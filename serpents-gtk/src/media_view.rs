//! Message widgets for voice notes, audio files and videos, played in place
//! by [`crate::player::Player`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use serpents_core::{ChatMessage, Content};

use crate::player::{self, Player};
use crate::{Ui, util};
use crate::i18n::fl;

pub const BAR: f64 = 3.0;
pub const GAP: f64 = 2.0;

pub fn player_key(m: &ChatMessage) -> String {
    format!("{}|{}", m.key.chat, m.key.id)
}

/// Downloads the attachment (or uses the cached file) and opens a player.
/// `busy` shows a spinner in place of its content meanwhile.
fn load(ui: &Rc<Ui>, m: &ChatMessage, video: bool, busy: &gtk::Button, done: impl FnOnce(Rc<Player>) + 'static) {
    let face = busy.child();
    busy.set_sensitive(false);
    busy.set_child(Some(&adw::Spinner::new()));
    let key = player_key(m);
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[strong] busy,
        #[strong(rename_to = msg_key)] m.key,
        async move {
            let result = ui.backend.download_media(&msg_key).await;
            log::debug!("media for {key}: {result:?}");
            busy.set_sensitive(true);
            busy.set_child(face.as_ref());
            match result.map(|path| Player::open(&key, &path, video)) {
                Ok(Ok(p)) => done(p),
                Ok(Err(e)) => ui.fail(fl!("play-failed"), format!("{key}: {e}")),
                Err(e) => ui.error(&e),
            }
        }
    ));
}

// ------------------------------------------------------------------ audio

thread_local! {
    /// Where to start audio that has no player yet (share of its length): set
    /// by dragging before the first play, and kept when its row is rebuilt.
    static START: RefCell<std::collections::HashMap<String, f64>> = RefCell::default();
}

struct AudioState {
    player: RefCell<Option<Rc<Player>>>,
    progress: Cell<f64>,
    /// The position is being dragged: it follows the pointer, not the player.
    dragging: Cell<bool>,
}

