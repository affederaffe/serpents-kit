//! Scrolling with a touchpad in a list that grows while it scrolls.
//!
//! When the fingers let go, a `GtkScrolledWindow` coasts along a path of absolute
//! positions, which it lays down at that moment. If the list gets older messages above
//! the ones shown, everything moves down by their height, and the next step of that path
//! leads back up by as much: a leap of many screens. Here every step goes on from where
//! the list is.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

/// Pixels per unit a touchpad reports, as GTK does it.
const PIXELS: f64 = 2.5;
/// The share of its speed that coasting loses in a second is `1 - e^-FRICTION`.
const FRICTION: f64 = 4.0;
/// It stops below so many pixels per second.
const SLOWEST: f64 = 10.0;

pub struct Coast {
    list: gtk::Widget,
    adjustment: gtk::Adjustment,
    /// Pixels per second; 0 at rest.
    speed: Cell<f64>,
    running: Cell<bool>,
}

impl Coast {
    /// For `list`, the child of `scroller`. `ends` says whether the list really ends at
    /// its top (`true`) or bottom (`false`): there, GTK shows that it does. It is asked
    /// when someone scrolls on at that edge.
    pub fn attach(scroller: &gtk::ScrolledWindow, list: &impl IsA<gtk::Widget>, ends: impl Fn(bool) -> bool + 'static) -> Rc<Self> {
        let this = Rc::new(Self {
            list: list.clone().upcast(),
            adjustment: scroller.vadjustment(),
            speed: Cell::new(0.0),
            running: Cell::new(false),
        });
        let fingers = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::KINETIC);
        // Also when they are only laid on.
        fingers.connect_scroll_begin(glib::clone!(
            #[weak] this,
            move |_| this.stop()
        ));
        fingers.connect_scroll(glib::clone!(
            #[weak] this,
            #[upgrade_or] glib::Propagation::Proceed,
            move |c, _, dy| {
                this.stop();
                // A wheel's steps are GTK's.
                let ended = this.at_edge(dy < 0.0) && ends(dy < 0.0);
                if c.unit() != gtk::gdk::ScrollUnit::Surface || ended {
                    return glib::Propagation::Proceed;
                }
                this.adjustment.set_value(this.adjustment.value() + dy * PIXELS);
                glib::Propagation::Stop
            }
        ));
        fingers.connect_decelerate(glib::clone!(
            #[weak] this,
            move |_, _, speed| this.go(speed * PIXELS)
        ));
        list.add_controller(fingers);
        this
    }

    fn at_edge(&self, top: bool) -> bool {
        let a = &self.adjustment;
        if top { a.value() <= a.lower() } else { a.value() + a.page_size() >= a.upper() }
    }

    pub fn stop(&self) {
        self.speed.set(0.0);
    }

    fn go(self: &Rc<Self>, speed: f64) {
        self.speed.set(speed);
        if speed == 0.0 || self.running.replace(true) {
            return;
        }
        let last = Cell::new(None);
        self.list.add_tick_callback(glib::clone!(
            #[weak(rename_to = this)] self,
            #[upgrade_or] glib::ControlFlow::Break,
            move |_, clock| {
                let now = clock.frame_time();
                let seconds = (now - last.replace(Some(now)).unwrap_or(now)) as f64 / 1e6;
                let speed = this.speed.get();
                if speed.abs() < SLOWEST {
                    this.stop();
                    this.running.set(false);
                    return glib::ControlFlow::Break;
                }
                let (way, left) = step(speed, seconds);
                this.speed.set(left);
                this.adjustment.set_value(this.adjustment.value() + way);
                glib::ControlFlow::Continue
            }
        ));
    }
}

/// How far one gets in `seconds`, and the speed then.
fn step(speed: f64, seconds: f64) -> (f64, f64) {
    let left = speed * (-FRICTION * seconds).exp();
    ((speed - left) / FRICTION, left)
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn as_far_in_many_steps_as_in_one() {
        let (way, speed) = step(5_000.0, 0.5);
        let (mut w, mut s) = (0.0, 5_000.0);
        for _ in 0..50 {
            let (more, left) = step(s, 0.01);
            (w, s) = (w + more, left);
        }
        assert!((w - way).abs() < 0.01 && (s - speed).abs() < 0.01);
        assert!(way > 0.0 && step(-5_000.0, 0.5).0 == -way);
        assert_eq!(step(5_000.0, 0.0), (0.0, 5_000.0));
    }
}
