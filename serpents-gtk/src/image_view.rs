//! Photos: shown inline at full quality once downloaded (WhatsApp also
//! downloads photos automatically), and enlarged in the [`crate::lightbox`]
//! with zoom, panning and previous/next through the chat's photos.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serpents_core::{ChatMessage, Content, Fault};

use crate::{Ui, lightbox, util};
use crate::i18n::fl;

/// Longest side of the inline (downscaled) copy, in pixels.
const INLINE_MAX: i32 = 1024;
/// Longest side in the viewer: plenty for zooming, bounded in memory.
const FULL_MAX: i32 = 4096;
const CACHE: std::num::NonZeroUsize = std::num::NonZeroUsize::new(48).unwrap();

/// An inline picture and its "load from phone" badge.
type Shown = (glib::WeakRef<gtk::Picture>, glib::WeakRef<gtk::Widget>);

thread_local! {
    /// Downscaled inline textures, the least recently used dropped first.
    static INLINE: RefCell<lru::LruCache<String, gdk::Texture>> = RefCell::new(lru::LruCache::new(CACHE));
    /// Photos the CDN could not deliver, not retried on every redraw of
    /// their row; `true` when only the phone can still send them.
    static FAILED: RefCell<HashMap<String, bool>> = RefCell::default();
    /// Downloads in progress.
    static LOADING: RefCell<std::collections::HashSet<String>> = RefCell::default();
    /// Photos being sent again by the phone (after a click on "Load from phone").
    static FROM_PHONE: RefCell<std::collections::HashSet<String>> = RefCell::default();
    /// Inline photos on screen (picture and its "load from phone" badge), so
    /// a finished download updates every copy, wherever it was started.
    static SHOWN: RefCell<HashMap<String, Vec<Shown>>> = RefCell::default();
    /// Each photo's blurred stand-in, for when it turns out to need a download.
    static STAND_INS: RefCell<HashMap<String, Option<gdk::Texture>>> = RefCell::default();

}

/// The blurred stand-in for a photo that cannot be shown itself (it needs an
/// explicit download): its embedded thumbnail, or the first scan the app fetched
/// while the photo was still on the service's servers.
fn stand_in(m: &ChatMessage) -> Option<gdk::Texture> {
    let Content::Image { thumbnail, .. } = &m.content else { return None };
    util::texture_from_bytes(thumbnail)
}

fn key_of(m: &ChatMessage) -> String {
    format!("{}|{}", m.key.chat, m.key.id)
}

fn cached(key: &str) -> Option<gdk::Texture> {
    INLINE.with_borrow_mut(|c| c.get(key).cloned())
}

fn remember(key: String, tex: gdk::Texture) {
    INLINE.with_borrow_mut(|c| c.put(key, tex));
}

/// Decodes `path` off the main thread, honouring EXIF orientation and
/// scaled so its longest side is at most `max`.
async fn decode(path: PathBuf, max: i32) -> serpents_core::Result<gdk::Texture> {
    decode_raw(path, max).await.map_err(|e| Fault::Picture.with(e))
}

async fn decode_raw(path: PathBuf, max: i32) -> Result<gdk::Texture, String> {
    let raw = gio::spawn_blocking(move || -> Result<(glib::Bytes, i32, i32, usize, bool), String> {
        use gtk::gdk_pixbuf::Pixbuf;
        let (_, w, h) = Pixbuf::file_info(&path).ok_or("unknown image format")?;
        let scale = (f64::from(max) / f64::from(w.max(h).max(1))).min(1.0);
        let pb = Pixbuf::from_file_at_scale(&path, (f64::from(w) * scale) as i32, (f64::from(h) * scale) as i32, true)
            .map_err(|e| e.to_string())?;
        let pb = pb.apply_embedded_orientation().unwrap_or(pb);
        Ok((pb.read_pixel_bytes(), pb.width(), pb.height(), pb.rowstride() as usize, pb.has_alpha()))
    })
    .await
    .map_err(|_| "decoder crashed".to_string())??;
    let (bytes, w, h, stride, alpha) = raw;
    let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    Ok(gdk::MemoryTexture::new(w, h, format, &bytes, stride).upcast())
}

