//! Contact and group info, one window for both (after WhatsApp Web's info
//! panel): picture, name, number or member count, calls, "about" or
//! description, the media sent in the chat, and then
//! - for a contact: groups in common, adding them to a group or starting a new
//!   one with them, block and delete;
//! - for a group: its permissions, invite link, members, editing and exit.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serpents_core::backend::Supported;
use serpents_core::{ChatKind, ChatMessage, Content, GroupAction};

use crate::{Ui, dialogs, util};
use crate::i18n::fl;

/// Thumbnails shown before "See all".
const MEDIA_PREVIEW: u32 = 8;

/// Whether there is something to show about a chat: about a group only if the
/// messenger tells.
pub fn has(ui: &crate::Ui, jid: &str) -> bool {
    ui.backend.groups().is_some() || ui.backend.store().kind_of(jid) != ChatKind::Group
}

/// The info of a group, or of a person wherever they appear (a message, a
/// member list): under the address their chat has, as groups may name people by
/// phone number or with a device.
pub fn show_of(ui: &Rc<Ui>, jid: &str) {
    show(ui, &ui.backend.store().person(jid));
}

pub fn show(ui: &Rc<Ui>, jid: &str) {
    if !has(ui, jid) {
        return;
    }
    match ui.backend.store().kind_of(jid) {
        ChatKind::Group => {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned] jid,
                async move { backend.groups().supported()?.group_info(&jid).await }
            ), |ui, info| {
                let subtitle = fl!("group-subtitle", count = info.participants.len());
                let (dialog, page) = frame(ui, &info.jid, &info.subject, &subtitle);
                about_group(&page, info.description.as_deref());
                media_group(ui, &dialog, &page, &info.jid);
                page.add(&crate::themes::background_group(ui, &info.jid));
                dialogs::add_group_sections(ui, &page, &info);
                present(ui, &dialog);
            });
        }
        _ => {
            let store = ui.backend.store();
            let name = if store.is_me(jid) { fl!("note-to-self") } else { store.display_name(jid) };
            let number = store.phone_number(jid).unwrap_or_default();
            let push = store.saved_name(jid).is_none().then(|| store.push_name(jid)).flatten();
            let subtitle = match push {
                Some(p) if !number.is_empty() && name == number => format!("~{p}"),
                _ if name != number => number.clone(),
                _ => String::new(),
            };
            let (dialog, page) = frame(ui, jid, &name, &subtitle);
            about_contact(ui, &page, jid);
            media_group(ui, &dialog, &page, jid);
            crate::safety::group(ui, &page, jid);
            common_groups(ui, &dialog, &page, jid, &name);
            // Settings of a chat: only once there is one.
            if store.chat(jid).ok().flatten().is_some() {
                page.add(&crate::themes::background_group(ui, jid));
            }
            contact_actions(ui, &dialog, &page, jid);
            present(ui, &dialog);
        }
    }
}

