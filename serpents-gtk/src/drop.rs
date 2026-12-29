//! Files dragged onto a chat, to send them there: they wait at the text box (see
//! [`crate::tray`]) until the message is sent.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use serpents_core::media::AttachKind;

use crate::i18n::fl;
use crate::Ui;

/// As what a dropped file is sent: pictures and videos to look at, audio to play,
/// anything else (also pictures that not every app can show) as a file.
fn kind_of(path: &Path) -> AttachKind {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    match (mime.type_().as_str(), mime.subtype().as_str()) {
        ("image", "jpeg" | "png" | "webp" | "gif") | ("video", _) => AttachKind::Media,
        ("audio", _) => AttachKind::Audio,
        _ => AttachKind::Document,
    }
}

/// Lets `area` (the open chat) take files. Over it, `hint` says so meanwhile.
pub fn connect(ui: &Rc<Ui>, area: &impl IsA<gtk::Widget>, hint: &gtk::Label) {
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    // Before the text box, which would take the files' addresses as text.
    target.set_propagation_phase(gtk::PropagationPhase::Capture);
    target.connect_enter(glib::clone!(
        #[weak] ui,
        #[weak] hint,
        #[upgrade_or] gdk::DragAction::empty(),
        move |_, _, _| {
            if !ui.chat.takes_files() {
                return gdk::DragAction::empty();
            }
            hint.set_visible(true);
            gdk::DragAction::COPY
        }
    ));
    target.connect_leave(glib::clone!(
        #[weak] hint,
        move |_| hint.set_visible(false)
    ));
    target.connect_drop(glib::clone!(
        #[weak] ui,
        #[weak] hint,
        #[upgrade_or] false,
        move |_, value, _, _| {
            hint.set_visible(false);
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            if !ui.chat.takes_files() {
                return false;
            }
            let files = list.files();
            // From a web page, say: only an address.
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).filter(|p| p.is_file()).collect();
            if paths.len() < files.len() {
                ui.toast(fl!("drop-only-files"));
            }
            if !paths.is_empty() {
                ui.chat.attach(paths.into_iter().map(|p| { let kind = kind_of(&p); (p, kind) }).collect());
            }
            true
        }
    ));
    area.add_controller(target);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_sent_as_what_they_are() {
        for (name, kind) in [
            ("a.JPG", AttachKind::Media),
            ("a.webp", AttachKind::Media),
            ("clip.mp4", AttachKind::Media),
            ("song.mp3", AttachKind::Audio),
            ("drawing.svg", AttachKind::Document),
            ("photo.heic", AttachKind::Document),
            ("letter.pdf", AttachKind::Document),
            ("Makefile", AttachKind::Document),
        ] {
            assert_eq!(kind_of(Path::new(name)), kind, "{name}");
        }
    }
}
