//! What is behind the messages: a colour (`.chat-backdrop` in `theme/base.css`), or a
//! picture that fills the place, faded towards the window's colour.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use adw::prelude::*;
use gtk::{gdk, glib};

/// A file as it is now: another one may be saved under its name.
#[derive(Clone, PartialEq)]
struct Shown {
    path: PathBuf,
    changed: Option<SystemTime>,
}

#[derive(Clone)]
pub struct Backdrop {
    /// To put behind the messages.
    pub widget: gtk::Overlay,
    picture: gtk::Picture,
    veil: gtk::Box,
    shown: Rc<RefCell<Option<Shown>>>,
}

impl Backdrop {
    pub fn new() -> Self {
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
        let veil = gtk::Box::builder().visible(false).build();
        veil.add_css_class("chat-veil");
        // Only what lies over it is asked for its size, and this gets what there is.
        let widget = gtk::Overlay::builder().can_target(false).child(&gtk::Box::builder().build()).build();
        widget.add_css_class("chat-backdrop");
        widget.add_overlay(&picture);
        widget.add_overlay(&veil);
        Self { widget, picture, veil, shown: Rc::default() }
    }

    /// Shows `path`, or only the colour; `dim`: how much it is faded, 0 to 1.
    pub fn show(&self, path: Option<&Path>, dim: f64) {
        self.veil.set_opacity(dim);
        let wanted = path.map(|p| Shown { path: p.into(), changed: std::fs::metadata(p).and_then(|m| m.modified()).ok() });
        if *self.shown.borrow() == wanted {
            return;
        }
        self.shown.replace(wanted.clone());
        let Some(wanted) = wanted else { return self.set(None) };
        // The one before stays until this one is read.
        let this = self.clone();
        glib::spawn_future_local(async move {
            let texture = crate::image_view::decode_full(wanted.path.clone()).await;
            if this.shown.borrow().as_ref() != Some(&wanted) {
                return;
            }
            if let Err(e) = &texture {
                log::warn!("the background picture: {}", e.detail());
            }
            this.set(texture.ok());
        });
    }

    fn set(&self, texture: Option<gdk::Texture>) {
        self.veil.set_visible(texture.is_some());
        self.picture.set_paintable(texture.as_ref());
    }
}