/// The window with its header: large picture, name, a subtitle and call buttons.
fn frame(ui: &Rc<Ui>, jid: &str, name: &str, subtitle: &str) -> (adw::Dialog, adw::PreferencesPage) {
    let page = adw::PreferencesPage::new();
    let head = gtk::Box::new(gtk::Orientation::Vertical, 6);
    head.set_halign(gtk::Align::Center);
    head.append(&crate::avatars::chat_picture_clickable(ui, jid, name, 112));
    let title = gtk::Label::new(Some(name));
    title.add_css_class("title-1");
    title.set_wrap(true);
    title.set_justify(gtk::Justification::Center);
    title.set_selectable(true);
    title.set_can_focus(false);
    head.append(&title);
    if !subtitle.is_empty() {
        let sub = gtk::Label::new(Some(subtitle));
        sub.add_css_class("dim-label");
        sub.set_selectable(true);
        sub.set_can_focus(false);
        head.append(&sub);
    }
    let calls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    calls.set_halign(gtk::Align::Center);
    calls.set_margin_top(12);
    // Reached from elsewhere (a group's members): to the chat with them.
    if ui.chat.current().as_deref() != Some(jid) {
        let content = adw::ButtonContent::builder().icon_name("chat-message-new-symbolic").label(fl!("contact-message")).build();
        let b = gtk::Button::builder().child(&content).build();
        b.add_css_class("pill");
        b.add_css_class("info-action");
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            #[to_owned] jid,
            move |_| {
                // This window and the ones it was opened from.
                let open = ui.window.dialogs();
                let open: Vec<_> = (0..open.n_items()).filter_map(|i| open.item(i).and_downcast::<adw::Dialog>()).collect();
                for d in open {
                    d.force_close();
                }
                ui.sidebar.switch_to_chats();
                ui.chat.open(&ui, &jid);
            }
        ));
        calls.append(&b);
    }
    for (icon, label, video) in [("call-start-symbolic", fl!("call-voice"), false), ("camera-video-symbolic", fl!("call-video"), true)] {
        if ui.backend.calls().is_none() || crate::util::is_me(ui, jid) {
            break;
        }
        let content = adw::ButtonContent::builder().icon_name(icon).label(&label).build();
        let b = gtk::Button::builder().child(&content).build();
        crate::util::tint(&b, if video { "pink" } else { "green" });
        b.add_css_class("pill");
        b.add_css_class("info-action");
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            #[to_owned] jid,
            move |_| if video { dialogs::start_video_call(&ui, &jid) } else { dialogs::start_call(&ui, &jid) }
        ));
        calls.append(&b);
    }
    head.append(&calls);
    let top = adw::PreferencesGroup::new();
    top.add(&head);
    page.add(&top);

    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    let dialog = adw::Dialog::builder()
        .title(if ui.backend.store().kind_of(jid) == ChatKind::Group { fl!("group-info") } else { fl!("contact-info") })
        .content_width(460)
        .content_height(720)
        .child(&view)
        .build();
    (dialog, page)
}

fn present(ui: &Rc<Ui>, dialog: &adw::Dialog) {
    dialog.present(Some(&ui.window));
    // The dialog itself takes the focus on opening, not a text field or the
    // call buttons; key presses then still reach it, so Escape closes it.
    dialog.set_focusable(true);
    glib::idle_add_local_once(glib::clone!(
        #[strong] dialog,
        move || {
            dialog.grab_focus();
        }
    ));
}

fn about_group(page: &adw::PreferencesPage, description: Option<&str>) {
    let Some(text) = description.map(str::trim).filter(|t| !t.is_empty()) else { return };
    let group = adw::PreferencesGroup::builder().title(fl!("description")).build();
    group.add(&wrapped_label(text));
    page.add(&group);
}

/// The person's "about" text (fetched; hidden if they do not share it).
fn about_contact(ui: &Rc<Ui>, page: &adw::PreferencesPage, jid: &str) {
    let group = adw::PreferencesGroup::builder().title(fl!("about")).visible(false).build();
    page.add(&group);
    let group = group.downgrade();
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] jid,
        async move {
            if let (Ok(Some(text)), Some(group)) = (async { backend.profile().supported()?.about(&jid).await }.await, group.upgrade()) {
                group.add(&wrapped_label(&text));
                group.set_visible(true);
            }
        }
    ));
}

fn wrapped_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    l.set_selectable(true);
    l.set_can_focus(false);
    l.add_css_class("info-about");
    l
}

// ------------------------------------------------------------------- media

