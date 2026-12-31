//! Dialogs: forms, pickers, info panes and the call window.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serpents_core::backend::{AudienceKind, StatusAudience, Supported};
use serpents_core::info::ME;
use serpents_core::{CallControl, CallInfo, ChatAction, ChatKind, ChatMessage, GroupAction, MsgKey};

use crate::{Ui, util};
use crate::call_stage::{CallFrame, CallStage};
use crate::floating::Room;
use crate::i18n::fl;

thread_local! {
    static CALL_DIALOG: RefCell<Option<adw::Dialog>> = const { RefCell::new(None) };
}

pub fn timer_label(seconds: u32) -> String {
    match seconds {
        0 => fl!("timer-off"),
        86_400 => fl!("timer-24-hours"),
        604_800 => fl!("timer-7-days"),
        7_776_000 => fl!("timer-90-days"),
        s => {
            let (id, unit) = [(86_400, 'd'), (3600, 'h'), (60, 'm')].into_iter().find(|(n, _)| s % n == 0).map_or(('s', 1), |(n, id)| (id, n));
            let count = s / unit;
            match id {
                'd' => fl!("timer-days", count = count),
                'h' => fl!("timer-hours", count = count),
                'm' => fl!("timer-minutes", count = count),
                _ => fl!("timer-seconds", count = count),
            }
        }
    }
}

/// A form with entry rows; returns the values or `None` if cancelled.
pub(crate) async fn form(ui: &Rc<Ui>, heading: &str, body: &str, ok: &str, fields: &[(&str, &str)]) -> Option<Vec<String>> {
    let dialog = adw::AlertDialog::new(Some(heading), (!body.is_empty()).then_some(body));
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", ok);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    let group = adw::PreferencesGroup::new();
    let rows: Vec<adw::EntryRow> = fields
        .iter()
        .map(|(title, initial)| {
            let row = adw::EntryRow::builder().title(*title).text(*initial).build();
            group.add(&row);
            row
        })
        .collect();
    dialog.set_extra_child(Some(&group));
    if let Some(first) = rows.first() {
        first.grab_focus();
    }
    let response = dialog.choose_future(Some(&ui.window)).await;
    (response == "ok").then(|| rows.iter().map(|r| r.text().to_string()).collect())
}

pub(crate) async fn confirm(ui: &Rc<Ui>, heading: &str, body: &str, ok: &str) -> bool {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", ok);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    dialog.choose_future(Some(&ui.window)).await == "ok"
}

/// Asks for whom a message is to be deleted, and does it.
pub fn delete_message(ui: &Rc<Ui>, m: &ChatMessage) {
    let dialog = adw::AlertDialog::new(Some(&fl!("delete-message-question")), Some(&fl!("delete-message-body")));
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("me", &fl!("delete-for-me"));
    dialog.set_response_appearance("me", adw::ResponseAppearance::Destructive);
    if m.key.from_me {
        dialog.add_response("all", &fl!("delete-for-everyone"));
        dialog.set_response_appearance("all", adw::ResponseAppearance::Destructive);
    }
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, glib::clone!(
        #[strong] ui,
        #[strong(rename_to = key)] m.key,
        move |_, response| {
            let everyone = match response {
                "me" => false,
                "all" => true,
                _ => return,
            };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] key,
                async move { if everyone { backend.revoke(&key).await } else { backend.delete_for_me(&key).await } }
            ), |_, _| {});
        }
    ));
    dialog.present(Some(&ui.window));
}

/// Contact picker (known contacts and direct chats) with search.
pub(crate) async fn pick_contacts(ui: &Rc<Ui>, heading: &str, ok: &str, multiple: bool) -> Option<Vec<String>> {
    let people = pickable(ui.backend.store());

    let dialog = adw::AlertDialog::new(Some(heading), None);
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", ok);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    let search = gtk::SearchEntry::new();
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    let mut rows: Vec<(Pickable, gtk::CheckButton, adw::ActionRow)> = Vec::new();
    let mut leader: Option<gtk::CheckButton> = None;
    for person in people {
        let check = gtk::CheckButton::new();
        if !multiple {
            match &leader {
                Some(l) => check.set_group(Some(l)),
                None => leader = Some(check.clone()),
            }
        }
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&person.contact.name).as_str())
            .subtitle(&person.contact.number)
            .activatable_widget(&check)
            .visible(person.added)
            .build();
        row.add_prefix(&check);
        list.append(&row);
        rows.push((person, check, row));
    }
    let rows = Rc::new(rows);
    // Without a search, those the user added; the others only when looked for,
    // or picked already.
    search.connect_search_changed(glib::clone!(
        #[strong] rows,
        move |s| {
            let query = s.text().trim().to_lowercase();
            for (person, check, row) in rows.iter() {
                row.set_visible(if query.is_empty() { person.added || check.is_active() } else { person.contact.matches(&query) });
            }
        }
    ));
    let scroller = gtk::ScrolledWindow::builder().min_content_height(360).child(&list).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&search);
    content.append(&scroller);
    dialog.set_extra_child(Some(&content));
    if dialog.choose_future(Some(&ui.window)).await != "ok" {
        return None;
    }
    let chosen: Vec<String> = rows.iter().filter(|(_, c, _)| c.is_active()).map(|(p, _, _)| p.contact.jid.clone()).collect();
    (!chosen.is_empty()).then_some(chosen)
}

/// Someone who can be picked from a list.
struct Pickable {
    contact: serpents_core::SavedContact,
    /// Saved by the user; others are known from groups or chats only.
    added: bool,
}

/// Everybody who can be picked and has a name or a number, by name; never by an
/// internal address.
fn pickable(store: &serpents_core::store::Store) -> Vec<Pickable> {
    let mut people: Vec<Pickable> =
        store.saved_contacts().unwrap_or_default().into_iter().map(|contact| Pickable { contact, added: true }).collect();
    let mut seen: std::collections::HashSet<String> = people.iter().map(|p| p.contact.jid.clone()).collect();
    let names = store.names().ok();
    let chats = store.chats().unwrap_or_default().into_iter().filter(|c| c.kind == ChatKind::Direct).map(|c| c.jid);
    for jid in store.contacts().unwrap_or_default().into_iter().map(|(jid, _)| jid).chain(chats) {
        let jid = store.person(&jid);
        let Some(name) = names.as_ref().and_then(|n| n.known_name(&jid)).filter(|_| seen.insert(jid.clone())) else { continue };
        let number = store.phone_number(&jid).filter(|n| *n != name).unwrap_or_default();
        people.push(Pickable { contact: serpents_core::SavedContact { jid, name, number, ..Default::default() }, added: false });
    }
    people.retain(|p| !store.is_me(&p.contact.jid));
    people.sort_by_cached_key(|p| p.contact.name.to_lowercase());
    people
}

// ------------------------------------------------------------ new things

pub fn new_chat(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let by_name = ui.backend.usernames().is_some();
            let (body, field) = if by_name { (fl!("new-chat-body"), fl!("number-or-username")) } else { (String::new(), fl!("phone-number-placeholder")) };
            let Some(v) = form(&ui, &fl!("new-chat"), &body, &fl!("open"), &[(&field, "")]).await else { return };
            let input = v[0].trim().to_string();
            let backend = ui.backend.clone();
            if by_name && input.starts_with('@') {
                ui.spawn(async move { backend.usernames().supported()?.lookup_username(&input).await }, |ui, jid| match jid {
                    Some(j) => ui.chat.open(ui, &j),
                    None => ui.toast(fl!("no-account-with-username", service = crate::service_name())),
                });
            } else {
                ui.spawn(async move { backend.lookup_phone(&input).await }, |ui, jid| match jid {
                    Some(j) => {
                        let _ = ui.backend.store().ensure_chat(&j, None, ChatKind::Direct);
                        ui.sidebar.switch_to_chats();
                        ui.chat.open(ui, &j);
                    }
                    None => ui.toast(fl!("number-not-on-service", service = crate::service_name())),
                });
            }
        }
    ));
}

pub fn new_group(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("new-group"), "", &fl!("next"), &[(&fl!("group-name"), "")]).await else { return };
            let name = v[0].trim().to_string();
            if name.is_empty() {
                return;
            }
            let members = pick_contacts(&ui, &fl!("add-members"), &fl!("create"), true).await.unwrap_or_default();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.groups().supported()?.create_group(&name, members).await }
            ), |ui, jid| {
                ui.sidebar.reload(ui);
                ui.chat.open(ui, &jid);
            });
        }
    ));
}

pub fn new_community(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("new-community"), &fl!("new-community-body"), &fl!("create"), &[(&fl!("name"), ""), (&fl!("description"), "")]).await else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong(rename_to = name)] v[0],
                #[strong(rename_to = desc)] v[1],
                async move { backend.communities().supported()?.create_community(&name, Some(desc)).await }
            ), |ui, _| {
                ui.toast(fl!("community-created"));
                ui.sidebar.reload(ui);
            });
        }
    ));
}

pub fn join_group(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("join-group"), &fl!("join-group-body"), &fl!("join"), &[(&fl!("invite-link"), "")]).await else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong(rename_to = link)] v[0],
                async move { backend.groups().supported()?.group_action("", GroupAction::Join(link)).await }
            ), |ui, _| ui.toast(fl!("joined")));
        }
    ));
}

pub fn follow_channel(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("follow-channel-title"), &fl!("follow-channel-body"), &fl!("follow"), &[(&fl!("channel-link"), "")]).await else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong(rename_to = link)] v[0],
                async move { backend.channels().supported()?.follow_channel(&link).await }
            ), |ui, ch| {
                ui.toast(fl!("following-channel", name = ch.name.as_str()));
                ui.sidebar.reload_channels(ui);
            });
        }
    ));
}

// ----------------------------------------------------------------- calls

/// Where the call is shown: floating over the main window, or in a window of
/// its own.
struct CallHost {
    title: String,
    /// The floating panel, in [`crate::Ui::call_layer`] (hidden while the
    /// call has its own window).
    panel: CallFrame,
    /// What it floats over.
    /// Whether there are pictures: the call has another size then.
    pictures: Rc<std::cell::Cell<bool>>,
    /// Where the call's content sits in the panel.
    slot: gtk::Box,
    /// The call's content: stage, controls and reactions.
    body: gtk::Widget,
    /// Moves and resizes the panel; on the layer, so it follows the pointer.
    gesture: gtk::GestureDrag,
    /// Gives the panel its size and place.
    placed: Option<glib::SignalHandlerId>,
    /// The call's own window, while detached.
    window: Option<adw::Window>,
}

/// The open call and its media.
struct CallUi {
    id: String,
    host: CallHost,
    status: gtk::Label,
    stage: gtk::Stack,
    videos: CallStage,
    remote: gtk::Picture,
    /// The other person's picture, or a note while their video is off.
    remote_view: gtk::Stack,
    remote_note: gtk::Label,
    /// The latest from the other person's camera (`None`: never on).
    peer_video: Option<serpents_core::PeerVideo>,
    local: gtk::Picture,
    /// The self-view with its label; shown while our camera is on.
    self_tile: gtk::Overlay,
    reaction: gtk::Label,
    reaction_timer: Option<glib::SourceId>,
    /// Our own reactions, in the corner of our video.
    my_reaction: gtk::Label,
    my_reaction_timer: Option<glib::SourceId>,
    waiting: gtk::ListBox,
    camera: gtk::ToggleButton,
    screen: gtk::ToggleButton,
    video_out: Option<crate::video::VideoOut>,
    video_in: Option<crate::video::VideoIn>,
    /// While the screen is shared.
    screen_session: Option<crate::video::ScreenSession>,
    /// The camera was on when the sharing began, and will be again.
    camera_before: bool,
    /// Since when they have been talking.
    since: Option<std::time::Instant>,
    /// Shows for how long.
    clock: Option<glib::SourceId>,
    /// Something else is said in its place until then.
    said: Rc<std::cell::Cell<Option<std::time::Instant>>>,
}

impl CallUi {
    fn sharing(&self) -> bool {
        self.screen_session.is_some()
    }
}

impl Drop for CallUi {
    fn drop(&mut self) {
        if let Some(clock) = self.clock.take() {
            clock.remove();
        }
    }
}

thread_local! {
    static CALL: RefCell<Option<CallUi>> = const { RefCell::new(None) };
}

/// An incoming call nobody has answered yet.
struct Ringing {
    /// The caller, with the group's name for a group call.
    who: String,
    dialog: adw::AlertDialog,
    group: bool,
}

thread_local! {
    static RINGING: RefCell<std::collections::HashMap<String, Ringing>> = RefCell::default();
}

