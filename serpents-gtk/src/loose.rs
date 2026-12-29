//! A one-child container that takes less width than its child asks for. GTK never
//! makes anything narrower than its widest part needs: one message that cannot be
//! broken would widen the window's content beyond the window, and push the title
//! bar's buttons out of it.

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// What happens to the child when there is not enough room.
#[derive(Clone, Copy, Default)]
enum Short {
    /// Its end is cut off.
    #[default]
    Cut,
    /// It is not shown at all.
    Hide,
    /// It is made narrower: it wants this size, but any width will do.
    Shrink(i32, i32),
}

/// The least width of something that can shrink.
const LEAST: i32 = 160;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Loose {
        pub(super) short: Cell<Short>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Loose {
        const NAME: &'static str = "KitLoose";
        type Type = super::Loose;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Loose {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Loose {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            match self.short.get() {
                Short::Shrink(..) => gtk::SizeRequestMode::ConstantSize,
                _ => self.obj().first_child().map_or(gtk::SizeRequestMode::ConstantSize, |c| c.request_mode()),
            }
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            let across = orientation == gtk::Orientation::Horizontal;
            if let Short::Shrink(width, height) = self.short.get() {
                return if across { (width.min(LEAST), width, -1, -1) } else { (height, height, -1, -1) };
            }
            if across {
                return (0, child.measure(orientation, for_size).1, -1, -1);
            }
            let width = if for_size < 0 { -1 } else { for_size.max(child.measure(gtk::Orientation::Horizontal, -1).0) };
            let (least, natural, ..) = child.measure(orientation, width);
            (least, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(child) = self.obj().first_child() else { return };
            let needs = child.measure(gtk::Orientation::Horizontal, -1).0;
            if let Short::Hide = self.short.get() {
                child.set_child_visible(width >= needs);
                if width < needs {
                    return;
                }
            }
            child.allocate(width.max(needs), height, baseline, None);
        }
    }
}

glib::wrapper! {
    pub struct Loose(ObjectSubclass<imp::Loose>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Loose {
    fn new(child: &impl IsA<gtk::Widget>, short: Short) -> Self {
        let bin: Self = glib::Object::new();
        bin.imp().short.set(short);
        bin.set_overflow(gtk::Overflow::Hidden);
        child.set_parent(&bin);
        bin
    }

    /// Takes all the room there is, and cuts `child` off where it ends.
    pub fn cut(child: &impl IsA<gtk::Widget>) -> Self {
        let bin = Self::new(child, Short::Cut);
        bin.set_hexpand(true);
        bin.set_vexpand(true);
        bin
    }

    /// Shows `child` only where it fits.
    pub fn hide(child: &impl IsA<gtk::Widget>) -> Self {
        Self::new(child, Short::Hide)
    }

    /// `child` at `width` × `height`, or narrower.
    pub fn shrink(child: &impl IsA<gtk::Widget>, width: i32, height: i32) -> Self {
        Self::new(child, Short::Shrink(width, height))
    }
}