/// "Media": the newest photos and videos of the chat, with "See all".
fn media_group(ui: &Rc<Ui>, dialog: &adw::Dialog, page: &adw::PreferencesPage, jid: &str) {
    let group = adw::PreferencesGroup::builder().title(fl!("media")).visible(false).build();
    page.add(&group);
    let store = ui.backend.shared_store();
    let (dialog, group) = (dialog.downgrade(), group.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            let Ok(Ok((media, total))) = gio::spawn_blocking(glib::clone!(
                #[strong] jid,
                move || store.media(&jid, MEDIA_PREVIEW)
            )).await else { return };
            let (Some(group), Some(dialog)) = (group.upgrade(), dialog.upgrade()) else { return };
            if total == 0 {
                return;
            }
            group.set_description(Some(&fl!("media-count", count = total)));
            if total > MEDIA_PREVIEW {
                let all = gtk::Button::with_label(&fl!("see-all"));
                all.add_css_class("flat");
                all.set_valign(gtk::Align::Center);
                all.connect_clicked(glib::clone!(
                    #[strong] ui,
                    #[strong] jid,
                    move |_| all_media(&ui, &jid)
                ));
                group.set_header_suffix(Some(&all));
            }
            group.add(&media_grid(&ui, &dialog, &media));
            group.set_visible(true);
        }
    ));
}

fn media_grid(ui: &Rc<Ui>, dialog: &adw::Dialog, media: &[ChatMessage]) -> gtk::FlowBox {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(4)
        .max_children_per_line(4)
        .column_spacing(6)
        .row_spacing(6)
        .homogeneous(true)
        .build();
    grid.add_css_class("media-grid");
    for m in media {
        grid.append(&thumbnail(ui, dialog, m));
    }
    grid
}

/// A square thumbnail; videos carry a play mark. Opens the photo viewer or plays.
fn thumbnail(ui: &Rc<Ui>, dialog: &adw::Dialog, m: &ChatMessage) -> gtk::Widget {
    let (bytes, video) = match &m.content {
        Content::Image { thumbnail, .. } => (thumbnail.as_slice(), false),
        Content::Video { thumbnail, .. } => (thumbnail.as_slice(), true),
        _ => (&[][..], false),
    };
    let frame = gtk::Overlay::new();
    frame.add_css_class("media-thumb");
    frame.set_overflow(gtk::Overflow::Hidden);
    // A tinted tile with an icon until (if ever) there is a picture.
    let placeholder = gtk::Image::from_icon_name(if video { "camera-video-symbolic" } else { "image-x-generic-symbolic" });
    placeholder.add_css_class("dim-label");
    placeholder.set_size_request(96, 96);
    frame.set_child(Some(&placeholder));
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    pic.set_can_shrink(true);
    pic.set_paintable(util::texture_from_bytes(bytes).as_ref());
    frame.add_overlay(&pic);
    if !video {
        crate::image_view::fill_picture(ui, m, &pic);
    } else if !crate::media_view::downloaded(m) {
        pic.add_css_class("blurred");
    }
    if video {
        let mark = gtk::Image::from_icon_name("media-playback-start-symbolic");
        mark.add_css_class("osd");
        mark.add_css_class("media-thumb-mark");
        mark.set_halign(gtk::Align::Center);
        mark.set_valign(gtk::Align::Center);
        frame.add_overlay(&mark);
    }
    frame.set_cursor_from_name(Some("pointer"));
    let click = gtk::GestureClick::new();
    let dialog = dialog.downgrade();
    click.connect_released(glib::clone!(
        #[strong] ui,
        #[strong] m,
        move |_, _, _, _| {
            // The viewer covers the main window: close the info window first.
            if let Some(d) = dialog.upgrade() {
                d.close();
            }
            if video {
                crate::media_view::open_video(&ui, &m);
            } else {
                crate::image_view::open(&ui, &m);
            }
        }
    ));
    frame.add_controller(click);
    frame.upcast()
}

/// Every photo and video of the chat, in a window of its own.
fn all_media(ui: &Rc<Ui>, jid: &str) {
    let store = ui.backend.shared_store();
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            let Ok(Ok((media, total))) = gio::spawn_blocking(glib::clone!(
                #[strong] jid,
                move || store.media(&jid, 2000)
            )).await else { return };
            let view = adw::ToolbarView::new();
            view.add_top_bar(&adw::HeaderBar::new());
            let dialog = adw::Dialog::builder()
                .title(fl!("media-title", count = total))
                .content_width(520)
                .content_height(640)
                .child(&view)
                .build();
            let grid = media_grid(&ui, &dialog, &media);
            grid.set_margin_start(12);
            grid.set_margin_end(12);
            grid.set_margin_top(12);
            grid.set_margin_bottom(12);
            view.set_content(Some(&gtk::ScrolledWindow::builder().child(&grid).hscrollbar_policy(gtk::PolicyType::Never).build()));
            dialog.present(Some(&ui.window));
        }
    ));
}