/// A photo file as a small preview.
pub async fn decode_small(path: PathBuf) -> serpents_core::Result<gdk::Texture> {
    decode(path, 160).await
}

/// A photo file in the viewer's quality.
pub async fn decode_full(path: PathBuf) -> serpents_core::Result<gdk::Texture> {
    decode(path, FULL_MAX).await
}

/// A preview of the photo or video `m` that takes the same place as the real
/// one, so nothing jumps when that replaces it. `None` if its size is unknown.
pub fn placeholder(m: &ChatMessage, preview: &gdk::Texture) -> Option<gdk::Paintable> {
    let (w, h) = match &m.content {
        Content::Image { width, height, .. } if *width > 0 && *height > 0 => (*width as f32, *height as f32),
        _ => return None,
    };
    let snapshot = gtk::Snapshot::new();
    snapshot.append_texture(preview, &gtk::graphene::Rect::new(0.0, 0.0, w, h));
    snapshot.to_paintable(Some(&gtk::graphene::Size::new(w, h)))
}

/// Inline display size: at most 300 wide and 400 high, aspect preserved.
fn inline_size(m: &ChatMessage, thumb: Option<&gdk::Texture>) -> (i32, i32) {
    let Content::Image { width, height, .. } = &m.content else { return (300, 200) };
    let (w, h) = match (width, height, thumb) {
        (w, h, _) if *w > 0 && *h > 0 => (f64::from(*w), f64::from(*h)),
        (_, _, Some(t)) => (f64::from(t.width()), f64::from(t.height())),
        _ => return (300, 200),
    };
    let ratio = h / w;
    let width = w.clamp(120.0, 300.0);
    let height = (width * ratio).clamp(120.0, 400.0);
    let width = if height >= 400.0 { (400.0 / ratio).clamp(120.0, 300.0) } else { width };
    (width as i32, height as i32)
}

/// Over a photo or sticker that does not come by itself ([`comes_by_itself`], or the
/// service's servers dropped it): the download's size, as
/// WhatsApp shows it, on a button that gets it, from the phone if need be ([`show_expired`]); a
/// spinner takes its place until the file is here ([`show_loading`]). The
/// click is the picture's.
pub fn phone_badge(size: u64) -> gtk::Stack {
    let button = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for c in ["osd", "media-badge", "phone-badge"] {
        button.add_css_class(c);
    }
    button.append(&gtk::Image::from_icon_name("folder-download-symbolic"));
    let label = if size > 0 { glib::format_size(size).to_string() } else { fl!("download") };
    button.append(&gtk::Label::new(Some(&label)));
    let spinner = adw::Spinner::new();
    spinner.set_size_request(40, 40);
    spinner.add_css_class("osd");
    spinner.add_css_class("phone-spinner");
    spinner.set_tooltip_text(Some(&fl!("asking-your-phone")));
    let badge = gtk::Stack::new();
    badge.set_hhomogeneous(false);
    badge.set_vhomogeneous(false);
    badge.add_named(&button, Some("button"));
    badge.add_named(&spinner, Some("loading"));
    badge.set_halign(gtk::Align::Center);
    badge.set_valign(gtk::Align::Center);
    badge.set_can_target(false);
    badge.set_visible(false);
    badge
}

fn is_here(m: &ChatMessage) -> bool {
    m.media_path.as_deref().is_some_and(|p| std::path::Path::new(p).exists())
}

/// Whether the file of `m` is got when the message is seen, or only with a click.
pub fn comes_by_itself(m: &ChatMessage) -> bool {
    is_here(m) || m.timestamp >= serpents_core::service::media_since(util::now())
}

