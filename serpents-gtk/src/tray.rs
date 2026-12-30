//! Files that wait above the text box until the message is sent, for each chat its
//! own. They are only noted here: the files themselves stay where they are.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{glib, pango};
use serpents_core::media::AttachKind;

use crate::i18n::fl;
use crate::util;

pub type File = (PathBuf, AttachKind);

/// Side of a picture's preview.
const PREVIEW: i32 = 40;

pub struct Tray {
    pub root: gtk::ScrolledWindow,
    row: gtk::Box,
    files: RefCell<HashMap<String, Vec<File>>>,
    /// The chat whose files are shown.
    chat: RefCell<Option<String>>,
}

impl Tray {
    pub fn new() -> Rc<Self> {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_margin_start(12);
        row.set_margin_end(12);
        row.set_margin_top(6);
        // Many are scrolled through, instead of making the window wider.
        let root = gtk::ScrolledWindow::builder()
            .child(&row)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .visible(false)
            .build();
        root.add_css_class("tray");
        Rc::new(Self { root, row, files: RefCell::default(), chat: RefCell::default() })
    }

    /// Shows what waits in `chat`.
    pub fn show(self: &Rc<Self>, chat: Option<&str>) {
        self.chat.replace(chat.map(Into::into));
        self.draw();
    }

    /// Adds files to the chat shown; one that waits there already does not twice.
    pub fn add(self: &Rc<Self>, files: Vec<File>) {
        let Some(chat) = self.chat.borrow().clone() else { return };
        {
            let mut all = self.files.borrow_mut();
            let here = all.entry(chat).or_default();
            for file in files {
                if !here.iter().any(|(path, _)| *path == file.0) {
                    here.push(file);
                }
            }
        }
        self.draw();
    }

    /// Takes the files of the chat shown, to send them.
    pub fn take(self: &Rc<Self>) -> Vec<File> {
        let files = self.chat.borrow().as_ref().and_then(|chat| self.files.borrow_mut().remove(chat)).unwrap_or_default();
        self.draw();
        files
    }

    fn remove(self: &Rc<Self>, path: &Path) {
        if let Some(chat) = self.chat.borrow().as_ref()
            && let Some(here) = self.files.borrow_mut().get_mut(chat)
        {
            here.retain(|(p, _)| p != path);
        }
        crate::drop::discard(path);
        self.draw();
    }

    fn draw(self: &Rc<Self>) {
        while let Some(chip) = self.row.first_child() {
            self.row.remove(&chip);
        }
        let files = self.chat.borrow().as_ref().and_then(|chat| self.files.borrow().get(chat).cloned()).unwrap_or_default();
        self.root.set_visible(!files.is_empty());
        for (path, kind) in &files {
            self.row.append(&self.chip(path, *kind));
        }
    }

    /// One file: its preview, name and size, and a button to leave it out.
    fn chip(self: &Rc<Self>, path: &Path, kind: AttachKind) -> gtk::Box {
        let chip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        chip.add_css_class("tray-file");
        let name = util::one_line(&path.file_name().unwrap_or_default().to_string_lossy());
        chip.set_tooltip_text(Some(&name));
        chip.append(&preview(path, kind));
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::builder().label(&name).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).max_width_chars(20).build();
        text.append(&title);
        if let Ok(m) = std::fs::metadata(path) {
            let size = gtk::Label::builder().label(glib::format_size(m.len())).xalign(0.0).build();
            size.add_css_class("caption");
            size.add_css_class("dim-label");
            text.append(&size);
        }
        chip.append(&text);
        let remove = gtk::Button::from_icon_name("window-close-symbolic");
        for c in ["flat", "circular"] {
            remove.add_css_class(c);
        }
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some(&fl!("tray-remove")));
        remove.connect_clicked(glib::clone!(
            #[weak(rename_to = tray)] self,
            #[strong(rename_to = path)] path.to_path_buf(),
            move |_| tray.remove(&path)
        ));
        chip.append(&remove);
        chip
    }
}

/// A picture as itself, anything else as an icon.
fn preview(path: &Path, kind: AttachKind) -> gtk::Widget {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let icon = match (kind, mime.type_().as_str()) {
        (AttachKind::Media, "image") => "image-x-generic-symbolic",
        (AttachKind::Media, _) => "video-x-generic-symbolic",
        (AttachKind::Audio, _) => "audio-x-generic-symbolic",
        _ => "text-x-generic-symbolic",
    };
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(24);
    image.set_size_request(PREVIEW, PREVIEW);
    if kind == AttachKind::Media && mime.type_() == "image" {
        glib::spawn_future_local(glib::clone!(
            #[weak] image,
            #[strong(rename_to = path)] path.to_path_buf(),
            async move {
                if let Ok(texture) = crate::image_view::decode_small(path).await {
                    image.set_paintable(Some(&texture));
                    image.set_pixel_size(PREVIEW);
                }
            }
        ));
    }
    image.upcast()
}