// ----------------------------------------------------------------- contact

/// "N groups in common", plus adding the person to a group or starting one.
fn common_groups(ui: &Rc<Ui>, dialog: &adw::Dialog, page: &adw::PreferencesPage, jid: &str, name: &str) {
    if ui.backend.groups().is_none() {
        return;
    }
    let group = adw::PreferencesGroup::builder().title(fl!("groups-in-common")).build();
    let add = adw::ButtonRow::builder().title(fl!("add-to-group")).start_icon_name("list-add-symbolic").build();
    let create = adw::ButtonRow::builder()
        .title(fl!("new-group-with", name = name))
        .start_icon_name("system-users-symbolic")
        .build();
    let change = ui.backend.groups().is_some_and(|g| g.can_change_groups());
    add.set_visible(change);
    create.set_visible(change);
    group.add(&add);
    group.add(&create);
    page.add(&group);

    add.connect_activated(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        move |_| add_to_group(&ui, &jid)
    ));
    let d = dialog.downgrade();
    create.connect_activated(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        #[to_owned] name,
        move |_| new_group_with(&ui, &jid, &name, d.upgrade())
    ));

    let store = ui.backend.shared_store();
    let (dialog, group) = (dialog.downgrade(), group.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            let Ok(groups) = gio::spawn_blocking(glib::clone!(
                #[strong] store,
                move || {
                    store.groups_in_common(&jid)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|c| {
                            let n = store.group_member_count(&c.jid);
                            (c, n)
                        })
                        .collect::<Vec<_>>()
                }
            ))
            .await
            else {
                return;
            };
            let Some(group) = group.upgrade() else { return };
            group.set_title(&fl!("groups-in-common-count", count = groups.len()));
            for (c, members) in groups {
                let name = crate::sidebar::display_name(&ui, &c);
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&name).as_str())
                    .subtitle(if members > 0 { fl!("member-count", count = members) } else { String::new() })
                    .activatable(true)
                    .build();
                row.add_prefix(&crate::avatars::avatar(&ui, &c.jid, &name, 36));
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                row.connect_activated(glib::clone!(
                    #[strong] ui,
                    #[strong(rename_to = g)] c.jid,
                    #[strong] dialog,
                    move |_| {
                        if let Some(dialog) = dialog.upgrade() {
                            dialog.close();
                        }
                        ui.chat.open(&ui, &g);
                    }
                ));
                group.add(&row);
            }
        }
    ));
}

/// Picks one of our groups and adds the person to it.
fn add_to_group(ui: &Rc<Ui>, jid: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            // Not the groups they are already in, nor those we have left.
            let store = ui.backend.store();
            let theirs = store.member_of(&jid).unwrap_or_default();
            let known = store.groups_with_members().unwrap_or_default();
            let own = ui.own_jid.borrow().clone().unwrap_or_default();
            let ours = store.member_of(&own).unwrap_or_default();
            let mut groups: Vec<_> = store
                .chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.kind == ChatKind::Group && !theirs.contains(&c.jid) && (ours.contains(&c.jid) || !known.contains(&c.jid)))
                .map(|c| (crate::sidebar::display_name(&ui, &c), c))
                .collect();
            groups.sort_by_key(|(n, _)| n.to_lowercase());
            let dialog = adw::AlertDialog::new(Some("Add to group"), Some(&format!("Add {} to:", ui.backend.store().display_name(&jid))));
            dialog.add_response("cancel", &fl!("cancel"));
            dialog.add_response("add", &fl!("add"));
            dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
            dialog.set_response_enabled("add", false);
            let list = gtk::ListBox::new();
            list.add_css_class("boxed-list");
            let mut leader: Option<gtk::CheckButton> = None;
            let mut checks = Vec::new();
            for (name, c) in &groups {
                let check = gtk::CheckButton::new();
                match &leader {
                    Some(l) => check.set_group(Some(l)),
                    None => leader = Some(check.clone()),
                }
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(name).as_str()).activatable_widget(&check).build();
                row.add_prefix(&check);
                check.connect_toggled(glib::clone!(
                    #[strong] dialog,
                    move |_| dialog.set_response_enabled("add", true)
                ));
                list.append(&row);
                checks.push((c.jid.clone(), check));
            }
            if groups.is_empty() {
                dialog.set_body(&fl!("no-group-to-add-to"));
            } else {
                dialog.set_extra_child(Some(&gtk::ScrolledWindow::builder().min_content_height(320).child(&list).build()));
            }
            if dialog.choose_future(Some(&ui.window)).await != "add" {
                return;
            }
            if let Some((group, _)) = checks.iter().find(|(_, c)| c.is_active()) {
                dialogs::group_action(&ui, group, GroupAction::Add(vec![jid.clone()]), fl!("added-to-group"));
            }
        }
    ));
}

