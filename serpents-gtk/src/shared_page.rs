//! All that was sent in a chat, by kind: photos and videos, audio, links and files. A page
//! of the info window.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serpents_core::{ChatMessage, Content, Shared};

use crate::i18n::fl;
use crate::{Ui, chat_info, util};

/// Read at once, and again whenever the end is reached.
const PAGE: u32 = 60;

pub fn page(ui: &Rc<Ui>, jid: &str) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    for (what, name, title, icon) in [
        (Shared::Media, "media", fl!("shared-media"), "image-x-generic-symbolic"),
        (Shared::Audio, "audio", fl!("shared-audio"), "audio-x-generic-symbolic"),
        (Shared::Links, "links", fl!("shared-links"), "insert-link-symbolic"),
        (Shared::Files, "files", fl!("shared-files"), "folder-documents-symbolic"),
    ] {
        stack.add_titled_with_icon(&tab(ui, jid, what), Some(name), &title, icon);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&stack));
    view.add_bottom_bar(&adw::ViewSwitcherBar::builder().stack(&stack).reveal(true).build());
    adw::NavigationPage::builder().title(fl!("shared-title")).tag("shared").child(&view).build()
}

/// One kind, read when it is first shown.
fn tab(ui: &Rc<Ui>, jid: &str, what: Shared) -> gtk::Widget {
    let list: gtk::Widget = if what == Shared::Media {
        chat_info::media_grid(ui, &[]).upcast()
    } else {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).build();
        list.add_css_class("boxed-list");
        list.upcast()
    };
    let clamp = adw::Clamp::builder().maximum_size(700).child(&list).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    let scroller = gtk::ScrolledWindow::builder().child(&clamp).hscrollbar_policy(gtk::PolicyType::Never).build();
    let nothing = adw::StatusPage::builder().title(match what {
        Shared::Media => fl!("no-shared-media"),
        Shared::Audio => fl!("no-shared-audio"),
        Shared::Links => fl!("no-shared-links"),
        Shared::Files => fl!("no-shared-files"),
    });
    let pages = gtk::Stack::new();
    pages.add_named(&scroller, Some("list"));
    pages.add_named(&nothing.build(), Some("nothing"));

    // How many are there, and whether more are on their way or there are none.
    let shown = Rc::new(Cell::new(0));
    let done = Rc::new(Cell::new(false));
    let more = glib::clone!(
        #[weak] ui,
        #[weak] list,
        #[weak] pages,
        #[to_owned] jid,
        move || {
            if done.replace(true) {
                return;
            }
            let store = ui.backend.shared_store();
            let skip = shown.get();
            glib::spawn_future_local(glib::clone!(
                #[strong] jid,
                #[strong] done,
                #[strong] shown,
                async move {
                    let Ok(Ok((some, all))) = gio::spawn_blocking(move || store.shared(&jid, what, skip, PAGE)).await else { return };
                    shown.set(skip + some.len() as u32);
                    done.set(shown.get() >= all || some.is_empty());
                    if all == 0 {
                        pages.set_visible_child_name("nothing");
                    }
                    for m in &some {
                        if let Some(grid) = list.downcast_ref::<gtk::FlowBox>() {
                            grid.append(&chat_info::thumbnail(&ui, m));
                        } else if let Some(list) = list.downcast_ref::<gtk::ListBox>() {
                            for row in rows(&ui, m, what) {
                                list.append(&row);
                            }
                        }
                    }
                }
            ));
        }
    );
    let more = Rc::new(more);
    pages.connect_map(glib::clone!(
        #[strong] more,
        #[strong(rename_to = first)] Cell::new(true).into_rc(),
        move |_| if first.replace(false) { more() }
    ));
    // Some way before the end.
    let near = move |a: &gtk::Adjustment| if a.upper() > a.page_size() && a.value() + 2.0 * a.page_size() > a.upper() { more() };
    scroller.vadjustment().connect_value_changed(near.clone());
    // A page that is not even full.
    scroller.vadjustment().connect_changed(near);
    pages.upcast()
}

trait IntoRc: Sized {
    fn into_rc(self) -> Rc<Self> {
        Rc::new(self)
    }
}

impl<T> IntoRc for Cell<T> {}

/// Who sent it, and when.
fn from(ui: &Rc<Ui>, m: &ChatMessage) -> String {
    format!("{} · {}", crate::chat_view::sender_label(ui, &m.key), util::format_day(m.timestamp))
}

fn rows(ui: &Rc<Ui>, m: &ChatMessage, what: Shared) -> Vec<gtk::Widget> {
    match (&m.content, what) {
        (Content::Text { text }, Shared::Links) => {
            util::links(text).into_iter().map(|(shown, uri)| link_row(ui, m, &shown, uri).upcast()).collect()
        }
        (Content::Document { file_name, size, .. }, Shared::Files) => vec![file_row(ui, m, file_name, *size).upcast()],
        (Content::Audio { .. }, Shared::Audio) => vec![audio_row(ui, m)],
        _ => vec![],
    }
}

fn row(ui: &Rc<Ui>, m: &ChatMessage, title: &str, subtitle: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title).as_str())
        .title_lines(2)
        .subtitle(glib::markup_escape_text(subtitle).as_str())
        .activatable(true)
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row.add_suffix(&go_there(ui, m));
    row
}

fn link_row(ui: &Rc<Ui>, m: &ChatMessage, shown: &str, uri: String) -> adw::ActionRow {
    let row = row(ui, m, shown, &from(ui, m), "insert-link-symbolic");
    row.connect_activated(glib::clone!(
        #[weak] ui,
        move |_| util::open_uri(&ui, &uri)
    ));
    row
}

fn file_row(ui: &Rc<Ui>, m: &ChatMessage, name: &str, size: u64) -> adw::ActionRow {
    let row = row(ui, m, name, &format!("{} · {}", glib::format_size(size), from(ui, m)), "text-x-generic-symbolic");
    row.connect_activated(glib::clone!(
        #[weak] ui,
        #[strong(rename_to = key)] m.key,
        move |row| {
            // Large files, or those only the phone has, take a while.
            row.set_sensitive(false);
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] key,
                #[weak] row,
                async move {
                    let file = ui.backend.download_media(&key).await;
                    row.set_sensitive(true);
                    match file {
                        Ok(path) => util::open_file(&ui, &path),
                        Err(e) => ui.error(&e),
                    }
                }
            ));
        }
    ));
    row
}

fn audio_row(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Widget {
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let label = gtk::Label::builder().label(from(ui, m)).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    head.append(&label);
    head.append(&go_there(ui, m));
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).margin_top(6).margin_bottom(8).margin_start(12).margin_end(6).build();
    all.append(&head);
    all.append(&crate::media_view::audio(ui, m));
    gtk::ListBoxRow::builder().child(&all).activatable(false).build().upcast()
}

/// A button to the message in its chat.
fn go_there(ui: &Rc<Ui>, m: &ChatMessage) -> gtk::Button {
    let button = gtk::Button::builder().icon_name("go-jump-symbolic").tooltip_text(fl!("show-in-chat")).valign(gtk::Align::Center).build();
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.connect_clicked(glib::clone!(
        #[weak] ui,
        #[strong(rename_to = key)] m.key,
        #[strong(rename_to = at)] m.timestamp,
        move |_| {
            ui.close_dialogs();
            ui.sidebar.switch_to_chats();
            ui.chat.open_at(&ui, &key.chat, &key.id, at);
        }
    ));
    button
}