/// Runs `f` on the open call window. `None` when there is none, and also when
/// the window is already in use further up the stack: GStreamer and GTK emit
/// some signals synchronously (a paintable resizing while its pipeline stops),
/// and a handler reached that way skips rather than panic.
fn with_call<R>(f: impl FnOnce(&mut CallUi) -> R) -> Option<R> {
    // (And as the program ends there is nothing at all.)
    CALL.try_with(|c| c.try_borrow_mut().ok()?.as_mut().map(f)).ok().flatten()
}

/// Whether the call window of `id` is (still) open.
fn call_open(id: &str) -> bool {
    with_call(|c| c.id == id).unwrap_or(false)
}

pub fn new_call_link(ui: &Rc<Ui>) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.calls().supported()?.create_call_link(false).await }
    ), |ui, link| {
        ui.window.clipboard().set_text(&link);
        let d = adw::AlertDialog::new(Some(&fl!("call-link-created")), Some(&fl!("call-link-created-body", link = link.as_str())));
        d.add_response("close", &fl!("close"));
        d.add_response("join", &fl!("join-now"));
        d.set_response_appearance("join", adw::ResponseAppearance::Suggested);
        d.connect_response(Some("join"), glib::clone!(
            #[strong] ui,
            #[strong] link,
            move |_, _| join_call(&ui, &link)
        ));
        d.present(Some(&ui.window));
    });
}

pub fn join_call_link(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("join-call"), "", &fl!("join"), &[(&fl!("call-link"), "")]).await else { return };
            join_call(&ui, &v[0]);
        }
    ));
}

pub fn join_call(ui: &Rc<Ui>, link: &str) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] link,
        async move { backend.calls().supported()?.join_call_link(&link, None).await }
    ), |ui, id| show_call(ui, id, &fl!("call-link"), true, true, None));
}

fn raw_video(ui: &Ui) -> bool {
    ui.backend.calls().is_some_and(|c| c.abilities().raw_video)
}

/// Whether one can call the people of `chat`.
pub fn can_call(ui: &Ui, chat: &str) -> bool {
    let kind = ui.backend.store().kind_of(chat);
    !crate::util::is_me(ui, chat) && ui.backend.calls().is_some_and(|c| kind == ChatKind::Direct || kind == ChatKind::Group && c.abilities().groups)
}

/// Opens camera + decoder (the desktop may ask the user first); toasts and
/// returns `None` if video is unavailable.
async fn open_video(ui: &Rc<Ui>) -> Option<(serpents_core::VideoEndpoints, crate::video::VideoOut, crate::video::VideoIn)> {
    let raw = raw_video(ui);
    let mut result = crate::video::camera().await.and_then(|c| crate::video::open(c, raw));
    if let Err(e) = &result {
        // The kept portal remote may no longer work: once more with a new one.
        log::info!("camera failed ({e:?}); asking the portal again");
        crate::video::forget_camera_remote();
        result = crate::video::camera().await.and_then(|c| crate::video::open(c, raw));
    }
    match result {
        Ok(v) => Some(v),
        Err(e) => {
            match e {
                crate::video::Error::Refused => ui.toast(fl!("camera-not-allowed", app = crate::app_name())),
                crate::video::Error::NoCamera => ui.toast(fl!("camera-none-found")),
                crate::video::Error::NoCodec => ui.fail(fl!("no-video-codec"), "no H.264 encoder or decoder in GStreamer"),
                crate::video::Error::Failed(e) => ui.fail(fl!("camera-unavailable"), e),
            }
            None
        }
    }
}

pub fn start_call(ui: &Rc<Ui>, peer: &str) {
    start_call_with(ui, peer, false);
}

pub fn start_video_call(ui: &Rc<Ui>, peer: &str) {
    start_call_with(ui, peer, true);
}

fn start_call_with(ui: &Rc<Ui>, peer: &str, video: bool) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] peer,
        async move {
            let media = if video { open_video(&ui).await } else { None };
            let (endpoints, local) = match media {
                Some((e, o, i)) => (Some(e), Some((o, i))),
                None => (None, None),
            };
            let name = ui.backend.store().display_name(&peer);
            let group = ui.backend.store().kind_of(&peer) == ChatKind::Group;
            ui.spawn(
                glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    async move {
                        if group { backend.calls().supported()?.start_group_call(&peer, endpoints).await } else { backend.calls().supported()?.start_call(&peer, endpoints).await }
                    }
                ),
                move |ui, id| show_call(ui, id, &name, false, group, local),
            );
        }
    ));
}

pub fn incoming_call(ui: &Rc<Ui>, info: CallInfo) {
    // Announced again: it rings already, or we are in it.
    if call_open(&info.call_id) || RINGING.with_borrow(|r| r.contains_key(&info.call_id)) {
        return;
    }
    let who = match &info.group_jid {
        Some(g) => format!("{} · {}", crate::sidebar::name_of_jid(ui, g), info.peer_name),
        None => info.peer_name.clone(),
    };
    let d = adw::AlertDialog::new(Some(&incoming_call_title(&info)), Some(&who));
    d.add_response("reject", &fl!("decline"));
    d.add_response("accept", &fl!("call-voice"));
    d.set_response_appearance("reject", adw::ResponseAppearance::Destructive);
    if info.video {
        d.add_response("video", &fl!("call-video"));
        d.set_response_appearance("video", adw::ResponseAppearance::Suggested);
    } else {
        d.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    }
    d.connect_response(None, glib::clone!(
        #[strong] ui,
        #[strong(rename_to = id)] info.call_id,
        move |_, r| {
            answer_call(&ui, &id, if matches!(r, "accept" | "video") { Some(r == "video") } else { None });
        }
    ));
    ui.notifier.incoming_call(ui, &info, &who);
    RINGING.with_borrow_mut(|r| r.insert(info.call_id.clone(), Ringing { who, dialog: d.clone(), group: info.group }));
    d.present(Some(&ui.window));
}

pub fn incoming_call_title(info: &CallInfo) -> String {
    fl!("incoming-call-title", kind = if info.video { "video" } else { "voice" }, group = if info.group { "yes" } else { "no" })
}

/// Accepts (`Some(with video)`) or declines a ringing call, from its dialog or
/// its notification. Does nothing for one that no longer rings.
pub fn answer_call(ui: &Rc<Ui>, id: &str, accept: Option<bool>) {
    let Some(Ringing { who, dialog, group }) = RINGING.with_borrow_mut(|r| r.remove(id)) else { return };
    dialog.force_close();
    ui.notifier.call_answered(id);
    let (ui, backend, id) = (ui.clone(), ui.backend.clone(), id.to_string());
    let Some(video) = accept else {
        return ui.spawn(async move { backend.calls().supported()?.call_control(&id, CallControl::Reject).await }, |_, _| {});
    };
    glib::spawn_future_local(async move {
        let media = if video { open_video(&ui).await } else { None };
        let (endpoints, local) = match media {
            Some((e, o, i)) => (Some(e), Some((o, i))),
            None => (None, None),
        };
        ui.spawn(glib::clone!(
            #[strong] id,
            async move { backend.calls().supported()?.accept_call(&id, endpoints).await }
        ), move |ui, _| show_call(ui, id, &who, false, group, local));
    });
}

/// The call stopped ringing: the caller gave up, or it was answered on another
/// device.
pub fn stop_ringing(id: &str) {
    // Taken out first, so that closing the dialog does not count as declining.
    if let Some(ringing) = RINGING.with_borrow_mut(|r| r.remove(id)) {
        ringing.dialog.force_close();
    }
}

const LARGE_FACE: i32 = 96;
const SMALL_FACE: i32 = 32;
const MICROPHONE_ON: &str = "audio-input-microphone-symbolic";
const MICROPHONE_OFF: &str = "microphone-disabled-symbolic";

