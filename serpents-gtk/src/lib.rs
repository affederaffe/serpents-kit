//! The UI of a messenger, GTK4 and libadwaita. Everything it does goes through
//! the interface in [`serpents_core::backend`]; what the app is called and how its
//! backend starts is in its [`App`], given to [`run`].

mod avatars;
mod backdrop;
mod call_stage;
mod chat_info;
mod coast;
mod composer;
mod density;
mod drop;
mod edit_bubble;
mod field_row;
mod floating;
mod i18n;
mod chat_view;
mod icon_menu;
mod image_view;
mod lightbox;
mod logger;
mod look;
mod loose;
mod message_line;
mod notify;
mod media_view;
mod panes;
mod pin_bar;
mod player;
mod desktop_search;
mod dialogs;
mod go_to;
mod prefs;
mod qr_code;
mod recorder;
mod reply;
mod row;
mod safety;
mod selection;
mod shared_page;
mod sidebar;
mod slide;
mod status_view;
mod style_switch;
mod stickers;
mod sync_card;
mod themes;
mod timed_text;
#[cfg(feature = "transcription")]
mod transcribe;
mod tray;
mod username_row;
mod util;
mod video;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use adw::prelude::*;
pub use gtk;
pub use logger::Harmless;
pub use gtk::glib;
use serpents_core::backend::{Backend, Supported};
use serpents_core::{Config, Event};
use crate::i18n::fl;

/// What one app has of its own.
pub struct App {
    /// Also the name of the desktop entry, the icons and the Flatpak.
    pub id: &'static str,
    pub version: &'static str,
    pub website: &'static str,
    pub issues: &'static str,
    pub license: gtk::License,
    /// Where the icons are if not installed (while developing), or "".
    pub icons: &'static str,
    /// Whether there is an account linked already, or a code has to be shown.
    pub linked: fn(&Config) -> bool,
    pub start: Start,
    /// Opens the database without anything else, to look into it.
    pub open: fn(&Config) -> serpents_core::Result<serpents_core::store::Store>,
    pub texts: Texts,
    /// Privacy switches only this app has.
    pub switches: fn() -> Vec<Switch>,
    /// Messages of the libraries it uses that are no fault, though logged as one: they
    /// are shown with `RUST_LOG=debug` only.
    pub harmless: &'static [Harmless],
}

/// Starts the backend: what the UI asks, and what it is told.
pub type Start = fn(Config) -> serpents_core::Result<(Arc<dyn Backend>, async_channel::Receiver<Event>)>;

/// Texts that are different in every app.
pub struct Texts {
    /// How to scan the code: where to go on the phone.
    pub scan_hint: fn() -> String,
    /// Below the code: what the app does not do.
    pub privacy_note: fn() -> String,
    pub about: fn() -> String,
    /// Where a chat would be, while none is open: a word about the app.
    pub empty_note: fn() -> String,
}

/// A switch in the app's privacy settings, kept as `key` in
/// [`serpents_core::PrivacyConfig::extra`].
pub struct Switch {
    pub key: &'static str,
    pub default: bool,
    pub title: String,
    pub subtitle: String,
}

static APP: OnceLock<App> = OnceLock::new();

pub(crate) fn app() -> &'static App {
    #[cfg(test)]
    let _ = APP.set(tests::app());
    APP.get().expect("set when the app starts")
}

/// The app's name, and the service's.
pub(crate) fn app_name() -> &'static str {
    serpents_core::service::get().app()
}

pub(crate) fn service_name() -> &'static str {
    serpents_core::service::get().name()
}

/// One of the UI's own icons, which every app installs under its own name
/// (from `icons/`).
pub(crate) fn icon(name: &str) -> String {
    format!("{}-{name}-symbolic", app().id)
}

