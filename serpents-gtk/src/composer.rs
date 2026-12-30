//! The message text box: several lines (Shift+Return), growing with its text
//! up to [`MAX_HEIGHT`], scrolling only after that. Return sends.

use adw::prelude::*;
use gtk::glib;

/// Tallest the box grows before it scrolls (about seven lines).
const MAX_HEIGHT: i32 = 160;

#[derive(Clone)]
pub struct Composer {
    pub root: gtk::Overlay,
    view: gtk::TextView,
}

impl Composer {
    pub fn new(placeholder: &str) -> Self {
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .hexpand(true)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(12)
            .right_margin(12)
            .build();
        view.add_css_class("composer-text");
        view.update_property(&[gtk::accessible::Property::Placeholder(placeholder)]);
        // Not scrollable while the text fits: the box grows with it instead.
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(MAX_HEIGHT)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .child(&view)
            .build();
        scroller.add_css_class("composer-box");
        // A text view has no placeholder of its own: a dim label over it while empty.
        let hint = gtk::Label::builder()
            .label(placeholder)
            .xalign(0.0)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .margin_start(13)
            .can_target(false)
            .build();
        hint.add_css_class("dim-label");
        let root = gtk::Overlay::new();
        root.set_hexpand(true);
        root.set_valign(gtk::Align::Center);
        root.set_child(Some(&scroller));
        root.add_overlay(&hint);
        let buffer = view.buffer();
        buffer.connect_changed(move |b| hint.set_visible(b.char_count() == 0));
        // The text's height is the adjustment's upper end.
        scroller.vadjustment().connect_changed(glib::clone!(
            #[weak] view,
            move |adj| {
                let Some(scroller) = view.parent().and_downcast::<gtk::ScrolledWindow>() else { return };
                let height = adj.upper();
                let over = height > f64::from(MAX_HEIGHT);
                let scrolls = scroller.vscrollbar_policy() == gtk::PolicyType::Automatic;
                if over != scrolls {
                    scroller.set_vscrollbar_policy(if over { gtk::PolicyType::Automatic } else { gtk::PolicyType::Never });
                    if over {
                        // Where one is writing stays in view.
                        glib::idle_add_local_once(move || view.scroll_mark_onscreen(&view.buffer().get_insert()));
                    }
                }
            }
        ));
        // While all of the text fits, it stays at the top. A key press scrolls
        // to the cursor before the box has grown, and the text view keeps to
        // that: it learns of its new height only with the next longer line.
        scroller.vadjustment().connect_value_changed(|adj| {
            if adj.value() != 0.0 && adj.upper() <= f64::from(MAX_HEIGHT) {
                adj.set_value(0.0);
            }
        });
        // A text view knows how tall its first line is only once it was drawn,
        // and does not say so by itself.
        view.connect_map(|view| {
            glib::idle_add_local_once(glib::clone!(
                #[weak] view,
                move || view.queue_resize()
            ));
        });
        Self { root, view }
    }

    pub fn view(&self) -> &gtk::TextView {
        &self.view
    }

    pub fn text(&self) -> String {
        let b = self.view.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    pub fn set_text(&self, text: &str) {
        let b = self.view.buffer();
        b.set_text(text);
        b.place_cursor(&b.end_iter());
    }

    pub fn grab_focus(&self) {
        self.view.grab_focus();
    }

    /// Inserts at the cursor (replacing a selection), as typing would.
    pub fn insert(&self, text: &str) {
        let b = self.view.buffer();
        b.delete_selection(true, true);
        b.insert_at_cursor(text);
        self.view.grab_focus();
    }

    /// Return (without Shift) calls `f`; Shift+Return inserts a new line.
    pub fn connect_send(&self, f: impl Fn() + 'static) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            let enter = matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::ISO_Enter);
            if enter && !state.intersects(gtk::gdk::ModifierType::SHIFT_MASK | gtk::gdk::ModifierType::CONTROL_MASK) {
                f();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.view.add_controller(keys);
    }

    pub fn connect_changed(&self, f: impl Fn(&Self) + 'static) {
        self.view.buffer().connect_changed(glib::clone!(
            #[strong(rename_to = me)] self,
            move |_| f(&me)
        ));
    }
}
