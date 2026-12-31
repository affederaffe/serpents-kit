//! Settings, the same pages in every app: general, privacy (what the app sends, kept
//! here, and what the account shows, kept by the service), appearance, transcription,
//! and the profile. What a backend cannot do is left out.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serpents_core::backend::Supported;
use serpents_core::{Config, PrivacyCategory, PrivacyConfig, privacy_value_label};

use crate::Ui;
use crate::field_row::FieldRow;
use crate::i18n::fl;

thread_local! {
    /// The open settings' "Your name" field.
    static NAME_ROW: RefCell<std::rc::Weak<FieldRow>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// Our profile name changed (on the phone, or set here): kept, and shown in
/// the open settings unless the field is being edited.
pub fn own_name_changed(ui: &Ui, name: &str) {
    ui.own_name.replace(name.to_string());
    if let Some(row) = NAME_ROW.with_borrow(std::rc::Weak::upgrade) {
        row.settle(name);
    }
}

pub fn show(ui: &Rc<Ui>) {
    show_page(ui, "general");
}

/// The settings, on the page named `page`.
pub fn show_page(ui: &Rc<Ui>, page: &str) {
    let dialog = adw::PreferencesDialog::new();
    let config = Rc::new(RefCell::new(Config::default_for_user()));
    let mut pages = vec![general_page(ui, &config), privacy_page(ui, &config), crate::themes::settings_page(ui, &dialog)];
    #[cfg(feature = "transcription")]
    pages.push(crate::transcribe::settings_page(ui));
    let mut picture = None;
    if ui.backend.profile().is_some() {
        let (page, own) = profile_page(ui);
        pages.push(page);
        picture = Some(own);
    }
    for page in &pages {
        dialog.add(page);
    }
    // The tabs are at the bottom, with their names below the icons, in every app: libadwaita
    // puts them there where the window has less than 110 pt (147 px) for each.
    dialog.set_content_width((146 * pages.len() as i32).min(640));
    // The first field of the profile would get the focus, with all of its text selected: the
    // picture has it instead. (With none at all, Escape would not close the settings.)
    dialog.connect_visible_page_name_notify(move |dialog| {
        if let Some(picture) = picture.clone().filter(|_| dialog.visible_page_name().as_deref() == Some("profile")) {
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, glib::clone!(
                #[weak] picture,
                #[upgrade_or] glib::ControlFlow::Break,
                move || {
                    picture.grab_focus();
                    glib::ControlFlow::Break
                }
            ));
        }
    });
    dialog.set_visible_page_name(page);
    dialog.present(Some(&ui.window));
}

/// A switch for one of the app's own settings, saved at once. `changed` is told of the
/// new settings.
fn switch(
    ui: &Rc<Ui>,
    config: &Rc<RefCell<Config>>,
    (title, subtitle): (String, String),
    get: impl Fn(&PrivacyConfig) -> bool,
    set: impl Fn(&mut PrivacyConfig, bool) + 'static,
    changed: impl Fn(&Rc<Ui>, &PrivacyConfig) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(get(&config.borrow().privacy)).build();
    row.connect_active_notify(glib::clone!(
        #[strong] config,
        #[strong] ui,
        move |r| {
            let mut c = config.borrow_mut();
            set(&mut c.privacy, r.is_active());
            changed(&ui, &c.privacy);
            ui.backend.privacy_changed(&c.privacy);
            if let Err(e) = c.save_privacy() {
                ui.fail(fl!("could-not-save"), e);
            }
        }
    ));
    row
}