/// The photo inside a message bubble.
pub fn inline(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    let key = key_of(m);
    let thumb = stand_in(m);
    let (w, h) = inline_size(m, thumb.as_ref());

    let frame = gtk::Overlay::new();
    frame.add_css_class("image-message");
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.set_halign(gtk::Align::Start);
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    pic.set_cursor_from_name(Some("pointer"));
    pic.set_tooltip_text(Some(&fl!("view-photo")));
    frame.set_child(Some(&util::fixed_size(&pic, w, h)));

    let badge = phone_badge(match &m.content {
        Content::Image { size, .. } => *size,
        _ => 0,
    });
    frame.add_overlay(&badge);
    SHOWN.with_borrow_mut(|s| {
        let list = s.entry(key.clone()).or_default();
        list.retain(|(p, _)| p.upgrade().is_some());
        list.push((pic.downgrade(), badge.clone().upcast::<gtk::Widget>().downgrade()));
    });
    // While the photo loads by itself (from disk or the server): an
    // empty frame, a spinner if it takes a moment; no blurred stand-in.
    let loading = adw::Spinner::new();
    loading.set_size_request(32, 32);
    loading.set_halign(gtk::Align::Center);
    loading.set_valign(gtk::Align::Center);
    loading.set_widget_name("photo-spinner");
    loading.set_can_target(false);
    loading.set_visible(false);
    frame.add_overlay(&loading);
    STAND_INS.with_borrow_mut(|s| s.insert(key.clone(), thumb));
    // Fetched meanwhile, by another way than a click on it.
    if is_here(m) {
        FAILED.with_borrow_mut(|f| f.remove(&key));
    } else if cached(&key).is_none() && !comes_by_itself(m) {
        // The button, from the start.
        FAILED.with_borrow_mut(|f| *f.entry(key.clone()).or_insert(true));
    }
    if FROM_PHONE.with_borrow(|p| p.contains(&key)) {
        show_stand_in(&key, &pic);
        show_loading(badge.upcast_ref());
    } else if let Some(expired) = FAILED.with_borrow(|f| f.get(&key).copied()) {
        show_stand_in(&key, &pic);
        if expired {
            show_expired(&pic, badge.upcast_ref());
        }
    }

    match cached(&key) {
        Some(tex) => pic.set_paintable(Some(&tex)),
        None => {
            // Fetched once the row is actually shown.
            let (ui, started) = (Rc::downgrade(ui), Cell::new(false));
            pic.connect_map(glib::clone!(
                #[strong] m,
                move |p| {
                    if let Some(ui) = ui.upgrade().filter(|_| !started.replace(true)) {
                        load_inline(&ui, &m);
                        // The spinner, unless the photo is there in a moment.
                        let (p, key) = (p.downgrade(), key_of(&m));
                        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                            if let Some(p) = p.upgrade()
                                && LOADING.with_borrow(|l| l.contains(&key))
                            {
                                set_photo_spinner(&p, true);
                            }
                        });
                    }
                }
            ));
        }
    }

    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[strong] ui,
        #[strong] m,
        move |g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            let key = key_of(&m);
            // Only the phone has it: the first click fetches it, the next one opens it.
            if cached(&key).is_none() && FAILED.with_borrow(|f| f.get(&key) == Some(&true)) {
                load_from_phone(&ui, &m);
            } else {
                open(&ui, &m);
            }
        }
    ));
    pic.add_controller(click);
    frame.upcast()
}

/// Asks the phone for a photo the server no longer has, with a spinner
/// in its place meanwhile. It is then shown in the chat; another click enlarges it.
fn load_from_phone(ui: &Rc<Ui>, m: &ChatMessage) {
    let key = key_of(m);
    if !FROM_PHONE.with_borrow_mut(|p| p.insert(key.clone())) {
        return; // already asked
    }
    for (_, badge) in shown_copies(&key) {
        if let Some(b) = badge {
            show_loading(&b);
        }
    }
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[strong] m,
        async move {
            let path = ui.backend.download_media(&m.key).await;
            let tex = match &path {
                Ok(p) => decode(p.clone(), INLINE_MAX).await,
                Err(e) => Err(e.clone()),
            };
            FROM_PHONE.with_borrow_mut(|p| p.remove(&key));
            match tex {
                Ok(tex) => publish(key, Ok(tex)),
                Err(e) => {
                    // The button again, to try once more.
                    for (pic, badge) in shown_copies(&key) {
                        if let Some(b) = badge {
                            show_expired(&pic, &b);
                        }
                    }
                    ui.error(&e);
                }
            }
        }
    ));
}

