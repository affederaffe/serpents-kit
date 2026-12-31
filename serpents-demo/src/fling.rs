//! Flings the messages of a long chat as fingers on a touchpad do, and looks at every
//! frame: what is on screen has to go on moving smoothly, also where older messages come
//! in. The touchpad is one mutter makes up (its interface for remote control).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gio;
use serpents_gtk::{glib, gtk};

const BUS: &str = "org.gnome.Mutter.RemoteDesktop";
/// As mutter names them: the end of a movement, and that fingers make it.
const FINISH: u32 = 1;
const FINGERS: u32 = 4;

pub struct Touchpad {
    session: gio::DBusProxy,
}

impl Touchpad {
    pub async fn new() -> Result<Self, glib::Error> {
        let proxy = |path: String, interface: &'static str| gio::DBusProxy::for_bus_future(gio::BusType::Session, gio::DBusProxyFlags::NONE, None, BUS, &path, interface);
        let desktop = proxy("/org/gnome/Mutter/RemoteDesktop".into(), "org.gnome.Mutter.RemoteDesktop").await?;
        let made = desktop.call_future("CreateSession", None, gio::DBusCallFlags::NONE, 5_000).await?;
        let path = made.child_value(0).str().unwrap_or_default().to_string();
        let session = proxy(path, "org.gnome.Mutter.RemoteDesktop.Session").await?;
        session.call_future("Start", None, gio::DBusCallFlags::NONE, 5_000).await?;
        Ok(Self { session })
    }

    async fn send(&self, what: &str, values: glib::Variant) {
        if let Err(e) = self.session.call_future(what, Some(&values), gio::DBusCallFlags::NONE, 2_000).await {
            eprintln!("touchpad: {e}");
        }
    }

    /// Puts the pointer to a place on the screen.
    pub async fn point(&self, x: f64, y: f64) {
        for by in [(-5_000.0, -5_000.0), (x, y), (1.0, 1.0)] {
            self.send("NotifyPointerMotionRelative", by.to_variant()).await;
            glib::timeout_future(Duration::from_millis(100)).await;
        }
    }

    /// Presses a key and lets it go, by its X11 name's number.
    pub async fn key(&self, keysym: u32) {
        for down in [true, false] {
            self.send("NotifyKeyboardKeysym", (keysym, down).to_variant()).await;
            glib::timeout_future(Duration::from_millis(40)).await;
        }
    }

    /// The same while another one is held down.
    pub async fn key_with(&self, held: u32, keysym: u32) {
        self.send("NotifyKeyboardKeysym", (held, true).to_variant()).await;
        glib::timeout_future(Duration::from_millis(40)).await;
        self.key(keysym).await;
        self.send("NotifyKeyboardKeysym", (held, false).to_variant()).await;
        glib::timeout_future(Duration::from_millis(40)).await;
    }

    /// Two fingers move by `dy` in each of `steps` steps, and let go.
    pub async fn fling(&self, dy: f64, steps: u32) {
        for _ in 0..steps {
            self.send("NotifyPointerAxis", (0.0, dy, FINGERS).to_variant()).await;
            glib::timeout_future(Duration::from_millis(8)).await;
        }
        self.send("NotifyPointerAxis", (0.0, 0.0, FINGERS | FINISH).to_variant()).await;
    }
}

/// One frame: when, and how far the messages moved since the one before (`None`: none of
/// them is there any more).
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub at: i64,
    pub moved: Option<f64>,
}

/// Notes every frame of the list until it is dropped.
pub struct Watch {
    pub frames: Rc<RefCell<Vec<Frame>>>,
    tick: Option<gtk::TickCallbackId>,
}

impl Watch {
    pub fn new(list: &gtk::ListView) -> Self {
        let frames = Rc::new(RefCell::new(Vec::new()));
        let before = RefCell::new(HashMap::new());
        let f = frames.clone();
        let tick = list.add_tick_callback(move |list, clock| {
            let now = places(list);
            let last = before.replace(now.clone());
            // Rows can also change their height: the one nearest to the middle counts.
            let middle = list.height() as f64 / 2.0;
            let common = now.iter().filter_map(|(id, y)| Some((y, y - last.get(id)?)));
            let moved = common.min_by(|a, b| (a.0 - middle).abs().total_cmp(&(b.0 - middle).abs())).map(|c| c.1);
            f.borrow_mut().push(Frame { at: clock.frame_time(), moved });
            glib::ControlFlow::Continue
        });
        Self { frames, tick: Some(tick) }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(t) = self.tick.take() {
            t.remove();
        }
    }
}

/// Where the messages on screen are.
fn places(list: &gtk::ListView) -> HashMap<String, f64> {
    let mut found = HashMap::new();
    let mut row = list.first_child();
    while let Some(r) = row {
        if let Some(bin) = r.first_child().filter(|b| b.is_mapped() && b.has_property("message"))
            && let Some(b) = r.compute_bounds(list)
            && b.y() + b.height() > 0.0
            && b.y() < list.height() as f32
        {
            found.insert(bin.property("message"), f64::from(b.y()));
        }
        row = r.next_sibling();
    }
    found
}

/// How a fling went.
#[derive(Debug, Default)]
pub struct Report {
    /// The whole way, in pixels.
    pub way: f64,
    /// The fastest frame.
    pub fastest: f64,
    /// The most that a frame moved more than the one before it.
    pub jump: f64,
    /// Frames after which nothing was left of what had been on screen.
    pub lost: usize,
    /// The longest time between two frames, in milliseconds.
    pub gap: i64,
    /// Frames that came more than 30 ms after the one before.
    pub late: usize,
}

/// `from`: the first frame after the fingers let go.
pub fn report(frames: &[Frame], from: usize) -> Report {
    let mut r = Report::default();
    let mut speed: Option<f64> = None;
    for pair in frames[from.min(frames.len())..].windows(2) {
        let ms = ((pair[1].at - pair[0].at) / 1000).max(1);
        r.gap = r.gap.max(ms);
        r.late += usize::from(ms > 30);
        let Some(moved) = pair[1].moved else {
            r.lost += 1;
            speed = None;
            continue;
        };
        r.way += moved;
        r.fastest = r.fastest.max(moved.abs());
        if let Some(before) = speed {
            // A late frame goes further.
            r.jump = r.jump.max(moved.abs() - before * (ms as f64 / 16.0).max(1.0));
        }
        speed = Some(moved.abs());
    }
    r
}
