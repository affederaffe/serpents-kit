//! The pinned messages of the open chat, one at a time in a bar above its messages. A click
//! goes to the one shown, and shows the next one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serpents_core::backend::Supported;
use serpents_core::{ChatMessage, MsgKey};

use crate::i18n::fl;
use crate::{Ui, util};

pub struct PinBar {
    pub root: gtk::Revealer,
    go: gtk::Button,
    title: gtk::Label,
    text: gtk::Label,
    unpin: gtk::Button,
    /// The last pinned one first.
    pins: RefCell<Vec<ChatMessage>>,
    shown: Cell<usize>,
}

impl PinBar {
    pub fn new() -> Rc<Self> {
        let line = |class: &str| {
            let l = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
            l.add_css_class(class);
            l
        };
        let (title, text) = (line("caption-heading"), line("caption"));
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        words.append(&title);
        words.append(&text);
        let icon = gtk::Image::from_icon_name("view-pin-symbolic");
        util::tint(&icon, "orange");
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        inner.append(&icon);
        inner.append(&words);
        let go = gtk::Button::builder().child(&inner).hexpand(true).tooltip_text(fl!("pinned-go")).build();
        go.add_css_class("flat");
        let unpin = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(fl!("unpin")).valign(gtk::Align::Center).build();
        for c in ["flat", "circular"] {
            unpin.add_css_class(c);
        }
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("pin-bar");
        bar.append(&go);
        bar.append(&unpin);
        let root = gtk::Revealer::builder().child(&bar).transition_type(gtk::RevealerTransitionType::SlideDown).build();
        Rc::new(Self { root, go, title, text, unpin, pins: RefCell::default(), shown: Cell::new(0) })
    }

    pub fn connect(self: &Rc<Self>, ui: &Rc<Ui>) {
        self.go.connect_clicked(glib::clone!(
            #[weak(rename_to = this)] self,
            #[weak] ui,
            move |_| {
                let Some(m) = this.current() else { return };
                ui.chat.open_at(&ui, &m.key.chat, &m.key.id, m.timestamp);
                this.shown.set((this.shown.get() + 1) % this.pins.borrow().len().max(1));
                this.draw(&ui);
            }
        ));
        self.unpin.connect_clicked(glib::clone!(
            #[weak(rename_to = this)] self,
            #[weak] ui,
            move |_| {
                if let Some(m) = this.current() {
                    unpin(&ui, &m.key);
                }
            }
        ));
    }

    fn current(&self) -> Option<ChatMessage> {
        self.pins.borrow().get(self.shown.get()).cloned()
    }

    /// Reads the pins of `chat` anew (`None`: no chat is open).
    pub fn refresh(&self, ui: &Rc<Ui>, chat: Option<&str>) {
        let pins = chat.filter(|_| ui.backend.pins().is_some()).and_then(|c| ui.backend.store().pinned_messages(c).ok()).unwrap_or_default();
        let ids = |list: &[ChatMessage]| list.iter().map(|m| m.key.clone()).collect::<Vec<_>>();
        // A new one, or another chat: from the last one on.
        if ids(&pins) != ids(&self.pins.borrow()) {
            self.shown.set(0);
        }
        self.pins.replace(pins);
        self.draw(ui);
    }

    fn draw(&self, ui: &Rc<Ui>) {
        let current = self.current();
        // What it showed stays while it goes.
        self.root.set_reveal_child(current.is_some());
        let Some(m) = current else { return };
        let (number, count) = (self.shown.get() + 1, self.pins.borrow().len());
        self.title.set_label(&match count {
            1 => fl!("pinned-message"),
            _ => fl!("pinned-message-of", number = number, count = count),
        });
        self.text.set_label(&format!("{}: {}", crate::chat_view::sender_label(ui, &m.key), util::one_line(&m.preview())));
    }
}

/// Unpins a message for everyone.
pub fn unpin(ui: &Rc<Ui>, key: &MsgKey) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong] key,
        async move { backend.pins().supported()?.pin_message(&key, None).await }
    ), |_, _| {});
}