/// Shared UI state. Lives as long as the window (`Rc` + interior mutability,
/// all on the GTK main thread).
pub struct Ui {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    /// Over everything in the window: the call, floating.
    pub call_layer: gtk::Overlay,
    pub root: gtk::Stack,
    pub backend: Arc<dyn Backend>,
    pub login: Login,
    pub panes: panes::Panes,
    pub lightbox: lightbox::Lightbox,
    pub sidebar: sidebar::Sidebar,
    pub chat: chat_view::ChatView,
    pub own_jid: RefCell<Option<String>>,
    /// Our profile name, as the service has it ("" until known).
    pub own_name: RefCell<String>,
    pub avatars: avatars::Avatars,
    pub active_call: RefCell<Option<String>>,
    pub notifier: notify::Notifier,
    pub themes: themes::Themes,
    pub density: Cell<serpents_core::Density>,
    /// Go on without the window when it is closed.
    pub background: Cell<bool>,
    /// Says that the connection is lost, unless it is back by then.
    offline_notice: RefCell<Option<glib::SourceId>>,
}

pub struct Login {
    pub page: gtk::Box,
    pub qr: qr_code::QrCode,
    /// Over the code once it was scanned.
    pub busy: adw::Spinner,
    /// The other way to link.
    pub by_number: gtk::Box,
    pub status: gtk::Label,
    pub code_label: gtk::Label,
}

impl Login {
    /// The code was scanned: it is of no use any more, and something happens.
    fn set_busy(&self, busy: bool) {
        self.busy.set_visible(busy);
        self.by_number.set_sensitive(!busy);
        self.qr.set_opacity(if busy { 0.12 } else { 1.0 });
    }
}

/// How long the connection may be gone before the user hears of it.
const OFFLINE_AFTER: std::time::Duration = std::time::Duration::from_secs(4);

impl Ui {
    /// After a logout: the login page, waiting for the new session's QR code.
    pub fn show_relink(&self) {
        self.connection_is_settled();
        self.root.set_visible_child_name("login");
        self.login.qr.set_code(None);
        self.login.set_busy(false);
        self.login.status.set_label(&fl!("logged-out-relinking", app = crate::app_name()));
    }

    /// The connection broke off. Often it is back at once; and when this device
    /// is unlinked, that is how it begins: neither is worth a word.
    fn connection_lost(self: &Rc<Self>) {
        self.connection_is_settled();
        let notice = glib::timeout_add_local_once(OFFLINE_AFTER, glib::clone!(
            #[weak(rename_to = ui)] self,
            move || {
                ui.offline_notice.take();
                ui.toast(fl!("disconnected-reconnecting", service = crate::service_name()));
            }
        ));
        self.offline_notice.replace(Some(notice));
    }

    /// Connected again, or not linked any more.
    fn connection_is_settled(&self) {
        if let Some(notice) = self.offline_notice.take() {
            notice.remove();
        }
    }

    /// Ends the app, also if it goes on without its window.
    pub fn quit(self: &Rc<Self>) {
        self.background.set(false);
        // A call ends first.
        if let Some(over) = dialogs::leave_call(self) {
            self.window.set_visible(false);
            glib::spawn_future_local(glib::clone!(
                #[strong(rename_to = ui)] self,
                async move {
                    over.await;
                    ui.quit();
                }
            ));
            return;
        }
        self.window.close();
        if let Some(app) = gtk::gio::Application::default() {
            app.quit();
        }
    }

    /// Unpins messages whose time is over. Every device does that by itself.
    fn end_pins(self: &Rc<Self>) {
        let store = self.backend.store();
        for key in store.end_pins(util::now()).unwrap_or_default() {
            if let Ok(Some(m)) = store.message(&key.chat, &key.id) {
                self.handle(Event::MessageChanged(m));
            }
        }
    }

    /// Closes all that lies above the chats.
    pub fn close_dialogs(&self) {
        for d in self.dialogs() {
            d.force_close();
        }
    }

    /// The open dialogs, the lowest first.
    pub fn dialogs(&self) -> Vec<adw::Dialog> {
        let open = self.window.dialogs();
        (0..open.n_items()).filter_map(|i| open.item(i).and_downcast()).collect()
    }

    pub fn toast(&self, text: impl AsRef<str>) {
        self.toasts.add_toast(adw::Toast::new(text.as_ref()));
    }

