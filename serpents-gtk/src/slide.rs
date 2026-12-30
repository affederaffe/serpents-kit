//! A one-child container that shows its child beside its place, to have it slide there
//! after it got a new one.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Slide {
        /// How far to the right of its place the child is, in pixels.
        pub offset: Cell<f32>,
        pub animation: RefCell<Option<adw::TimedAnimation>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Slide {
        const NAME: &'static str = "KitSlide";
        type Type = super::Slide;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Slide {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Slide {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.obj().first_child().map_or((0, 0, -1, -1), |c| c.measure(orientation, for_size))
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                let there = gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(self.offset.get(), 0.0));
                child.allocate(width, height, baseline, Some(there));
            }
        }
    }
}

glib::wrapper! {
    pub struct Slide(ObjectSubclass<imp::Slide>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Slide {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let this: Self = glib::Object::new();
        child.set_parent(&this);
        this
    }

    /// The child is `offset` px beside its place now, and comes there in a moment.
    /// `along` is told how far it is (0 to 1).
    pub fn from(&self, offset: f32, along: impl Fn(f64) + 'static) {
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = this)] self,
            move |t| {
                this.imp().offset.set(offset * (1.0 - t) as f32);
                this.queue_allocate();
                along(t);
            }
        ));
        let animation = adw::TimedAnimation::new(self, 0.0, 1.0, 250, target);
        animation.set_easing(adw::Easing::EaseInOutCubic);
        if let Some(before) = self.imp().animation.replace(Some(animation.clone())) {
            before.pause();
        }
        animation.play();
    }
}
