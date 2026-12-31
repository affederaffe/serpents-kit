//! A message's line in the chat: its bubble at one side, as wide as it likes to be or as
//! there is room, the writer's picture before it, and buttons that show under the
//! pointer behind it, where they fit.
//!
//! The buttons are made when the pointer or the keyboard's focus first gets to the
//! message: they are more than half of what there is to a line, and GTK takes most of a
//! millisecond for each part, which one notices when scrolling. Their room is kept free
//! from the beginning, so that nothing moves then.
//!
//! A `GtkBox` would find out its height by asking every part how wide it has to be for a
//! given height. Text answers that only by trying, and not always as it answers the
//! opposite question; here, only that one is asked.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

const GAP: i32 = 4;
/// So long a message stands still under the pointer before its buttons are made.
const REST: std::time::Duration = std::time::Duration::from_millis(60);

/// How wide the bubble gets, and whether there is room for the buttons.
fn share(width: i32, (least, natural): (i32, i32), buttons: i32) -> (i32, bool) {
    let beside = width - buttons;
    // The buttons do not take more than half of what the bubble could grow by.
    if buttons > 0 && (natural <= beside || (width - least) / 2 >= buttons) {
        (natural.min(beside), true)
    } else {
        (natural.min(width).max(least), false)
    }
}

mod imp {
    use super::*;
    use std::cell::{Cell, OnceCell, RefCell};

    thread_local! {
        /// The width of a button, once there was one. (They are all alike.)
        static WIDE: Cell<i32> = const { Cell::new(0) };
    }

    pub fn knows_width() -> bool {
        WIDE.get() > 0
    }

    type Make = Box<dyn FnOnce() -> gtk::Widget>;