fn show_call(
    ui: &Rc<Ui>,
    call_id: String,
    title: &str,
    link_call: bool,
    group: bool,
    media: Option<(crate::video::VideoOut, crate::video::VideoIn)>,
) {
    close_call_dialog(ui);
    ui.active_call.replace(Some(call_id.clone()));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(6);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let status = gtk::Label::new(Some(&fl!("connecting")));
    status.add_css_class("dim-label");
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&status);

    // The other person's picture, with their name at its foot and reactions floating
    // in the middle; and ours.
    let remote = gtk::Picture::new();
    remote.set_content_fit(gtk::ContentFit::Contain);
    remote.set_hexpand(true);
    remote.set_vexpand(true);
    let note_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    note_box.set_valign(gtk::Align::Center);
    let face = adw::Avatar::new(LARGE_FACE, Some(title), true);
    note_box.append(&face);
    let remote_note = gtk::Label::new(Some(&fl!("call-peer-video-waiting")));
    remote_note.add_css_class("call-video-note");
    remote_note.set_ellipsize(gtk::pango::EllipsizeMode::End);
    note_box.append(&remote_note);
    let remote_view = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    remote_view.add_named(&note_box, Some("note"));
    remote_view.add_named(&remote, Some("picture"));
    remote_view.set_visible_child_name("note");
    let local = gtk::Picture::new();
    let name_chip = gtk::Label::new(Some(title));
    name_chip.add_css_class("call-name-chip");
    name_chip.set_halign(gtk::Align::Start);
    name_chip.set_valign(gtk::Align::End);
    name_chip.set_margin_start(8);
    name_chip.set_margin_bottom(8);
    name_chip.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let reaction = gtk::Label::new(None);
    reaction.add_css_class("call-reaction");
    reaction.set_halign(gtk::Align::Center);
    reaction.set_valign(gtk::Align::Center);
    reaction.set_visible(false);
    reaction.set_can_target(false);
    let remote_tile = gtk::Overlay::new();
    remote_tile.add_css_class("call-video");
    remote_tile.set_overflow(gtk::Overflow::Hidden);
    remote_tile.set_child(Some(&remote_view));
    remote_tile.add_overlay(&name_chip);
    remote_tile.add_overlay(&reaction);
    let self_chip = gtk::Label::new(Some(&fl!("you")));
    self_chip.add_css_class("call-name-chip");
    self_chip.set_halign(gtk::Align::Start);
    self_chip.set_valign(gtk::Align::End);
    self_chip.set_margin_start(8);
    self_chip.set_margin_bottom(8);
    // Our reactions, in the corner of our own video.
    let my_reaction = gtk::Label::new(None);
    my_reaction.add_css_class("call-own-reaction");
    my_reaction.set_halign(gtk::Align::End);
    my_reaction.set_valign(gtk::Align::End);
    my_reaction.set_margin_end(8);
    my_reaction.set_margin_bottom(4);
    my_reaction.set_visible(false);
    my_reaction.set_can_target(false);
    let self_tile = gtk::Overlay::new();
    self_tile.add_css_class("call-video");
    self_tile.set_overflow(gtk::Overflow::Hidden);
    self_tile.set_child(Some(&local));
    self_tile.add_overlay(&self_chip);
    self_tile.add_overlay(&my_reaction);
    self_tile.set_visible(false);
    let videos = CallStage::new(&[(remote_tile.clone().upcast(), remote.clone()), (self_tile.clone().upcast(), local.clone())], glib::clone!(
        #[weak] face,
        #[weak] remote_note,
        #[weak] remote_tile,
        #[weak] local,
        move |tile, large| {
            if tile == remote_tile.upcast_ref::<gtk::Widget>() {
                face.set_size(if large { LARGE_FACE } else { SMALL_FACE });
                remote_note.set_visible(large);
            } else {
                // Small, it is only to see that one is in it.
                local.set_content_fit(if large { gtk::ContentFit::Contain } else { gtk::ContentFit::Cover });
            }
            tile.set_tooltip_text((!large).then(|| fl!("call-enlarge")).as_deref());
        }
    ));
    videos.set_vexpand(true);
    let avatar = adw::Avatar::new(LARGE_FACE, Some(title), true);
    let stage = gtk::Stack::new();
    // Only as tall as what it shows: small for a voice call.
    stage.set_vhomogeneous(false);
    stage.set_hhomogeneous(false);
    stage.add_named(&avatar, Some("avatar"));
    stage.add_named(&videos, Some("video"));
    content.append(&stage);

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.set_halign(gtk::Align::Center);
    let mute = gtk::ToggleButton::builder().icon_name(MICROPHONE_ON).tooltip_text(fl!("mute")).build();
    mute.add_css_class("call-mute");
    let camera = gtk::ToggleButton::builder().icon_name("camera-video-symbolic").tooltip_text(fl!("camera")).build();
    let screen = gtk::ToggleButton::builder().icon_name("video-display-symbolic").tooltip_text(fl!("share-screen")).build();
    let hand = gtk::ToggleButton::builder().icon_name("emoji-body-symbolic").tooltip_text(fl!("raise-hand")).build();
    let add = gtk::Button::builder().icon_name("contact-new-symbolic").tooltip_text(fl!("add-people")).build();
    let hangup = gtk::Button::builder().icon_name("call-stop-symbolic").tooltip_text(fl!("end-call")).build();
    hangup.add_css_class("destructive-action");
    for b in [mute.upcast_ref::<gtk::Widget>(), camera.upcast_ref(), screen.upcast_ref(), hand.upcast_ref(), add.upcast_ref(), hangup.upcast_ref()] {
        b.add_css_class("circular");
        controls.append(b);
    }
    content.append(&controls);
    // How a 1:1 call raises a hand is not known yet (WhatsApp sends it inside the call's
    // media, not as a call message); the library raises hands in group calls only.
    hand.set_visible(group);
    let abilities = ui.backend.calls().map(|c| c.abilities());
    add.set_visible(abilities.is_some_and(|a| a.invites));

    let reactions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    reactions.add_css_class("call-reactions");
    reactions.set_halign(gtk::Align::Center);
    for e in ["👍", "❤️", "😂", "👏", "🎉"] {
        let b = gtk::Button::with_label(e);
        b.add_css_class("flat");
        b.connect_clicked(glib::clone!(
            #[strong] ui,
            #[strong] call_id,
            move |_| {
                control(&ui, &call_id, CallControl::React(e.to_string()));
                show_own_reaction(e);
            }
        ));
        reactions.append(&b);
    }
    // Any other emoji, from GTK's emoji picker.
    let more = gtk::MenuButton::builder().icon_name("list-add-symbolic").tooltip_text(fl!("call-more-reactions")).build();
    more.add_css_class("flat");
    let chooser = gtk::EmojiChooser::new();
    chooser.connect_emoji_picked(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |_, e| {
            control(&ui, &call_id, CallControl::React(e.to_string()));
            show_own_reaction(e);
        }
    ));
    more.set_popover(Some(&chooser));
    reactions.append(&more);
    reactions.set_visible(abilities.is_some_and(|a| a.reactions));
    content.append(&reactions);

    let waiting = gtk::ListBox::new();
    waiting.add_css_class("boxed-list");
    waiting.set_visible(false);
    content.append(&waiting);
    if link_call {
        let approval = adw::SwitchRow::builder().title(fl!("require-approval-to-join")).build();
        approval.connect_active_notify(glib::clone!(
            #[strong] ui,
            #[strong] call_id,
            move |s| control(&ui, &call_id, CallControl::RequireApproval(s.is_active()))
        ));
        let group = adw::PreferencesGroup::new();
        group.add(&approval);
        content.append(&group);
    }

    mute.connect_toggled(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |b| {
            let muted = b.is_active();
            // Crossed out, and red (see the style sheet).
            b.set_icon_name(if muted { MICROPHONE_OFF } else { MICROPHONE_ON });
            b.set_tooltip_text(Some(&if muted { fl!("unmute-microphone") } else { fl!("mute") }));
            control(&ui, &call_id, CallControl::Mute(muted));
        }
    ));
    hand.connect_toggled(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |b| control(&ui, &call_id, CallControl::RaiseHand(b.is_active()))
    ));
    add.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] call_id,
                async move {
                    if let Some(people) = pick_contacts(&ui, &fl!("add-to-call"), &fl!("invite"), true).await {
                        for p in people {
                            control(&ui, &call_id, CallControl::Invite(p));
                        }
                    }
                }
            ));
        }
    ));
    camera.connect_toggled(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |b| {
            if !b.is_active() {
                // Not the screen, which is sent in its place.
                let was_on = with_call(|c| !c.sharing() && c.video_out.take().is_some()).unwrap_or(false);
                if was_on {
                    with_call(refresh_stage);
                    control(&ui, &call_id, CallControl::StopVideo);
                }
                return;
            }
            // The camera instead of the screen.
            let screen = with_call(|c| {
                c.camera_before = false;
                c.sharing().then(|| c.screen.clone())
            });
            if let Some(screen) = screen.flatten() {
                screen.set_active(false);
            }
            if with_call(|c| c.video_out.is_some()).unwrap_or(false) {
                return;
            }
            // Not again while the desktop asks for permission.
            b.set_sensitive(false);
            glib::spawn_future_local(glib::clone!(
                #[strong] b,
                #[strong] ui,
                #[strong] call_id,
                async move {
                    let video = open_video(&ui).await;
                    b.set_sensitive(true);
                    if !call_open(&call_id) {
                        return;
                    }
                    // The screen may be shared meanwhile.
                    let video = video.filter(|_| !with_call(|c| c.sharing()).unwrap_or(false));
                    if let Some((endpoints, out, inp)) = video {
                        attach_video(out, Some(inp));
                        control(&ui, &call_id, CallControl::StartVideo(endpoints));
                    } else {
                        b.set_active(false);
                    }
                }
            ));
        }
    ));
    screen.connect_toggled(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |b| {
            if !b.is_active() {
                return stop_sharing(&ui, &call_id);
            }
            // Not again while the desktop asks which one.
            b.set_sensitive(false);
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] call_id,
                #[strong] b,
                async move {
                    let picked = crate::video::pick_screen(ui.window.upcast_ref()).await;
                    b.set_sensitive(true);
                    // The call may be over: what was picked is let go of.
                    if !call_open(&call_id) {
                        return;
                    }
                    if let Err(e) = picked.and_then(|(source, session)| share(&ui, &call_id, source, session)) {
                        b.set_active(false);
                        match e {
                            // Closed by the user: nothing went wrong.
                            crate::video::Error::Refused => {}
                            crate::video::Error::NoCodec => ui.fail(fl!("no-video-codec"), "no H.264 encoder or decoder in GStreamer"),
                            e => ui.fail(fl!("screen-capture-failed"), format!("{e:?}")),
                        }
                    }
                }
            ));
        }
    ));
    hangup.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] call_id,
        move |_| {
            control(&ui, &call_id, CallControl::Hangup);
            close_call_dialog(&ui);
        }
    ));

    // Floating over the window: everything else stays usable.
    let host = float_call(ui, title, content.upcast_ref());
    CALL.with(|c| {
        c.replace(Some(CallUi {
            id: call_id,
            host,
            status,
            stage: stage.clone(),
            videos,
            remote,
            remote_view,
            remote_note,
            peer_video: None,
            local,
            self_tile,
            reaction,
            reaction_timer: None,
            my_reaction,
            my_reaction_timer: None,
            waiting,
            camera: camera.clone(),
            screen,
            video_out: None,
            video_in: None,
            screen_session: None,
            camera_before: false,
            since: None,
            clock: None,
            said: Rc::default(),
        }))
    });
    if let Some((out, inp)) = media {
        // Attached first: the camera button's handler sees the camera is on
        // and opens no second one (which replaced the camera the call sends
        // from, so the peer saw nothing).
        attach_video(out, Some(inp));
        camera.set_active(true);
    }
}

/// Sends a screen or window in place of the camera, until either side ends it.
fn share(ui: &Rc<Ui>, call_id: &str, source: crate::video::Source, session: crate::video::ScreenSession) -> Result<(), crate::video::Error> {
    // The camera stays on if this fails.
    let (endpoints, mut out, inp) = crate::video::open(source, raw_video(ui))?;
    let ended = glib::clone!(
        #[weak] ui,
        #[to_owned] call_id,
        move || {
            // Not from within what is about to be dropped.
            glib::idle_add_local_once(glib::clone!(
                #[strong] ui,
                #[strong] call_id,
                move || {
                    let screen = with_call(|c| (c.id == call_id && c.sharing()).then(|| c.screen.clone())).flatten();
                    if let Some(screen) = screen {
                        ui.toast(fl!("screen-share-ended"));
                        screen.set_active(false);
                    }
                }
            ));
        }
    );
    out.on_end(ended.clone());
    session.on_end(ended);
    let camera = with_call(|c| {
        c.camera_before = c.video_out.take().is_some();
        c.screen_session = Some(session);
        c.camera_before.then(|| c.camera.clone())
    });
    if let Some(camera) = camera.flatten() {
        control(ui, call_id, CallControl::StopVideo);
        camera.set_active(false);
    }
    attach_video(out, Some(inp));
    control(ui, call_id, CallControl::StartVideo(endpoints));
    control(ui, call_id, CallControl::ScreenShare(true));
    Ok(())
}

/// Ends the sharing, here and for the desktop; the camera is on again if it was before.
fn stop_sharing(ui: &Rc<Ui>, call_id: &str) {
    // Taken out first: stopping them emits signals whose handlers look at the call again.
    let shared = with_call(|c| c.screen_session.take().map(|s| (c.video_out.take(), s, std::mem::take(&mut c.camera_before), c.camera.clone())));
    // Nothing was picked.
    let Some((out, session, camera_before, camera)) = shared.flatten() else { return };
    drop(out);
    drop(session);
    with_call(refresh_stage);
    control(ui, call_id, CallControl::StopVideo);
    control(ui, call_id, CallControl::ScreenShare(false));
    if camera_before {
        camera.set_active(true);
    }
}

/// Installs capture/decoder pipelines in the open call window.
fn attach_video(out: crate::video::VideoOut, inp: Option<crate::video::VideoIn>) {
    with_call(|c| {
        c.local.set_paintable(out.preview.as_ref());
        c.video_out = Some(out);
        if let Some(i) = inp {
            watch(c, i);
        }
        refresh_stage(c);
    });
}

/// The other person's pictures are shown.
fn watch(c: &mut CallUi, pictures: crate::video::VideoIn) {
    c.remote.set_paintable(pictures.paintable.as_ref());
    // The first decoded picture gives the paintable its size: only
    // then is there something to show.
    if let Some(p) = &pictures.paintable {
        p.connect_invalidate_size(|_| {
            with_call(refresh_stage);
        });
    }
    c.video_in = Some(pictures);
}

/// Shows the video stage while either camera is involved, the avatar
/// otherwise; on the stage, the other person's picture once it arrives and
/// is not switched off, a note in its place until then.
fn refresh_stage(c: &mut CallUi) {
    use serpents_core::PeerVideo;
    let ours = c.video_out.is_some();
    c.self_tile.set_visible(ours);
    let frames = c.remote.paintable().is_some_and(|p| p.intrinsic_width() > 0);
    let theirs = c.video_in.is_some() && c.peer_video != Some(PeerVideo::Off) && (frames || c.peer_video.is_some());
    let pictures = ours || theirs;
    c.stage.set_visible_child_name(if pictures { "video" } else { "avatar" });
    c.host.show_pictures(pictures);
    let note = match c.peer_video {
        Some(PeerVideo::Off) => Some(fl!("call-peer-camera-off")),
        Some(PeerVideo::Paused) => Some(fl!("call-peer-video-paused")),
        _ if !frames => Some(fl!("call-peer-video-waiting")),
        _ => None,
    };
    match note {
        Some(text) => {
            c.remote_note.set_label(&text);
            c.remote_view.set_visible_child_name("note");
        }
        None => c.remote_view.set_visible_child_name("picture"),
    }
    // A picture may have come, or be of another shape.
    c.videos.refresh();
}

/// How far the call is, in place of its status; once connected, for how long.
pub fn call_phase(call_id: &str, phase: serpents_core::CallPhase) {
    use serpents_core::CallPhase;
    with_call(|c| {
        if c.id != call_id {
            return;
        }
        match phase {
            CallPhase::Ringing => c.status.set_label(&fl!("call-ringing")),
            CallPhase::Reconnecting => c.status.set_label(&fl!("call-reconnecting")),
            CallPhase::Connected if c.clock.is_some() => {}
            CallPhase::Connected => {
                let since = std::time::Instant::now();
                c.since = Some(since);
                let said = c.said.clone();
                c.status.add_css_class("numeric");
                c.status.set_label(&crate::player::clock(since.elapsed()));
                let status = c.status.downgrade();
                c.clock = Some(glib::timeout_add_seconds_local(1, move || {
                    let over = said.get().is_none_or(|until| until <= std::time::Instant::now());
                    if let Some(status) = status.upgrade().filter(|_| over) {
                        status.set_label(&crate::player::clock(since.elapsed()));
                    }
                    glib::ControlFlow::Continue
                }));
            }
        }
    });
}

/// For how long they have been talking in a call, while it goes on.
pub fn talked(call_id: &str) -> Option<std::time::Duration> {
    with_call(|c| c.since.filter(|_| c.id == call_id)).flatten().map(|since| since.elapsed())
}

