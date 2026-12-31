//! One person's status updates, shown one after the other in the
//! [`crate::lightbox`]: photos and texts for a few seconds, videos to their
//! end. A bar on top has one segment per update; after the last one the
//! viewer closes.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use serpents_core::backend::Supported;
use serpents_core::{ChatKind, ChatMessage, Content, MessageStatus};

use crate::i18n::fl;
use crate::look::{self, LookView};
use crate::player::Player;
use crate::{Ui, dialogs, lightbox, util};

/// How long a photo or text is shown at least, and at most (long texts).
const SHOWN_MIN: Duration = Duration::from_secs(5);
const SHOWN_MAX: Duration = Duration::from_secs(20);
/// Loading that takes no longer than this leaves the previous picture up.
const PATIENCE: Duration = Duration::from_millis(250);
/// Reading speed, in characters per second.
const READING: f64 = 15.0;

const BAR: f64 = 3.0;
const GAP: f64 = 4.0;

/// What moves the current update's progress.
enum Running {
    /// Being fetched: the time stands still.
    Loading,
    /// Shown for a time.
    Timed { shown: Duration, total: Duration },
    Playing(Rc<Player>),
}

struct Viewer {
    ui: Rc<Ui>,
    items: Vec<ChatMessage>,
    index: Cell<usize>,
    running: RefCell<Running>,
    /// The previous video: its last frame stays until the next picture is here.
    leaving: RefCell<Option<Rc<Player>>>,
    paused: Cell<bool>,
    /// The current update's progress, 0…1.
    progress: Cell<f64>,
    /// Frame time of the last tick, in microseconds.
    last_tick: Cell<i64>,
    /// Bumped per shown update so late downloads of the previous one are dropped.
    generation: Cell<u64>,
    path: RefCell<Option<PathBuf>>,
    /// The next photo, decoded in advance: its index, file and picture.
    ahead: RefCell<Option<(usize, PathBuf, gdk::Texture)>>,
    page: glib::WeakRef<gtk::Widget>,
    bar: gtk::DrawingArea,
    pic: gtk::Picture,
    text: gtk::Label,
    /// Behind a text whose author chose colours.
    backdrop: LookView,
    spinner: adw::Spinner,
    caption: gtk::Label,
    prev: gtk::Button,
    next: gtk::Button,
    pause: gtk::Button,
    external: gtk::Button,
    /// Who saw it, for ours.
    views: gtk::Button,
    /// Where one answers, for others'.
    reply: gtk::Entry,
}

/// Whether the user has not seen this one yet.
pub fn is_new(m: &ChatMessage) -> bool {
    !m.key.from_me && m.status < MessageStatus::Read
}

/// How long to show something with this text in it.
fn reading_time(text: &str) -> Duration {
    Duration::from_secs_f64(text.chars().count() as f64 / READING).clamp(SHOWN_MIN, SHOWN_MAX)
}

fn caption_of(m: &ChatMessage) -> &str {
    match &m.content {
        Content::Image { caption: Some(c), .. } | Content::Video { caption: Some(c), .. } => c.trim(),
        _ => "",
    }
}

/// How full segment `i` is while `current` is at `progress`.
fn filled(i: usize, current: usize, progress: f64) -> f64 {
    match i.cmp(&current) {
        std::cmp::Ordering::Less => 1.0,
        std::cmp::Ordering::Equal => progress.clamp(0.0, 1.0),
        std::cmp::Ordering::Greater => 0.0,
    }
}