    /// Shows an error: who it comes from in a toast, its details in the log.
    #[track_caller]
    pub fn error(&self, e: &serpents_core::Error) {
        self.fail(e.message(), e.detail());
    }

    /// Shows `text` (short, not technical, and clear about who is at fault);
    /// the details go to the log, with the place in the code.
    #[track_caller]
    pub fn fail(&self, text: impl AsRef<str>, detail: impl std::fmt::Display) {
        log::warn!("{}: {detail}", std::panic::Location::caller());
        self.toast(text);
    }

    /// Runs a command of the backend on the GLib loop and toasts errors.
    #[track_caller]
    pub fn spawn<F, T>(self: &Rc<Self>, fut: F, done: impl FnOnce(&Rc<Ui>, T) + 'static)
    where
        F: std::future::Future<Output = serpents_core::Result<T>> + 'static,
        T: 'static,
    {
        let from = std::panic::Location::caller();
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = ui)] self,
            async move {
                match fut.await {
                    Ok(v) => done(&ui, v),
                    Err(e) => {
                        log::warn!("{from}: {}", e.detail());
                        ui.toast(e.message());
                    }
                }
            }
        ));
    }

    /// Handles events that arrived together: a chat updated or a message
    /// changed several times counts once (its last state), the chat list is
    /// re-read once, and new messages join the open chat in one step.
    fn handle_batch(self: &Rc<Self>, batch: Vec<Event>) {
        use std::collections::HashMap;
        let mut last_update: HashMap<&str, usize> = HashMap::new();
        let mut last_change: HashMap<(&str, &str), usize> = HashMap::new();
        let mut last_reload = None;
        for (i, ev) in batch.iter().enumerate() {
            match ev {
                Event::ChatUpdated(c) => {
                    last_update.insert(c.jid.as_str(), i);
                }
                Event::MessageChanged(m) => {
                    last_change.insert((m.key.chat.as_str(), m.key.id.as_str()), i);
                }
                Event::ChatsReloaded | Event::ChatRemoved(_) => last_reload = Some(i),
                _ => {}
            }
        }
        let keep_update: Vec<usize> = last_update.into_values().collect();
        let keep_change: Vec<usize> = last_change.into_values().collect();
        // Many chats changed: one re-read of the list beats a row update each.
        let reload_list = keep_update.len() > 20;
        let chats_changed = !keep_update.is_empty() || last_reload.is_some();
        let read: Vec<String> = batch
            .iter()
            .enumerate()
            .filter_map(|(i, ev)| match ev {
                Event::ChatUpdated(c) if c.unread == 0 && keep_update.contains(&i) => Some(c.jid.clone()),
                _ => None,
            })
            .collect();
        for ev in &batch {
            // (Not if a message came since, and with it the chat.)
            if let Event::ChatRemoved(jid) = ev
                && !matches!(self.backend.store().chat(jid), Ok(Some(_)))
            {
                self.chat.forget(self, jid);
            }
        }
        let mut new_messages: Vec<serpents_core::ChatMessage> = Vec::new();
        for (i, ev) in batch.into_iter().enumerate() {
            match ev {
                Event::ChatUpdated(_) if reload_list || !keep_update.contains(&i) => {}
                Event::MessageChanged(_) if !keep_change.contains(&i) => {}
                Event::ChatsReloaded | Event::ChatRemoved(_) if last_reload != Some(i) => {}
                Event::NewMessage(m) => new_messages.push(m),
                // A message both added and changed in this batch: added as changed.
                Event::MessageChanged(m) if new_messages.iter().any(|n| n.key.chat == m.key.chat && n.key.id == m.key.id) => {
                    if let Some(n) = new_messages.iter_mut().find(|n| n.key.chat == m.key.chat && n.key.id == m.key.id) {
                        *n = m;
                    }
                }
                ev => self.handle(ev),
            }
        }
        if reload_list && last_reload.is_none() {
            self.sidebar.reload(self);
            self.chat.refresh_header(self);
        }
        if !new_messages.is_empty() {
            for m in new_messages.iter().filter(|m| !m.key.from_me) {
                let sender = m.key.sender.clone().unwrap_or_else(|| m.key.chat.clone());
                self.chat.message_arrived(self, &m.key.chat, &sender);
            }
            self.chat.add_messages(self, &new_messages);
            self.notifier.messages(self, &new_messages);
        }
        if chats_changed {
            self.notifier.forget_read(self);
        }
        read.iter().for_each(|jid| self.notifier.chat_read(jid));
    }

    fn handle(self: &Rc<Self>, ev: Event) {
        match ev {
            Event::QrCode { code, valid_secs } => {
                log::info!("pairing QR code received ({} chars, valid {valid_secs}s)", code.len());
                self.root.set_visible_child_name("login");
                self.login.qr.set_code(Some(&code));
                self.login.set_busy(false);
                self.login.status.set_label(&(crate::app().texts.scan_hint)());
            }
            Event::PairSuccess => {
                self.login.status.set_label(&fl!("linked-setting-up"));
                self.login.set_busy(true);
                self.sidebar.sync.reset();
                // Its messages are gone, and come anew.
                self.chat.close(self);
            }
            Event::Connected { own_jid, push_name } => {
                self.connection_is_settled();
                *self.own_jid.borrow_mut() = Some(own_jid);
                if !push_name.is_empty() {
                    prefs::own_name_changed(self, &push_name);
                }
                self.root.set_visible_child_name("main");
                self.login.set_busy(false);
                self.sidebar.reload(self);
            }
            Event::OwnNameChanged { name } => prefs::own_name_changed(self, &name),
            Event::Disconnected => self.connection_lost(),
            Event::LoggedOut { reason } => {
                log::info!("logged out: {reason}");
                self.show_relink();
            }
            Event::ChatsReloaded | Event::ChatRemoved(_) => {
                self.sidebar.reload(self);
                self.chat.refresh_header(self);
                // Newly learnt phone numbers rename group senders in the open chat.
                self.chat.refresh_sender_names(self);
            }
            Event::ChatUpdated(c) => {
                self.sidebar.update_chat(self, &c);
                if self.chat.current().as_deref() == Some(c.jid.as_str()) {
                    self.chat.refresh_header(self);
                }
            }
            Event::NewMessage(m) => self.handle_batch(vec![Event::NewMessage(m)]),
            Event::MessageChanged(m) => {
                self.chat.replace_message(self, &m);
                self.chat.pins_changed(self, &m.key.chat);
                self.notifier.message_changed(self, &m);
            }
            Event::MessageRemoved(k) => {
                self.chat.remove_message(&k);
                self.chat.pins_changed(self, &k.chat);
            }
            Event::Activity { chat, sender, activity } => self.chat.show_activity(self, &chat, &sender, activity),
            Event::Presence { jid, online, last_seen } => self.chat.show_presence(&jid, online, last_seen),
            Event::StatusPosted(_) | Event::StatusesChanged => self.sidebar.reload_status(self),
            Event::GroupChanged(_) => {}
            Event::IncomingCall(info) => dialogs::incoming_call(self, info),
            Event::CallEnded { call_id, .. } => {
                dialogs::stop_ringing(&call_id);
                self.notifier.call_ended(self, &call_id);
                if self.active_call.borrow().as_deref() == Some(call_id.as_str()) || call_id.is_empty() {
                    self.active_call.replace(None);
                    dialogs::close_call_dialog(self);
                }
            }
            Event::CallWaitingRoom { call_id, users } => dialogs::call_waiting_room(self, &call_id, users),
            Event::CallVideoRequest { call_id } => dialogs::call_video_request(self, &call_id),
            Event::CallUpdate { call_id, text } => dialogs::call_status(&call_id, &text),
            Event::CallPhase { call_id, phase } => dialogs::call_phase(&call_id, phase),
            Event::CallKeyframeNeeded { call_id } => dialogs::call_keyframe(&call_id),
            Event::CallPeerVideo { call_id, video } => dialogs::call_peer_video(self, &call_id, video),
            Event::CallReaction { call_id, name, emoji } => dialogs::call_reaction(&call_id, &name, &emoji),
            Event::AvatarChanged(jid) => self.avatars.invalidate(self, &jid),
            // The sticker panel is built anew each time it opens.
            Event::StickersChanged => {}
            Event::CallsChanged => self.sidebar.render_calls(self),
            Event::ListsChanged => self.sidebar.reload_lists(self),
            Event::HistoryLoaded { chat, end } => self.chat.history_loaded(self, &chat, end),
            Event::HistorySync { messages, percent, done } => self.sidebar.sync.show(messages, percent, done),
            Event::MediaSync { files, all, done } => self.sidebar.sync.show_media(files, all, done),
            Event::Error(e) => self.error(&e),
        }
    }
}

