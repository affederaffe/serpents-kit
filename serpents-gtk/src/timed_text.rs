//! A message's text with its time in the bottom corner, as WhatsApp lays it out:
//! beside the last line if there is room, else below it.
//!
//! The text's label holds nothing but the text. (An invisible gap at its end, as wide
//! as the time, would be simpler, but could be selected and copied with it.)

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, pango};

/// Between the end of the text and the time.
const GAP: i32 = 10;

/// The narrowest width from `min` to `natural` at which something is at most `height`
/// high; `natural` if there is none.
fn narrowest(min: i32, natural: i32, height: i32, height_at: impl Fn(i32) -> i32) -> i32 {
    if height_at(natural) > height {
        return natural;
    }
    let (mut lo, mut hi) = (min, natural);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if height_at(mid) <= height {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

mod imp {
    use super::*;
    use std::cell::OnceCell;

    #[derive(Default)]
    pub struct TimedText {
        pub text: OnceCell<gtk::Label>,
        pub time: OnceCell<gtk::Widget>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TimedText {
        const NAME: &'static str = "KitTimedText";
        type Type = super::TimedText;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for TimedText {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl TimedText {
        fn children(&self) -> (&gtk::Label, &gtk::Widget) {
            (self.text.get().expect("the text"), self.time.get().expect("the time"))
        }

        /// How much room the last line leaves on the time's side when the text is
        /// `width` px wide. None in a line that is written towards the time's side.
        fn room(&self, width: i32) -> i32 {
            let layout = self.children().0.layout().copy();
            layout.set_width(width * pango::SCALE);
            let mut lines = layout.iter();
            while lines.next_line() {}
            let (_, line) = lines.line_extents();
            let room = if self.obj().direction() == gtk::TextDirection::Rtl { line.x() } else { width * pango::SCALE - line.x() - line.width() };
            room.div_euclid(pango::SCALE)
        }

        fn natural_width(&self) -> i32 {
            let (text, time) = self.children();
            let needed = time.measure(gtk::Orientation::Horizontal, -1).1;
            let width = text.measure(gtk::Orientation::Horizontal, -1).1;
            let wider = width + (needed + GAP - self.room(width)).max(0);
            // Not wider than text gets.
            let metrics = text.pango_context().metrics(None, None);
            let most = metrics.approximate_char_width().max(metrics.approximate_digit_width()) * text.max_width_chars() / pango::SCALE;
            if wider <= most.max(width) && self.room(wider) >= needed + GAP { wider } else { width.max(needed) }
        }

        /// The heights of the text and of everything.
        fn heights(&self, width: i32) -> (i32, i32) {
            let (text, time) = self.children();
            let text = text.measure(gtk::Orientation::Vertical, width).1;
            let (needed, below) = (time.measure(gtk::Orientation::Horizontal, -1).1, time.measure(gtk::Orientation::Vertical, -1).1);
            (text, if self.room(width) >= needed + GAP { text.max(below) } else { text + below })
        }
    }

    impl WidgetImpl for TimedText {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (text, time) = self.children();
            let least = text.measure(gtk::Orientation::Horizontal, -1).0.max(time.measure(gtk::Orientation::Horizontal, -1).1);
            let natural = self.natural_width().max(least);
            if orientation == gtk::Orientation::Vertical {
                let height = self.heights(if for_size < 0 { natural } else { for_size.max(least) }).1;
                return (height, height, -1, -1);
            }
            if for_size < 0 {
                return (least, natural, -1, -1);
            }
            let narrowest = super::narrowest(least, natural, for_size, |w| self.heights(w).1);
            (narrowest, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let (text, time) = self.children();
            text.size_allocate(&gtk::Allocation::new(0, 0, width, self.heights(width).0), -1);
            let (w, h) = (time.measure(gtk::Orientation::Horizontal, -1).1, time.measure(gtk::Orientation::Vertical, -1).1);
            let x = if self.obj().direction() == gtk::TextDirection::Rtl { 0 } else { width - w };
            time.size_allocate(&gtk::Allocation::new(x, height - h, w, h), -1);
        }
    }
}

glib::wrapper! {
    pub struct TimedText(ObjectSubclass<imp::TimedText>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TimedText {
    pub fn new(text: &gtk::Label, time: &impl IsA<gtk::Widget>) -> Self {
        let this: Self = glib::Object::new();
        this.imp().text.set(text.clone()).expect("new");
        this.imp().time.set(time.clone().upcast()).expect("new");
        text.set_parent(&this);
        time.set_parent(&this);
        this
    }
}