/// Creates a group with the person and opens it.
fn new_group_with(ui: &Rc<Ui>, jid: &str, name: &str, info: Option<adw::Dialog>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        #[to_owned] name,
        async move {
            let Some(v) = dialogs::form(&ui, &fl!("new-group-with", name = name.clone()), "", &fl!("create"), &[(&fl!("group-name"), "")]).await else { return };
            let subject = v[0].trim().to_string();
            if subject.is_empty() {
                return;
            }
            if let Some(d) = info {
                d.close();
            }
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.groups().supported()?.create_group(&subject, vec![jid]).await }
            ), |ui, group| {
                ui.sidebar.reload(ui);
                ui.chat.open(ui, &group);
            });
        }
    ));
}

/// Block or unblock, and delete the chat.
fn contact_actions(ui: &Rc<Ui>, dialog: &adw::Dialog, page: &adw::PreferencesPage, jid: &str) {
    let group = adw::PreferencesGroup::new();
    let block = adw::ButtonRow::builder().title(fl!("block")).start_icon_name("action-unavailable-symbolic").build();
    block.add_css_class("destructive-action");
    let delete = adw::ButtonRow::builder().title(fl!("delete-chat")).start_icon_name("user-trash-symbolic").build();
    delete.add_css_class("destructive-action");
    delete.set_visible(ui.backend.store().chat(jid).ok().flatten().is_some());
    group.add(&block);
    group.add(&delete);
    page.add(&group);

    // Whether they are blocked is only known after asking the server.
    let blocked = Rc::new(std::cell::Cell::new(false));
    let b = block.downgrade();
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] jid,
        #[strong] blocked,
        async move {
            if let (Ok(true), Some(b)) = (backend.is_blocked(&jid).await, b.upgrade()) {
                blocked.set(true);
                b.set_title(&fl!("unblock"));
            }
        }
    ));
    block.connect_activated(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        move |row| {
            let unblock = blocked.get();
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] jid,
                #[strong] row,
                #[strong] blocked,
                async move {
                    let name = ui.backend.store().display_name(&jid);
                    if !unblock
                        && !dialogs::confirm(&ui, &fl!("block-confirm", name = name.clone()), &fl!("block-confirm-body"), &fl!("block")).await
                    {
                        return;
                    }
                    ui.spawn(glib::clone!(
                        #[strong(rename_to = backend)] ui.backend,
                        async move { backend.set_blocked(&jid, !unblock).await }
                    ), move |ui, _| {
                        blocked.set(!unblock);
                        row.set_title(&if unblock { fl!("block") } else { fl!("unblock") });
                        ui.toast(if unblock { fl!("unblocked") } else { fl!("blocked") });
                    });
                }
            ));
        }
    ));
    let d = dialog.downgrade();
    delete.connect_activated(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
            dialogs::confirm_delete_chat(&ui, &jid);
        }
    ));
}