fn build_login(backend: &Arc<dyn Backend>) -> Login {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    page.set_margin_top(24);
    page.set_margin_bottom(24);
    page.set_margin_start(24);
    page.set_margin_end(24);

    let title = gtk::Label::new(Some(&fl!("link-title", app = crate::app_name(), service = crate::service_name())));
    title.add_css_class("title-1");
    title.set_wrap(true);
    title.set_justify(gtk::Justification::Center);
    let qr = qr_code::QrCode::new();
    let busy = adw::Spinner::builder().width_request(96).height_request(96).halign(gtk::Align::Center).valign(gtk::Align::Center).visible(false).build();
    let code = gtk::Overlay::builder().child(&qr).build();
    code.add_overlay(&busy);
    let status = gtk::Label::new(Some(&fl!("connecting")));
    status.set_wrap(true);
    status.set_max_width_chars(48);
    status.set_justify(gtk::Justification::Center);
    status.add_css_class("dim-label");

    let phone_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    phone_row.set_halign(gtk::Align::Center);
    phone_row.set_visible(backend.link_by_code().is_some());
    let phone = gtk::Entry::builder().placeholder_text(fl!("phone-number-placeholder")).build();
    let link = gtk::Button::with_label(&fl!("link-with-phone-number"));
    phone_row.append(&phone);
    phone_row.append(&link);
    let code_label = gtk::Label::new(None);
    code_label.add_css_class("title-2");
    code_label.set_selectable(true);

    let privacy = gtk::Label::new(Some(&(crate::app().texts.privacy_note)()));
    privacy.set_wrap(true);
    privacy.set_max_width_chars(56);
    privacy.add_css_class("caption");
    privacy.add_css_class("dim-label");

    for w in [title.upcast_ref::<gtk::Widget>(), code.upcast_ref(), status.upcast_ref(), phone_row.upcast_ref(), code_label.upcast_ref(), privacy.upcast_ref()] {
        page.append(w);
    }

    link.connect_clicked(glib::clone!(
        #[strong] backend,
        #[strong] code_label,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] backend,
                #[to_owned(rename_to = number)] phone.text(),
                #[strong] code_label,
                async move {
                    match async { backend.link_by_code().supported()?.request_pair_code(&number).await }.await {
                        Ok(code) => code_label.set_label(&fl!("pair-code-hint", code = code)),
                        Err(e) => {
                            log::warn!("no linking code: {}", e.detail());
                            code_label.set_label(&e.message());
                        }
                    }
                }
            ));
        }
    ));

    Login { page, qr, busy, by_number: phone_row, status, code_label }
}