/// Shows `who`'s updates of the last 24 hours, from the oldest on.
pub fn open(ui: &Rc<Ui>, who: &str) {
    let people = ui.backend.store().statuses_by_person(util::now()).unwrap_or_default();
    let Some(person) = people.into_iter().find(|p| p.who == who) else {
        // Over 24 hours old, or deleted, since the list was made.
        ui.sidebar.reload_status(ui);
        return;
    };

    let pic = gtk::Picture::new();
    pic.set_can_shrink(true);
    let body = gtk::Overlay::new();
    body.add_css_class("lightbox-body");
    body.set_child(Some(&pic));
    let backdrop = LookView::new();
    body.add_overlay(&backdrop);
    let text = gtk::Label::new(None);
    text.add_css_class("status-text");
    text.set_wrap(true);
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_justify(gtk::Justification::Center);
    text.set_max_width_chars(40);
    text.set_halign(gtk::Align::Center);
    text.set_valign(gtk::Align::Center);
    text.set_can_target(false);
    body.add_overlay(&text);
    let nav = |icon: &str, tip: &str, align: gtk::Align| {
        let b = gtk::Button::from_icon_name(icon);
        for c in ["osd", "circular", "lightbox-nav"] {
            b.add_css_class(c);
        }
        b.set_tooltip_text(Some(tip));
        b.set_halign(align);
        b.set_valign(gtk::Align::Center);
        b.set_margin_start(16);
        b.set_margin_end(16);
        body.add_overlay(&b);
        b
    };
    let prev = nav("go-previous-symbolic", &fl!("previous-status", stories = serpents_core::service::stories()), gtk::Align::Start);
    let next = nav("go-next-symbolic", &fl!("next-status", stories = serpents_core::service::stories()), gtk::Align::End);
    let spinner = adw::Spinner::new();
    spinner.set_size_request(48, 48);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_can_target(false);
    body.add_overlay(&spinner);
    let caption = gtk::Label::new(None);
    caption.add_css_class("lightbox-caption");
    caption.set_wrap(true);
    caption.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    caption.set_justify(gtk::Justification::Center);
    caption.set_max_width_chars(80);
    let bar = gtk::DrawingArea::new();
    bar.add_css_class("status-progress");
    bar.set_content_height(BAR as i32);
    bar.set_hexpand(true);

    let reply = gtk::Entry::new();
    reply.add_css_class("status-reply");
    reply.set_max_width_chars(50);
    reply.set_halign(gtk::Align::Center);
    reply.set_input_hints(gtk::InputHints::EMOJI);
    reply.set_show_emoji_icon(true);
    let views = gtk::Button::new();
    views.add_css_class("flat");
    views.set_valign(gtk::Align::Center);

    // From the first one that is new; if none is, from the start.
    let first = person.updates.iter().position(is_new).unwrap_or(0);
    let v = Rc::new(Viewer {
        ui: ui.clone(),
        items: person.updates,
        index: Cell::new(first),
        running: RefCell::new(Running::Loading),
        leaving: RefCell::default(),
        paused: Cell::new(false),
        progress: Cell::new(0.0),
        last_tick: Cell::new(0),
        generation: Cell::new(0),
        path: RefCell::default(),
        ahead: RefCell::default(),
        page: glib::WeakRef::new(),
        bar,
        pic,
        text,
        backdrop,
        spinner,
        caption,
        prev,
        next,
        pause: lightbox::action("media-playback-pause-symbolic", &fl!("pause")),
        external: lightbox::action("document-open-symbolic", &fl!("open-with-other-app")),
        views,
        reply,
    });
    let mut actions: Vec<gtk::Widget> = vec![v.pause.clone().upcast(), v.external.clone().upcast()];
    if person.from_me {
        actions.insert(0, v.views.clone().upcast());
        v.views.connect_clicked(weakly(&v, |v| {
            v.set_paused(true);
            dialogs::message_info(&v.ui, &v.items[v.index.get()]);
        }));
        let delete = lightbox::action("user-trash-symbolic", &fl!("delete-for-everyone"));
        delete.connect_clicked(weakly(&v, |v| v.delete()));
        actions.push(delete.upcast());
    }
    let title = if person.from_me { fl!("my-status", stories = serpents_core::service::stories()) } else { ui.backend.store().display_name(who) };
    let page = lightbox::frame(ui, &title, "", &actions, body.upcast_ref(), Some(v.caption.upcast_ref()));
    if let Some(page) = page.downcast_ref::<gtk::Box>() {
        page.prepend(&v.bar);
        page.append(&v.reply);
    }
    v.page.set(Some(&page));

    v.prev.connect_clicked(weakly(&v, |v| v.back()));
    v.next.connect_clicked(weakly(&v, |v| v.advance()));
    v.pause.connect_clicked(weakly(&v, |v| v.set_paused(!v.paused.get())));
    v.external.connect_clicked(weakly(&v, |v| {
        if let Some(path) = v.path.borrow().as_ref() {
            v.set_paused(true);
            util::open_file(&v.ui, path);
        }
    }));
    v.reply.connect_activate(glib::clone!(
        #[weak] v,
        move |_| v.answer()
    ));
    // Time to write.
    let writing = gtk::EventControllerFocus::new();
    writing.connect_enter(glib::clone!(
        #[weak] v,
        move |_| v.set_paused(true)
    ));
    v.reply.add_controller(writing);
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[weak] v,
        move |_, _, _, _| {
            v.set_paused(!v.paused.get());
        }
    ));
    v.pic.add_controller(click);
    v.bar.set_draw_func(glib::clone!(
        #[weak] v,
        move |area, cr, width, _| {
            draw_segments(area, cr, f64::from(width), v.items.len(), |i| filled(i, v.index.get(), v.progress.get()));
        }
    ));
    let w = Rc::downgrade(&v);
    page.add_tick_callback(move |_, clock| match w.upgrade() {
        Some(v) => {
            v.tick(clock.frame_time());
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });

    v.show();
    // The key handler holds the only lasting reference: the lightbox drops it
    // on closing, and a playing video with it.
    ui.lightbox.show(&page, move |key| {
        if v.reply.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
            return false;
        }
        match key {
            gdk::Key::Left | gdk::Key::KP_Left => v.back(),
            gdk::Key::Right | gdk::Key::KP_Right => v.advance(),
            gdk::Key::space => v.set_paused(!v.paused.get()),
            _ => return false,
        }
        true
    });
}