fn general_page(ui: &Rc<Ui>, config: &Rc<RefCell<Config>>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(fl!("general")).icon_name("preferences-system-symbolic").name("general").build();
    let notifications = adw::PreferencesGroup::builder().title(fl!("notifications")).build();
    let configure = |ui: &Rc<Ui>, p: &PrivacyConfig| ui.notifier.configure(p);
    let text = (fl!("show-notifications"), fl!("show-notifications-subtitle"));
    notifications.add(&switch(ui, config, text, |p| p.notifications, |p, v| p.notifications = v, configure));
    let text = (fl!("show-message-text"), fl!("show-message-text-subtitle"));
    notifications.add(&switch(ui, config, text, |p| p.notification_text, |p, v| p.notification_text = v, configure));
    page.add(&notifications);

    let app = adw::PreferencesGroup::new();
    let text = (fl!("run-in-background"), fl!("run-in-background-subtitle"));
    app.add(&switch(ui, config, text, |p| p.background, |p, v| p.background = v, |ui, p| {
        if p.background && !ui.background.get() {
            glib::spawn_future_local(ask_for_background(ui.clone()));
        }
        ui.background.set(p.background);
    }));
    let text = (fl!("desktop-search"), fl!("desktop-search-subtitle"));
    app.add(&switch(ui, config, text, |p| p.desktop_search, |p, v| p.desktop_search = v, |_, _| {}));
    let drafts = adw::SwitchRow::builder().title(fl!("drafts-first")).subtitle(fl!("drafts-first-subtitle")).active(ui.sidebar.drafts_first()).build();
    drafts.connect_active_notify(glib::clone!(
        #[strong] ui,
        move |r| ui.sidebar.set_drafts_first(&ui, r.is_active())
    ));
    app.add(&drafts);
    page.add(&app);
    page
}

fn privacy_page(ui: &Rc<Ui>, config: &Rc<RefCell<Config>>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(fl!("privacy")).icon_name("security-high-symbolic").name("privacy").build();
    page.add(&sent_group(ui, config));
    if ui.backend.privacy().is_some() {
        page.add(&account_group(ui));
        page.add(&timer_group(ui));
    }
    page.add(&blocked_group(ui));
    page
}

/// What the app tells others, or its service, by itself.
fn sent_group(ui: &Rc<Ui>, config: &Rc<RefCell<Config>>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(fl!("what-app-sends", app = crate::app_name()))
        .description(fl!("what-app-sends-description"))
        .build();
    if ui.backend.has_presence() {
        let text = (fl!("show-online"), fl!("show-online-subtitle", app = crate::app_name()));
        group.add(&switch(ui, config, text, |p| p.announce_online, |p, v| p.announce_online = v, |_, _| {}));
    }
    let text = (fl!("send-read-receipts"), fl!("send-read-receipts-subtitle"));
    group.add(&switch(ui, config, text, |p| p.send_read_receipts, |p, v| p.send_read_receipts = v, |_, _| {}));
    let text = (fl!("send-typing"), fl!("send-typing-subtitle"));
    group.add(&switch(ui, config, text, |p| p.send_typing, |p, v| p.send_typing = v, |_, _| {}));
    for crate::Switch { key, default, title, subtitle } in (crate::app().switches)() {
        let set = move |p: &mut PrivacyConfig, v| {
            p.extra.insert(key.into(), v);
        };
        group.add(&switch(ui, config, (title, subtitle), move |p| p.extra(key, default), set, |_, _| {}));
    }
    group
}

/// What the service lets others see, on all devices.
fn account_group(ui: &Rc<Ui>) -> adw::PreferencesGroup {
    let who = adw::PreferencesGroup::builder()
        .title(fl!("who-can-see-my-info"))
        .description(fl!("who-can-see-my-info-description", service = crate::service_name()))
        .build();
    let mut rows = Vec::new();
    for cat in PrivacyCategory::ALL {
        let labels: Vec<String> = cat.values().iter().map(|v| privacy_value_label(v)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder().title(cat.label()).model(&gtk::StringList::new(&labels)).sensitive(false).build();
        who.add(&row);
        rows.push((cat, row));
    }
    let rows = Rc::new(rows);
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.privacy().supported()?.privacy_settings().await }
    ), glib::clone!(
        #[strong] rows,
        move |ui, settings| {
            for (cat, row) in rows.iter() {
                if let Some((_, value)) = settings.iter().find(|(c, _)| c == cat)
                    && let Some(i) = cat.values().iter().position(|v| v == value) {
                        row.set_selected(i as u32);
                    }
                row.set_sensitive(true);
                let cat = *cat;
                row.connect_selected_notify(glib::clone!(
                    #[strong] ui,
                    move |r| {
                        let value = cat.values()[r.selected() as usize];
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            async move { backend.privacy().supported()?.set_privacy(cat, value).await }
                        ), |ui, _| ui.toast(fl!("privacy-setting-saved")));
                    }
                ));
            }
        }
    ));
    who
}

