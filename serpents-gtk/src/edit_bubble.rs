//! Editing a message: everything but it gets dark, and a bubble with its text points at
//! it, above or below, where there is more room.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

use crate::Ui;
use crate::composer::Composer;
use crate::i18n::fl;

/// The bubble's distance from the message, which its arrow bridges, and from the
/// window's edges.
const ARROW: f32 = 10.0;
const MARGIN: f32 = 12.0;
const WIDTH: i32 = 480;
/// As `.bubble` in the style sheet.
const CORNER: f32 = 14.0;
/// So many frames without the message (its row may just be built anew), and it is gone.
const PATIENCE: u32 = 30;

type Find = Box<dyn Fn(&gtk::Widget) -> Option<gtk::graphene::Rect>>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EditBubble {
        pub card: adw::Bin,
        /// Where the message is, in this widget.
        pub message: Cell<Option<gtk::graphene::Rect>>,
        /// Where the arrow's tip is and whether it points up.
        tip: Cell<(f32, f32, bool)>,
        pub fade: RefCell<Option<adw::TimedAnimation>>,
        pub closing: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EditBubble {
        const NAME: &'static str = "KitEditBubble";
        type Type = super::EditBubble;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for EditBubble {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_css_class("edit-shade");
            self.card.add_css_class("edit-card");
            self.card.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.card.unparent();
        }
    }

    impl WidgetImpl for EditBubble {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            // It takes what there is; asked, as GTK wants it before placing it.
            let _ = self.card.measure(orientation, -1);
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let (w, h) = (width as f32, height as f32);
            let least = self.card.measure(gtk::Orientation::Horizontal, -1).0;
            let card_w = WIDTH.min(width - 2 * MARGIN as i32).max(least);
            let card_h = self.card.measure(gtk::Orientation::Vertical, card_w).1;
            let place = place(self.message.get(), (w, h), (card_w as f32, card_h as f32));
            self.tip.set(place.tip);
            self.card.size_allocate(&gtk::Allocation::new(place.x as i32, place.y as i32, card_w, card_h), -1);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let this = self.obj();
            let (w, h) = (this.width() as f32, this.height() as f32);
            let shade = gtk::gsk::PathBuilder::new();
            shade.add_rect(&gtk::graphene::Rect::new(0.0, 0.0, w, h));
            if let Some(message) = self.message.get() {
                shade.add_rounded_rect(&gtk::gsk::RoundedRect::from_rect(message, CORNER));
            }
            let dark = gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.55);
            snapshot.append_fill(&shade.to_path(), gtk::gsk::FillRule::EvenOdd, &dark);
            if self.message.get().is_some() {
                let (x, y, up) = self.tip.get();
                let base = if up { y + ARROW + 1.0 } else { y - ARROW - 1.0 };
                let arrow = gtk::gsk::PathBuilder::new();
                arrow.move_to(x, y);
                arrow.line_to(x - ARROW, base);
                arrow.line_to(x + ARROW, base);
                arrow.close();
                // The style sheet gives this widget the card's colour.
                snapshot.append_fill(&arrow.to_path(), gtk::gsk::FillRule::Winding, &this.color());
            }
            this.snapshot_child(&self.card, snapshot);
        }
    }
}