/// The other person turned their camera on, off, or paused it.
pub fn call_peer_video(ui: &Rc<Ui>, call_id: &str, video: serpents_core::PeerVideo) {
    // Nothing shows their pictures yet, as our camera was never on.
    let blind = with_call(|c| c.id == call_id && c.video_in.is_none()).unwrap_or(false);
    let abilities = ui.backend.calls().map(|c| c.abilities());
    if blind && video == serpents_core::PeerVideo::On && abilities.is_some_and(|a| a.one_way_video) {
        match crate::video::VideoIn::start(raw_video(ui)) {
            Ok((pictures, inp)) => {
                with_call(|c| watch(c, inp));
                control(ui, call_id, CallControl::ReceiveVideo(pictures));
            }
            Err(e) => ui.fail(fl!("no-video-codec"), format!("{e:?}")),
        }
    }
    with_call(|c| {
        if c.id == call_id {
            c.peer_video = Some(video);
            refresh_stage(c);
        }
    });
}

/// Shows a reaction large on the stage for a moment (and who sent it below
/// the name).
pub fn call_reaction(call_id: &str, name: &str, emoji: &str) {
    with_call(|c| {
        if c.id != call_id {
            return;
        }
        c.status.set_label(&format!("{name} {emoji}"));
        c.reaction.set_label(emoji);
        c.reaction.set_visible(true);
        if let Some(t) = c.reaction_timer.take() {
            t.remove();
        }
        c.reaction_timer = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(2500), || {
            with_call(|c| {
                c.reaction_timer = None;
                c.reaction.set_visible(false);
            });
        }));
    });
}

fn control(ui: &Rc<Ui>, id: &str, c: CallControl) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] id,
        async move { backend.calls().supported()?.call_control(&id, c).await }
    ), |_, _| {});
}

/// As the app is about to close: ends the call, if there is one. What is returned is to be
/// waited for before the app ends, so that the others hear of it.
pub fn leave_call(ui: &Rc<Ui>) -> Option<impl Future<Output = ()> + 'static> {
    let id = with_call(|c| c.id.clone())?;
    close_call_dialog(ui);
    let backend = ui.backend.clone();
    Some(async move {
        let hang_up = async { backend.calls().supported()?.call_control(&id, CallControl::Hangup).await };
        match glib::future_with_timeout(std::time::Duration::from_secs(1), hang_up).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log::warn!("the call is not hung up: {}", e.detail()),
            Err(_) => log::warn!("hanging up takes too long"),
        }
    })
}

/// The window is hidden and the app goes on: a call then has a window of its own, or
/// nobody would see that it goes on, too.
pub fn keep_call(ui: &Rc<Ui>) {
    detach_call(ui);
}

/// Ends the call's display: the panel and its own window go, the media stops.
pub fn close_call_dialog(ui: &Rc<Ui>) {
    // Taken out first: stopping the pipelines (dropping the call's media)
    // emits signals whose handlers look at the call again.
    let call = CALL.with(|c| c.borrow_mut().take());
    let Some(mut call) = call else { return };
    if ui.active_call.borrow().as_deref() == Some(call.id.as_str()) {
        ui.active_call.replace(None);
    }
    let host_window = call.host.window.take();
    ui.call_layer.remove_controller(&call.host.gesture);
    if let Some(placed) = call.host.placed.take() {
        ui.call_layer.disconnect(placed);
    }
    let panel = call.host.panel.clone();
    drop(call);
    ui.call_layer.remove_overlay(&panel);
    if let Some(w) = host_window {
        w.destroy();
    }
}

/// The floating panel: a title bar to drag it by (with a button to give the
/// call its own window), the call, and a corner to resize it. Put on the
/// window's call layer, top right.
fn float_call(ui: &Rc<Ui>, title: &str, body: &gtk::Widget) -> CallHost {
    let layer = ui.call_layer.clone();
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    header.add_css_class("call-panel-header");
    header.set_cursor_from_name(Some("grab"));
    let name = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    name.add_css_class("heading");
    header.append(&name);
    let detach = gtk::Button::builder().icon_name("window-new-symbolic").tooltip_text(fl!("call-detach")).build();
    detach.add_css_class("flat");
    detach.add_css_class("circular");
    header.append(&detach);
    let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    slot.append(body);
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.append(&header);
    frame.append(&slot);
    let grip = gtk::Box::builder().halign(gtk::Align::End).valign(gtk::Align::End).build();
    grip.add_css_class("call-panel-grip");
    grip.set_cursor_from_name(Some("se-resize"));
    grip.set_tooltip_text(Some(&fl!("call-resize")));
    let with_grip = gtk::Overlay::new();
    with_grip.set_child(Some(&frame));
    with_grip.add_overlay(&grip);
    let panel = CallFrame::new(&with_grip);
    panel.add_css_class("call-panel");
    panel.set_overflow(gtk::Overflow::Hidden);
    let pictures = Rc::new(std::cell::Cell::new(false));
    let room = room_for_call(ui);
    // Asked whenever the window is laid out.
    let placed = layer.connect_get_child_position(glib::clone!(
        #[weak] panel,
        #[strong] pictures,
        #[strong] room,
        #[upgrade_or] None,
        move |_, child| {
            if child != panel.upcast_ref::<gtk::Widget>() {
                return None;
            }
            let room = room();
            let size = panel.fit(call_size(room, pictures.get()), (room.width, room.height));
            let (x, y) = room.place(size, FLOATING.with(|f| f.share.get()));
            Some(gtk::gdk::Rectangle::new(x, y, size.0, size.1))
        }
    ));
    layer.add_overlay(&panel);
    detach.connect_clicked(glib::clone!(
        #[strong] ui,
        move |_| detach_call(&ui)
    ));

    // Dragged by the title bar (not its button), resized by the corner. On
    // the layer: its coordinates do not move with the panel.
    #[derive(Clone, Copy)]
    enum Drag {
        None,
        /// From this corner.
        Move(i32, i32),
        /// From this size, with the upper left corner staying there.
        Resize((i32, i32), (i32, i32)),
    }
    let mode = Rc::new(std::cell::Cell::new(Drag::None));
    let gesture = gtk::GestureDrag::new();
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    gesture.connect_drag_begin(glib::clone!(
        #[strong] mode,
        #[weak] panel,
        #[weak] layer,
        #[weak] header,
        #[weak] grip,
        move |gesture, x, y| {
            let inside = |w: &gtk::Widget, area: &gtk::Widget| w == area || w.is_ancestor(area);
            let picked = layer.pick(x, y, gtk::PickFlags::DEFAULT);
            let corner = panel.compute_bounds(&layer).map_or((0, 0), |b| (b.x().round() as i32, b.y().round() as i32));
            let drag = match picked {
                Some(w) if panel.is_visible() && inside(&w, grip.upcast_ref()) => Drag::Resize((panel.width(), panel.height()), corner),
                Some(w) if panel.is_visible()
                    && inside(&w, header.upcast_ref())
                    && !w.ancestor(gtk::Button::static_type()).is_some_and(|b| b.is_ancestor(&header)) =>
                {
                    Drag::Move(corner.0, corner.1)
                }
                _ => Drag::None,
            };
            mode.set(drag);
            if matches!(drag, Drag::Move(..)) {
                header.set_cursor_from_name(Some("grabbing"));
            }
            if matches!(drag, Drag::None) {
                gesture.set_state(gtk::EventSequenceState::Denied);
            } else {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        }
    ));
    gesture.connect_drag_update(glib::clone!(
        #[strong] mode,
        #[strong] pictures,
        #[weak] panel,
        move |_, dx, dy| {
            let (dx, dy) = (dx.round() as i32, dy.round() as i32);
            let room = room();
            let (size, corner) = match mode.get() {
                Drag::None => return,
                Drag::Move(x, y) => ((panel.width(), panel.height()), (x + dx, y + dy)),
                Drag::Resize((width, height), corner) => {
                    // Up to the edge of the room.
                    let most = (room.x + room.width - corner.0, room.y + room.height - corner.1);
                    let size = panel.fit(((width + dx).max(PANEL_MIN_WIDTH), Some(height + dy)), most);
                    FLOATING.with(|f| if pictures.get() { &f.pictures } else { &f.voice }.set(Some(size)));
                    (size, corner)
                }
            };
            FLOATING.with(|f| f.share.set(room.share(size, corner, f.share.get())));
            panel.queue_resize();
        }
    ));
    gesture.connect_drag_end(glib::clone!(
        #[weak] header,
        move |_, _, _| {
            mode.set(Drag::None);
            header.set_cursor_from_name(Some("grab"));
        }
    ));
    layer.add_controller(gesture.clone());

    CallHost { title: title.to_string(), panel, pictures, slot, body: body.clone(), gesture, placed: Some(placed), window: None }
}

/// Its narrowest width, if its buttons do not need more.
const PANEL_MIN_WIDTH: i32 = 240;

/// Where the user has the call, and how large: one size with pictures and one without, for
/// this call and the next ones. Not chosen yet: [`call_size`] says.
struct Floating {
    voice: std::cell::Cell<Option<(i32, i32)>>,
    pictures: std::cell::Cell<Option<(i32, i32)>>,
    /// Of the room beside it: 0 at the left and at the top, 1 at the right and at the
    /// bottom.
    share: std::cell::Cell<(f64, f64)>,
}

thread_local! {
    static FLOATING: Floating = const { Floating { voice: std::cell::Cell::new(None), pictures: std::cell::Cell::new(None), share: std::cell::Cell::new((1.0, 0.0)) } };
    /// In a window of its own: without and with pictures.
    static DETACHED: [std::cell::Cell<(i32, i32)>; 2] = const { [std::cell::Cell::new((420, 360)), std::cell::Cell::new((1040, 760))] };
}

/// The size the floating call is to have.
fn call_size(room: Room, pictures: bool) -> (i32, Option<i32>) {
    let chosen = FLOATING.with(|f| if pictures { f.pictures.get() } else { f.voice.get() });
    match chosen {
        Some((width, height)) => (width, Some(height)),
        // The chats beside it stay in view. Around the picture: title and buttons.
        None if pictures => {
            let width = (room.width * 11 / 20).clamp(PANEL_MIN_WIDTH, 960);
            (width, Some(width * 9 / 16 + 220))
        }
        None => (320, None),
    }
}

/// Where the call may be: not over the bars at the top and at the bottom, of both sides.
/// Also of the side that is not shown now, or the call would jump whenever the window goes
/// from two sides to one, or slides from one to the other.
fn room_for_call(ui: &Rc<Ui>) -> Rc<dyn Fn() -> Room> {
    let ui = Rc::downgrade(ui);
    // As high as each was when it was last to be seen.
    let heights: [std::cell::Cell<i32>; 4] = Default::default();
    Rc::new(move || {
        let Some(ui) = ui.upgrade() else { return Room::new((1, 1), 0, 1) };
        let bars: [&gtk::Widget; 4] = [ui.sidebar.header.upcast_ref(), ui.chat.header.upcast_ref(), ui.sidebar.switcher.upcast_ref(), ui.chat.bottom.upcast_ref()];
        for (bar, height) in bars.iter().zip(&heights) {
            if bar.is_mapped() && bar.height() > 0 {
                height.set(bar.height());
            }
        }
        // Where one writes, only if there is a chat.
        let writing = if ui.chat.current().is_some() { heights[3].get() } else { 0 };
        let size = (ui.call_layer.width(), ui.call_layer.height());
        Room::new(size, heights[0].get().max(heights[1].get()), size.1 - heights[2].get().max(writing))
    })
}

impl CallHost {
    /// With pictures or without: as large as it was the last time it was so.
    fn show_pictures(&self, on: bool) {
        if self.pictures.replace(on) == on {
            return;
        }
        if let Some(window) = self.window.as_ref().filter(|w| !w.is_maximized()) {
            DETACHED.with(|sizes| {
                sizes[usize::from(!on)].set((window.width(), window.height()));
                let (width, height) = sizes[usize::from(on)].get();
                window.set_default_size(width, height);
            });
        }
        self.panel.queue_resize();
    }
}

/// Gives the call a window of its own (the panel goes); closing that window,
/// or its button, puts the call back into the main window.
fn detach_call(ui: &Rc<Ui>) {
    let created = with_call(|c| {
        if c.host.window.is_some() {
            return None;
        }
        c.host.slot.remove(&c.host.body);
        let header = adw::HeaderBar::new();
        let attach = gtk::Button::builder().icon_name("view-restore-symbolic").tooltip_text(fl!("call-attach")).build();
        header.pack_end(&attach);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&c.host.body));
        let window = adw::Window::builder().title(&c.host.title).content(&view).build();
        let (width, height) = DETACHED.with(|s| s[usize::from(c.host.pictures.get())].get());
        window.set_default_size(width, height);
        window.set_application(ui.window.application().as_ref());
        attach.connect_clicked(|_| attach_call());
        window.connect_close_request(|_| {
            // Not hung up: back into the main window (after this signal).
            glib::idle_add_local_once(attach_call);
            glib::Propagation::Stop
        });
        c.host.panel.set_visible(false);
        c.host.window = Some(window.clone());
        Some(window)
    })
    .flatten();
    if let Some(w) = created {
        w.present();
    }
}

