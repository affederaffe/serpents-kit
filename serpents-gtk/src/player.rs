//! In-app playback of audio and video messages with GStreamer `playbin3`;
//! video frames reach GTK through `gtk4paintablesink`.
//!
//! One [`Player`] exists per message while any widget shows it, so a row
//! that is rebuilt (a reaction arrives, an edit) picks up the running
//! playback instead of cutting it off. Only one message plays at a time.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gst::prelude::*;
use gtk::{gdk, glib};

/// Called on every state or position change; returns `false` once the
/// widget it updates is gone, which unsubscribes it.
type Listener = Box<dyn Fn(&Player) -> bool>;

pub const RATES: [f64; 3] = [1.0, 1.5, 2.0];

pub struct Player {
    playbin: gst::Element,
    pub paintable: Option<gdk::Paintable>,
    listeners: RefCell<Vec<Listener>>,
    playing: Cell<bool>,
    rate: Cell<f64>,
    looping: Cell<bool>,
    failed: Cell<bool>,
    /// Played to the end, and not started again since.
    ended: Cell<bool>,
    /// At the end the last frame stays, instead of going back to the start.
    stay_at_end: Cell<bool>,
    /// Where a seek under way leads (GStreamer seeks in the background and
    /// reports the old position, or none, until it is done).
    seeking: Cell<Option<gst::ClockTime>>,
    /// The file is open: its length is known, if it ever will be.
    ready: Cell<bool>,
    /// Share of the media to go to as soon as it is ready.
    start_at: Cell<Option<f64>>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    ticker: RefCell<Option<glib::SourceId>>,
}