fn build_ui(app: &adw::Application) {
    // A second launch (or a desktop activation) only raises the window: one
    // session per profile, never two connections.
    if let Some(window) = app.active_window().or_else(|| app.windows().into_iter().next()) {
        window.present();
        return;
    }
    let config = Config::default_for_user();
    // Before any portal request: the portals learn which app this is.
    glib::spawn_future_local(video::register_with_portals());
    let notifier = notify::Notifier::new(app, &config.privacy);
    let themes = themes::Themes::new(&config);
    let density = config.appearance.density;
    let background = config.privacy.background;
    style_switch::apply(config.appearance.style);
    let linked = (crate::app().linked)(&config);
    let (backend, events) = match (crate::app().start)(config) {
        Ok(started) => started,
        Err(e) => {
            log::error!("cannot start: {}", e.detail());
            let w = adw::ApplicationWindow::builder().application(app).build();
            let d = adw::AlertDialog::new(Some(&fl!("start-failed", app = crate::app_name())), Some(&e.message()));
            d.add_response("close", &fl!("close"));
            d.present(Some(&w));
            return;
        }
    };

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(app_name())
        .default_width(1100)
        .default_height(760)
        .maximized(Config::default_for_user().appearance.maximized)
        .build();
    window.connect_maximized_notify(|window| {
        // Not while it goes: the next time it is as it was.
        if !window.is_mapped() {
            return;
        }
        let mut config = Config::default_for_user();
        config.appearance.maximized = window.is_maximized();
        if let Err(e) = config.save_appearance() {
            log::warn!("the state of the window: {e}");
        }
    });
    let toasts = adw::ToastOverlay::new();
    let root = gtk::Stack::new();
    root.set_transition_type(gtk::StackTransitionType::Crossfade);
    // Only the page that is shown is measured.
    root.set_hhomogeneous(false);
    root.set_vhomogeneous(false);

    let login = build_login(&backend);
    let login_view = adw::ToolbarView::new();
    login_view.add_top_bar(&adw::HeaderBar::new());
    login_view.set_content(Some(&gtk::ScrolledWindow::builder().child(&login.page).hscrollbar_policy(gtk::PolicyType::Never).build()));
    root.add_named(&login_view, Some("login"));

    let sidebar = sidebar::Sidebar::new(&*backend);
    let chat = chat_view::ChatView::new(&*backend);
    let panes = panes::Panes::new(&sidebar.root, &chat.root);
    // The window's buttons are at its outer edges, and the chat has a way back.
    panes.bind_property("collapsed", &sidebar.header, "show-end-title-buttons").sync_create().build();
    panes.bind_property("collapsed", &chat.header, "show-start-title-buttons").sync_create().build();
    panes.bind_property("collapsed", &chat.back, "visible").sync_create().build();
    // The list as wide as it was left.
    panes.set_sidebar_width(Config::default_for_user().appearance.sidebar_width.unwrap_or(0));
    let saving: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    panes.connect_sidebar_width_notify(move |panes| {
        // Once it is let go of, or held still.
        let save = glib::timeout_add_local_once(std::time::Duration::from_millis(500), glib::clone!(
            #[strong] saving,
            #[weak] panes,
            move || {
                saving.take();
                let mut config = Config::default_for_user();
                config.appearance.sidebar_width = Some(panes.sidebar_width()).filter(|w| *w > 0);
                if let Err(e) = config.save_appearance() {
                    log::warn!("the width of the chat list: {e}");
                }
            }
        ));
        if let Some(before) = saving.replace(Some(save)) {
            before.remove();
        }
    });
    chat.back.connect_clicked(glib::clone!(
        #[weak] panes,
        move |_| panes.set_show_content(false)
    ));
    // One column or two, by the width: decided in the main view itself, so it
    // takes no time while the login page is shown.
    let main = adw::BreakpointBin::new();
    main.set_child(Some(&panes));
    main.set_size_request(360, 200);
    root.add_named(&main, Some("main"));

    let lightbox = lightbox::Lightbox::new(&root);
    let call_layer = gtk::Overlay::new();
    call_layer.set_child(Some(lightbox.widget()));
    toasts.set_child(Some(&call_layer));
    window.set_content(Some(&toasts));

    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        720.0,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(&panes, "collapsed", Some(&true.to_value()));
    main.add_breakpoint(breakpoint);

    // As narrow as on a phone: only one breakpoint applies at a time, the last.
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 460.0, adw::LengthUnit::Sp));
    narrow.add_setter(&panes, "collapsed", Some(&true.to_value()));
    for part in &chat.roomy {
        narrow.add_setter(part, "visible", Some(&false.to_value()));
    }
    main.add_breakpoint(narrow);

    let ui = Rc::new(Ui {
        window: window.clone(),
        toasts,
        call_layer,
        root,
        backend,
        login,
        panes,
        lightbox,
        sidebar,
        chat,
        own_jid: RefCell::new(None),
        own_name: RefCell::default(),
        avatars: avatars::Avatars::default(),
        active_call: RefCell::new(None),
        notifier,
        themes,
        density: Cell::new(density),
        background: Cell::new(background),
        offline_notice: RefCell::new(None),
    });
    density::apply(&ui.window, density);
    ui.themes.connect(&ui);
    ui.sidebar.connect(&ui);
    ui.chat.connect(&ui);
    // The chats right away if an account is linked; otherwise the place for the QR
    // code, also if there are still chats here from before it was unlinked.
    ui.root.set_visible_child_name(if linked { "main" } else { "login" });
    ui.sidebar.reload(&ui);
    ui.sidebar.reload_lists(&ui);

    // Online presence follows window focus (only if allowed in settings).
    window.connect_is_active_notify(glib::clone!(
        #[strong] ui,
        move |w| {
            let active = w.is_active();
            if active {
                ui.notifier.window_focused();
                // What came into the open chat meanwhile is seen now.
                ui.chat.mark_seen(&ui);
            }
            glib::spawn_future_local(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move {
                    let _ = backend.set_online(active).await;
                }
            ));
        }
    ));

    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            // Events come in bursts (catching up after being offline, history from
            // the phone, receipts for many messages): whatever has arrived is handled
            // as one batch, then the window gets to draw.
            while let Ok(ev) = events.recv().await {
                let mut batch = vec![ev];
                while batch.len() < 2000
                    && let Ok(ev) = events.try_recv()
                {
                    batch.push(ev);
                }
                ui.handle_batch(batch);
                glib::timeout_future(std::time::Duration::ZERO).await;
            }
        }
    ));

    install_actions(app, &ui);
    desktop_search::window_opened(app, &ui);
    // Pins that end, to the minute.
    glib::timeout_add_seconds_local(20, glib::clone!(
        #[weak] ui,
        #[upgrade_or] glib::ControlFlow::Break,
        move || {
            ui.end_pins();
            glib::ControlFlow::Continue
        }
    ));
    // Drafts are saved when leaving a chat; closing the app leaves the open one.
    window.connect_close_request(glib::clone!(
        #[strong] ui,
        move |window| {
            ui.chat.save_draft_on_quit(&ui);
            if ui.background.get() {
                // Starting the app again, or a notification, shows it again.
                dialogs::keep_call(&ui);
                window.set_visible(false);
                return glib::Propagation::Stop;
            }
            ui.notifier.withdraw_all();
            // A call ends first.
            if let Some(over) = dialogs::leave_call(&ui) {
                window.set_visible(false);
                glib::spawn_future_local(glib::clone!(
                    #[weak] window,
                    async move {
                        over.await;
                        window.destroy();
                    }
                ));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    window.set_icon_name(Some(crate::app().id));
    selection::let_go_on_clicks(&window);
    window.present();
    // Asked to end, as when the user logs out.
    for signal in [2, 15] {
        glib_unix::unix_signal_add_local(signal, glib::clone!(
            #[weak] ui,
            #[upgrade_or] glib::ControlFlow::Break,
            move || {
                ui.quit();
                glib::ControlFlow::Continue
            }
        ));
    }
}

/// An application menu action.
type UiAction = fn(&Rc<Ui>);
/// An action on a chat or a call.
type TargetAction = fn(&Rc<Ui>, &str);

fn install_actions(app: &adw::Application, ui: &Rc<Ui>) {
    let actions: [(&str, UiAction); 15] = [
        ("go-to", |ui| go_to::show(ui, "")),
        ("quit", |ui| ui.quit()),
        ("search", sidebar::search),
        ("lists", dialogs::manage_lists),
        ("post-media-status", dialogs::post_media_status),
        ("new-chat", dialogs::new_chat),
        ("new-group", dialogs::new_group),
        ("new-community", dialogs::new_community),
        ("new-call-link", dialogs::new_call_link),
        ("join-call-link", dialogs::join_call_link),
        ("follow-channel", dialogs::follow_channel),
        ("join-group", dialogs::join_group),
        ("starred", dialogs::starred_messages),
        ("preferences", prefs::show),
        ("logout", dialogs::logout),
    ];
    for (name, f) in actions {
        let action = gtk::gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[strong] ui,
            move |_, _| f(&ui)
        ));
        app.add_action(&action);
    }
    // What notifications lead to; their target is a chat or a call.
    let targeted: [(&str, TargetAction); 6] = [
        ("reply", reply::open),
        ("open-chat", |ui, jid| {
            ui.window.present();
            ui.chat.open(ui, jid);
        }),
        ("mark-read", |ui, jid| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned] jid,
                async move { backend.mark_read(&jid).await }
            ), |_, _| {});
        }),
        ("accept-call", |ui, id| {
            ui.window.present();
            dialogs::answer_call(ui, id, Some(false));
        }),
        ("accept-video-call", |ui, id| {
            ui.window.present();
            dialogs::answer_call(ui, id, Some(true));
        }),
        ("decline-call", |ui, id| dialogs::answer_call(ui, id, None)),
    ];
    for (name, f) in targeted {
        let action = gtk::gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        action.connect_activate(glib::clone!(
            #[strong] ui,
            move |_, target| {
                if let Some(target) = target.and_then(|t| t.str()) {
                    f(&ui, target);
                }
            }
        ));
        app.add_action(&action);
    }
    let show = gtk::gio::SimpleAction::new("show-window", None);
    show.connect_activate(glib::clone!(
        #[strong(rename_to = win)] ui.window,
        move |_, _| win.present()
    ));
    app.add_action(&show);
    let about = gtk::gio::SimpleAction::new("about", None);
    about.connect_activate(glib::clone!(
        #[strong(rename_to = win)] ui.window,
        move |_, _| {
            let dialog = adw::AboutDialog::builder()
                .application_name(app_name())
                .application_icon(crate::app().id)
                .version(crate::app().version)
                .website(crate::app().website)
                .issue_url(crate::app().issues)
                .license_type(crate::app().license)
                .comments((crate::app().texts.about)())
                .build();
            dialog.present(Some(&win));
        }
    ));
    app.add_action(&about);
    app.set_accels_for_action("app.new-chat", &["<Control>n"]);
    app.set_accels_for_action("app.search", &["<Control>f"]);
    app.set_accels_for_action("app.go-to", &["<Control>k"]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);
}