/// Voice note / audio file: accent play button, waveform seek bar, time and
/// (while a player exists) a playback-speed pill.
pub fn audio(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    let Content::Audio { seconds, voice_note, waveform, .. } = &m.content else { unreachable!() };
    let total = Duration::from_secs(u64::from(*seconds));

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    root.add_css_class("audio-message");
    root.set_size_request(260, -1);
    let play = gtk::Button::from_icon_name("media-playback-start-symbolic");
    play.add_css_class("circular");
    play.add_css_class("media-play");
    play.set_valign(gtk::Align::Center);
    play.set_tooltip_text(Some(&if *voice_note { fl!("play-voice-message") } else { fl!("play-audio") }));
    root.append(&play);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 2);
    right.set_hexpand(true);
    right.set_valign(gtk::Align::Center);
    let wave = gtk::DrawingArea::new();
    wave.set_content_height(28);
    wave.set_hexpand(true);
    wave.add_css_class("waveform");
    right.append(&wave);
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let start = START.with_borrow(|s| s.get(&player_key(m)).copied()).unwrap_or(0.0);
    let time = gtk::Label::new(Some(&player::clock(if start > 0.0 { total.mul_f64(start) } else { total })));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    time.add_css_class("numeric");
    time.set_xalign(0.0);
    time.set_hexpand(true);
    bottom.append(&time);
    let speed = gtk::Button::with_label("1×");
    speed.add_css_class("speed-pill");
    speed.set_tooltip_text(Some(&fl!("playback-speed")));
    speed.set_visible(false);
    bottom.append(&speed);
    if !*voice_note {
        let icon = gtk::Image::from_icon_name("audio-x-generic-symbolic");
        icon.add_css_class("dim-label");
        bottom.append(&icon);
    }
    right.append(&bottom);
    root.append(&right);
    // A voice note's transcript goes under the player.
    #[cfg(feature = "transcription")]
    let root = if *voice_note {
        let transcript = crate::transcribe::attach(ui, m, &bottom);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.append(&root);
        column.append(&transcript);
        column
    } else {
        root
    };

    let state = Rc::new(AudioState { player: RefCell::default(), progress: Cell::new(start), dragging: Cell::new(false) });
    wave.set_draw_func(glib::clone!(
        #[strong] waveform,
        #[strong] state,
        move |area, cr, w, h| draw_waveform(area, cr, f64::from(w), f64::from(h), &waveform, state.progress.get())
    ));

    let attach = {
        let (state, play, wave, time, speed) = (Rc::downgrade(&state), play.downgrade(), wave.downgrade(), time.downgrade(), speed.downgrade());
        move |p: Rc<Player>| {
            let Some(s) = state.upgrade() else { return };
            s.player.replace(Some(p.clone()));
            let state = Rc::downgrade(&s);
            p.subscribe(glib::clone!(
                #[strong] play,
                #[strong] wave,
                #[strong] time,
                #[strong] speed,
                move |p| {
                    let (Some(s), Some(play), Some(wave), Some(time), Some(speed)) =
                        (state.upgrade(), play.upgrade(), wave.upgrade(), time.upgrade(), speed.upgrade())
                    else {
                        return false;
                    };
                    play.set_icon_name(if p.is_playing() { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
                    play.set_tooltip_text(Some(&if p.is_playing() { fl!("pause") } else { fl!("play") }));
                    if s.dragging.get() {
                        return true;
                    }
                    let position = p.position().unwrap_or_default();
                    let started = p.is_playing() || !position.is_zero();
                    if p.failed() {
                        time.set_label(&fl!("cannot-play-file"));
                    } else {
                        time.set_label(&player::clock(if started { position } else { p.duration().unwrap_or(total) }));
                    }
                    speed.set_visible(started);
                    speed.set_label(&format!("{}×", p.rate()));
                    s.progress.set(p.fraction());
                    wave.queue_draw();
                    true
                }
            ));
        }
    };
    if let Some(p) = Player::existing(&player_key(m)) {
        attach(p);
    }

    let attach = Rc::new(attach);
    play.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] m,
        #[strong] state,
        move |b| {
            if let Some(p) = state.player.borrow().clone() {
                p.toggle();
                return;
            }
            let key = player_key(&m);
            load(&ui, &m, false, b, glib::clone!(
                #[strong] attach,
                move |p| {
                    if let Some(start) = START.with_borrow_mut(|s| s.remove(&key)) {
                        p.seek(start);
                    }
                    attach(p.clone());
                    p.play();
                }
            ));
        }
    ));
    speed.connect_clicked(glib::clone!(
        #[strong] state,
        move |_| {
            if let Some(p) = state.player.borrow().as_ref() {
                p.next_rate();
            }
        }
    ));
    // A click or drag on the waveform moves the position, playing or not: it
    // follows the pointer and the player goes there on release. Nothing starts
    // playing; before the first play the position is where that will start.
    let drag = gtk::GestureDrag::new();
    let follow = glib::clone!(
        #[strong] state,
        #[weak] wave,
        #[weak] time,
        move |x: f64| {
            let at = (x / f64::from(wave.width().max(1))).clamp(0.0, 1.0);
            let length = state.player.borrow().as_ref().and_then(|p| p.duration()).unwrap_or(total);
            state.dragging.set(true);
            state.progress.set(at);
            time.set_label(&player::clock(length.mul_f64(at)));
            wave.queue_draw();
        }
    );
    let follow = Rc::new(follow);
    drag.connect_drag_begin(glib::clone!(
        #[strong] follow,
        move |g, x, _| {
            // Ours alone: held for a moment, the press would open the message menu.
            g.set_state(gtk::EventSequenceState::Claimed);
            follow(x);
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[strong] follow,
        move |g, dx, _| {
            if let Some((x, _)) = g.start_point() {
                follow(x + dx);
            }
        }
    ));
    let (st, key) = (state, player_key(m));
    drag.connect_drag_end(move |g, dx, _| {
        // A quick flick may end without an update.
        if let Some((x, _)) = g.start_point() {
            follow(x + dx);
        }
        if !st.dragging.replace(false) {
            return;
        }
        match st.player.borrow().clone() {
            Some(p) => p.seek(st.progress.get()),
            None => _ = START.with_borrow_mut(|s| s.insert(key.clone(), st.progress.get())),
        }
    });
    wave.add_controller(drag);
    root.upcast()
}

