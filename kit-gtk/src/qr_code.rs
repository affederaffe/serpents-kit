//! The linking QR code, as large as its place allows. It is generated once;
//! for another size the same picture is scaled while drawing, on the graphics
//! card, so resizing the window costs nothing.

use std::cell::RefCell;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

/// The smallest and largest side, in pixels: small enough for any window,
/// large enough to scan; no larger than useful on a big screen.
const MIN: i32 = 200;
const MAX: i32 = 720;

/// Pixels per module in the picture: more than are shown even on a screen
/// with a scale of 1.5, so the edges stay sharp.
const MODULE: u32 = 16;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct QrCode {
        pub picture: RefCell<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QrCode {
        const NAME: &'static str = "KitQrCode";
        type Type = super::QrCode;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for QrCode {}

    impl WidgetImpl for QrCode {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        /// A square: what the page's other lines leave between `MIN` and `MAX`.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let natural = match orientation {
                gtk::Orientation::Vertical if for_size >= 0 => for_size.clamp(MIN, MAX),
                _ => MAX,
            };
            (MIN, natural, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(picture) = &*self.picture.borrow() {
                let (w, h) = (self.obj().width(), self.obj().height());
                snapshot.append_scaled_texture(picture, gsk::ScalingFilter::Trilinear, &square(w, h));
            }
        }
    }
}

glib::wrapper! {
    pub struct QrCode(ObjectSubclass<imp::QrCode>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl QrCode {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Shows the QR code for `code`; `None`: an empty place.
    pub fn set_code(&self, code: Option<&str>) {
        self.imp().picture.replace(code.map(|c| picture(c.as_bytes())));
        self.queue_draw();
    }

    /// The same for a code that is not text.
    pub fn set_bytes(&self, code: &[u8]) {
        self.imp().picture.replace(Some(picture(code)));
        self.queue_draw();
    }
}

/// The largest square in the middle of a place this large.
fn square(width: i32, height: i32) -> graphene::Rect {
    let side = width.min(height);
    graphene::Rect::new(((width - side) / 2) as f32, ((height - side) / 2) as f32, side as f32, side as f32)
}

/// The code with the quiet zone around it that scanners need.
fn picture(code: &[u8]) -> gdk::Texture {
    let qr = qrcode::QrCode::new(code).expect("QR payload fits");
    let image = qr.render::<image::Luma<u8>>().quiet_zone(true).module_dimensions(MODULE, MODULE).build();
    let (width, height) = image.dimensions();
    let bytes = glib::Bytes::from_owned(image.into_raw());
    gdk::MemoryTexture::new(width as i32, height as i32, gdk::MemoryFormat::G8, &bytes, width as usize).upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_larger_than_it_is_shown() {
        let code = "2@abcdefghijklmnopqrstuvwxyz0123456789,ABCDEFGHIJKLMNOPQRSTUVWXYZ+/=,abcdefghijklmnopqrstuvwxyz0123456789=";
        let p = picture(code.as_bytes());
        assert_eq!(p.width(), p.height());
        assert!(p.width() > MAX, "{}", p.width());
    }

    #[test]
    fn it_sits_in_the_middle() {
        let r = square(700, 360);
        assert_eq!((r.x(), r.y(), r.width(), r.height()), (170.0, 0.0, 360.0, 360.0));
        let r = square(300, 400);
        assert_eq!((r.x(), r.y(), r.width(), r.height()), (0.0, 50.0, 300.0, 300.0));
    }
}
