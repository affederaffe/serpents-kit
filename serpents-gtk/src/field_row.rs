//! A field of a settings page whose text is only used once it is applied: while it is
//! edited, there is a button for that, and one that brings the old text back.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;

use crate::i18n::fl;

pub struct FieldRow {
    pub root: adw::EntryRow,
    /// As it is without the changes.
    saved: RefCell<String>,
    buttons: [gtk::Button; 2],
}

/// "Cancel" and "Apply", hidden at first.
pub fn buttons() -> [gtk::Button; 2] {
    let button = |icon: &str, tooltip: String, class: &str| {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).valign(gtk::Align::Center).visible(false).build();
        b.add_css_class(class);
        b
    };
    [button("window-close-symbolic", fl!("cancel"), "flat"), button("object-select-symbolic", fl!("apply"), "suggested-action")]
}

impl FieldRow {
    /// `apply` gets the new text. It has to be told ([`Self::settle`]) when that is saved.
    pub fn new(title: &str, apply: impl Fn(&Rc<Self>, String) + 'static) -> Rc<Self> {
        let this = Rc::new(Self { root: adw::EntryRow::builder().title(title).build(), saved: RefCell::default(), buttons: buttons() });
        for b in &this.buttons {
            this.root.add_suffix(b);
        }
        let [cancel, done] = &this.buttons;
        let weak: Weak<Self> = Rc::downgrade(&this);
        cancel.connect_clicked(glib::clone!(
            #[strong] weak,
            move |_| {
                if let Some(this) = weak.upgrade() {
                    let saved = this.saved.borrow().clone();
                    this.root.set_text(&saved);
                }
            }
        ));
        let apply = Rc::new(move || {
            if let Some(this) = weak.upgrade().filter(|t| t.is_edited()) {
                apply(&this, this.root.text().into());
            }
        });
        done.connect_clicked(glib::clone!(
            #[strong] apply,
            move |_| apply()
        ));
        this.root.connect_entry_activated(move |_| apply());
        this.root.connect_changed(glib::clone!(
            #[weak] this,
            move |_| this.update()
        ));
        this
    }

    fn is_edited(&self) -> bool {
        self.root.text() != self.saved.borrow().as_str()
    }

    fn update(&self) {
        let edited = self.is_edited();
        self.buttons.iter().for_each(|b| b.set_visible(edited));
    }

    /// The text is `text` now, saved here or changed elsewhere. What is being typed stays.
    pub fn settle(&self, text: &str) {
        let edited = self.is_edited();
        self.saved.replace(text.to_string());
        if edited { self.update() } else { self.root.set_text(text) }
    }
}