/// Every inline copy of a photo on screen, with its badge (if it has one).
fn shown_copies(key: &str) -> Vec<(gtk::Picture, Option<gtk::Widget>)> {
    SHOWN.with_borrow_mut(|s| {
        let list = s.entry(key.to_string()).or_default();
        list.retain(|(p, _)| p.upgrade().is_some());
        list.iter().filter_map(|(p, b)| Some((p.upgrade()?, b.upgrade()))).collect()
    })
}

pub fn show_loading(badge: &gtk::Widget) {
    badge.set_visible(true);
    if let Some(stack) = badge.downcast_ref::<gtk::Stack>() {
        stack.set_visible_child_name("loading");
    }
}

/// Fills `pic` with a photo message as a preview (the chat info's media grid):
/// the cached copy, else the embedded thumbnail meanwhile and a CDN download
/// (never the phone) decoded off the UI thread, exactly as for inline photos.
pub fn fill_picture(ui: &Rc<Ui>, m: &ChatMessage, pic: &gtk::Picture) {
    let key = key_of(m);
    if let Some(tex) = cached(&key) {
        pic.set_paintable(Some(&tex));
        return;
    }
    // No "load from phone" badge here; the blurred stand-in only for a photo
    // that needs a download.
    STAND_INS.with_borrow_mut(|s| s.insert(key.clone(), stand_in(m)));
    if FAILED.with_borrow(|f| f.contains_key(&key)) {
        show_stand_in(&key, pic);
    }
    SHOWN.with_borrow_mut(|s| {
        let list = s.entry(key).or_default();
        list.retain(|(p, _)| p.upgrade().is_some());
        list.push((pic.downgrade(), glib::WeakRef::new()));
    });
    load_inline(ui, m);
}

/// Shows the photo's blurred stand-in (when it needs an explicit download).
fn show_stand_in(key: &str, pic: &gtk::Picture) {
    if cached(key).is_some() {
        return;
    }
    if let Some(t) = STAND_INS.with_borrow(|s| s.get(key).cloned().flatten()) {
        pic.set_paintable(Some(&t));
        pic.add_css_class("blurred");
    }
}

fn set_photo_spinner(pic: &gtk::Picture, visible: bool) {
    // The photo's frame: the overlay around it (the photo sits in clamps).
    let mut child = pic.ancestor(gtk::Overlay::static_type()).and_then(|f| f.first_child());
    while let Some(c) = child {
        if c.widget_name() == "photo-spinner" {
            c.set_visible(visible);
        }
        child = c.next_sibling();
    }
}

pub fn show_expired(pic: &gtk::Picture, badge: &gtk::Widget) {
    badge.set_visible(true);
    if let Some(stack) = badge.downcast_ref::<gtk::Stack>() {
        stack.set_visible_child_name("button");
    }
    pic.set_tooltip_text(Some(&fl!("photo-expired-hint", service = crate::service_name())));
}

/// Fetches the inline copy from the CDN only; never wakes the phone.
fn load_inline(ui: &Rc<Ui>, m: &ChatMessage) {
    let key = key_of(m);
    if FAILED.with_borrow(|f| f.contains_key(&key)) || !LOADING.with_borrow_mut(|l| l.insert(key.clone())) {
        return;
    }
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong(rename_to = msg_key)] m.key,
        async move {
            let result = match backend.download_media_from_cdn(&msg_key).await {
                Ok(path) => decode(path, INLINE_MAX).await.map_err(|e| (e, false)),
                Err(e) => {
                    let expired = e.fault == Fault::MediaExpired;
                    Err((e, expired))
                }
            };
            LOADING.with_borrow_mut(|l| l.remove(&key));
            publish(key, result);
        }
    ));
}