thread_local! {
    static PLAYERS: RefCell<HashMap<String, Weak<Player>>> = RefCell::default();
    static CURRENT: RefCell<Weak<Player>> = RefCell::default();
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(id) = self.ticker.take() {
            id.remove();
        }
        self.watch.take();
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

impl Player {
    /// The live player for `key`, if a widget still holds one.
    pub fn existing(key: &str) -> Option<Rc<Player>> {
        PLAYERS.with(|p| p.borrow().get(key).and_then(Weak::upgrade))
    }

    /// Opens `path` (prerolled and paused). `video` adds a paintable sink.
    pub fn open(key: &str, path: &Path, video: bool) -> Result<Rc<Player>, String> {
        if let Some(p) = Self::existing(key) {
            return Ok(p);
        }
        let make = |name: &str| gst::ElementFactory::make(name).build().map_err(|e| format!("{name}: {e}"));
        let uri = glib::filename_to_uri(path, None).map_err(|e| e.to_string())?;
        let playbin = make("playbin3")?;
        playbin.set_property("uri", uri.as_str());
        let paintable = if video {
            let sink = make("gtk4paintablesink")?;
            let paintable = sink.property::<gdk::Paintable>("paintable");
            playbin.set_property("video-sink", &sink);
            Some(paintable)
        } else {
            playbin.set_property("video-sink", make("fakesink")?);
            None
        };
        // Keeps the pitch when voice notes play faster.
        if let Ok(tempo) = make("scaletempo") {
            playbin.set_property("audio-filter", &tempo);
        }
        let player = Rc::new(Player {
            playbin,
            paintable,
            listeners: RefCell::default(),
            playing: Cell::new(false),
            rate: Cell::new(1.0),
            looping: Cell::new(false),
            failed: Cell::new(false),
            ended: Cell::new(false),
            stay_at_end: Cell::new(false),
            seeking: Cell::new(None),
            ready: Cell::new(false),
            start_at: Cell::new(None),
            watch: RefCell::default(),
            ticker: RefCell::default(),
        });
        let bus = player.playbin.bus().ok_or("pipeline without bus")?;
        let weak = Rc::downgrade(&player);
        let watch = bus
            .add_watch_local(move |_, msg| {
                if let Some(p) = weak.upgrade() {
                    p.on_message(msg);
                }
                glib::ControlFlow::Continue
            })
            .map_err(|e| e.to_string())?;
        player.watch.replace(Some(watch));
        player.playbin.set_state(gst::State::Paused).map_err(|e| e.to_string())?;
        PLAYERS.with(|p| {
            let mut p = p.borrow_mut();
            p.retain(|_, w| w.strong_count() > 0);
            p.insert(key.to_string(), Rc::downgrade(&player));
        });
        Ok(player)
    }

    fn on_message(self: &Rc<Self>, msg: &gst::Message) {
        use gst::MessageView;
        match msg.view() {
            MessageView::Eos(_) if self.looping.get() => self.seek_time(gst::ClockTime::ZERO),
            MessageView::Eos(_) => {
                self.ended.set(true);
                self.pause();
                if !self.stay_at_end.get() {
                    self.seek_time(gst::ClockTime::ZERO);
                }
            }
            MessageView::Error(e) => {
                log::warn!("playback failed: {} ({:?})", e.error(), e.debug());
                self.failed.set(true);
                self.pause();
            }
            MessageView::AsyncDone(_) => {
                self.seeking.set(None);
                self.ready.set(true);
                if let Some(fraction) = self.start_at.take() {
                    self.seek(fraction);
                    if self.playing.get() {
                        let _ = self.playbin.set_state(gst::State::Playing);
                    }
                }
                self.notify();
            }
            MessageView::DurationChanged(_) => self.notify(),
            _ => {}
        }
    }

    pub fn subscribe(&self, listener: impl Fn(&Player) -> bool + 'static) {
        if listener(self) {
            self.listeners.borrow_mut().push(Box::new(listener));
        }
    }

    fn notify(&self) {
        // Listeners may cause another notification (e.g. a seek): run them
        // outside the borrow and keep ones subscribed in the meantime.
        let mut current = std::mem::take(&mut *self.listeners.borrow_mut());
        current.retain(|f| f(self));
        let mut listeners = self.listeners.borrow_mut();
        current.append(&mut listeners);
        *listeners = current;
    }

    pub fn play(self: &Rc<Self>) {
        CURRENT.with(|c| {
            let previous = c.replace(Rc::downgrade(self));
            if let Some(p) = previous.upgrade().filter(|p| !Rc::ptr_eq(p, self)) {
                p.pause();
            }
        });
        self.failed.set(false);
        self.ended.set(false);
        // With a start position to go to, the sound starts once it got there.
        if self.start_at.get().is_none() {
            let _ = self.playbin.set_state(gst::State::Playing);
        }
        self.playing.set(true);
        if self.ticker.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let id = glib::timeout_add_local(Duration::from_millis(100), move || {
                if let Some(p) = weak.upgrade() {
                    p.notify();
                }
                glib::ControlFlow::Continue
            });
            self.ticker.replace(Some(id));
        }
        self.notify();
    }

    pub fn pause(&self) {
        let _ = self.playbin.set_state(gst::State::Paused);
        self.playing.set(false);
        if let Some(id) = self.ticker.take() {
            id.remove();
        }
        self.notify();
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.playing.get() { self.pause() } else { self.play() }
    }

    pub fn is_playing(&self) -> bool {
        self.playing.get()
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    pub fn stay_at_end(&self) {
        self.stay_at_end.set(true);
    }

    pub fn ended(&self) -> bool {
        self.ended.get()
    }

    pub fn position(&self) -> Option<Duration> {
        self.seeking.get().or_else(|| self.playbin.query_position()).map(Into::into)
    }

    pub fn duration(&self) -> Option<Duration> {
        self.playbin.query_duration::<gst::ClockTime>().map(Into::into).filter(|d: &Duration| !d.is_zero())
    }

    /// Played share of the media, 0…1.
    pub fn fraction(&self) -> f64 {
        match (self.position(), self.duration()) {
            (Some(p), Some(d)) => (p.as_secs_f64() / d.as_secs_f64()).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// Goes to `fraction` (0…1) of the media; it stays paused if it was. Right
    /// after [`Player::open`] this happens once the file is ready.
    pub fn seek(&self, fraction: f64) {
        let fraction = fraction.clamp(0.0, 1.0);
        match self.duration() {
            Some(d) => self.seek_time(gst::ClockTime::from_nseconds(d.mul_f64(fraction).as_nanos() as u64)),
            None if !self.ready.get() => self.start_at.set(Some(fraction)),
            None => {}
        }
    }

    fn seek_time(&self, at: gst::ClockTime) {
        let sought = self.playbin.seek(
            self.rate.get(),
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            at,
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        self.seeking.set(sought.is_ok().then_some(at));
        self.notify();
    }

    pub fn rate(&self) -> f64 {
        self.rate.get()
    }

    /// Steps through [`RATES`].
    pub fn next_rate(&self) {
        let i = RATES.iter().position(|r| *r == self.rate.get()).unwrap_or(0);
        self.rate.set(RATES[(i + 1) % RATES.len()]);
        let at = self.seeking.get().or_else(|| self.playbin.query_position()).unwrap_or(gst::ClockTime::ZERO);
        self.seek_time(at);
    }

    /// GIFs: endless and silent.
    pub fn set_gif_mode(&self) {
        self.looping.set(true);
        self.playbin.set_property("mute", true);
    }
}

/// `m:ss` for a playback position.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}