/// Puts a detached call back into the main window, floating.
fn attach_call() {
    let window = with_call(|c| {
        let window = c.host.window.take()?;
        if let Some(view) = window.content().and_downcast::<adw::ToolbarView>() {
            view.set_content(None::<&gtk::Widget>);
        }
        if !window.is_maximized() {
            DETACHED.with(|s| s[usize::from(c.host.pictures.get())].set((window.width(), window.height())));
        }
        c.host.slot.append(&c.host.body);
        c.host.panel.set_visible(true);
        Some(window)
    })
    .flatten();
    if let Some(w) = window {
        w.destroy();
    }
}

/// Our own reaction, for a moment in the corner of our video (or, with our
/// camera off, under the call's name).
fn show_own_reaction(emoji: &str) {
    with_call(|c| {
        if !c.self_tile.is_visible() {
            c.status.set_label(&format!("{} {emoji}", fl!("you")));
            return;
        }
        c.my_reaction.set_label(emoji);
        c.my_reaction.set_visible(true);
        if let Some(t) = c.my_reaction_timer.take() {
            t.remove();
        }
        c.my_reaction_timer = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(2500), || {
            with_call(|c| {
                c.my_reaction_timer = None;
                c.my_reaction.set_visible(false);
            });
        }));
    });
}

/// Call events from the core, routed to the open call window.
pub fn call_status(call_id: &str, text: &str) {
    with_call(|c| {
        if c.id == call_id {
            c.status.set_label(text);
            // Time to read it, before the clock goes on.
            c.said.set(Some(std::time::Instant::now() + std::time::Duration::from_secs(4)));
        }
    });
}

pub fn call_keyframe(call_id: &str) {
    with_call(|c| {
        if c.id == call_id
            && let Some(out) = &c.video_out {
                out.force_keyframe();
            }
    });
}

pub fn call_waiting_room(ui: &Rc<Ui>, call_id: &str, users: Vec<(String, String)>) {
    with_call(glib::clone!(
        #[strong] ui,
        move |c| {
            if c.id != call_id {
                return;
            }
            while let Some(child) = c.waiting.first_child() {
                c.waiting.remove(&child);
            }
            c.waiting.set_visible(!users.is_empty());
            for (jid, name) in users {
                let row = adw::ActionRow::builder().title(fl!("wants-to-join", name = name.as_str())).build();
                for (label, admit) in [(fl!("deny"), false), (fl!("admit"), true)] {
                    let b = gtk::Button::with_label(&label);
                    b.set_valign(gtk::Align::Center);
                    if admit {
                        b.add_css_class("suggested-action");
                    }
                    b.connect_clicked(glib::clone!(
                        #[strong] ui,
                        #[strong(rename_to = id)] c.id,
                        #[strong] jid,
                        move |_| {
                            control(&ui, &id, if admit { CallControl::Admit(jid.clone()) } else { CallControl::Deny(jid.clone()) })
                        }
                    ));
                    row.add_suffix(&b);
                }
                c.waiting.append(&row);
            }
        }
    ));
}

pub fn call_video_request(ui: &Rc<Ui>, call_id: &str) {
    let d = adw::AlertDialog::new(Some(&fl!("switch-to-video")), Some(&fl!("switch-to-video-body")));
    d.add_response("no", &fl!("not-now"));
    d.add_response("yes", &fl!("turn-on-camera"));
    d.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    d.connect_response(Some("yes"), glib::clone!(
        #[strong] ui,
        #[to_owned] call_id,
        move |_, _| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] call_id,
                async move {
                    if let Some((endpoints, out, inp)) = open_video(&ui).await
                        && call_open(&call_id)
                    {
                        attach_video(out, Some(inp));
                        let camera = with_call(|c| c.camera.clone());
                        if let Some(camera) = camera {
                            camera.set_active(true);
                        }
                        control(&ui, &call_id, CallControl::AcceptVideo(endpoints));
                    }
                }
            ));
        }
    ));
    d.present(Some(&ui.window));
}

// ---------------------------------------------------------------- status

/// What a text can stand on: white has the higher contrast on all of them, as one of the
/// services takes white in any case.
const STATUS_COLORS: [u32; 7] = [0xFF1A_5FB4, 0xFF1F_6F5C, 0xFF61_3583, 0xFFA5_1D2D, 0xFFB0_3D00, 0xFF63_452C, 0xFF3D_3846];
/// More is shown by none of the services.
const STATUS_LENGTH: i32 = 700;

/// Asks for a text and the colour it stands on.
async fn write_status(ui: &Rc<Ui>) -> Option<(String, u32)> {
    let dialog = adw::AlertDialog::new(Some(&fl!("text-status", stories = serpents_core::service::stories())), Some(&fl!("text-status-body")));
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", &fl!("next"));
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("ok", false);

    let text = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .justification(gtk::Justification::Center)
        .accepts_tab(false)
        .top_margin(16)
        .bottom_margin(16)
        .left_margin(16)
        .right_margin(16)
        .build();
    text.update_property(&[gtk::accessible::Property::Label(&fl!("status-text", stories = serpents_core::service::stories()))]);
    text.buffer().connect_changed(glib::clone!(
        #[weak] dialog,
        move |b| {
            let written = b.text(&b.start_iter(), &b.end_iter(), false);
            dialog.set_response_enabled("ok", !written.trim().is_empty());
            if b.char_count() > STATUS_LENGTH {
                // Not while it is being put in.
                glib::idle_add_local_once(glib::clone!(
                    #[weak] b,
                    move || b.delete(&mut b.iter_at_offset(STATUS_LENGTH), &mut b.end_iter())
                ));
            }
        }
    ));
    let editor = gtk::ScrolledWindow::builder().child(&text).min_content_height(180).max_content_height(320).propagate_natural_height(true).build();
    editor.add_css_class("status-editor");
    editor.set_overflow(gtk::Overflow::Hidden);

    let chosen = Rc::new(std::cell::Cell::new(0));
    let colors = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    colors.set_halign(gtk::Align::Center);
    let mut first: Option<gtk::ToggleButton> = None;
    for i in 0..STATUS_COLORS.len() {
        let swatch = gtk::ToggleButton::new();
        swatch.add_css_class("status-swatch");
        swatch.add_css_class(&format!("status-color-{i}"));
        let number = i + 1;
        let name = fl!("status-colour", number = number);
        swatch.set_tooltip_text(Some(&name));
        swatch.update_property(&[gtk::accessible::Property::Label(&name)]);
        swatch.connect_toggled(glib::clone!(
            #[weak] editor,
            #[strong] chosen,
            move |s| {
                let class = format!("status-color-{i}");
                if s.is_active() {
                    chosen.set(i);
                    editor.add_css_class(&class);
                } else {
                    editor.remove_css_class(&class);
                }
            }
        ));
        match &first {
            Some(f) => swatch.set_group(Some(f)),
            None => first = Some(swatch.clone()),
        }
        colors.append(&swatch);
    }
    if let Some(f) = first {
        f.set_active(true);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&editor);
    content.append(&colors);
    dialog.set_extra_child(Some(&content));
    text.grab_focus();
    if dialog.choose_future(Some(&ui.window)).await != "ok" {
        return None;
    }
    let b = text.buffer();
    let written: String = b.text(&b.start_iter(), &b.end_iter(), false).trim().chars().take(STATUS_LENGTH as usize).collect();
    (!written.is_empty()).then(|| (written, STATUS_COLORS[chosen.get()]))
}

type Audiences = glib::JoinHandle<serpents_core::Result<Option<Vec<StatusAudience>>>>;

/// The account's lists may take a moment: they are got while the user writes.
fn audiences(ui: &Rc<Ui>) -> Audiences {
    let backend = ui.backend.clone();
    glib::spawn_future_local(async move { backend.stories().supported()?.audiences().await })
}

/// Whom a status goes to: the account's lists and groups where it has some, else people.
async fn pick_audience(ui: &Rc<Ui>, known: Audiences) -> Option<Vec<String>> {
    let known = match known.await {
        Ok(Ok(Some(known))) => known,
        Ok(Ok(None)) => return pick_contacts(ui, &fl!("share-with"), &fl!("post"), true).await,
        Ok(Err(e)) => {
            log::warn!("audiences: {}", e.detail());
            ui.toast(e.message());
            return None;
        }
        Err(_) => return None,
    };
    let dialog = adw::AlertDialog::new(Some(&fl!("share-with")), None);
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", &fl!("post"));
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("ok", false);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let rows: Rc<Vec<(String, gtk::CheckButton)>> = Rc::new(known.into_iter().map(|a| {
        let people = fl!("audience-people", count = a.people);
        let (name, about) = match a.kind {
            AudienceKind::Mine => (fl!("my-status", stories = serpents_core::service::stories()), people),
            AudienceKind::List => (a.name, people),
            AudienceKind::Group => (a.name, fl!("audience-group", people = people.as_str())),
        };
        let check = gtk::CheckButton::new();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&name).as_str())
            .subtitle(about)
            .activatable_widget(&check)
            // Nobody would see it.
            .sensitive(a.people > 0)
            .build();
        row.add_prefix(&check);
        list.append(&row);
        (a.id, check)
    }).collect());
    for (_, check) in rows.iter() {
        check.connect_toggled(glib::clone!(
            #[weak] dialog,
            #[weak] rows,
            move |_| dialog.set_response_enabled("ok", rows.iter().any(|(_, c)| c.is_active()))
        ));
    }
    dialog.set_extra_child(Some(&gtk::ScrolledWindow::builder().min_content_height(300).child(&list).build()));
    if dialog.choose_future(Some(&ui.window)).await != "ok" {
        return None;
    }
    let chosen: Vec<String> = rows.iter().filter(|(_, c)| c.is_active()).map(|(id, _)| id.clone()).collect();
    (!chosen.is_empty()).then_some(chosen)
}

pub fn post_status(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let known = audiences(&ui);
            let Some((text, color)) = write_status(&ui).await else { return };
            let Some(audience) = pick_audience(&ui, known).await else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.stories().supported()?.post_text_status(&text, color, audience).await }
            ), |ui, _| ui.toast(fl!("status-posted", stories = serpents_core::service::stories())));
        }
    ));
}

pub fn post_media_status(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let filter = gtk::FileFilter::new();
            filter.add_mime_type("image/*");
            filter.add_mime_type("video/*");
            let dialog = gtk::FileDialog::builder().title(fl!("status-media-title", stories = serpents_core::service::stories())).default_filter(&filter).build();
            let Ok(file) = dialog.open_future(Some(&ui.window)).await else { return };
            let Some(path) = file.path() else { return };
            post_media(&ui, path).await;
        }
    ));
}

/// Asks for the rest, and posts a photo or video.
async fn post_media(ui: &Rc<Ui>, path: std::path::PathBuf) {
    let known = audiences(ui);
    let about = fl!("caption-body", stories = serpents_core::service::stories());
    let Some(written) = form(ui, &fl!("caption"), &about, &fl!("next"), &[(&fl!("caption"), "")]).await else { return };
    let caption = written.into_iter().next().filter(|c| !c.trim().is_empty());
    let Some(audience) = pick_audience(ui, known).await else { return };
    ui.toast(fl!("uploading-status", stories = serpents_core::service::stories()));
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        async move { backend.stories().supported()?.post_media_status(path, caption, audience).await }
    ), |ui, _| {
        ui.toast(fl!("status-posted", stories = serpents_core::service::stories()));
        ui.sidebar.reload_status(ui);
    });
}

// ------------------------------------------------------- composer extras

pub fn send_contact(ui: &Rc<Ui>, chat: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] chat,
        async move {
            let Some(v) = form(&ui, &fl!("share-contact"), "", &fl!("send"), &[(&fl!("name"), ""), (&fl!("phone-number"), "+")]).await else { return };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong(rename_to = name)] v[0],
                #[strong(rename_to = phone)] v[1],
                async move { backend.contact_cards().supported()?.send_contact(&chat, &name, &phone).await }
            ), |_, _| {});
        }
    ));
}