/// Runs the app until its window is closed. The service has to be set before
/// ([`serpents_core::service::set`]). `args` are the command line for GTK, with the
/// program's name.
pub fn run(app: App, args: &[String]) -> glib::ExitCode {
    let _ = APP.set(app);
    i18n::init();
    // The chat list needs them right away; loading them takes a while.
    std::thread::spawn(serpents_core::store::load_phone_formats);
    logger::init(crate::app().harmless);
    if let Err(e) = gst::init() {
        log::warn!("GStreamer unavailable, voice notes disabled: {e}");
    }
    // A custom data directory is a separate profile: run it as its own
    // (non-unique) instance so it never hands over to the default one.
    let flags = if std::env::var_os(format!("{}_DATA_DIR", serpents_core::service::get().id().to_uppercase())).is_some() {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::empty()
    };
    let app: adw::Application = desktop_search::Application::new(crate::app().id, flags).upcast();
    app.connect_startup(|_| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            if !crate::app().icons.is_empty() {
                gtk::IconTheme::for_display(&display).add_search_path(crate::app().icons);
            }
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    });
    app.connect_activate(build_ui);
    app.run_with_args(args)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn app() -> App {
        App {
            id: "test.App",
            version: "0",
            website: "",
            issues: "",
            license: gtk::License::MitX11,
            icons: "",
            linked: |_| false,
            start: |_| Err(serpents_core::Fault::App.into()),
            open: |_| Err(serpents_core::Fault::App.into()),
            texts: Texts { scan_hint: String::new, privacy_note: String::new, about: String::new, empty_note: String::new },
            switches: Vec::new,
            harmless: &[],
        }
    }
}