fn draw_waveform(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, samples: &[u8], progress: f64) {
    // The CSS colour of `.waveform` is the accent colour.
    let c = area.color();
    let bars = (((w + GAP) / (BAR + GAP)).floor() as usize).max(1);
    cr.set_line_width(BAR);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    for i in 0..bars {
        let level = if samples.is_empty() {
            0.12
        } else {
            let from = i * samples.len() / bars;
            let to = ((i + 1) * samples.len() / bars).max(from + 1).min(samples.len());
            let peak = samples[from..to].iter().copied().max().unwrap_or(0);
            (f64::from(peak) / 100.0).clamp(0.12, 1.0)
        };
        let x = i as f64 * (BAR + GAP) + BAR / 2.0;
        let bar = (level * h).max(BAR);
        let played = x / w <= progress && progress > 0.0;
        let alpha = if played { 1.0 } else { 0.35 };
        cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), f64::from(c.alpha()) * alpha);
        cr.move_to(x, (h - bar) / 2.0 + BAR / 2.0);
        cr.line_to(x, (h + bar) / 2.0 - BAR / 2.0);
        let _ = cr.stroke();
    }
}

// ------------------------------------------------------------------ video

thread_local! {
    /// Videos downloaded since their message was read from the cache.
    static DOWNLOADED: RefCell<std::collections::HashSet<String>> = RefCell::default();
}

/// Whether a video has its file here, so needs no download.
pub fn downloaded(m: &ChatMessage) -> bool {
    m.media_path.as_deref().is_some_and(|p| std::path::Path::new(p).exists()) || DOWNLOADED.with_borrow(|d| d.contains(&player_key(m)))
}