    #[derive(Default)]
    pub struct MessageLine {
        pub ours: Cell<bool>,
        pub picture: OnceCell<gtk::Widget>,
        pub bubble: OnceCell<gtk::Widget>,
        pub buttons: OnceCell<gtk::Widget>,
        /// How many there are, or will be.
        pub count: Cell<i32>,
        pub make: RefCell<Option<Make>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageLine {
        const NAME: &'static str = "KitMessageLine";
        type Type = super::MessageLine;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for MessageLine {
        fn constructed(&self) {
            self.parent_constructed();
            let pointer = gtk::EventControllerMotion::new();
            pointer.connect_enter(|c, _, _| {
                if let Some(line) = c.widget().and_downcast::<super::MessageLine>().filter(|l| l.imp().make.borrow().is_some()) {
                    line.imp().when_at_rest(c);
                }
            });
            self.obj().add_controller(pointer);
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl MessageLine {
        fn bubble(&self) -> &gtk::Widget {
            self.bubble.get().expect("a bubble")
        }

        /// The width of the picture or the buttons, with the gap to the bubble.
        fn beside(&self, part: &OnceCell<gtk::Widget>) -> i32 {
            part.get().map_or(0, |p| p.measure(gtk::Orientation::Horizontal, -1).1 + GAP)
        }

        /// Makes the buttons once the message stands still under the pointer: not for all
        /// those that are scrolled past it.
        fn when_at_rest(&self, pointer: &gtk::EventControllerMotion) {
            let line = self.obj();
            let place = |line: &super::MessageLine| line.root().and_then(|r| line.compute_point(&r, &gtk::graphene::Point::zero())).map(|p| p.y());
            let before = place(&line);
            glib::timeout_add_local_once(REST, glib::clone!(
                #[weak] line,
                #[weak] pointer,
                move || match pointer.contains_pointer() {
                    true if place(&line) == before => line.imp().make_buttons(),
                    true => line.imp().when_at_rest(&pointer),
                    false => {}
                }
            ));
        }

        pub fn make_buttons(&self) {
            let Some(make) = self.make.take() else { return };
            let buttons = make();
            buttons.set_parent(&*self.obj());
            let _ = self.buttons.set(buttons);
        }

        /// The width of the buttons with their gap, also before they are there.
        fn buttons_wide(&self) -> i32 {
            let count = self.count.get();
            if count == 0 {
                return 0;
            }
            if self.buttons.get().is_some() {
                let wide = self.beside(&self.buttons);
                WIDE.set((wide - GAP) / count);
                return wide;
            }
            match WIDE.get() {
                0 => 0,
                wide => count * wide + GAP,
            }
        }

        fn share(&self, width: i32) -> (i32, bool) {
            let (least, natural, ..) = self.bubble().measure(gtk::Orientation::Horizontal, -1);
            super::share(width - self.beside(&self.picture), (least, natural), self.buttons_wide())
        }
    }

    impl WidgetImpl for MessageLine {
        fn focus(&self, direction: gtk::DirectionType) -> bool {
            self.make_buttons();
            self.parent_focus(direction)
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let picture = self.beside(&self.picture);
            let (least, natural, ..) = self.bubble().measure(gtk::Orientation::Horizontal, -1);
            if orientation == gtk::Orientation::Horizontal {
                return (picture + least, picture + natural + self.buttons_wide(), -1, -1);
            }
            let width = if for_size < 0 { natural } else { self.share(for_size).0 };
            let high = |part: &OnceCell<gtk::Widget>| part.get().map_or(0, |p| p.measure(gtk::Orientation::Vertical, -1).1);
            let height = self.bubble().measure(gtk::Orientation::Vertical, width).1.max(high(&self.picture)).max(high(&self.buttons));
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let (bubble, shown) = self.share(width);
            // From the bubble's side of the line on.
            let left = self.ours.get() == (self.obj().direction() == gtk::TextDirection::Rtl);
            let mut at = 0;
            let mut place = |part: &gtk::Widget, wide: i32| {
                let x = if left { at } else { width - at - wide };
                part.size_allocate(&gtk::Allocation::new(x, 0, wide, height), -1);
                at += wide + GAP;
            };
            if let Some(p) = self.picture.get() {
                place(p, self.beside(&self.picture) - GAP);
            }
            place(self.bubble(), bubble);
            if let Some(b) = self.buttons.get() {
                b.set_child_visible(shown);
                if shown {
                    place(b, self.beside(&self.buttons) - GAP);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct MessageLine(ObjectSubclass<imp::MessageLine>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageLine {
    /// `ours`: at the side where our own messages are.
    pub fn new(ours: bool) -> Self {
        let this: Self = glib::Object::new();
        this.imp().ours.set(ours);
        this
    }

    pub fn set_picture(&self, picture: &impl IsA<gtk::Widget>) {
        picture.set_parent(self);
        self.imp().picture.set(picture.clone().upcast()).expect("one picture");
    }

    pub fn set_bubble(&self, bubble: &impl IsA<gtk::Widget>) {
        bubble.set_parent(self);
        self.imp().bubble.set(bubble.clone().upcast()).expect("one bubble");
    }

    /// `make` gives the buttons, `count` of them, when they are needed.
    pub fn set_buttons(&self, count: i32, make: impl FnOnce() -> gtk::Widget + 'static) {
        self.imp().count.set(count);
        self.imp().make.replace(Some(Box::new(make)));
        if !imp::knows_width() {
            self.imp().make_buttons();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::share;

    #[test]
    fn who_gets_which_room() {
        // All of it fits.
        assert_eq!(share(900, (60, 300), 150), (300, true));
        // A long text leaves the buttons their room, but not in a narrow window.
        assert_eq!(share(900, (60, 2_000), 150), (750, true));
        assert_eq!(share(340, (60, 2_000), 150), (340, false));
        assert_eq!(share(340, (60, 120), 150), (120, true));
        // Without buttons, and with a part that cannot get narrower.
        assert_eq!(share(340, (60, 2_000), 0), (340, false));
        assert_eq!(share(340, (400, 2_000), 150), (400, false));
    }
}
