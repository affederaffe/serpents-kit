//! The card above the chats while the phone sends its messages for the first
//! time, and while their files are fetched: how many there are by now, and how far
//! it is.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::fl;

pub struct SyncCard {
    pub root: gtk::Revealer,
    text: gtk::Label,
    bar: gtk::ProgressBar,
    /// Moves the bar while nobody knows how much there is.
    pulse: RefCell<Option<glib::SourceId>>,
    /// Closed by the user: it stays away until the app is linked again.
    closed: Cell<bool>,
    /// Counts what was shown, so that the end of one sync does not hide the next.
    shown: Cell<u64>,
}

impl SyncCard {
    pub fn new() -> Rc<Self> {
        let text = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        text.add_css_class("numeric");
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some(&fl!("close")));
        close.set_valign(gtk::Align::Center);
        for c in ["flat", "circular"] {
            close.add_css_class(c);
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&text);
        line.append(&close);
        let bar = gtk::ProgressBar::new();
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("card");
        card.add_css_class("sync-card");
        card.append(&line);
        card.append(&bar);
        let root = gtk::Revealer::builder().child(&card).build();
        // Hidden, it takes no room, not even the space around it.
        root.set_visible(false);
        root.connect_child_revealed_notify(|r| r.set_visible(r.reveals_child()));

        let new = Rc::new(Self { root, text, bar, pulse: RefCell::default(), closed: Cell::new(false), shown: Cell::new(0) });
        close.connect_clicked(glib::clone!(
            #[weak(rename_to = card)] new,
            move |_| {
                card.closed.set(true);
                card.hide();
            }
        ));
        new
    }

    /// The app was linked: what comes now is new.
    pub fn reset(&self) {
        self.closed.set(false);
        self.hide();
    }

    /// `percent`: how far it is, if that is known.
    pub fn show(self: &Rc<Self>, messages: u64, percent: Option<u32>, done: bool) {
        self.update(&fl!("syncing-messages", count = messages), percent, done);
    }

    pub fn show_media(self: &Rc<Self>, files: u64, all: u64, done: bool) {
        self.update(&fl!("syncing-media", files = files, all = all), Some((files * 100 / all.max(1)) as u32), done);
    }

    fn update(self: &Rc<Self>, text: &str, percent: Option<u32>, done: bool) {
        self.shown.set(self.shown.get() + 1);
        if self.closed.get() || (done && !self.root.reveals_child()) {
            return;
        }
        self.text.set_label(text);
        match percent {
            None if done => {
                self.stop_pulse();
                self.bar.set_fraction(1.0);
            }
            Some(p) => {
                self.stop_pulse();
                self.bar.set_fraction(f64::from(p.min(100)) / 100.0);
            }
            None => self.start_pulse(),
        }
        self.root.set_visible(true);
        self.root.set_reveal_child(true);
        if done {
            // Time to see that it is complete.
            let last = self.shown.get();
            glib::timeout_add_local_once(Duration::from_secs(2), glib::clone!(
                #[weak(rename_to = card)] self,
                move || {
                    if card.shown.get() == last {
                        card.hide();
                    }
                }
            ));
        }
    }

    fn hide(&self) {
        self.stop_pulse();
        self.root.set_reveal_child(false);
        // Without an animation there is no end of it to be told of.
        if !self.root.is_child_revealed() {
            self.root.set_visible(false);
        }
    }

    fn start_pulse(self: &Rc<Self>) {
        if self.pulse.borrow().is_some() {
            return;
        }
        let source = glib::timeout_add_local(Duration::from_millis(120), glib::clone!(
            #[weak(rename_to = card)] self,
            #[upgrade_or] glib::ControlFlow::Break,
            move || {
                card.bar.pulse();
                glib::ControlFlow::Continue
            }
        ));
        self.pulse.replace(Some(source));
    }

    fn stop_pulse(&self) {
        if let Some(source) = self.pulse.take() {
            source.remove();
        }
    }
}