glib::wrapper! {
    pub struct EditBubble(ObjectSubclass<imp::EditBubble>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

struct Place {
    x: f32,
    y: f32,
    /// The arrow's tip, and whether it points up.
    tip: (f32, f32, bool),
}

/// Where a card of the size `card` goes in a window of the size `window`: below a
/// message in the upper half, above one in the lower half, or on the other side if it
/// only fits there.
fn place(message: Option<gtk::graphene::Rect>, window: (f32, f32), card: (f32, f32)) -> Place {
    let inside = |at: f32, size: f32, all: f32| at.min(all - MARGIN - size).max(MARGIN);
    let Some(m) = message else {
        return Place { x: inside((window.0 - card.0) / 2.0, card.0, window.0), y: inside((window.1 - card.1) / 2.0, card.1, window.1), tip: (0.0, 0.0, false) };
    };
    let (top, bottom, middle) = (m.y(), m.y() + m.height(), m.x() + m.width() / 2.0);
    let needs = card.1 + ARROW + MARGIN;
    let (above, below) = (top >= needs, window.1 - bottom >= needs);
    let is_below = if above == below { (top + bottom) / 2.0 < window.1 / 2.0 } else { below };
    let x = inside(middle - card.0 / 2.0, card.0, window.0);
    let y = inside(if is_below { bottom + ARROW } else { top - ARROW - card.1 }, card.1, window.1);
    let tip_x = middle.max(x + CORNER + ARROW).min(x + card.0 - CORNER - ARROW);
    Place { x, y, tip: (tip_x, if is_below { y - ARROW } else { y + card.1 + ARROW }, is_below) }
}

impl EditBubble {
    /// Opens it for the message that `find` finds (where it is, in the given widget).
    /// `save` gets the new text.
    pub fn open(ui: &Rc<Ui>, text: &str, find: impl Fn(&gtk::Widget) -> Option<gtk::graphene::Rect> + 'static, save: impl Fn(String) + 'static) -> Self {
        let this: Self = glib::Object::new();
        let entry = Composer::new(&fl!("edit-message"));
        entry.set_text(text);
        let button = |icon: &str, label: String| {
            let b = gtk::Button::from_icon_name(icon);
            b.set_tooltip_text(Some(&label));
            b.set_valign(gtk::Align::End);
            b.add_css_class("circular");
            b
        };
        let cancel = button("window-close-symbolic", fl!("cancel"));
        cancel.add_css_class("flat");
        let done = button("object-select-symbolic", fl!("save"));
        done.add_css_class("suggested-action");
        done.set_sensitive(false);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for w in [cancel.upcast_ref::<gtk::Widget>(), entry.root.upcast_ref(), done.upcast_ref()] {
            line.append(w);
        }
        this.imp().card.set_child(Some(&line));

        // Nothing written or nothing changed: nothing to save.
        let before = text.trim().to_string();
        let changed = {
            let entry = entry.clone();
            Rc::new(move || Some(entry.text()).filter(|t| !t.trim().is_empty() && t.trim() != before))
        };
        entry.connect_changed(glib::clone!(
            #[weak] done,
            #[strong] changed,
            move |_| done.set_sensitive(changed().is_some())
        ));
        let finish = Rc::new(glib::clone!(
            #[weak(rename_to = this)] this,
            #[weak] ui,
            #[strong] changed,
            move || {
                if let Some(text) = changed() {
                    save(text);
                }
                this.close(&ui);
            }
        ));
        entry.connect_send(glib::clone!(
            #[strong] finish,
            move || finish()
        ));
        done.connect_clicked(move |_| finish());
        cancel.connect_clicked(glib::clone!(
            #[weak] this,
            #[weak] ui,
            move |_| this.close(&ui)
        ));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak] this,
            #[weak] ui,
            #[upgrade_or] glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key != gtk::gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                this.close(&ui);
                glib::Propagation::Stop
            }
        ));
        this.add_controller(keys);
        // A click beside it ends it, unless that would lose what was written.
        let click = gtk::GestureClick::new();
        click.connect_released(glib::clone!(
            #[weak] this,
            #[weak] ui,
            move |_, _, x, y| {
                let on_card = this.imp().card.compute_bounds(&this).is_some_and(|b| b.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
                if !on_card && changed().is_none() {
                    this.close(&ui);
                }
            }
        ));
        this.add_controller(click);
        // What is below is not scrolled meanwhile.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.connect_scroll(|_, _, _| glib::Propagation::Stop);
        this.add_controller(wheel);

        this.set_opacity(0.0);
        ui.call_layer.add_overlay(&this);
        // Below a call, which can still be ended.
        this.insert_after(&ui.call_layer, Some(ui.lightbox.widget()));
        // The keyboard stays in it.
        ui.root.set_can_focus(false);
        entry.grab_focus();
        this.follow(ui, Box::new(find));
        this.fade(1.0, || {});
        this
    }

    /// Stays with the message when it moves, as the window changes its size or messages
    /// arrive; closes when it is gone.
    fn follow(&self, ui: &Rc<Ui>, find: Find) {
        self.imp().message.set(find(self.upcast_ref()));
        let missing = Cell::new(0);
        let ui = Rc::downgrade(ui);
        self.add_tick_callback(move |this, _| {
            let found = find(this.upcast_ref());
            missing.set(if found.is_some() { 0 } else { missing.get() + 1 });
            if missing.get() > PATIENCE {
                if let Some(ui) = ui.upgrade() {
                    this.close(&ui);
                }
                return glib::ControlFlow::Break;
            }
            if found.is_some() && found != this.imp().message.get() {
                this.imp().message.set(found);
                this.queue_allocate();
                this.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    fn fade(&self, to: f64, done: impl Fn() + 'static) {
        let target = adw::PropertyAnimationTarget::new(self, "opacity");
        let fade = adw::TimedAnimation::new(self, self.opacity(), to, 150, target);
        fade.connect_done(move |_| done());
        if let Some(before) = self.imp().fade.replace(Some(fade.clone())) {
            before.pause();
        }
        fade.play();
    }

    pub fn is_open(&self) -> bool {
        !self.imp().closing.get()
    }

    pub fn close(&self, ui: &Rc<Ui>) {
        if self.imp().closing.replace(true) {
            return;
        }
        ui.root.set_can_focus(true);
        self.set_can_target(false);
        self.set_can_focus(false);
        ui.chat.focus_composer();
        let (this, layer) = (self.downgrade(), ui.call_layer.clone());
        self.fade(0.0, move || {
            if let Some(this) = this.upgrade().filter(|t| t.parent().is_some()) {
                layer.remove_overlay(&this);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_where_there_is_room() {
        let window = (1000.0, 700.0);
        let card = (480.0, 60.0);
        let at = |x, y, w, h| place(Some(gtk::graphene::Rect::new(x, y, w, h)), window, card);
        // High up: below, and its arrow points up at the message's lower edge.
        let p = at(600.0, 80.0, 200.0, 40.0);
        assert!(p.tip == (700.0, 120.0, true) && p.y == 130.0 && p.x == 460.0);
        // Far down: above.
        let p = at(600.0, 600.0, 200.0, 40.0);
        assert!(p.tip == (700.0, 600.0, false) && p.y + card.1 == 590.0);
        // At the edge, it stays in the window, and the arrow with the message.
        let p = at(900.0, 600.0, 80.0, 40.0);
        assert!(p.x + card.0 == 988.0 && p.tip.0 == 940.0);
        // A long message in the lower half with no room above it.
        let p = at(600.0, 50.0, 200.0, 520.0);
        assert!(p.tip.2 && p.y == 580.0);
        // As high as the window: in it all the same.
        let p = at(600.0, 0.0, 200.0, 700.0);
        assert!(p.y >= 12.0 && p.y + card.1 <= 688.0);
    }
}
