//! A one-child container for a child that is never given more than its natural
//! width, whose width-for-height is derived from its height-for-width, so the
//! two always agree.
//!
//! A horizontal `GtkBox` finds its minimum height by asking each child how
//! wide it must be for a given height. GTK's nested boxes answer that question
//! with their own search, which can disagree with their height-for-width by a
//! pixel (a message bubble: 149 px tall at 524 px wide, yet "859 px wide for
//! 149 px"); and asked for the height at the box's full width, they may answer
//! a pixel more than at their natural width. The box then reports a minimum
//! height above its natural one and GTK warns. Wrapping the bubble in this bin
//! keeps the answers consistent.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct HfwBin;

    #[glib::object_subclass]
    impl ObjectSubclass for HfwBin {
        const NAME: &'static str = "KitHfwBin";
        type Type = super::HfwBin;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for HfwBin {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for HfwBin {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            if for_size < 0 {
                return child.measure(orientation, for_size);
            }
            let (min_w, nat_w, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            if orientation == gtk::Orientation::Vertical {
                // The child is never given more than its natural width (the row
                // gives the rest to a spacer), so it is not measured wider either:
                // labels are not always shorter when wider (line heights differ
                // with the fonts a line needs), and a row asking at full width
                // would get a minimum above its natural height.
                return child.measure(orientation, for_size.min(nat_w));
            }
            // The narrowest width at which the child fits into `for_size`.
            let height_at = |w: i32| child.measure(gtk::Orientation::Vertical, w).0;
            if height_at(nat_w) > for_size {
                return (nat_w, nat_w, -1, -1);
            }
            let (mut lo, mut hi) = (min_w, nat_w);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if height_at(mid) <= for_size {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            (lo, nat_w.max(lo), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct HfwBin(ObjectSubclass<imp::HfwBin>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl HfwBin {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let bin: Self = glib::Object::new();
        child.set_parent(&bin);
        bin
    }
}
