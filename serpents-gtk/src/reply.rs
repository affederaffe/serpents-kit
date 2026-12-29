//! A small window to answer a message from its notification, without the app
//! coming to the front. (GNOME's notifications have no text field.)

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::composer::Composer;
use crate::i18n::fl;
use crate::{Ui, util};

/// How many of the unread messages it shows.
const LINES: usize = 4;

/// Whether one can write there: not in a locked chat, whose notification does
/// not say who it is with, nor before a stranger is accepted.
pub fn possible(chat: &serpents_core::ChatSummary) -> bool {
    !chat.locked && !chat.request && matches!(chat.kind, serpents_core::ChatKind::Direct | serpents_core::ChatKind::Group)
}

pub fn open(ui: &Rc<Ui>, jid: &str) {
    let Ok(Some(chat)) = ui.backend.store().chat(jid) else { return };
    // Meanwhile it may have become one that cannot be answered like this.
    if !possible(&chat) {
        ui.window.present();
        return ui.chat.open(ui, jid);
    }
    let name = crate::sidebar::display_name(ui, &chat);
    let title = gtk::Label::builder().label(&name).ellipsize(gtk::pango::EllipsizeMode::End).build();
    title.add_css_class("heading");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_start(&crate::avatars::chat_picture(ui, jid, &name, 24));

    let messages = gtk::Label::builder().label(unread(ui, &chat)).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    messages.add_css_class("dim-label");
    let scroller = gtk::ScrolledWindow::builder()
        .child(&messages)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(160)
        .build();
    let entry = Composer::new(&fl!("type-a-message"));
    let send = gtk::Button::from_icon_name(&crate::icon("send"));
    send.set_tooltip_text(Some(&fl!("send")));
    send.set_valign(gtk::Align::End);
    for c in ["suggested-action", "circular"] {
        send.add_css_class(c);
    }
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&entry.root);
    line.append(&send);
    let error = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    error.add_css_class("error");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    for (set, space) in [(gtk::Box::set_margin_start as fn(&gtk::Box, i32), 12), (gtk::Box::set_margin_end, 12), (gtk::Box::set_margin_bottom, 12)] {
        set(&content, space);
    }
    for w in [scroller.upcast_ref::<gtk::Widget>(), line.upcast_ref(), error.upcast_ref()] {
        content.append(w);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));
    // Not one of the app's windows, or the app would take it for its own.
    let window = adw::Window::builder().title(fl!("reply-to", name = name)).default_width(420).resizable(false).content(&view).build();

    let submit = {
        let (weak_ui, window, jid, entry, send) = (Rc::downgrade(ui), window.downgrade(), jid.to_string(), entry.clone(), send.clone());
        move || {
            let (Some(ui), text) = (weak_ui.upgrade(), entry.text()) else { return };
            if text.trim().is_empty() || !send.is_sensitive() {
                return;
            }
            send.set_sensitive(false);
            glib::spawn_future_local(glib::clone!(
                #[strong] window,
                #[strong] jid,
                #[strong] send,
                #[strong] error,
                async move {
                    match ui.backend.send_text(&jid, &text, None).await {
                        Ok(_) => {
                            // Who answers has read it.
                            let _ = ui.backend.mark_read(&jid).await;
                            if let Some(w) = window.upgrade() {
                                w.close();
                            }
                        }
                        Err(e) => {
                            log::warn!("reply: {}", e.detail());
                            error.set_label(&e.message());
                            error.set_visible(true);
                            send.set_sensitive(true);
                        }
                    }
                }
            ));
        }
    };
    let submit = Rc::new(submit);
    entry.connect_send(glib::clone!(
        #[strong] submit,
        move || submit()
    ));
    send.connect_clicked(move |_| submit());
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak] window,
        #[upgrade_or] glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    window.add_controller(keys);
    window.present();
    entry.grab_focus();
}

/// The latest unread messages, or the last one if all are read by now.
fn unread(ui: &Ui, chat: &serpents_core::ChatSummary) -> String {
    let store = ui.backend.store();
    let count = (chat.unread as usize).clamp(1, LINES) as u32;
    let messages = store.messages(&chat.jid, count, None).unwrap_or_default();
    messages.iter().map(|m| crate::notify::line(ui, m)).map(|l| util::one_line(&l)).collect::<Vec<_>>().join("\n")
}