/// After which time messages in new chats disappear.
fn timer_group(ui: &Rc<Ui>) -> adw::PreferencesGroup {
    let disappearing = adw::PreferencesGroup::builder().title(fl!("disappearing-messages")).build();
    let timers = [(fl!("timer-off"), 0u32), (fl!("timer-24-hours"), 86_400), (fl!("timer-7-days"), 604_800), (fl!("timer-90-days"), 7_776_000)];
    let timer_row = adw::ComboRow::builder()
        .title(fl!("default-message-timer"))
        .subtitle(fl!("default-message-timer-subtitle"))
        .model(&gtk::StringList::new(&timers.iter().map(|t| t.0.as_str()).collect::<Vec<_>>()))
        .build();
    timer_row.connect_selected_notify(glib::clone!(
        #[strong] ui,
        move |r| {
            let secs = timers[r.selected() as usize].1;
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.privacy().supported()?.set_default_disappearing(secs).await }
            ), |ui, _| ui.toast(fl!("default-timer-saved")));
        }
    ));
    disappearing.add(&timer_row);
    disappearing
}

/// The people blocked, to let them write again.
fn blocked_group(ui: &Rc<Ui>) -> adw::PreferencesGroup {
    let blocked = adw::PreferencesGroup::builder().title(fl!("blocked-contacts")).build();
    let expander = adw::ExpanderRow::builder().title(fl!("blocked-contacts")).subtitle(fl!("loading")).build();
    blocked.add(&expander);
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.blocklist().await }
    ), glib::clone!(
        #[strong] expander,
        move |ui, list| {
            expander.set_subtitle(&format!("{}", list.len()));
            for jid in list {
                let store = ui.backend.store();
                let name = store.display_name(&jid);
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name).as_str()).build();
                if let Some(number) = store.phone_number(&jid).filter(|n| *n != name) {
                    row.set_subtitle(&number);
                }
                let unblock = gtk::Button::with_label(&fl!("unblock"));
                unblock.set_valign(gtk::Align::Center);
                unblock.connect_clicked(glib::clone!(
                    #[strong] ui,
                    #[strong] jid,
                    move |b| {
                        b.set_sensitive(false);
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            #[strong] jid,
                            async move { backend.chat_action(&jid, serpents_core::ChatAction::Block(false)).await }
                        ), |ui, _| ui.toast(fl!("unblocked")));
                    }
                ));
                row.add_suffix(&unblock);
                expander.add_row(&row);
            }
        }
    ));
    blocked
}