/// A button handler that does not keep the viewer alive.
fn weakly(v: &Rc<Viewer>, act: impl Fn(&Rc<Viewer>) + 'static) -> impl Fn(&gtk::Button) + 'static {
    glib::clone!(
        #[weak] v,
        move |_| {
            act(&v);
        }
    )
}

impl Viewer {
    /// The next update; after the last one the viewer closes.
    fn advance(self: &Rc<Self>) {
        if self.index.get() + 1 < self.items.len() {
            self.index.set(self.index.get() + 1);
            self.show();
        } else {
            self.ui.lightbox.close();
        }
    }

    /// The previous update, or the first one again from its start.
    fn back(self: &Rc<Self>) {
        self.index.set(self.index.get().saturating_sub(1));
        self.show();
    }

    fn set_paused(&self, paused: bool) {
        self.paused.set(paused);
        if let Running::Playing(p) = &*self.running.borrow() {
            if paused { p.pause() } else { p.play() }
        }
        self.pause.set_icon_name(if paused { "media-playback-start-symbolic" } else { "media-playback-pause-symbolic" });
        self.pause.set_tooltip_text(Some(&if paused { fl!("play") } else { fl!("pause") }));
    }

    /// Moves the progress on, once per frame while the viewer is visible.
    fn tick(self: &Rc<Self>, now: i64) {
        // After a pause in drawing (window hidden) it goes on where it was.
        let step = Duration::from_micros((now - self.last_tick.replace(now)).clamp(0, 500_000) as u64);
        if self.paused.get() {
            return;
        }
        let mut failed = false;
        let (progress, over) = match &mut *self.running.borrow_mut() {
            Running::Loading => return,
            Running::Timed { shown, total } => {
                *shown += step;
                (shown.as_secs_f64() / total.as_secs_f64(), *shown >= *total)
            }
            Running::Playing(p) => {
                failed = p.failed();
                (p.fraction(), p.ended())
            }
        };
        if failed {
            self.show_failure(&fl!("cannot-play-file"));
        } else if over {
            self.advance();
        } else if progress != self.progress.replace(progress) {
            self.bar.queue_draw();
        }
    }

    fn show(self: &Rc<Self>) {
        let index = self.index.get();
        let m = &self.items[index];
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        if let Running::Playing(p) = self.running.replace(Running::Loading) {
            p.pause();
            self.leaving.replace(Some(p));
        }
        self.progress.set(0.0);
        self.bar.queue_draw();
        self.set_paused(false);
        self.path.replace(None);

        if !m.content.is_media() {
            let written = m.preview().trim().to_string();
            self.pic.set_paintable(None::<&gdk::Paintable>);
            self.describe(&written);
            self.color();
            self.seen();
            self.running.replace(Running::Timed { shown: Duration::ZERO, total: reading_time(&written) });
            self.fetch_next();
            return;
        }
        if let Some((_, path, texture)) = self.ahead.take().filter(|(i, ..)| *i == index) {
            self.start(path, Media::Photo(texture));
            self.fetch_next();
            return;
        }

        // The previous picture stays for a moment: usually the new one is here
        // by then. If not, its small preview, at the size of the real one.
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(PATIENCE, move || {
            let Some(v) = w.upgrade().filter(|v| v.generation.get() == generation && v.path.borrow().is_none()) else { return };
            if !matches!(&*v.running.borrow(), Running::Loading) {
                return; // it failed
            }
            v.show_preview();
            v.spinner.set_visible(true);
        });
        let w = Rc::downgrade(self);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] self.ui.backend,
            #[strong] m,
            async move {
                let loaded = match backend.download_media(&m.key).await {
                    Ok(path) => prepare(&m, path.clone()).await.map(|media| (path, media)),
                    Err(e) => Err((e.message(), e.detail())),
                };
                let Some(v) = w.upgrade().filter(|v| v.generation.get() == generation) else { return };
                match loaded {
                    Ok((path, media)) => v.start(path, media),
                    Err((text, detail)) => {
                        log::warn!("status {}: {detail}", m.key.id);
                        v.show_preview();
                        v.show_failure(&text);
                    }
                }
                v.fetch_next();
            }
        ));
    }

    /// Everything around the picture, changed together with it. `written`
    /// stands in the middle.
    fn describe(&self, written: &str) {
        let m = &self.items[self.index.get()];
        if let Some(page) = self.page.upgrade() {
            let (time, number) = (util::format_time(m.timestamp), self.index.get() + 1);
            let mut subtitle = match self.items.len() {
                1 => time,
                total => fl!("photo-position", time = time.as_str(), index = number, total = total),
            };
            // A group's: by whom.
            let group = m.key.sender.as_deref().is_some_and(|s| self.ui.backend.store().kind_of(s) == ChatKind::Group);
            if group && !m.sender_name.is_empty() {
                subtitle = format!("{} · {subtitle}", m.sender_name);
            }
            lightbox::set_subtitle(&page, &subtitle);
        }
        self.prev.set_visible(self.index.get() > 0);
        self.next.set_visible(self.index.get() + 1 < self.items.len());
        self.external.set_visible(m.content.is_media());
        let caption = caption_of(m);
        util::wrap_words(&self.caption, caption);
        self.caption.set_label(caption);
        self.caption.set_visible(!caption.is_empty());
        self.text.set_label(written);
        self.text.set_visible(!written.is_empty());
        self.spinner.set_visible(false);
        self.backdrop.show(None);
        self.text.set_attributes(None);
        self.leaving.take();
        if m.key.from_me {
            self.views.set_visible(self.ui.backend.stories().is_some_and(|s| s.knows_viewers()));
            self.views.set_label(&fl!("status-viewers", count = dialogs::viewers(&self.ui, m)));
        }
        self.reply.set_text("");
        self.reply.set_editable(true);
        let answerable = self.ui.backend.stories().is_some_and(|s| s.takes_reply(&m.key));
        self.reply.set_visible(answerable);
        if answerable {
            let author = m.key.sender.as_deref().unwrap_or_default();
            let hint = fl!("status-reply-to", name = self.ui.backend.store().display_name(author));
            self.reply.set_placeholder_text(Some(&hint));
            self.reply.update_property(&[gtk::accessible::Property::Label(&hint)]);
        }
    }

    /// The colours its author chose for a text.
    fn color(&self) {
        let look = self.ui.backend.stories().and_then(|s| s.look(&self.items[self.index.get()].key));
        if let Some(look) = look {
            self.text.set_attributes(Some(&look::text_attributes(&look)));
            self.backdrop.show(Some(look));
        }
    }

    /// It is on the screen: no longer new, and its author may know.
    fn seen(&self) {
        let m = &self.items[self.index.get()];
        if !is_new(m) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] self.ui.backend,
            #[strong(rename_to = key)] m.key,
            async move {
                let Some(stories) = backend.stories() else { return };
                if let Err(e) = stories.status_viewed(&key).await {
                    log::warn!("status {} is seen here only: {}", key.id, e.detail());
                }
            }
        ));
    }

    /// Sends what is in the text box to the author.
    fn answer(self: &Rc<Self>) {
        let text = self.reply.text().trim().to_string();
        // Not editable: it is on its way already.
        if text.is_empty() || !self.reply.is_editable() {
            return;
        }
        let (key, generation) = (self.items[self.index.get()].key.clone(), self.generation.get());
        self.reply.set_editable(false);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = ui)] self.ui,
            async move {
                let sent = async { ui.backend.stories().supported()?.reply_to_status(&key, &text).await }.await;
                match &sent {
                    Ok(()) => ui.toast(fl!("status-reply-sent")),
                    Err(e) => {
                        log::warn!("no answer to status {}: {}", key.id, e.detail());
                        ui.toast(e.message());
                    }
                }
                let Some(v) = w.upgrade().filter(|v| v.generation.get() == generation) else { return };
                v.reply.set_editable(true);
                if sent.is_ok() {
                    v.reply.set_text("");
                    v.pause.grab_focus();
                    v.set_paused(false);
                }
            }
        ));
    }

    /// The small picture that came with the message.
    fn show_preview(&self) {
        log::debug!("status {}: preview shown while it loads", self.index.get() + 1);
        let m = &self.items[self.index.get()];
        let preview = match &m.content {
            Content::Image { thumbnail, .. } => util::texture_from_bytes(thumbnail).and_then(|t| crate::image_view::placeholder(m, &t)),
            Content::Video { thumbnail, .. } => util::texture_from_bytes(thumbnail).map(|t| t.upcast()),
            _ => None,
        };
        self.fit();
        self.pic.set_paintable(preview.as_ref());
        self.describe("");
    }

    /// Photos at their own size at most; videos fill the window.
    fn fit(&self) {
        let video = matches!(self.items[self.index.get()].content, Content::Video { .. });
        self.pic.set_content_fit(if video { gtk::ContentFit::Contain } else { gtk::ContentFit::ScaleDown });
    }

    fn start(self: &Rc<Self>, path: PathBuf, media: Media) {
        self.path.replace(Some(path));
        log::debug!("status {}: ready", self.index.get() + 1);
        let m = &self.items[self.index.get()];
        match media {
            Media::Photo(texture) => {
                self.fit();
                self.pic.set_paintable(Some(&texture));
                self.describe("");
                self.seen();
                self.running.replace(Running::Timed { shown: Duration::ZERO, total: reading_time(caption_of(m)) });
            }
            Media::Playable(p) => {
                match p.paintable.clone() {
                    // Its first frame takes a moment more.
                    Some(frames) if frames.intrinsic_width() == 0 => {
                        let (w, generation) = (Rc::downgrade(self), self.generation.get());
                        let waiting = Cell::new(true);
                        frames.connect_invalidate_size(move |frames| {
                            if let Some(v) = w.upgrade().filter(|v| v.generation.get() == generation)
                                && frames.intrinsic_width() > 0
                                && waiting.replace(false)
                            {
                                v.show_frames(frames);
                            }
                        });
                    }
                    Some(frames) => self.show_frames(&frames),
                    None => {
                        self.pic.set_paintable(None::<&gdk::Paintable>);
                        self.describe(m.preview().trim());
                        self.seen();
                    }
                }
                p.stay_at_end();
                // The same video again: from its start.
                if p.position().is_some_and(|at| !at.is_zero()) {
                    p.seek(0.0);
                }
                // Paused while it was loading: it starts with the next click.
                if !self.paused.get() {
                    p.play();
                }
                self.running.replace(Running::Playing(p));
            }
        }
    }

    fn show_frames(&self, frames: &gdk::Paintable) {
        self.fit();
        self.pic.set_paintable(Some(frames));
        self.describe("");
        self.seen();
    }

    /// Says what is wrong in the update's place, and goes on after a while.
    fn show_failure(&self, what: &str) {
        self.text.set_label(what);
        self.text.set_visible(true);
        self.spinner.set_visible(false);
        self.running.replace(Running::Timed { shown: Duration::ZERO, total: SHOWN_MIN });
    }

    /// Has the next update ready by the time it is its turn.
    fn fetch_next(self: &Rc<Self>) {
        let index = self.index.get() + 1;
        let Some(m) = self.items.get(index).filter(|m| m.content.is_media()) else { return };
        let w = Rc::downgrade(self);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] self.ui.backend,
            #[strong] m,
            async move {
                let Ok(path) = backend.download_media_from_cdn(&m.key).await else { return };
                if !matches!(m.content, Content::Image { .. }) {
                    return;
                }
                if let Ok(texture) = crate::image_view::decode_full(path.clone()).await
                    && let Some(v) = w.upgrade().filter(|v| v.index.get() + 1 == index)
                {
                    v.ahead.replace(Some((index, path, texture)));
                }
            }
        ));
    }

    /// Deletes the shown update (one of ours), after asking.
    fn delete(self: &Rc<Self>) {
        let id = self.items[self.index.get()].key.id.clone();
        let was_paused = self.paused.get();
        self.set_paused(true);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = ui)] self.ui,
            async move {
                if !dialogs::confirm(&ui, &fl!("delete-status-confirm", stories = serpents_core::service::stories()), &fl!("delete-status-body"), &fl!("delete")).await {
                    if let Some(v) = w.upgrade() {
                        v.set_paused(was_paused);
                    }
                    return;
                }
                if w.upgrade().is_some() {
                    ui.lightbox.close();
                }
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    async move { backend.stories().supported()?.revoke_status(&id).await }
                ), |ui, _| {
                    ui.toast(fl!("status-deleted", stories = serpents_core::service::stories()));
                    ui.sidebar.reload_status(ui);
                });
            }
        ));
    }
}