pub fn send_location(ui: &Rc<Ui>, chat: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] chat,
        async move {
            let Some(v) = form(&ui, &fl!("share-location"), &fl!("share-location-body", app = crate::app_name()), &fl!("send"), &[(&fl!("latitude"), ""), (&fl!("longitude"), ""), (&fl!("place-name-optional"), "")]).await else { return };
            let (Ok(lat), Ok(lon)) = (v[0].trim().replace(',', ".").parse::<f64>(), v[1].trim().replace(',', ".").parse::<f64>()) else {
                ui.toast(fl!("invalid-coordinates"));
                return;
            };
            let name = (!v[2].is_empty()).then(|| v[2].clone());
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.locations().supported()?.send_location(&chat, lat, lon, name).await }
            ), |_, _| {});
        }
    ));
}

pub fn create_poll(ui: &Rc<Ui>, chat: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] chat,
        async move {
            let dialog = adw::AlertDialog::new(Some("Create poll"), None);
            dialog.add_response("cancel", &fl!("cancel"));
            dialog.add_response("ok", &fl!("send"));
            dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            let group = adw::PreferencesGroup::new();
            let question = adw::EntryRow::builder().title(fl!("question")).build();
            group.add(&question);
            let options: Vec<adw::EntryRow> = (1..=6)
                .map(|i| {
                    let r = adw::EntryRow::builder().title(fl!("poll-option", number = i)).build();
                    group.add(&r);
                    r
                })
                .collect();
            let multi = adw::SwitchRow::builder().title(fl!("allow-multiple-answers")).active(true).build();
            group.add(&multi);
            dialog.set_extra_child(Some(&group));
            if dialog.choose_future(Some(&ui.window)).await != "ok" {
                return;
            }
            let opts: Vec<String> = options.iter().map(|o| o.text().to_string()).filter(|o| !o.trim().is_empty()).collect();
            if question.text().is_empty() || opts.len() < 2 {
                ui.toast(fl!("poll-needs-options"));
                return;
            }
            let m = multi.is_active();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[to_owned(rename_to = q)] question.text(),
                async move { backend.polls().supported()?.create_poll(&chat, &q, opts, m).await }
            ), |_, _| {});
        }
    ));
}

pub fn create_event(ui: &Rc<Ui>, chat: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] chat,
        async move {
            let tomorrow = glib::DateTime::now_local().ok().and_then(|d| d.add_days(1).ok());
            let default_start = tomorrow.and_then(|d| d.format("%Y-%m-%d 18:00").ok()).map(|s| s.to_string()).unwrap_or_default();
            let dialog = adw::AlertDialog::new(Some("Create event"), None);
            dialog.add_response("cancel", &fl!("cancel"));
            dialog.add_response("ok", &fl!("send"));
            dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            let group = adw::PreferencesGroup::new();
            let name = adw::EntryRow::builder().title(fl!("event-name")).build();
            let desc = adw::EntryRow::builder().title(fl!("description-optional")).build();
            let start = adw::EntryRow::builder().title(fl!("event-start")).text(&default_start).build();
            let end = adw::EntryRow::builder().title(fl!("event-end")).build();
            let location = adw::EntryRow::builder().title(fl!("location-optional")).build();
            let call = adw::SwitchRow::builder().title(fl!("add-call-link", service = crate::service_name())).build();
            for r in [name.upcast_ref::<gtk::Widget>(), desc.upcast_ref(), start.upcast_ref(), end.upcast_ref(), location.upcast_ref(), call.upcast_ref()] {
                group.add(r);
            }
            dialog.set_extra_child(Some(&group));
            if dialog.choose_future(Some(&ui.window)).await != "ok" {
                return;
            }
            let parse = |s: &str| -> Option<i64> {
                let (date, time) = s.trim().split_once(' ')?;
                let mut d = date.split('-').map(|x| x.parse::<i32>().ok());
                let mut t = time.split(':').map(|x| x.parse::<i32>().ok());
                let dt = glib::DateTime::from_local(d.next()??, d.next()??, d.next()??, t.next()??, t.next()??, 0.0).ok()?;
                Some(dt.to_unix())
            };
            let Some(start_ts) = parse(&start.text()) else {
                ui.toast(fl!("invalid-start-time"));
                return;
            };
            let end_ts = parse(&end.text());
            let opt = |r: &adw::EntryRow| (!r.text().is_empty()).then(|| r.text().to_string());
            let (n, d, l, c) = (name.text().to_string(), opt(&desc), opt(&location), call.is_active());
            let event = serpents_core::NewEvent { name: n, description: d, start: start_ts, end: end_ts, location: l, with_call_link: c };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.events().supported()?.create_event(&chat, event).await }
            ), |_, _| {});
        }
    ));
}

pub fn forward(ui: &Rc<Ui>, key: &MsgKey) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[strong] key,
        async move {
            let Some(targets) = pick_contacts(&ui, &fl!("forward-to"), &fl!("forward"), true).await else { return };
            for t in targets {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] key,
                    async move { backend.forward(&key, &t).await }
                ), |_, _| {});
            }
            ui.toast(fl!("forwarded"));
        }
    ));
}

/// Who voted for what in a poll, one group per option.
pub fn poll_votes(ui: &Rc<Ui>, key: &serpents_core::MsgKey) {
    let Ok(Some(m)) = ui.backend.store().message(&key.chat, &key.id) else { return };
    let serpents_core::Content::Poll { question, .. } = &m.content else { return };
    let page = adw::PreferencesPage::new();
    let voters: std::collections::HashSet<&String> = m.poll_tally.iter().flat_map(|t| &t.voters).collect();
    let summary = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(question).as_str())
        .description(match voters.len() {
            0 => fl!("poll-no-votes"),
            n => fl!("poll-people-voted", count = n),
        })
        .build();
    page.add(&summary);
    for t in &m.poll_tally {
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&t.option).as_str())
            .description(fl!("poll-votes", count = t.voters.len()))
            .build();
        let mut people: Vec<(String, String)> = t
            .voters
            .iter()
            .map(|v| {
                let name = if v == ME { fl!("you") } else { ui.backend.store().display_name(v) };
                (v.clone(), name)
            })
            .collect();
        // You first, then by name.
        people.sort_by_key(|(v, name)| (v != ME, name.to_lowercase()));
        for (jid, name) in people {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name).as_str()).build();
            let who = if jid == ME { ui.own_jid.borrow().clone().unwrap_or_default() } else { jid };
            row.add_prefix(&crate::avatars::avatar(ui, &who, &name, 32));
            if !who.is_empty() && !util::is_me(ui, &who) {
                row.set_activatable(true);
                row.set_tooltip_text(Some(&fl!("contact-info")));
                row.connect_activated(glib::clone!(
                    #[strong] ui,
                    move |_| crate::chat_info::show_of(&ui, &who)
                ));
            }
            group.add(&row);
        }
        page.add(&group);
    }
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    let dialog = adw::Dialog::builder()
        .title(fl!("poll-votes-title"))
        .content_width(420)
        .content_height(560)
        .child(&toolbar)
        .build();
    dialog.present(Some(&ui.window));
    // Votes the phone has and the app does not (a poll from history).
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong] key,
        async move {
            let _ = backend.refresh_from_phone(&key.chat, &key.id).await;
        }
    ));
}

/// How far a message of ours got with someone, the furthest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reached {
    Played,
    Read,
    Delivered,
    /// On its way: that phone was off since, say.
    Sent,
}

/// Everyone a message of ours went to, by how far it got, each with when.
fn reached(ui: &Ui, m: &ChatMessage) -> std::collections::BTreeMap<Reached, Vec<(String, i64)>> {
    use serpents_core::MessageStatus as S;
    let store = ui.backend.store();
    let mut by_state = std::collections::BTreeMap::<Reached, Vec<(String, i64)>>::new();
    let receipts = store.receipts(&m.key.chat, &m.key.id).unwrap_or_default();
    // Only what can be listened to is played.
    let plays = matches!(m.content, serpents_core::Content::Audio { .. }) || m.content.is_view_once();
    for r in &receipts {
        let (state, when) = match r {
            r if plays && r.played > 0 => (Reached::Played, r.played),
            r if r.read > 0 => (Reached::Read, r.read),
            r if r.played > 0 => (Reached::Read, r.played),
            r => (Reached::Delivered, r.delivered),
        };
        by_state.entry(state).or_default().push((r.who.clone(), when));
    }
    let known = |jid: &str| receipts.iter().any(|r| store.same_person(&r.who, jid));
    let kind = store.kind_of(&m.key.chat);
    if kind == ChatKind::Status {
        // Seen or not, that is all there is to say.
        let mut seen: Vec<(String, i64)> =
            receipts.iter().filter(|r| r.played.max(r.read) > 0).map(|r| (r.who.clone(), r.played.max(r.read))).collect();
        seen.dedup_by(|a, b| store.same_person(&a.0, &b.0));
        let mut rest: Vec<(String, i64)> = Vec::new();
        for to in store.status_audience(&m.key.id).unwrap_or_default() {
            let members = if store.kind_of(&to) == ChatKind::Group { store.members_of(&to).unwrap_or_default() } else { vec![to] };
            for who in members {
                if !util::is_me(ui, &who) && !seen.iter().chain(&rest).any(|(w, _)| store.same_person(w, &who)) {
                    rest.push((who, 0));
                }
            }
        }
        return [(Reached::Read, seen), (Reached::Sent, rest)].into_iter().filter(|(_, p)| !p.is_empty()).collect();
    }
    if kind == ChatKind::Group {
        for member in store.members_of(&m.key.chat).unwrap_or_default() {
            if !util::is_me(ui, &member) && !known(&member) {
                by_state.entry(Reached::Sent).or_default().push((member, 0));
            }
        }
    } else if receipts.is_empty() && !matches!(m.status, S::Pending | S::Failed) {
        // From before the app was linked: the state without the time.
        let state = match m.status {
            S::Played if plays => Reached::Played,
            S::Read | S::Played => Reached::Read,
            S::Delivered => Reached::Delivered,
            _ => Reached::Sent,
        };
        by_state.entry(state).or_default().push((m.key.chat.clone(), 0));
    }
    by_state
}

/// How many have seen a status of ours.
pub fn viewers(ui: &Ui, m: &ChatMessage) -> usize {
    reached(ui, m).get(&Reached::Read).map_or(0, Vec::len)
}

pub fn message_info(ui: &Rc<Ui>, m: &ChatMessage) {
    let page = adw::PreferencesPage::new();
    let person = |jid: &str, subtitle: &str| {
        let me = jid == ME || util::is_me(ui, jid);
        let name = if me { fl!("you") } else { ui.backend.store().display_name(jid) };
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name).as_str()).build();
        if !subtitle.is_empty() {
            row.set_subtitle(&glib::markup_escape_text(subtitle));
        }
        let own = ui.own_jid.borrow().clone();
        let jid = if me { own.unwrap_or_default() } else { jid.to_string() };
        row.add_prefix(&crate::avatars::avatar(ui, &jid, &name, 32));
        row
    };

    let about = adw::PreferencesGroup::new();
    let sent = adw::ActionRow::builder()
        .title(if m.key.from_me { fl!("message-info-sent") } else { fl!("message-info-received") })
        .subtitle(util::format_time(m.timestamp))
        .build();
    if m.key.from_me {
        sent.add_suffix(&util::ticks(m.status));
    }
    about.add(&sent);
    if m.edited {
        about.add(&adw::ActionRow::builder().title(fl!("message-info-edited")).build());
    }
    page.add(&about);

    if m.key.from_me {
        for (state, people) in reached(ui, m) {
            let status = ui.backend.store().kind_of(&m.key.chat) == ChatKind::Status;
            let state = match state {
                Reached::Read if status => fl!("status-viewed-by"),
                Reached::Sent if status => fl!("status-not-viewed"),
                Reached::Played => fl!("message-info-played"),
                Reached::Read => fl!("status-read"),
                Reached::Delivered => fl!("status-delivered"),
                Reached::Sent => fl!("message-info-waiting"),
            };
            let title = if status || ui.backend.store().kind_of(&m.key.chat) == ChatKind::Group { format!("{state} · {}", people.len()) } else { state };
            let group = adw::PreferencesGroup::builder().title(title).build();
            for (who, when) in people {
                group.add(&person(&who, &if when > 0 { util::format_time(when) } else { String::new() }));
            }
            page.add(&group);
        }
    }
    if !m.reactions.is_empty() {
        let group = adw::PreferencesGroup::builder().title(fl!("message-info-reactions")).build();
        for r in &m.reactions {
            let row = person(&r.sender, "");
            let emoji = gtk::Label::new(Some(&r.emoji));
            emoji.add_css_class("title-3");
            row.add_suffix(&emoji);
            group.add(&row);
        }
        page.add(&group);
    }
    for t in m.poll_tally.iter().filter(|t| !t.voters.is_empty()) {
        let group = adw::PreferencesGroup::builder().title(glib::markup_escape_text(&t.option).as_str()).build();
        for voter in &t.voters {
            group.add(&person(voter, ""));
        }
        page.add(&group);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    adw::Dialog::builder()
        .title(if ui.backend.store().kind_of(&m.key.chat) == ChatKind::Status { fl!("my-status", stories = serpents_core::service::stories()) } else { fl!("message-info") })
        .content_width(420)
        .content_height(560)
        .child(&view)
        .build()
        .present(Some(&ui.window));
}