/// The page, and the picture on it.
fn profile_page(ui: &Rc<Ui>) -> (adw::PreferencesPage, adw::Avatar) {
    let page = adw::PreferencesPage::builder().title(fl!("profile")).icon_name("avatar-default-symbolic").name("profile").build();
    // The current picture; a click shows it in full.
    let own = ui.own_jid.borrow().clone().map(|own| ui.backend.store().person(&own));
    let avatar = match &own {
        Some(own) => crate::avatars::avatar_clickable(ui, own, &ui.backend.store().display_name(own), 128),
        // Not connected yet.
        None => adw::Avatar::new(128, Some(&ui.own_name.borrow()), true),
    };
    avatar.set_halign(gtk::Align::Center);
    avatar.set_focusable(true);
    let head = adw::PreferencesGroup::new();
    head.add(&avatar);
    page.add(&head);
    let group = adw::PreferencesGroup::builder().title(fl!("profile")).build();
    let (two_names, mood_there) = ui.backend.profile().map_or((false, false), |p| (p.has_family_name(), p.has_mood()));
    // Both parts of the name are saved together: each has to know what the other says.
    let parts: Rc<RefCell<Vec<Rc<FieldRow>>>> = Rc::default();
    let set_name = glib::clone!(
        #[strong] ui,
        #[weak] parts,
        move |_: &Rc<FieldRow>, _: String| {
            let rows = parts.borrow().clone();
            let texts: Vec<String> = rows.iter().map(|r| r.root.text().into()).collect();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] texts,
                async move { backend.profile().supported()?.set_name(&texts[0], &texts[1]).await }
            ), move |ui, _| {
                rows.iter().zip(&texts).for_each(|(row, text)| row.settle(text));
                ui.toast(fl!("name-updated"));
            });
        }
    );
    let name = FieldRow::new(&if two_names { fl!("first-name") } else { fl!("your-name") }, set_name.clone());
    if !two_names {
        name.settle(&ui.own_name.borrow());
        NAME_ROW.set(Rc::downgrade(&name));
    }
    let family = FieldRow::new(&fl!("family-name"), set_name);
    family.root.set_visible(two_names);
    parts.replace(vec![name.clone(), family.clone()]);
    let about = FieldRow::new(&fl!("about"), glib::clone!(
        #[strong] ui,
        move |row, text| {
            let row = row.clone();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] text,
                async move { backend.profile().supported()?.set_about(&text).await }
            ), move |ui, _| {
                row.settle(&text);
                ui.toast(fl!("about-updated"));
            });
        }
    ));
    let mood = FieldRow::new(&fl!("current-mood"), glib::clone!(
        #[strong] ui,
        move |row, text| {
            let row = row.clone();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] text,
                async move { backend.profile().supported()?.set_mood(&text, None, Some(24)).await }
            ), move |ui, _| {
                row.settle(&text);
                ui.toast(fl!("mood-set"));
            });
        }
    ));
    mood.root.set_visible(mood_there);
    let picture = adw::ButtonRow::builder().title(fl!("change-profile-picture")).start_icon_name("camera-photo-symbolic").build();
    for r in [&name, &family, &about, &mood] {
        group.add(&r.root);
    }
    group.add(&picture);
    // The rows live as long as their page.
    let rows = [name.clone(), family.clone(), about.clone(), mood];
    page.connect_destroy(move |_| {
        let _ = (&rows, &parts);
    });
    page.add(&group);
    if ui.backend.usernames().is_some_and(|u| u.can_have_one()) {
        page.add(&username_group(ui));
    }

    // As it is with the service now. Until then nothing can be changed: with a name that
    // is not known yet, half of it would be lost.
    for r in [&name, &family, &about] {
        r.root.set_sensitive(false);
    }
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.profile().supported()?.own_profile().await }
    ), glib::clone!(
        #[weak] name,
        #[weak] family,
        #[weak] about,
        move |_, own| {
            if two_names {
                name.settle(&own.name);
                family.settle(&own.family_name);
            }
            about.settle(&own.about);
            for r in [&name, &family, &about] {
                r.root.set_sensitive(true);
            }
        }
    ));

    picture.connect_activated(glib::clone!(
        #[strong] ui,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                async move {
                    let filter = gtk::FileFilter::new();
                    filter.add_mime_type("image/*");
                    let dialog = gtk::FileDialog::builder().default_filter(&filter).build();
                    let Ok(file) = dialog.open_future(Some(&ui.window)).await else { return };
                    let Some(path) = file.path() else { return };
                    ui.spawn(glib::clone!(
                        #[strong(rename_to = backend)] ui.backend,
                        async move { backend.profile().supported()?.set_profile_picture(path).await }
                    ), |ui, _| ui.toast(fl!("profile-picture-updated")));
                }
            ));
        }
    ));
    (page, avatar)
}

