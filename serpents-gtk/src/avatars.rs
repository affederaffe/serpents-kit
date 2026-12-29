//! Profile pictures for `adw::Avatar`s. Each JID is fetched once per session
//! (the core caches files on disk for 24 hours); every avatar widget showing
//! that JID is updated when the picture arrives or changes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::Ui;
use crate::i18n::fl;

#[derive(Default)]
pub struct Avatars {
    textures: RefCell<HashMap<String, Option<gdk::Texture>>>,
    pending: RefCell<HashSet<String>>,
    widgets: RefCell<HashMap<String, Vec<glib::WeakRef<adw::Avatar>>>>,
}

impl Avatars {
    /// The picture changed on the server: refetch and update all widgets.
    pub fn invalidate(&self, ui: &Rc<Ui>, jid: &str) {
        self.textures.borrow_mut().remove(jid);
        let has_widgets = self.widgets.borrow().get(jid).is_some_and(|w| w.iter().any(|w| w.upgrade().is_some()));
        if has_widgets {
            request(ui, jid);
        }
    }
}

/// What a community's announcements group has for a picture, always.
pub fn megaphone_icon() -> String {
    crate::icon("megaphone")
}

pub fn megaphone(name: &str, size: i32) -> adw::Avatar {
    let widget = adw::Avatar::new(size, Some(name), false);
    widget.set_icon_name(Some(&megaphone_icon()));
    widget
}

/// What the chat with only ourselves has for a picture: a sheet with writing.
pub const NOTE_ICON: &str = "x-office-document-symbolic";

/// The picture of a chat: that of the person or group, but a note for the chat with
/// ourselves. (Our own picture is only where we are meant as a person.)
pub fn chat_picture(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    if ui.backend.store().is_me(jid) {
        let widget = adw::Avatar::new(size, Some(name), false);
        widget.set_icon_name(Some(NOTE_ICON));
        return widget;
    }
    avatar(ui, jid, name, size)
}

/// Like [`chat_picture`]; a click shows a person's or group's picture in full size.
pub fn chat_picture_clickable(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    if ui.backend.store().is_me(jid) { chat_picture(ui, jid, name, size) } else { avatar_clickable(ui, jid, name, size) }
}

/// An avatar with initials that switches to the profile picture once known.
pub fn avatar(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    if ui.backend.store().is_announcements_group(jid) {
        return megaphone(name, size);
    }
    let widget = adw::Avatar::new(size, Some(name), true);
    let known = ui.avatars.textures.borrow().get(jid).cloned();
    match known {
        Some(texture) => widget.set_custom_image(texture.as_ref()),
        None => request(ui, jid),
    }
    let mut widgets = ui.avatars.widgets.borrow_mut();
    let list = widgets.entry(jid.to_string()).or_default();
    list.retain(|w| w.upgrade().is_some());
    list.push(widget.downgrade());
    widget
}

fn request(ui: &Rc<Ui>, jid: &str) {
    if jid.is_empty() || !ui.avatars.pending.borrow_mut().insert(jid.to_string()) {
        return;
    }
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            let result = ui.backend.avatar(&jid).await;
            ui.avatars.pending.borrow_mut().remove(&jid);
            // Errors (e.g. not connected yet) are not cached: the next avatar
            // widget for this JID tries again.
            let Ok(path) = result else { return };
            // Decoding the image file is done on a worker thread.
            let texture = match path {
                Some(p) => gtk::gio::spawn_blocking(move || gdk::Texture::from_filename(&p).ok()).await.ok().flatten(),
                None => None,
            };
            ui.avatars.textures.borrow_mut().insert(jid.clone(), texture.clone());
            if let Some(widgets) = ui.avatars.widgets.borrow().get(&jid) {
                for w in widgets.iter().filter_map(|w| w.upgrade()) {
                    w.set_custom_image(texture.as_ref());
                }
            }
        }
    ));
}

/// Like [`avatar`]; a click shows the picture in full size.
pub fn avatar_clickable(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    let widget = avatar(ui, jid, name, size);
    if !widget.shows_initials() {
        return widget; // the megaphone: no picture to enlarge
    }
    // GTK has no CSS `cursor`; it is a widget property.
    widget.set_cursor_from_name(Some("pointer"));
    widget.set_tooltip_text(Some(&fl!("view-profile-picture")));
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[weak] ui,
        #[to_owned] jid,
        #[to_owned] name,
        move |g, _, _, _| {
            // Nothing to show for someone without a (visible) picture.
            if ui.avatars.textures.borrow().get(&jid).is_some_and(|t| t.is_none()) {
                return;
            }
            g.set_state(gtk::EventSequenceState::Claimed);
            show_full(&ui, &jid, &name);
        }
    ));
    widget.add_controller(click);
    widget
}

/// Makes `widget` (the picture or name of a person or group) open their info.
pub fn opens_info(ui: &Rc<Ui>, widget: &impl IsA<gtk::Widget>, jid: &str) {
    widget.set_cursor_from_name(Some("pointer"));
    let group = ui.backend.store().kind_of(jid) == serpents_core::ChatKind::Group;
    widget.set_tooltip_text(Some(&if group { fl!("group-info") } else { fl!("contact-info") }));
    let click = gtk::GestureClick::new();
    click.connect_released(glib::clone!(
        #[weak] ui,
        #[to_owned] jid,
        move |g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            crate::chat_info::show_of(&ui, &jid);
        }
    ));
    widget.add_controller(click);
}

/// The picture of a person or group that opens their info.
pub fn avatar_opening_info(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    info_opener(ui, jid, avatar(ui, jid, name, size))
}

/// The same for a chat.
pub fn chat_picture_opening_info(ui: &Rc<Ui>, jid: &str, name: &str, size: i32) -> adw::Avatar {
    info_opener(ui, jid, chat_picture(ui, jid, name, size))
}

fn info_opener(ui: &Rc<Ui>, jid: &str, widget: adw::Avatar) -> adw::Avatar {
    opens_info(ui, &widget, jid);
    widget
}

/// The profile picture of `jid` in the media viewer: the small preview at
/// once, the full-size picture as soon as it is downloaded.
pub fn show_full(ui: &Rc<Ui>, jid: &str, name: &str) {
    let preview = ui.avatars.textures.borrow().get(jid).cloned().flatten();
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Contain);
    pic.set_can_shrink(true);
    pic.set_paintable(preview.as_ref());
    let spinner = adw::Spinner::new();
    spinner.set_size_request(48, 48);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    let body = gtk::Overlay::new();
    body.set_child(Some(&pic));
    body.add_overlay(&spinner);
    body.add_css_class("lightbox-body");
    body.set_margin_bottom(24);
    let page = crate::lightbox::frame(ui, name, &fl!("profile-picture"), &[], body.upcast_ref(), None);
    ui.lightbox.show(&page, |_| false);

    let (pic, spinner) = (pic.downgrade(), spinner.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] jid,
        async move {
            let full = match backend.profile_picture_full(&jid).await {
                Ok(Some(path)) => gtk::gio::spawn_blocking(move || gdk::Texture::from_filename(&path).ok()).await.ok().flatten(),
                Ok(None) => None,
                Err(e) => {
                    log::debug!("full profile picture of {jid}: {}", e.detail());
                    None
                }
            };
            if let Some(s) = spinner.upgrade() {
                s.set_visible(false);
            }
            if let (Some(full), Some(pic)) = (full, pic.upgrade()) {
                pic.set_paintable(Some(&full));
            }
        }
    ));
}
