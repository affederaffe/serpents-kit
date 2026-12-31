//! Where the user chooses their username: `name.number`, in two fields. Neither takes what
//! cannot be in it, and what is still wrong is said below them.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::Ui;
use crate::i18n::fl;

pub struct UsernameRow {
    pub root: adw::PreferencesRow,
    name: gtk::Entry,
    number: gtk::Entry,
    cancel: gtk::Button,
    apply: gtk::Button,
    hint: gtk::Label,
    /// The one the user has now.
    own: RefCell<(String, String)>,
}

/// What of `text` can be in the name.
fn of_name(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

/// What of `text` can be in the number.
fn of_number(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// `name.number`, or one of them.
fn split(text: &str) -> (String, String) {
    let (name, number) = text.rsplit_once('.').unwrap_or((text, ""));
    (of_name(name), of_number(number))
}

impl UsernameRow {
    /// `chosen` gets what the user decided on: `name.number`, or only the name, to which
    /// the service adds a number.
    pub fn new(ui: &Rc<Ui>, chosen: impl Fn(&str) + 'static) -> Rc<Self> {
        let field = |title: String, width: i32| {
            let entry = gtk::Entry::builder().width_chars(width).max_width_chars(width).build();
            entry.update_property(&[gtk::accessible::Property::Label(&title)]);
            let caption = gtk::Label::builder().label(title).xalign(0.0).build();
            caption.add_css_class("caption");
            caption.add_css_class("dim-label");
            let both = gtk::Box::new(gtk::Orientation::Vertical, 4);
            both.append(&caption);
            both.append(&entry);
            (both, entry)
        };
        let (name_part, name) = field(fl!("username-name"), 12);
        name_part.set_hexpand(true);
        let (number_part, number) = field(fl!("username-number"), 7);
        number.set_input_purpose(gtk::InputPurpose::Digits);
        number.set_placeholder_text(Some(&fl!("username-number-any")));
        let dot = gtk::Label::builder().label(".").valign(gtk::Align::End).margin_bottom(6).build();
        dot.add_css_class("title-3");
        let [cancel, apply] = crate::field_row::buttons();
        for b in [&cancel, &apply] {
            b.set_valign(gtk::Align::End);
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for part in [name_part.upcast_ref::<gtk::Widget>(), dot.upcast_ref(), number_part.upcast_ref(), cancel.upcast_ref(), apply.upcast_ref()] {
            line.append(part);
        }
        let hint = gtk::Label::builder().xalign(0.0).wrap(true).build();
        hint.add_css_class("caption");
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(10).margin_bottom(10).margin_start(12).margin_end(12).build();
        all.append(&line);
        all.append(&hint);
        let root = adw::PreferencesRow::builder().child(&all).activatable(false).focusable(false).title(fl!("username")).sensitive(false).build();
        let this = Rc::new(Self { root, name, number, cancel, apply, hint, own: RefCell::default() });

        // Those left out are taken away again, wherever they were put in.
        this.name.connect_changed(glib::clone!(
            #[weak] this,
            #[weak] ui,
            move |entry| {
                let text = entry.text();
                // All of it at once, or the dot: on to the number.
                if let Some((name, number)) = text.split_once('.') {
                    let (name, number) = (of_name(name), of_number(number));
                    entry.set_text(&name);
                    if !number.is_empty() {
                        this.number.set_text(&number);
                    }
                    glib::idle_add_local_once(glib::clone!(
                        #[weak(rename_to = entry)] this.number,
                        move || {
                            entry.grab_focus();
                            entry.set_position(-1);
                        }
                    ));
                    return;
                }
                keep(entry, of_name(&text));
                this.check(&ui);
            }
        ));
        this.number.connect_changed(glib::clone!(
            #[weak] this,
            #[weak] ui,
            move |entry| {
                keep(entry, of_number(&entry.text()));
                this.check(&ui);
            }
        ));
        let done = Rc::new(glib::clone!(
            #[weak] this,
            move || {
                if this.apply.is_visible() && this.apply.is_sensitive() {
                    let (name, number) = (this.name.text(), this.number.text());
                    chosen(&if number.is_empty() { name.to_string() } else { format!("{name}.{number}") });
                }
            }
        ));
        for entry in [&this.name, &this.number] {
            entry.connect_activate(glib::clone!(
                #[strong] done,
                move |_| done()
            ));
        }
        this.apply.connect_clicked(move |_| done());
        this.cancel.connect_clicked(glib::clone!(
            #[weak] this,
            move |_| this.reset()
        ));
        this
    }

    /// The username as it is now; empty: none.
    pub fn show(&self, ui: &Rc<Ui>, own: &str) {
        let (name, number) = split(own);
        self.own.replace((name, number));
        self.reset();
        self.root.set_sensitive(true);
        self.check(ui);
    }

    /// Back to the one the user has.
    fn reset(&self) {
        let (name, number) = self.own.borrow().clone();
        self.name.set_text(&name);
        self.number.set_text(&number);
    }

    /// Says what is wrong with it, if anything.
    fn check(&self, ui: &Rc<Ui>) {
        let Some(rules) = ui.backend.usernames() else { return };
        let (name, number) = (self.name.text(), self.number.text());
        let name_ok = rules.is_name(&name);
        // Without one, the service chooses it.
        let number_ok = number.is_empty() || rules.is_number(&number);
        let nothing_yet = name.is_empty() && number.is_empty();
        self.hint.set_label(&match (name_ok || nothing_yet, number_ok) {
            (false, _) => fl!("username-name-rule"),
            (_, false) => fl!("username-number-rule"),
            _ => fl!("username-hint"),
        });
        let wrong = [(&self.name, !name_ok && !nothing_yet), (&self.number, !number_ok)];
        for (entry, wrong) in wrong {
            if wrong { entry.add_css_class("error") } else { entry.remove_css_class("error") }
        }
        if wrong.iter().any(|w| w.1) {
            self.hint.remove_css_class("dim-label");
            self.hint.add_css_class("error");
        } else {
            self.hint.remove_css_class("error");
            self.hint.add_css_class("dim-label");
        }
        let changed = *self.own.borrow() != (name.to_string(), number.to_string());
        for b in [&self.cancel, &self.apply] {
            b.set_visible(changed);
        }
        self.apply.set_sensitive(name_ok && number_ok);
    }
}

/// Leaves only `text` in the field, with the cursor where it was.
fn keep(entry: &gtk::Entry, text: String) {
    if entry.text() != text {
        let at = entry.position() - (entry.text().chars().count() - text.chars().count()) as i32;
        entry.set_text(&text);
        entry.set_position(at.max(0));
    }
}

#[cfg(test)]
mod tests {
    use super::{of_name, of_number, split};

    #[test]
    fn only_what_can_be_in_it() {
        assert_eq!(of_name("än_na 7!"), "n_na7");
        assert_eq!(of_number("4a2 ٣"), "42");
        assert_eq!(split("anna_b.42"), ("anna_b".into(), "42".into()));
        assert_eq!(split("anna"), ("anna".into(), String::new()));
        assert_eq!(split(""), (String::new(), String::new()));
    }
}