/// Video / GIF: thumbnail with a play button, played in place; the controls
/// fade out while playing unless hovered. One not downloaded yet has its
/// thumbnail blurred and, for the play button, one with the download's size.
pub fn video(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    let Content::Video { seconds, gif, thumbnail, size, .. } = &m.content else { unreachable!() };
    let gif = *gif;
    let here = downloaded(m);
    let overlay = gtk::Overlay::new();
    overlay.add_css_class("video-message");
    overlay.set_overflow(gtk::Overflow::Hidden);
    overlay.set_halign(gtk::Align::Start);

    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    let (mut w, mut h) = (300, 200);
    if let Some(tex) = util::texture_from_bytes(thumbnail) {
        let ratio = f64::from(tex.height()) / f64::from(tex.width().max(1));
        h = ((f64::from(w) * ratio) as i32).clamp(150, 400);
        if h == 400 {
            w = ((f64::from(h) / ratio) as i32).max(180);
        }
        pic.set_paintable(Some(&tex));
    }
    overlay.set_child(Some(&util::fixed_size(&pic, w, h)));

    let big_play = gtk::Button::from_icon_name("media-playback-start-symbolic");
    for class in ["osd", "circular", "big-play"] {
        big_play.add_css_class(class);
    }
    big_play.set_halign(gtk::Align::Center);
    big_play.set_valign(gtk::Align::Center);
    big_play.set_tooltip_text(Some(&if gif { fl!("play-gif") } else { fl!("play-video") }));
    big_play.set_visible(here);
    overlay.add_overlay(&big_play);

    let face = adw::ButtonContent::builder()
        .icon_name("folder-download-symbolic")
        .label(if *size > 0 { glib::format_size(*size).to_string() } else { fl!("download") })
        .build();
    let download = gtk::Button::builder().child(&face).tooltip_text(fl!("download-video")).build();
    for class in ["osd", "video-download"] {
        download.add_css_class(class);
    }
    download.set_halign(gtk::Align::Center);
    download.set_valign(gtk::Align::Center);
    download.set_visible(!here);
    overlay.add_overlay(&download);
    if !here {
        pic.add_css_class("blurred");
    }

    let badge = gtk::Label::new(Some(&if gif { fl!("gif-badge") } else { player::clock(Duration::from_secs(u64::from(*seconds))) }));
    badge.add_css_class("osd");
    badge.add_css_class("media-badge");
    badge.set_halign(gtk::Align::Start);
    badge.set_valign(gtk::Align::End);
    badge.set_margin_start(8);
    badge.set_margin_bottom(8);
    overlay.add_overlay(&badge);

    let current: Rc<RefCell<Option<Rc<Player>>>> = Rc::default();
    let attach = {
        let (big_play, badge) = (big_play.downgrade(), badge.downgrade());
        let download = download.downgrade();
        glib::clone!(
            #[weak] ui,
            #[weak] overlay,
            #[weak] pic,
            #[weak] current,
            #[strong] m,
            move |p: Rc<Player>| {
                current.replace(Some(p.clone()));
                pic.remove_css_class("blurred");
                if let Some(d) = download.upgrade() {
                    d.set_visible(false);
                }
                if gif {
                    p.set_gif_mode();
                }
                pic.set_paintable(p.paintable.as_ref());
                pic.set_content_fit(gtk::ContentFit::Contain);
                overlay.add_css_class("playing");
                if !gif {
                    let controls = controls(&ui, &p, Some(crate::image_view::titles(&ui, &m)));
                    controls.set_valign(gtk::Align::End);
                    controls.set_margin_start(6);
                    controls.set_margin_end(6);
                    controls.set_margin_bottom(6);
                    overlay.add_overlay(&controls);
                }
                let overlay = overlay.downgrade();
                p.subscribe(glib::clone!(
                    #[strong] big_play,
                    #[strong] badge,
                    move |p| {
                        let (Some(big_play), Some(badge), Some(overlay)) = (big_play.upgrade(), badge.upgrade(), overlay.upgrade()) else {
                            return false;
                        };
                        big_play.set_visible(!p.is_playing());
                        // Controls fade out only while running and not hovered.
                        if p.is_playing() {
                            overlay.add_css_class("running");
                        } else {
                            overlay.remove_css_class("running");
                        }
                        badge.set_visible(p.failed());
                        if p.failed() {
                            badge.set_label(&fl!("cannot-play-file"));
                        }
                        true
                    }
                ));
            }
        )
    };
    if let Some(p) = Player::existing(&player_key(m)) {
        attach(p);
    }
    let attach = Rc::new(attach);
    download.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] m,
        #[strong] attach,
        move |b| {
            let key = player_key(&m);
            load(&ui, &m, true, b, glib::clone!(
                #[strong] attach,
                move |p| {
                    DOWNLOADED.with_borrow_mut(|d| d.insert(key));
                    attach(p.clone());
                    p.play();
                }
            ));
        }
    ));
    big_play.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] m,
        #[strong] current,
        move |b| {
            if let Some(p) = current.borrow().clone() {
                p.play();
                return;
            }
            load(&ui, &m, true, b, glib::clone!(
                #[strong] attach,
                move |p| {
                    attach(p.clone());
                    p.play();
                }
            ));
        }
    ));
    // Clicking the running video pauses it.
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[strong] current,
        move |g, _, _, _| {
            if let Some(p) = current.borrow().as_ref().filter(|p| p.is_playing()) {
                p.pause();
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        }
    ));
    pic.add_controller(click);
    overlay.upcast()
}