/// Puts a finished download (or its failure) into every inline copy.
fn publish(key: String, result: Result<gdk::Texture, (serpents_core::Error, bool)>) {
    let shown = shown_copies(&key);
    match result {
        Ok(tex) => {
            FAILED.with_borrow_mut(|f| f.remove(&key));
            remember(key, tex.clone());
            for (pic, badge) in shown {
                pic.set_paintable(Some(&tex));
                pic.remove_css_class("blurred");
                pic.set_tooltip_text(Some(&fl!("view-photo")));
                set_photo_spinner(&pic, false);
                if let Some(b) = badge {
                    b.set_visible(false);
                }
            }
        }
        // Not to be had by itself: the blurred stand-in; expired ones offer
        // the phone.
        Err((e, expired)) => {
            log::debug!("photo {key}: {}", e.detail());
            FAILED.with_borrow_mut(|f| f.insert(key.clone(), expired));
            let asking = FROM_PHONE.with_borrow(|p| p.contains(&key));
            for (pic, badge) in shown {
                set_photo_spinner(&pic, false);
                show_stand_in(&key, &pic);
                // (A phone fetch under way keeps its spinner.)
                if let Some(b) = badge.filter(|_| expired && !asking) {
                    show_expired(&pic, &b);
                }
            }
        }
    }
}

/// After the viewer obtained the file (possibly from the phone), the inline
/// copies get it too.
fn refresh_inline(key: String, path: PathBuf) {
    if cached(&key).is_some() {
        return;
    }
    glib::spawn_future_local(async move {
        if let Ok(tex) = decode(path, INLINE_MAX).await {
            publish(key, Ok(tex));
        }
    });
}

/// Who sent `m` and when, for the viewer header.
pub fn titles(ui: &Rc<Ui>, m: &ChatMessage) -> (String, String) {
    let who = if m.key.from_me {
        fl!("you")
    } else {
        ui.backend.store().display_name(m.key.sender.as_deref().unwrap_or(&m.key.chat))
    };
    let at = glib::DateTime::from_unix_local(m.timestamp)
        .ok()
        .and_then(|d| d.format(&fl!("format-photo-time")).ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    (who, at)
}

// ------------------------------------------------------------------ viewer

/// What the viewer can show.
enum Photo {
    Sent(Box<ChatMessage>),
    /// A person's or group's picture, and the small one that is here already.
    Profile { jid: String, name: String, small: Option<gdk::Texture> },
}

struct Viewer {
    ui: Rc<Ui>,
    items: Vec<Photo>,
    index: Cell<usize>,
    page: glib::WeakRef<gtk::Widget>,
    pic: gtk::Picture,
    scroller: gtk::ScrolledWindow,
    zoom: gtk::ToggleButton,
    spinner: adw::Spinner,
    /// "Asking your phone…", shown when loading takes a while.
    hint: gtk::Label,
    caption: gtk::Label,
    prev: gtk::Button,
    next: gtk::Button,
    path: RefCell<Option<PathBuf>>,
    /// Bumped per shown photo so late downloads of the previous one are dropped.
    generation: Cell<u64>,
    /// Where a zoom-in was clicked, as fractions of the photo.
    focus: Cell<(f64, f64)>,
}

/// Enlarges `m` over the whole window.
pub fn open(ui: &Rc<Ui>, m: &ChatMessage) {
    let mut items: Vec<ChatMessage> = ui
        .backend
        .store()
        .images(&m.key.chat)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| matches!(i.content, Content::Image { view_once: false, .. }))
        .collect();
    let index = match items.iter().position(|i| i.key.id == m.key.id) {
        Some(i) => i,
        None => {
            items = vec![m.clone()];
            0
        }
    };
    view(ui, items.into_iter().map(|m| Photo::Sent(Box::new(m))).collect(), index);
}

pub fn open_profile_picture(ui: &Rc<Ui>, jid: &str, name: &str, small: Option<gdk::Texture>) {
    view(ui, vec![Photo::Profile { jid: jid.into(), name: name.into(), small }], 0);
}