enum Media {
    Photo(gdk::Texture),
    Playable(Rc<Player>),
}

/// Ready to be shown; or what to say instead, and the details for the log.
async fn prepare(m: &ChatMessage, path: PathBuf) -> Result<Media, (String, String)> {
    let play = |video| Player::open(&crate::media_view::player_key(m), &path, video).map(Media::Playable).map_err(|e| (fl!("play-failed"), e));
    match &m.content {
        Content::Video { .. } => play(true),
        Content::Audio { .. } => play(false),
        _ => crate::image_view::decode_full(path).await.map(Media::Photo).map_err(|e| (e.message(), e.detail())),
    }
}

fn draw_segments(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, width: f64, count: usize, filled: impl Fn(usize) -> f64) {
    let c = area.color();
    let gap = if count > 40 { 1.0 } else { GAP };
    let segment = ((width - gap * (count.max(1) - 1) as f64) / count.max(1) as f64).max(1.0);
    for i in 0..count {
        let x = i as f64 * (segment + gap);
        for (share, alpha) in [(1.0, 0.3), (filled(i), 1.0)] {
            if share > 0.0 {
                cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), f64::from(c.alpha()) * alpha);
                cr.rectangle(x, 0.0, segment * share, BAR);
                let _ = cr.fill();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_fill_one_after_the_other() {
        let bar = |current, progress| (0..4).map(|i| filled(i, current, progress)).collect::<Vec<_>>();
        assert_eq!(bar(0, 0.0), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(bar(2, 0.25), [1.0, 1.0, 0.25, 0.0]);
        assert_eq!(bar(3, 1.5), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn long_texts_stay_longer() {
        assert_eq!(reading_time(""), SHOWN_MIN);
        assert_eq!(reading_time(&"a".repeat(150)), Duration::from_secs(10));
        assert_eq!(reading_time(&"a".repeat(5000)), SHOWN_MAX);
    }
}