/// The name by which one can be found without a phone number, with its link: as a code to
/// scan, and to copy.
fn username_group(ui: &Rc<Ui>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(fl!("username")).description(fl!("username-description")).build();
    // The fields and what shows a new name need each other.
    type Show = dyn Fn(Option<serpents_core::OwnUsername>);
    let show_later: Rc<std::cell::OnceCell<std::rc::Weak<Show>>> = Rc::default();
    let fields = crate::username_row::UsernameRow::new(ui, glib::clone!(
        #[weak] ui,
        #[strong] show_later,
        move |wanted| {
            let Some(show) = show_later.get().and_then(std::rc::Weak::upgrade) else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned] wanted,
                async move { backend.usernames().supported()?.set_username(&wanted).await }
            ), move |ui, own| {
                ui.toast(fl!("username-updated", name = own.name.as_str()));
                show(Some(own));
            });
        }
    ));
    group.add(&fields.root);
    let code = crate::qr_code::QrCode::new();
    code.set_margin_top(12);
    code.set_margin_bottom(12);
    code.set_halign(gtk::Align::Center);
    let code_row = adw::PreferencesRow::builder().child(&code).activatable(false).title(fl!("username-code")).build();
    let link = adw::ActionRow::builder().title(fl!("username-link")).subtitle_selectable(true).build();
    let button = |icon: &str, tooltip: String| {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).valign(gtk::Align::Center).build();
        b.add_css_class("flat");
        b
    };
    let copy = button("edit-copy-symbolic", fl!("copy"));
    let renew = button("view-refresh-symbolic", fl!("username-new-link"));
    link.add_suffix(&copy);
    link.add_suffix(&renew);
    let remove = adw::ButtonRow::builder().title(fl!("username-remove")).start_icon_name("user-trash-symbolic").build();
    remove.add_css_class("destructive-action");
    for r in [code_row.upcast_ref::<gtk::Widget>(), link.upcast_ref(), remove.upcast_ref()] {
        r.set_visible(false);
        group.add(r);
    }

    let show: Rc<Show> = Rc::new(glib::clone!(
        #[weak] ui,
        #[strong] fields,
        #[weak] code,
        #[weak] code_row,
        #[weak] link,
        #[weak] copy,
        #[weak] remove,
        move |own: Option<serpents_core::OwnUsername>| {
            fields.show(&ui, own.as_ref().map(|o| o.name.as_str()).unwrap_or_default());
            remove.set_visible(own.is_some());
            // Without a link, there can still be a new one.
            link.set_visible(own.is_some());
            let address = own.and_then(|o| o.link);
            code.set_code(address.as_deref());
            code_row.set_visible(address.is_some());
            copy.set_visible(address.is_some());
            link.set_subtitle(&glib::markup_escape_text(address.as_deref().unwrap_or_default()));
        }
    ));
    let _ = show_later.set(Rc::downgrade(&show));
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.usernames().supported()?.own_username().await }
    ), glib::clone!(
        #[strong] show,
        move |_, own| show(own)
    ));
    copy.connect_clicked(glib::clone!(
        #[strong] ui,
        #[weak] link,
        move |b| {
            // As it is, without the markup of the row.
            if let Ok((_, text, _)) = gtk::pango::parse_markup(&link.subtitle().unwrap_or_default(), '\0') {
                b.clipboard().set_text(&text);
                ui.toast(fl!("copied"));
            }
        }
    ));
    // Both end links that others have.
    renew.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] show,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] show,
                async move {
                    if crate::dialogs::confirm(&ui, &fl!("username-new-link"), &fl!("username-new-link-body"), &fl!("username-new-link-confirm")).await {
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            async move { backend.usernames().supported()?.renew_username_link().await }
                        ), move |_, own| show(Some(own)));
                    }
                }
            ));
        }
    ));
    remove.connect_activated(glib::clone!(
        #[strong] ui,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] show,
                async move {
                    if crate::dialogs::confirm(&ui, &fl!("username-remove"), &fl!("username-remove-body"), &fl!("username-remove-confirm")).await {
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            async move { backend.usernames().supported()?.remove_username().await }
                        ), move |_, _| show(None));
                    }
                }
            ));
        }
    ));
    group
}

/// In a sandbox, the desktop ends apps without a window unless the user allowed
/// it; others may go on as they like.
async fn ask_for_background(ui: Rc<Ui>) {
    if !ashpd::is_sandboxed() {
        return;
    }
    let reason = fl!("run-in-background-subtitle");
    let answer = async { ashpd::desktop::background::Background::request().reason(reason.as_str()).send().await?.response() };
    match answer.await {
        Ok(a) if a.run_in_background() => {}
        Ok(_) => ui.toast(fl!("background-refused", app = crate::app_name())),
        Err(e) => log::warn!("permission to stay in the background: {e}"),
    }
}
