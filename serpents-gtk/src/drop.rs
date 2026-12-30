//! Files dragged onto a chat, or pasted into its text box, to send them there: they
//! wait at the text box (see [`crate::tray`]) until the message is sent.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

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
            attach(&ui, &list);
            true
        }
    ));
    area.add_controller(target);
}

/// The files of a list wait to be sent; `false` if there are none among them.
fn attach(ui: &Rc<Ui>, list: &gdk::FileList) -> bool {
    let files = list.files();
    // From a web page, say: only an address.
    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).filter(|p| p.is_file()).collect();
    if paths.len() < files.len() {
        ui.toast(fl!("drop-only-files"));
    }
    let any = !paths.is_empty();
    if any {
        ui.chat.attach(paths.into_iter().map(|p| { let kind = kind_of(&p); (p, kind) }).collect());
    }
    any
}

// --------------------------------------------------------------- pasting

/// Where pasted pictures are until they are sent.
static PASTED: OnceLock<PathBuf> = OnceLock::new();

/// What the clipboard has that can be sent as a file. Text comes first where there is
/// a picture as well: a spreadsheet's cells are copied as both.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pasted {
    Files,
    Picture,
}

fn pasted(formats: &gdk::ContentFormats) -> Option<Pasted> {
    if formats.contains_type(gdk::FileList::static_type()) {
        return Some(Pasted::Files);
    }
    let picture = formats.contains_type(gdk::Texture::static_type()) && !formats.contains_type(glib::Type::STRING);
    picture.then_some(Pasted::Picture)
}

/// Pasting files or a picture into `view` (the text box) attaches them.
pub fn connect_paste(ui: &Rc<Ui>, view: &gtk::TextView) {
    let dir = ui.backend.config().data_dir.join("pasted");
    // Of the last time: not sent.
    let _ = std::fs::remove_dir_all(&dir);
    let _ = PASTED.set(dir);

    // Set while the text box is to paste as always.
    let as_text = Rc::new(Cell::new(false));
    view.connect_paste_clipboard(glib::clone!(
        #[weak] ui,
        #[strong] as_text,
        move |view| {
            let what = pasted(&view.clipboard().formats()).filter(|_| ui.chat.takes_files() && !as_text.get());
            let Some(what) = what else { return };
            view.stop_signal_emission_by_name("paste-clipboard");
            glib::spawn_future_local(glib::clone!(
                #[strong] view,
                #[strong] as_text,
                async move {
                    let done = match what {
                        Pasted::Files => paste_files(&ui, &view.clipboard()).await,
                        Pasted::Picture => paste_picture(&ui, &view.clipboard()).await,
                    };
                    // A link from a browser, say, is a list of files, too.
                    if !done {
                        as_text.set(true);
                        view.emit_paste_clipboard();
                        as_text.set(false);
                    }
                }
            ));
        }
    ));

    // The text box's menu offers to paste text only. It decides that when it opens:
    // right after that is told otherwise.
    let offer = glib::clone!(
        #[weak] view,
        move || {
            glib::idle_add_local_once(move || {
                if pasted(&view.clipboard().formats()).is_some() {
                    view.action_set_enabled("clipboard.paste", true);
                }
            });
        }
    );
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).propagation_phase(gtk::PropagationPhase::Capture).build();
    click.connect_pressed(glib::clone!(
        #[strong] offer,
        move |_, _, _, _| offer()
    ));
    view.add_controller(click);
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(move |_, key, _, state| {
        if key == gdk::Key::Menu || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK)) {
            offer();
        }
        glib::Propagation::Proceed
    });
    view.add_controller(keys);
}

async fn paste_files(ui: &Rc<Ui>, clipboard: &gdk::Clipboard) -> bool {
    let list = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
    match list.ok().and_then(|v| v.get::<gdk::FileList>().ok()) {
        // Only addresses, but also as text: then that is meant.
        Some(list) if list.files().iter().all(|f| f.path().is_none()) => false,
        Some(list) => {
            attach(ui, &list);
            true
        }
        None => false,
    }
}

/// A screenshot, or a picture from a web page: kept as a file until it is sent.
async fn paste_picture(ui: &Rc<Ui>, clipboard: &gdk::Clipboard) -> bool {
    let texture = match clipboard.read_texture_future().await {
        Ok(Some(t)) => t,
        Ok(None) => return false,
        Err(e) => {
            ui.fail(fl!("paste-failed"), e);
            return true;
        }
    };
    let Some(dir) = PASTED.get() else { return false };
    let now = glib::DateTime::now_local().ok().and_then(|t| t.format("%Y-%m-%d %H-%M-%S").ok()).unwrap_or_default();
    let name = |n: u32| if n == 1 { format!("{} {now}.png", fl!("pasted-picture")) } else { format!("{} {now} ({n}).png", fl!("pasted-picture")) };
    let path = (1..).map(|n| dir.join(name(n))).find(|p| !p.exists()).unwrap_or_default();
    let saved = gtk::gio::spawn_blocking(glib::clone!(
        #[strong] path,
        move || -> Result<(), String> {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            texture.save_to_png(&path).map_err(|e| e.to_string())
        }
    ))
    .await;
    match saved {
        Ok(Ok(())) => ui.chat.attach(vec![(path, AttachKind::Media)]),
        Ok(Err(e)) => ui.fail(fl!("paste-failed"), e),
        Err(_) => ui.fail(fl!("paste-failed"), "saving it crashed"),
    }
    true
}

/// A file was sent, or is not to be: nobody needs a pasted picture any more.
pub fn discard(path: &Path) {
    if PASTED.get().is_some_and(|dir| path.starts_with(dir)) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_pasted_as_a_file() {
        let of = |types: &[glib::Type]| pasted(&types.iter().fold(gdk::ContentFormatsBuilder::new(), |b, t| b.add_type(*t)).build());
        let (files, picture, text) = (gdk::FileList::static_type(), gdk::Texture::static_type(), glib::Type::STRING);
        assert_eq!(of(&[text]), None);
        // The file manager gives the paths as text, too.
        assert_eq!(of(&[files, text]), Some(Pasted::Files));
        assert_eq!(of(&[picture]), Some(Pasted::Picture));
        // Cells of a spreadsheet.
        assert_eq!(of(&[picture, text]), None);
    }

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