pub fn starred_messages(ui: &Rc<Ui>) {
    let messages = ui.backend.store().starred().unwrap_or_default();
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    for m in &messages {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&util::one_line(&m.preview())).as_str())
            .title_lines(2)
            .subtitle(format!("{} · {}", ui.backend.store().display_name(&m.key.chat), util::format_time(m.timestamp)))
            .activatable(true)
            .build();
        row.set_widget_name(&m.key.chat);
        list.append(&row);
    }
    if messages.is_empty() {
        list.append(&adw::ActionRow::builder().title(fl!("no-starred-messages")).build());
    }
    let dialog = adw::Dialog::builder()
        .title(fl!("starred-messages"))
        .content_width(480)
        .content_height(520)
        .child(&{
            let tv = adw::ToolbarView::new();
            tv.add_top_bar(&adw::HeaderBar::new());
            tv.set_content(Some(&gtk::ScrolledWindow::builder().child(&adw::Clamp::builder().child(&list).margin_top(12).margin_bottom(12).build()).build()));
            tv
        })
        .build();
    list.connect_row_activated(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        move |_, row| {
            dialog.close();
            ui.chat.open(&ui, &row.widget_name());
        }
    ));
    dialog.present(Some(&ui.window));
}

// --------------------------------------------------------- chat / groups

/// Contact or group info (one window for both, see [`crate::chat_info`]).
pub fn chat_info(ui: &Rc<Ui>, jid: &str) {
    crate::chat_info::show(ui, jid);
}

/// The group-only parts of the info window: permissions, invite link, members,
/// name and description (editable), exit. Added to `page` below the shared parts.
pub(crate) fn add_group_sections(ui: &Rc<Ui>, page: &adw::PreferencesPage, info: &serpents_core::GroupInfo) {
    let store = ui.backend.store();
    let is_me = |jid: &str| store.is_me(jid);
    let change = ui.backend.groups().is_some_and(|g| g.can_change_groups());
    let i_am_admin = change && info.participants.iter().any(|p| p.admin && is_me(&p.jid));

    // You, then the admins (owner first), contacts, people with a name of
    // their own, and last those known only by their number; by name within each.
    let rank = |p: &serpents_core::Participant| {
        if is_me(&p.jid) {
            0
        } else if p.super_admin {
            1
        } else if p.admin {
            2
        } else if store.saved_name(&p.jid).is_some() {
            3
        } else if store.push_name(&p.jid).is_some() {
            4
        } else {
            5
        }
    };
    let mut participants: Vec<(u8, &serpents_core::Participant)> = info.participants.iter().map(|p| (rank(p), p)).collect();
    participants.sort_by_cached_key(|(r, p)| (*r, p.name.to_lowercase()));

    // Editing name and description: after the members, so no text field is
    // the first thing in the window (and none takes the focus on opening).
    let about = adw::PreferencesGroup::builder().title(fl!("edit-group")).build();
    let subject = adw::EntryRow::builder().title(fl!("name")).text(&info.subject).show_apply_button(true).build();
    let desc = adw::EntryRow::builder().title(fl!("description")).text(info.description.clone().unwrap_or_default()).show_apply_button(true).build();
    about.add(&subject);
    about.add(&desc);

    let settings = adw::PreferencesGroup::builder().title(fl!("group-permissions")).build();
    let announce = adw::SwitchRow::builder().title(fl!("only-admins-send")).active(info.announce_only).sensitive(i_am_admin).build();
    let locked = adw::SwitchRow::builder().title(fl!("only-admins-edit")).active(info.locked).sensitive(i_am_admin).build();
    let approval = adw::SwitchRow::builder().title(fl!("approve-new-members")).active(info.approval_required).sensitive(i_am_admin).build();
    let timer = adw::ActionRow::builder().title(fl!("disappearing-messages")).subtitle(timer_label(info.ephemeral)).build();
    for r in [announce.upcast_ref::<gtk::Widget>(), locked.upcast_ref(), approval.upcast_ref(), timer.upcast_ref()] {
        settings.add(r);
    }
    page.add(&settings);

    let invite = adw::PreferencesGroup::builder().title(fl!("invite-link")).build();
    let get_link = adw::ButtonRow::builder().title(fl!("copy-invite-link")).build();
    let reset_link = adw::ButtonRow::builder().title(fl!("reset-invite-link")).build();
    invite.add(&get_link);
    invite.add(&reset_link);
    invite.set_visible(change);
    page.add(&invite);

    let members = adw::PreferencesGroup::builder().title(fl!("member-count", count = info.participants.len())).build();
    // A search among them, behind a button beside their number.
    let find = gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text(fl!("search-members")).valign(gtk::Align::Center).build();
    find.add_css_class("flat");
    members.set_header_suffix(Some(&find));
    let query = gtk::SearchEntry::builder().placeholder_text(fl!("search-members")).margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    let query_row = adw::PreferencesRow::builder().child(&query).activatable(false).focusable(false).title(fl!("search-members")).visible(false).build();
    members.add(&query_row);
    let nobody = adw::ActionRow::builder().title(fl!("no-members-found")).sensitive(false).visible(false).build();
    members.add(&nobody);
    // Each with what they are found by.
    let mut rows: Vec<(adw::ActionRow, serpents_core::SavedContact)> = Vec::new();
    let add_members = adw::ButtonRow::builder().title(fl!("add-members")).start_icon_name("list-add-symbolic").build();
    add_members.set_visible(change);
    members.add(&add_members);
    for (r, p) in participants {
        let me = r == 0;
        let known = serpents_core::SavedContact {
            jid: p.jid.clone(),
            name: if me { fl!("you") } else { p.name.clone() },
            number: store.phone_number(&p.jid).filter(|n| *n != p.name).unwrap_or_default(),
            chosen: store.push_name(&p.jid).filter(|_| store.saved_name(&p.jid).is_none()).unwrap_or_default(),
        };
        // The name they gave themselves, if theirs is only a number here.
        let chosen = Some(&known.chosen).filter(|c| !me && !c.is_empty() && !known.name.contains(c.as_str())).map(|c| format!("~{c}"));
        let role = if p.super_admin { Some(fl!("group-owner")) } else if p.admin { Some(fl!("group-admin")) } else { None };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&known.name).as_str())
            .subtitle(glib::markup_escape_text(&[role, chosen].into_iter().flatten().collect::<Vec<_>>().join(" · ")).as_str())
            .build();
        rows.push((row.clone(), known));
        // Our own picture shows in full size: there is no contact info of ours.
        row.add_prefix(&if me {
            crate::avatars::avatar_clickable(ui, &p.jid, &p.name, 32)
        } else {
            crate::avatars::avatar_opening_info(ui, &p.jid, &p.name, 32)
        });
        if !me {
            row.set_activatable(true);
            row.connect_activated(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = j)] p.jid,
                move |_| crate::chat_info::show_of(&ui, &j)
            ));
        }
        if i_am_admin && !me {
            let menu = gtk::gio::Menu::new();
            menu.append(Some(&if p.admin { fl!("dismiss-as-admin") } else { fl!("make-group-admin") }), Some("member.admin"));
            menu.append(Some(&fl!("remove")), Some("member.remove"));
            let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&menu).valign(gtk::Align::Center).build();
            button.add_css_class("flat");
            let group = gtk::gio::SimpleActionGroup::new();
            let make = gtk::gio::SimpleAction::new("admin", None);
            let admin = p.admin;
            make.connect_activate(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = g)] info.jid,
                #[strong(rename_to = m)] p.jid,
                move |_, _| {
                    let action = if admin { GroupAction::Demote(vec![m.clone()]) } else { GroupAction::Promote(vec![m.clone()]) };
                    group_action(&ui, &g, action, fl!("updated"));
                }
            ));
            let remove = gtk::gio::SimpleAction::new("remove", None);
            remove.connect_activate(glib::clone!(
                #[strong] ui,
                #[strong(rename_to = g)] info.jid,
                #[strong(rename_to = m)] p.jid,
                move |_, _| group_action(&ui, &g, GroupAction::Remove(vec![m.clone()]), fl!("removed"))
            ));
            group.add_action(&make);
            group.add_action(&remove);
            button.insert_action_group("member", Some(&group));
            row.add_suffix(&button);
        }
        members.add(&row);
    }
    page.add(&members);
    query.connect_search_changed(glib::clone!(
        #[weak] add_members,
        #[weak] nobody,
        move |query| {
            let text = query.text().trim().to_lowercase();
            add_members.set_visible(change && text.is_empty());
            let mut found = false;
            for (row, who) in &rows {
                let shown = text.is_empty() || who.matches(&text);
                row.set_visible(shown);
                found |= shown;
            }
            nobody.set_visible(!found);
        }
    ));
    find.connect_toggled(glib::clone!(
        #[weak] query,
        #[weak] query_row,
        #[weak] members,
        move |find| {
            query_row.set_visible(find.is_active());
            query.set_text("");
            if !find.is_active() {
                return;
            }
            query.grab_focus();
            // The list goes up as far as it can, to have room for those found.
            members.add_tick_callback(|members, _| {
                let view = members.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
                if let Some((view, at)) = view.and_then(|v| Some((v.clone(), members.compute_bounds(&v)?))) {
                    let adj = view.vadjustment();
                    adj.set_value(adj.value() + f64::from(at.y()) - 12.0);
                }
                glib::ControlFlow::Break
            });
        }
    ));
    // Escape ends the search, not the window.
    query.connect_stop_search(glib::clone!(
        #[weak] find,
        move |_| find.set_active(false)
    ));
    about.set_visible(change);
    page.add(&about);

    let danger = adw::PreferencesGroup::new();
    let leave = adw::ButtonRow::builder().title(fl!("exit-group")).build();
    leave.add_css_class("destructive-action");
    danger.add(&leave);
    danger.set_visible(change);
    page.add(&danger);

    let jid = info.jid.clone();
    subject.connect_apply(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |e| group_action(&ui, &jid, GroupAction::Subject(e.text().to_string()), fl!("name-changed"))
    ));
    desc.connect_apply(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |e| group_action(&ui, &jid, GroupAction::Description(Some(e.text().to_string())), fl!("description-changed"))
    ));
    announce.connect_active_notify(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |s| group_action(&ui, &jid, GroupAction::AnnounceOnly(s.is_active()), fl!("saved"))
    ));
    locked.connect_active_notify(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |s| group_action(&ui, &jid, GroupAction::Locked(s.is_active()), fl!("saved"))
    ));
    approval.connect_active_notify(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |s| group_action(&ui, &jid, GroupAction::ApprovalRequired(s.is_active()), fl!("saved"))
    ));
    for (row, reset) in [(get_link, false), (reset_link, true)] {
        row.connect_activated(glib::clone!(
            #[strong] ui,
            #[strong] jid,
            move |_| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    async move { backend.groups().supported()?.group_action(&jid, GroupAction::InviteLink { reset }).await }
                ), |ui, link| {
                    if let Some(link) = link {
                        ui.window.clipboard().set_text(&link);
                        ui.toast(fl!("copied", text = link.as_str()));
                    }
                });
            }
        ));
    }
    add_members.connect_activated(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] jid,
                async move {
                    if let Some(ms) = pick_contacts(&ui, &fl!("add-members"), &fl!("add"), true).await {
                        group_action(&ui, &jid, GroupAction::Add(ms), fl!("members-added"));
                    }
                }
            ));
        }
    ));
    leave.connect_activated(glib::clone!(
        #[strong] ui,
        #[strong] jid,
        move |_| confirm_leave_group(&ui, &jid)
    ));
}

pub(crate) fn group_action(ui: &Rc<Ui>, jid: &str, action: GroupAction, done: impl Into<String>) {
    let done: String = done.into();
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] jid,
        async move { backend.groups().supported()?.group_action(&jid, action).await }
    ), move |ui, _| ui.toast(done));
}