/// Play/pause, seek bar, time and (inline) an expand button.
fn controls(ui: &Rc<Ui>, p: &Rc<Player>, expand_to: Option<(String, String)>) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("osd");
    bar.add_css_class("video-controls");
    let toggle = gtk::Button::from_icon_name("media-playback-start-symbolic");
    toggle.add_css_class("flat");
    toggle.add_css_class("circular");
    bar.append(&toggle);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.001);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    bar.append(&scale);
    let time = gtk::Label::new(None);
    time.add_css_class("caption");
    time.add_css_class("numeric");
    bar.append(&time);
    if let Some((title, subtitle)) = expand_to {
        let expand = gtk::Button::from_icon_name("view-fullscreen-symbolic");
        expand.add_css_class("flat");
        expand.add_css_class("circular");
        expand.set_tooltip_text(Some(&fl!("larger-view")));
        expand.connect_clicked(glib::clone!(
            #[strong] ui,
            #[strong] p,
            move |_| viewer(&ui, &p, &title, &subtitle)
        ));
        bar.append(&expand);
    }

    toggle.connect_clicked(glib::clone!(
        #[strong] p,
        move |_| p.toggle()
    ));
    // Only user changes: programmatic updates below must not seek.
    scale.connect_change_value(glib::clone!(
        #[strong] p,
        move |_, _, v| {
            p.seek(v);
            glib::Propagation::Proceed
        }
    ));
    p.subscribe(glib::clone!(
        #[weak] toggle,
        #[weak] scale,
        #[weak] time,
        #[upgrade_or] false,
        move |p| {
            toggle.set_icon_name(if p.is_playing() { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
            toggle.set_tooltip_text(Some(&if p.is_playing() { fl!("pause") } else { fl!("play") }));
            scale.set_value(p.fraction());
            time.set_label(&format!(
                "{} / {}",
                player::clock(p.position().unwrap_or_default()),
                player::clock(p.duration().unwrap_or_default())
            ));
            true
        }
    ));
    bar
}

/// Plays a video message in the large viewer (from the chat info's media).
pub fn open_video(ui: &Rc<Ui>, m: &ChatMessage) {
    let key = player_key(m);
    let (title, subtitle) = crate::image_view::titles(ui, m);
    if let Some(p) = Player::existing(&key) {
        viewer(ui, &p, &title, &subtitle);
        p.play();
        return;
    }
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = msg_key)] m.key,
        async move {
            match ui.backend.download_media(&msg_key).await.map(|path| Player::open(&key, &path, true)) {
                Ok(Ok(p)) => {
                    viewer(&ui, &p, &title, &subtitle);
                    p.play();
                }
                Ok(Err(e)) => ui.fail(fl!("play-failed"), format!("{key}: {e}")),
                Err(e) => ui.error(&e),
            }
        }
    ));
}

/// The same playback, larger, over the whole window.
fn viewer(ui: &Rc<Ui>, p: &Rc<Player>, title: &str, subtitle: &str) {
    let overlay = gtk::Overlay::new();
    overlay.add_css_class("lightbox-body");
    let pic = gtk::Picture::new();
    pic.set_paintable(p.paintable.as_ref());
    pic.set_content_fit(gtk::ContentFit::Contain);
    overlay.set_child(Some(&pic));
    let bar = controls(ui, p, None);
    bar.set_valign(gtk::Align::End);
    bar.set_halign(gtk::Align::Center);
    bar.set_size_request(520, -1);
    bar.set_margin_bottom(24);
    overlay.add_overlay(&bar);
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[strong] p,
        move |_, _, _, _| p.toggle()
    ));
    pic.add_controller(click);
    let page = crate::lightbox::frame(ui, title, subtitle, &[], &overlay.upcast(), None);
    ui.lightbox.show(&page, glib::clone!(
        #[strong] p,
        move |key| {
            if key == gdk::Key::space {
                p.toggle();
                return true;
            }
            false
        }
    ));
}
