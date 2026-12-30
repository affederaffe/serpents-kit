//! The colours behind a text status, as its author chose them: drawn, as they are known
//! only while it is shown.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};
use serpents_core::backend::StatusLook;

/// Of the corners, as on other pictures.
const RADIUS: f32 = 12.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LookView {
        pub look: RefCell<Option<StatusLook>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LookView {
        const NAME: &'static str = "KitLookView";
        type Type = super::LookView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for LookView {}

    impl WidgetImpl for LookView {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let look = self.look.borrow();
            let Some(look) = look.as_ref() else { return };
            let (width, height) = (self.obj().width() as f32, self.obj().height() as f32);
            let all = graphene::Rect::new(0.0, 0.0, width, height);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(all, RADIUS));
            match look.colors.as_slice() {
                [] => {}
                [(_, one)] => snapshot.append_color(&rgba(*one), &all),
                many => {
                    let (start, end) = line(width, height, look.angle);
                    snapshot.append_linear_gradient(&all, &start, &end, &stops(many));
                }
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct LookView(ObjectSubclass<imp::LookView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LookView {
    pub fn new() -> Self {
        glib::Object::builder().property("can-target", false).build()
    }

    pub fn show(&self, look: Option<StatusLook>) {
        self.set_visible(look.is_some());
        self.imp().look.replace(look);
        self.queue_draw();
    }
}

/// The colour and weight of the text.
pub fn text_attributes(look: &StatusLook) -> pango::AttrList {
    let part = |shift: u32| (look.text >> shift & 0xFF) as u16 * 0x101;
    let list = pango::AttrList::new();
    list.insert(pango::AttrColor::new_foreground(part(16), part(8), part(0)));
    list.insert(pango::AttrInt::new_foreground_alpha(part(24)));
    list.insert(pango::AttrInt::new_weight(if look.bold { pango::Weight::Bold } else { pango::Weight::Normal }));
    list
}

fn rgba(c: u32) -> gdk::RGBA {
    let part = |shift: u32| (c >> shift & 0xFF) as f32 / 255.0;
    gdk::RGBA::new(part(16), part(8), part(0), part(24))
}

/// Each at its place or, if that is before the last one's, there.
fn stops(colors: &[(f32, u32)]) -> Vec<gsk::ColorStop> {
    let mut last = 0.0f32;
    colors
        .iter()
        .map(|(at, c)| {
            last = last.max(if at.is_finite() { at.clamp(0.0, 1.0) } else { 0.0 });
            gsk::ColorStop::new(last, rgba(*c))
        })
        .collect()
}

/// Where a gradient begins and ends, as in CSS: through the middle, so long that the
/// corners get the first and the last colour. 0 degrees: up, 90: to the right.
fn line(width: f32, height: f32, degrees: u32) -> (graphene::Point, graphene::Point) {
    let (sin, cos) = ((degrees % 360) as f32).to_radians().sin_cos();
    let half = (width * sin.abs() + height * cos.abs()) / 2.0;
    let (x, y) = (width / 2.0, height / 2.0);
    (graphene::Point::new(x - sin * half, y + cos * half), graphene::Point::new(x + sin * half, y - cos * half))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients_go_as_in_css() {
        let ends = |degrees| {
            let (a, b) = line(200.0, 100.0, degrees);
            [a.x(), a.y(), b.x(), b.y()].map(|c| c.round() as i32)
        };
        assert_eq!(ends(0), [100, 100, 100, 0]);
        assert_eq!(ends(90), [0, 50, 200, 50]);
        assert_eq!(ends(180), [100, 0, 100, 100]);
        assert_eq!(ends(450), ends(90));
        // Down to the right: beyond the box, so that its corners are the ends.
        assert_eq!(ends(135), [25, -25, 175, 125]);
        let places: Vec<f32> = stops(&[(0.0, 1), (0.5, 2), (0.25, 3), (3.0, 4), (f32::NAN, 5)]).iter().map(|s| s.offset()).collect();
        assert_eq!(places, [0.0, 0.5, 0.5, 1.0, 1.0]);
        assert_eq!(rgba(0x80FF_0000), gdk::RGBA::new(1.0, 0.0, 0.0, 128.0 / 255.0));
    }
}