pub fn community_info(ui: &Rc<Ui>, jid: &str) {
    let jid = jid.to_string();
    let name = ui.backend.store().chat(&jid).ok().flatten().map(|c| c.name).unwrap_or_default();
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[strong] jid,
        async move { backend.communities().supported()?.community_subgroups(&jid).await }
    ), move |ui, subs| {
        let page = adw::PreferencesPage::new();
        let groups = adw::PreferencesGroup::builder().title(fl!("groups-in-community")).build();
        for (gjid, subject) in &subs {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(subject).as_str()).activatable(true).build();
            row.add_prefix(&crate::avatars::avatar(ui, gjid, subject, 32));
            row.connect_activated(glib::clone!(
                #[strong] ui,
                #[strong] gjid,
                move |r| {
                    if let Some(d) = r.ancestor(adw::PreferencesDialog::static_type()) {
                        d.downcast::<adw::PreferencesDialog>().unwrap().close();
                    }
                    ui.chat.open(&ui, &gjid);
                }
            ));
            groups.add(&row);
        }
        let new_group = adw::ButtonRow::builder().title(fl!("new-group-in-community")).start_icon_name("list-add-symbolic").build();
        groups.add(&new_group);
        page.add(&groups);
        let danger = adw::PreferencesGroup::new();
        let deactivate = adw::ButtonRow::builder().title(fl!("deactivate-community")).build();
        deactivate.add_css_class("destructive-action");
        danger.add(&deactivate);
        page.add(&danger);

        new_group.connect_activated(glib::clone!(
            #[strong] ui,
            #[strong] jid,
            move |_| {
                glib::spawn_future_local(glib::clone!(
                    #[strong] ui,
                    #[strong] jid,
                    async move {
                        let Some(v) = form(&ui, &fl!("new-group-in-community"), "", &fl!("create"), &[(&fl!("group-name"), "")]).await else { return };
                        ui.spawn(glib::clone!(
                            #[strong(rename_to = backend)] ui.backend,
                            #[strong(rename_to = name)] v[0],
                            async move { backend.communities().supported()?.create_subgroup(&jid, &name).await }
                        ), |ui, _| ui.toast(fl!("group-created")));
                    }
                ));
            }
        ));
        let j = jid;
        deactivate.connect_activated(glib::clone!(
            #[strong] ui,
            move |_| {
                glib::spawn_future_local(glib::clone!(
                    #[strong] ui,
                    #[strong] j,
                    async move {
                        if confirm(&ui, &fl!("deactivate-community-confirm"), &fl!("deactivate-community-body"), &fl!("deactivate")).await {
                            ui.spawn(glib::clone!(
                                #[strong(rename_to = backend)] ui.backend,
                                async move { backend.communities().supported()?.deactivate_community(&j).await }
                            ), |ui, _| {
                                ui.toast(fl!("community-deactivated"));
                                ui.sidebar.reload(ui);
                            });
                        }
                    }
                ));
            }
        ));
        let dialog = adw::PreferencesDialog::builder().title(name.as_str()).build();
        dialog.add(&page);
        dialog.present(Some(&ui.window));
    });
}

/// Members shown as pictures in the join dialog; the rest as "+N".
const MEMBER_PICTURES: usize = 3;

/// A group of a community we are not in: what it is, and whether to join.
pub fn join_community_group(ui: &Rc<Ui>, community: &str, group: &str) {
    let name = ui
        .sidebar
        .community_group_name(community, group)
        .unwrap_or_else(|| ui.backend.store().display_name(group));
    let dialog = adw::AlertDialog::new(Some(&name), None);
    dialog.add_responses(&[("cancel", &fl!("cancel")), ("join", &fl!("join-group"))]);
    dialog.set_response_appearance("join", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("join"));
    dialog.set_close_response("cancel");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let picture = crate::avatars::avatar(ui, group, &name, 96);
    picture.set_halign(gtk::Align::Center);
    content.append(&picture);
    let details = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let spinner = adw::Spinner::new();
    spinner.set_size_request(32, 32);
    details.append(&spinner);
    content.append(&details);
    dialog.set_extra_child(Some(&content));

    let details2 = details.downgrade();
    let dialog2 = dialog.downgrade();
    glib::spawn_future_local(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned(rename_to = c)] community,
        #[to_owned(rename_to = g)] group,
        #[strong] ui,
        async move {
            let preview = async { backend.communities().supported()?.community_group_preview(&c, &g).await }.await;
            let (Some(details), Some(dialog)) = (details2.upgrade(), dialog2.upgrade()) else { return };
            while let Some(child) = details.first_child() {
                details.remove(&child);
            }
            match preview {
                Ok(p) => fill_group_preview(&ui, &dialog, &details, &p),
                Err(e) => {
                    log::warn!("the details of a group: {}", e.detail());
                    let l = gtk::Label::new(Some(&e.message()));
                    l.set_wrap(true);
                    l.add_css_class("dim-label");
                    details.append(&l);
                }
            }
        }
    ));

    dialog.connect_response(Some("join"), glib::clone!(
        #[strong] ui,
        #[to_owned] community,
        #[to_owned] group,
        move |_, _| {
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] community,
                #[strong] group,
                async move { backend.communities().supported()?.join_community_group(&community, &group).await }
            ), glib::clone!(
                #[strong] community,
                move |ui, outcome| {
                    ui.sidebar.forget_community_groups(&community);
                    ui.sidebar.reload(ui);
                    match outcome {
                        serpents_core::JoinOutcome::Joined(jid) => {
                            ui.toast(fl!("joined-group"));
                            ui.chat.open(ui, &jid);
                        }
                        serpents_core::JoinOutcome::Requested => ui.toast(fl!("join-requested")),
                    }
                }
            ));
        }
    ));
    dialog.present(Some(&ui.window));
}

/// The join dialog's details: who made the group and when, what it is about,
/// and its members (contacts first) as pictures.
fn fill_group_preview(ui: &Rc<Ui>, dialog: &adw::AlertDialog, details: &gtk::Box, p: &serpents_core::GroupPreview) {
    if !p.name.is_empty() {
        dialog.set_heading(Some(&p.name));
    }
    let store = ui.backend.store();
    let mut lines = Vec::new();
    match (&p.creator, p.created) {
        (Some(who), Some(when)) => lines.push(fl!("group-created-by-on", name = store.display_name(who), date = util::format_day(when))),
        (Some(who), None) => lines.push(fl!("group-created-by", name = store.display_name(who))),
        (None, Some(when)) => lines.push(fl!("group-created-on", date = util::format_day(when))),
        (None, None) => {}
    }
    if !lines.is_empty() {
        let l = gtk::Label::new(Some(&lines.join("\n")));
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        details.append(&l);
    }
    if let Some(d) = &p.description {
        let l = gtk::Label::new(Some(d));
        l.set_wrap(true);
        l.set_max_width_chars(40);
        l.set_justify(gtk::Justification::Center);
        l.add_css_class("dim-label");
        details.append(&l);
    }
    // Contacts first, as WhatsApp shows them; we are not in it yet.
    let mut members: Vec<&String> = p.members.iter().filter(|m| !util::is_me(ui, m)).collect();
    members.sort_by_key(|m| store.saved_name(m).is_none());
    let shown: Vec<&String> = members.iter().take(MEMBER_PICTURES).copied().collect();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.set_halign(gtk::Align::Center);
    for m in &shown {
        let name = store.display_name(m);
        let a = crate::avatars::avatar(ui, m, &name, 40);
        a.set_tooltip_text(Some(&name));
        line.append(&a);
    }
    let rest = (p.count as usize).saturating_sub(shown.len());
    if rest > 0 {
        let more = gtk::Label::new(Some(&format!("+{rest}")));
        more.add_css_class("heading");
        more.add_css_class("member-count");
        more.set_valign(gtk::Align::Center);
        line.append(&more);
    }
    if !shown.is_empty() || rest > 0 {
        let title = gtk::Label::new(Some(&fl!("group-member-count", count = p.count)));
        title.add_css_class("caption-heading");
        title.add_css_class("dim-label");
        details.append(&title);
        details.append(&line);
    }
}

pub fn confirm_delete_chat(ui: &Rc<Ui>, jid: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            if confirm(&ui, &fl!("delete-chat-confirm"), &fl!("delete-chat-body"), &fl!("delete")).await {
                // At once: the service may take a moment.
                ui.chat.forget(&ui, &jid);
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    async move { backend.chat_action(&jid, ChatAction::Delete).await }
                ), |ui, _| ui.sidebar.reload(ui));
            }
        }
    ));
}

pub fn confirm_leave_group(ui: &Rc<Ui>, jid: &str) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            if confirm(&ui, &fl!("exit-group-confirm"), &fl!("exit-group-body"), &fl!("exit")).await {
                group_action(&ui, &jid, GroupAction::Leave, fl!("you-left-group"));
            }
        }
    ));
}

pub fn logout(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            if confirm(&ui, &fl!("log-out-confirm"), &fl!("log-out-body", app = crate::app_name()), &fl!("log-out")).await {
                // The new QR code follows as soon as the fresh session is up.
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    async move { backend.logout().await }
                ), |ui, _| ui.show_relink());
            }
        }
    ));
}

// ------------------------------------------------------------------ lists

pub fn new_list(ui: &Rc<Ui>, chats: Vec<String>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(v) = form(&ui, &fl!("new-list-title"), &fl!("new-list-body"), &fl!("next"), &[(&fl!("list-name"), "")]).await else { return };
            let name = v[0].trim().to_string();
            if name.is_empty() {
                return;
            }
            let chats = if chats.is_empty() { pick_chats(&ui, &fl!("chats-in-list")).await.unwrap_or_default() } else { chats };
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                async move { backend.folders().supported()?.create_list(&name, chats).await }
            ), |ui, _| ui.toast(fl!("list-created")));
        }
    ));
}

/// Chat picker (all chats, including groups).
async fn pick_chats(ui: &Rc<Ui>, heading: &str) -> Option<Vec<String>> {
    let chats = ui.backend.store().chats().unwrap_or_default();
    let dialog = adw::AlertDialog::new(Some(heading), None);
    dialog.add_response("cancel", &fl!("cancel"));
    dialog.add_response("ok", &fl!("done"));
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    let mut checks = Vec::new();
    for c in chats.iter().filter(|c| matches!(c.kind, ChatKind::Direct | ChatKind::Group)) {
        let check = gtk::CheckButton::new();
        let name = crate::sidebar::display_name(ui, c);
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name).as_str()).activatable_widget(&check).build();
        row.add_prefix(&check);
        list.append(&row);
        checks.push((c.jid.clone(), check));
    }
    dialog.set_extra_child(Some(&gtk::ScrolledWindow::builder().min_content_height(360).child(&list).build()));
    if dialog.choose_future(Some(&ui.window)).await != "ok" {
        return None;
    }
    Some(checks.into_iter().filter(|(_, c)| c.is_active()).map(|(j, _)| j).collect())
}

pub fn manage_lists(ui: &Rc<Ui>) {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title(fl!("chat-lists"))
        .description(fl!("chat-lists-description", service = crate::service_name()))
        .build();
    let create = adw::ButtonRow::builder().title(fl!("new-list-title")).start_icon_name("list-add-symbolic").build();
    group.add(&create);
    for l in ui.backend.folders().map(|f| f.lists()).unwrap_or_default() {
        let row = adw::EntryRow::builder().title(fl!("chat-count", count = l.chats.len())).text(&l.name).show_apply_button(true).build();
        row.connect_apply(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = id)] l.id,
            move |e| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] id,
                    #[to_owned(rename_to = name)] e.text(),
                    async move { backend.folders().supported()?.rename_list(&id, &name).await }
                ), |ui, _| ui.toast(fl!("list-renamed")));
            }
        ));
        let delete = gtk::Button::from_icon_name("user-trash-symbolic");
        delete.add_css_class("flat");
        delete.set_valign(gtk::Align::Center);
        delete.connect_clicked(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = id)] l.id,
            #[strong] row,
            move |_| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] id,
                    async move { backend.folders().supported()?.delete_list(&id).await }
                ), glib::clone!(
                    #[strong] row,
                    move |ui, _| {
                        row.set_visible(false);
                        ui.toast(fl!("list-deleted"));
                    }
                ));
            }
        ));
        row.add_suffix(&delete);
        group.add(&row);
    }
    page.add(&group);
    let dialog = adw::PreferencesDialog::builder().title(fl!("chat-lists")).build();
    dialog.add(&page);
    create.connect_activated(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        move |_| {
            dialog.close();
            new_list(&ui, Vec::new());
        }
    ));
    dialog.present(Some(&ui.window));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serpents_core::theme::Color;

    #[test]
    fn posted_texts_are_white() {
        let css = include_str!("style.css");
        for (i, c) in STATUS_COLORS.iter().enumerate() {
            let c = Color::from_u32(*c);
            assert_eq!(c.readable_text(), Color::rgb(255, 255, 255));
            assert!(css.contains(&format!(".status-color-{i} {{ background: {c}; color: white; }}")), "{i}");
        }
        assert!(!css.contains(&format!(".status-color-{} ", STATUS_COLORS.len())));
    }
}