fn view(ui: &Rc<Ui>, items: Vec<Photo>, index: usize) {
    let pic = gtk::Picture::new();
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk::ContentFit::ScaleDown);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
    scroller.set_child(Some(&pic));
    let body = gtk::Overlay::new();
    body.add_css_class("lightbox-body");
    body.set_child(Some(&scroller));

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
    let prev = nav("go-previous-symbolic", &fl!("previous-photo"), gtk::Align::Start);
    let next = nav("go-next-symbolic", &fl!("next-photo"), gtk::Align::End);
    let spinner = adw::Spinner::new();
    spinner.set_size_request(48, 48);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_can_target(false);
    body.add_overlay(&spinner);
    let hint = gtk::Label::new(Some(&fl!("photo-from-phone-hint", service = crate::service_name())));
    hint.add_css_class("osd");
    hint.add_css_class("lightbox-hint");
    hint.set_justify(gtk::Justification::Center);
    hint.set_halign(gtk::Align::Center);
    hint.set_valign(gtk::Align::Center);
    hint.set_margin_top(120);
    hint.set_can_target(false);
    hint.set_visible(false);
    body.add_overlay(&hint);

    let zoom = gtk::ToggleButton::builder().icon_name("zoom-in-symbolic").tooltip_text(fl!("zoom")).build();
    zoom.add_css_class("flat");
    zoom.add_css_class("circular");
    let save = lightbox::action("document-save-as-symbolic", &fl!("save-as"));
    let external = lightbox::action("document-open-symbolic", &fl!("open-with-other-app"));

    let caption = gtk::Label::new(None);
    caption.add_css_class("lightbox-caption");
    caption.set_wrap(true);
    caption.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    caption.set_justify(gtk::Justification::Center);
    caption.set_selectable(true);
    caption.set_max_width_chars(80);

    let v = Rc::new(Viewer {
        ui: ui.clone(),
        items,
        index: Cell::new(index),
        page: glib::WeakRef::new(),
        pic,
        scroller,
        zoom,
        spinner,
        hint,
        caption,
        prev,
        next,
        path: RefCell::default(),
        generation: Cell::new(0),
        focus: Cell::new((0.5, 0.5)),
    });
    let page = lightbox::frame(
        ui,
        "",
        "",
        &[v.zoom.clone().upcast(), save.clone().upcast(), external.clone().upcast()],
        body.upcast_ref(),
        Some(v.caption.upcast_ref()),
    );
    v.page.set(Some(&page));

    v.prev.connect_clicked(glib::clone!(
        #[weak] v,
        move |_| {
            v.step(-1);
        }
    ));
    v.next.connect_clicked(glib::clone!(
        #[weak] v,
        move |_| {
            v.step(1);
        }
    ));
    v.zoom.connect_toggled(glib::clone!(
        #[weak] v,
        move |_| {
            v.apply_zoom();
        }
    ));
    save.connect_clicked(glib::clone!(
        #[weak] v,
        move |_| {
            v.save_as();
        }
    ));
    let w = Rc::downgrade(&v);
    external.connect_clicked(move |_| {
        if let Some(v) = w.upgrade()
            && let Some(path) = v.path.borrow().as_ref()
        {
            util::open_file(&v.ui, path);
        }
    });

    // Drag pans a zoomed photo; a click without dragging zooms on the photo
    // and closes beside it.
    let dragged = Rc::new(Cell::new(false));
    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0.0, 0.0)));
    let w = Rc::downgrade(&v);
    drag.connect_drag_begin(glib::clone!(
        #[strong] dragged,
        #[strong] start,
        move |_, _, _| {
            dragged.set(false);
            if let Some(v) = w.upgrade() {
                start.set((v.scroller.hadjustment().value(), v.scroller.vadjustment().value()));
            }
        }
    ));
    let (w, s) = (Rc::downgrade(&v), start);
    drag.connect_drag_update(glib::clone!(
        #[strong] dragged,
        move |_, dx, dy| {
            if dx.abs() + dy.abs() > 6.0 {
                dragged.set(true);
            }
            if let Some(v) = w.upgrade().filter(|v| v.zoom.is_active()) {
                v.pic.set_cursor_from_name(Some("grabbing"));
                v.scroller.hadjustment().set_value(s.get().0 - dx);
                v.scroller.vadjustment().set_value(s.get().1 - dy);
            }
        }
    ));
    drag.connect_drag_end(glib::clone!(
        #[weak] v,
        move |_, _, _| {
            v.update_cursor();
        }
    ));
    body.add_controller(drag);
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[weak] v,
        #[weak] body,
        move |_, _, x, y| {
            if dragged.get() {
                return;
            }
            let point = body.compute_point(&v.pic, &gtk::graphene::Point::new(x as f32, y as f32));
            match point.and_then(|p| v.on_photo(f64::from(p.x()), f64::from(p.y()))) {
                Some(focus) => {
                    v.focus.set(focus);
                    v.zoom.set_active(!v.zoom.is_active());
                }
                None => v.ui.lightbox.close(),
            }
        }
    ));
    body.add_controller(click);

    ui.lightbox.show(&page, glib::clone!(
        #[weak] v,
        #[upgrade_or] false,
        move |key| {
            match key {
                gdk::Key::Left | gdk::Key::KP_Left => v.step(-1),
                gdk::Key::Right | gdk::Key::KP_Right => v.step(1),
                gdk::Key::plus | gdk::Key::KP_Add | gdk::Key::equal => v.zoom.set_active(true),
                gdk::Key::minus | gdk::Key::KP_Subtract => v.zoom.set_active(false),
                _ => return false,
            }
            true
        }
    ));
    // The viewer lives as long as its page (it holds the page weakly).
    page.connect_destroy(glib::clone!(
        #[strong] v,
        move |_| {
            let _ = &v;
        }
    ));
    v.show();
}

