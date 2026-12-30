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
use crate::i18n::fl;

thread_local! {
    /// The open settings' "Your name" field, and the name it last showed.
    static NAME_ROW: RefCell<Option<(glib::WeakRef<adw::EntryRow>, String)>> = const { RefCell::new(None) };
}

/// Our profile name changed (on the phone, or set here): kept, and shown in
/// the open settings unless the field is being edited.
pub fn own_name_changed(ui: &Ui, name: &str) {
    ui.own_name.replace(name.to_string());
    NAME_ROW.with_borrow_mut(|row| {
        let Some((weak, shown)) = row else { return };
        let Some(entry) = weak.upgrade() else {
            *row = None;
            return;
        };
        // Typed into and not applied yet: what is typed stays.
        if entry.text() == shown.as_str() {
            entry.set_text(name);
        }
        *shown = name.to_string();
    });
}

pub fn show(ui: &Rc<Ui>) {
    show_page(ui, "general");
}

/// The settings, on the page named `page`.
pub fn show_page(ui: &Rc<Ui>, page: &str) {
    let dialog = adw::PreferencesDialog::new();
    let config = Rc::new(RefCell::new(Config::default_for_user()));
    dialog.add(&general_page(ui, &config));
    dialog.add(&privacy_page(ui, &config));
    dialog.add(&crate::themes::settings_page(ui, &dialog));
    #[cfg(feature = "transcription")]
    dialog.add(&crate::transcribe::settings_page(ui));
    if ui.backend.profile().is_some() {
        dialog.add(&profile_page(ui));
    }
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
    if ui.backend.chooses_history() {
        let text = (fl!("load-history"), fl!("load-history-subtitle"));
        app.add(&switch(ui, config, text, |p| p.history_sync, |p, v| p.history_sync = v, |_, _| {}));
    }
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
        .description(fl!("what-app-sends-description", app = crate::app_name()))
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

    let previews = adw::SwitchRow::builder()
        .title(fl!("disable-link-previews"))
        .subtitle(fl!("disable-link-previews-subtitle", app = crate::app_name()))
        .build();
    previews.connect_active_notify(glib::clone!(
        #[strong] ui,
        move |r| {
            let v = r.is_active();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.privacy().supported()?.set_link_previews_disabled(v).await }
            ), |_, _| {});
        }
    ));
    who.add(&previews);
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

fn profile_page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(fl!("profile")).icon_name("avatar-default-symbolic").build();
    // The current picture; a click shows it in full.
    if let Some(own) = ui.own_jid.borrow().clone() {
        let own = ui.backend.store().person(&own);
        let name = ui.backend.store().display_name(&own);
        let head = adw::PreferencesGroup::new();
        let avatar = crate::avatars::avatar_clickable(ui, &own, &name, 128);
        avatar.set_halign(gtk::Align::Center);
        head.add(&avatar);
        page.add(&head);
    }
    let group = adw::PreferencesGroup::builder().title(fl!("profile")).build();
    let name = adw::EntryRow::builder().title(fl!("your-name")).show_apply_button(true).text(ui.own_name.borrow().as_str()).build();
    NAME_ROW.set(Some((name.downgrade(), ui.own_name.borrow().clone())));
    let about = adw::EntryRow::builder().title(fl!("about")).show_apply_button(true).build();
    let mood = adw::EntryRow::builder().title(fl!("current-mood")).show_apply_button(true).build();
    let picture = adw::ButtonRow::builder().title(fl!("change-profile-picture")).start_icon_name("camera-photo-symbolic").build();
    for r in [name.upcast_ref::<gtk::Widget>(), about.upcast_ref(), mood.upcast_ref(), picture.upcast_ref()] {
        group.add(r);
    }
    page.add(&group);

    name.connect_apply(glib::clone!(
        #[strong] ui,
        move |e| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned(rename_to = t)] e.text(),
                async move { backend.profile().supported()?.set_push_name(&t).await }
            ), |ui, _| ui.toast(fl!("name-updated")));
        }
    ));
    about.connect_apply(glib::clone!(
        #[strong] ui,
        move |e| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned(rename_to = t)] e.text(),
                async move { backend.profile().supported()?.set_about(&t).await }
            ), |ui, _| ui.toast(fl!("about-updated")));
        }
    ));
    mood.connect_apply(glib::clone!(
        #[strong] ui,
        move |e| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned(rename_to = t)] e.text(),
                async move { backend.profile().supported()?.set_mood(&t, None, Some(24)).await }
            ), |ui, _| ui.toast(fl!("mood-set")));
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
    page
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