impl Viewer {
    fn current(&self) -> &Photo {
        &self.items[self.index.get()]
    }

    fn step(self: &Rc<Self>, delta: isize) {
        let i = self.index.get() as isize + delta;
        if i >= 0 && (i as usize) < self.items.len() {
            self.index.set(i as usize);
            self.show();
        }
    }

    fn show(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let (title, mut subtitle) = match self.current() {
            Photo::Sent(m) => titles(&self.ui, m),
            Photo::Profile { name, .. } => (name.clone(), fl!("profile-picture")),
        };
        if self.items.len() > 1 {
            let index = self.index.get() + 1;
            subtitle = fl!("photo-position", time = subtitle.as_str(), index = index, total = self.items.len());
        }
        if let Some(page) = self.page.upgrade() {
            lightbox::set_titles(&page, &title, &subtitle);
        }
        let caption = match self.current() {
            Photo::Sent(m) => match &m.content {
                Content::Image { caption: Some(c), .. } => c.as_str(),
                _ => "",
            },
            Photo::Profile { .. } => "",
        };
        util::wrap_words(&self.caption, caption);
        self.caption.set_label(caption);
        self.caption.set_visible(!caption.is_empty());
        self.prev.set_visible(self.index.get() > 0);
        self.next.set_visible(self.index.get() + 1 < self.items.len());
        self.zoom.set_active(false);
        self.zoom.set_sensitive(false);
        self.path.replace(None);

        // Best available picture now, the full one when it is ready.
        let interim: Option<gdk::Paintable> = match self.current() {
            Photo::Sent(m) => {
                let on_disk = m.media_path.as_deref().is_some_and(|p| std::path::Path::new(p).exists());
                let picture = match cached(&key_of(m)) {
                    Some(t) => Some(t),
                    // A downloaded photo is there in a moment: nothing meanwhile.
                    None if on_disk => None,
                    None => stand_in(m),
                };
                picture.and_then(|t| placeholder(m, &t))
            }
            Photo::Profile { small, .. } => small.clone().map(|t| t.upcast()),
        };
        self.pic.set_paintable(interim.as_ref());
        self.spinner.set_visible(true);
        self.hint.set_visible(false);
        // Old photos come from the phone, which takes a few seconds.
        let (v, gen_now) = (Rc::downgrade(self), generation);
        glib::timeout_add_local_once(Duration::from_secs(2), move || {
            if let Some(v) = v.upgrade().filter(|v| v.generation.get() == gen_now && v.spinner.is_visible() && matches!(v.current(), Photo::Sent(_))) {
                v.hint.set_visible(true);
            }
        });
        let v = Rc::downgrade(self);
        let (key, jid) = match self.current() {
            Photo::Sent(m) => (Some(m.key.clone()), String::new()),
            Photo::Profile { jid, .. } => (None, jid.clone()),
        };
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] self.ui.backend,
            async move {
                let path = match &key {
                    Some(key) => backend.download_media(key).await,
                    None => backend.profile_picture_full(&jid).await.and_then(|p| p.ok_or_else(|| Fault::NotFound.into())),
                };
                let tex = match &path {
                    Ok(p) => decode(p.clone(), FULL_MAX).await,
                    Err(e) => Err(e.clone()),
                };
                let Some(v) = v.upgrade().filter(|v| v.generation.get() == generation) else { return };
                v.spinner.set_visible(false);
                v.hint.set_visible(false);
                match tex {
                    Ok(tex) => {
                        v.pic.set_paintable(Some(&tex));
                        v.zoom.set_sensitive(true);
                        if let (Ok(p), Photo::Sent(m)) = (&path, v.current()) {
                            refresh_inline(key_of(m), p.clone());
                        }
                        v.path.replace(path.ok());
                    }
                    // The small picture stays.
                    Err(e) if key.is_none() => log::debug!("full profile picture: {}", e.detail()),
                    Err(e) => v.ui.error(&e),
                }
                v.update_cursor();
            }
        ));
    }

    /// Point (in picture coordinates) as fractions of the shown photo, or
    /// `None` when it lies beside the photo.
    fn on_photo(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let paintable = self.pic.paintable()?;
        let (pw, ph) = (f64::from(self.pic.width()), f64::from(self.pic.height()));
        let (iw, ih) = (f64::from(paintable.intrinsic_width()), f64::from(paintable.intrinsic_height()));
        if iw <= 0.0 || ih <= 0.0 {
            return None;
        }
        let fit = (pw / iw).min(ph / ih);
        let scale = match (self.zoom.is_active(), self.pic.content_fit()) {
            (true, _) => 1.0,
            (false, gtk::ContentFit::ScaleDown) => fit.min(1.0),
            (false, _) => fit,
        };
        let (w, h) = (iw * scale, ih * scale);
        let (left, top) = ((pw - w) / 2.0, (ph - h) / 2.0);
        let (fx, fy) = ((x - left) / w, (y - top) / h);
        ((0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy)).then_some((fx, fy))
    }

    fn apply_zoom(self: &Rc<Self>) {
        let zoomed = self.zoom.is_active();
        self.zoom.set_icon_name(if zoomed { "zoom-out-symbolic" } else { "zoom-in-symbolic" });
        self.zoom.set_tooltip_text(Some(&if zoomed { fl!("fit-to-window") } else { fl!("zoom") }));
        self.pic.set_can_shrink(!zoomed);
        let (align, policy) =
            if zoomed { (gtk::Align::Center, gtk::PolicyType::Automatic) } else { (gtk::Align::Fill, gtk::PolicyType::Never) };
        self.pic.set_halign(align);
        self.pic.set_valign(align);
        self.scroller.set_policy(policy, policy);
        self.update_cursor();
        if zoomed {
            // Keep the clicked spot under the pointer once laid out.
            let (fx, fy) = self.focus.get();
            self.scroller.add_tick_callback(move |s, _| {
                for (adj, f) in [(s.hadjustment(), fx), (s.vadjustment(), fy)] {
                    adj.set_value(f * adj.upper() - adj.page_size() / 2.0);
                }
                glib::ControlFlow::Break
            });
        } else {
            self.focus.set((0.5, 0.5));
        }
    }

    fn update_cursor(&self) {
        let name = match (self.zoom.is_sensitive(), self.zoom.is_active()) {
            (false, _) => "default",
            (true, false) => "zoom-in",
            (true, true) => "zoom-out",
        };
        self.pic.set_cursor_from_name(Some(name));
    }

    fn save_as(&self) {
        if let Some(path) = self.path.borrow().as_deref() {
            crate::util::save_as(&self.ui, path, None);
        }
    }
}
