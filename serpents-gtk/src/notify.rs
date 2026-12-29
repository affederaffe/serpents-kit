//! Desktop notifications for messages and calls that arrive while the app is not
//! being looked at.
//!
//! They are sent as `GNotification`s: through the Notification portal in a
//! sandbox, GNOME's own service where there is one, and the freedesktop.org
//! service elsewhere. GNOME only shows them for installed applications (it
//! looks for the desktop entry).
//!
//! One notification stands for a chat, with its latest messages; it goes away
//! once the chat is read, here or on the phone.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use serpents_core::{CallInfo, CallResult, ChatKind, ChatMessage, ChatSummary, Content, Notice, PrivacyConfig};

use crate::i18n::fl;
use crate::{Ui, util};

/// Messages older than this on arrival were sent while the app was offline. They
/// come in quick succession, so they are announced together when all are there.
const LATE_SECS: i64 = 120;
const LATE_SETTLE: Duration = Duration::from_secs(3);
/// With late messages in more chats than this, one notification stands for all.
const LATE_CHATS: usize = 3;
/// Missed calls older than this are only in the call list.
const MISSED_CALL_SECS: i64 = 86_400;
const LINES: usize = 4;
const LINE_CHARS: usize = 200;
const LATE_ID: &str = "late-messages";

pub struct Notifier {
    app: adw::Application,
    enabled: Cell<bool>,
    show_text: Cell<bool>,
    /// Announced, still unread messages by chat: (message id, line).
    unseen: RefCell<HashMap<String, Vec<(String, String)>>>,
    /// Chats whose late messages are not announced yet.
    late: RefCell<BTreeSet<String>>,
    settle: RefCell<Option<glib::SourceId>>,
    /// Chats whose notification was taken back, or which had none to begin
    /// with, since the last one was sent.
    clear: RefCell<HashSet<String>>,
    /// Calls with a notification, ringing or missed.
    calls: RefCell<HashSet<String>>,
}

fn chat_id(jid: &str) -> String {
    format!("chat:{jid}")
}

fn call_id(id: &str) -> String {
    format!("call:{id}")
}

/// Whether a message deserves a notification. `watched`: its chat is open in
/// the focused window.
fn wanted(chat: &ChatSummary, m: &ChatMessage, watched: bool, now: i64) -> bool {
    !m.key.from_me
        && !watched
        && !matches!(m.content, Content::Notice { .. } | Content::Info(_) | Content::Call { .. })
        && !matches!(chat.kind, ChatKind::Newsletter | ChatKind::Status)
        && !chat.is_muted(now)
        && !chat.archived
        // Read on the phone before it arrived here.
        && chat.unread > 0
}

impl Notifier {
    pub fn new(app: &adw::Application, config: &PrivacyConfig) -> Self {
        Self {
            app: app.clone(),
            enabled: Cell::new(config.notifications),
            show_text: Cell::new(config.notification_text),
            unseen: RefCell::default(),
            late: RefCell::default(),
            settle: RefCell::default(),
            clear: RefCell::default(),
            calls: RefCell::default(),
        }
    }

    /// Applies changed settings at once.
    pub fn configure(&self, config: &PrivacyConfig) {
        self.enabled.set(config.notifications);
        self.show_text.set(config.notification_text);
        if !config.notifications {
            self.withdraw_all();
        }
    }

    // ------------------------------------------------------------ messages

    pub fn messages(&self, ui: &Rc<Ui>, messages: &[ChatMessage]) {
        if !self.enabled.get() {
            return;
        }
        let now = util::now();
        let watched = ui.chat.current().filter(|_| ui.window.is_active());
        let mut live = BTreeSet::new();
        for m in messages {
            let Ok(Some(chat)) = ui.backend.store().chat(&m.key.chat) else { continue };
            if !wanted(&chat, m, watched.as_deref() == Some(chat.jid.as_str()), now) {
                continue;
            }
            self.unseen.borrow_mut().entry(chat.jid.clone()).or_default().push((m.key.id.clone(), line(ui, m)));
            if now - m.timestamp > LATE_SECS {
                self.late.borrow_mut().insert(chat.jid);
            } else {
                live.insert(chat.jid);
            }
        }
        for jid in &live {
            self.late.borrow_mut().remove(jid);
            self.send_chat(ui, jid, false);
        }
        if !self.late.borrow().is_empty() {
            let id = glib::timeout_add_local_once(LATE_SETTLE, glib::clone!(
                #[strong] ui,
                move || {
                    ui.notifier.settle.take();
                    ui.notifier.send_late(&ui);
                }
            ));
            if let Some(previous) = self.settle.replace(Some(id)) {
                previous.remove();
            }
        }
    }

    fn send_late(&self, ui: &Rc<Ui>) {
        self.forget_read(ui);
        let chats = self.late.take();
        if chats.len() <= LATE_CHATS {
            chats.iter().for_each(|jid| self.send_chat(ui, jid, false));
            return;
        }
        let messages: usize = {
            let unseen = self.unseen.borrow();
            chats.iter().filter_map(|jid| unseen.get(jid)).map(Vec::len).sum()
        };
        let n = gio::Notification::new(&fl!("new-messages"));
        n.set_body(Some(&fl!("new-messages-in-chats", messages = messages, chats = chats.len())));
        n.set_category(Some("im.received"));
        n.set_default_action("app.show-window");
        self.app.send_notification(Some(LATE_ID), &n);
    }

    /// Shows (or replaces) a chat's notification. `quiet`: an update that
    /// leaves out messages, with no banner or sound.
    fn send_chat(&self, ui: &Rc<Ui>, jid: &str, quiet: bool) {
        let Ok(Some(chat)) = ui.backend.store().chat(jid) else { return };
        let body = {
            let unseen = self.unseen.borrow();
            let Some(lines) = unseen.get(jid).filter(|l| !l.is_empty()) else { return };
            if self.show_text.get() && !chat.locked {
                let latest = &lines[lines.len().saturating_sub(LINES)..];
                latest.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n")
            } else {
                fl!("new-messages-count", messages = lines.len())
            }
        };
        // A locked chat does not say who it is with.
        let title = if chat.locked { crate::app_name().to_string() } else { crate::sidebar::display_name(ui, &chat) };
        let n = gio::Notification::new(&title);
        n.set_body(Some(&body));
        n.set_category(Some("im.received"));
        if quiet {
            n.set_priority(gio::NotificationPriority::Low);
        }
        if !chat.locked && let Some(icon) = avatar(ui, jid) {
            n.set_icon(&icon);
        }
        n.set_default_action_and_target_value("app.open-chat", Some(&jid.to_variant()));
        if crate::reply::possible(&chat) {
            n.add_button_with_target_value(&fl!("reply"), "app.reply", Some(&jid.to_variant()));
        }
        n.add_button_with_target_value(&fl!("mark-as-read"), "app.mark-read", Some(&jid.to_variant()));
        self.clear.borrow_mut().remove(jid);
        self.app.send_notification(Some(&chat_id(jid)), &n);
    }

    /// A message was edited: so is the notification. Or it was deleted for
    /// everyone: its text leaves the notification.
    pub fn message_changed(&self, ui: &Rc<Ui>, m: &ChatMessage) {
        let left = {
            let mut unseen = self.unseen.borrow_mut();
            let Some(lines) = unseen.get_mut(&m.key.chat) else { return };
            let Some(pos) = lines.iter().position(|(id, _)| *id == m.key.id) else { return };
            if matches!(m.content, Content::Notice { notice: Notice::Deleted }) {
                lines.remove(pos);
            } else {
                // Other changes (a reaction, a star) leave the text alone.
                let new = line(ui, m);
                if lines[pos].1 == new {
                    return;
                }
                lines[pos].1 = new;
            }
            lines.len()
        };
        if left == 0 {
            self.withdraw_chat(&m.key.chat);
        } else if !self.late.borrow().contains(&m.key.chat) {
            self.send_chat(ui, &m.key.chat, true);
        }
    }

    /// Leaves out the messages read meanwhile (here, or on the phone or
    /// another device): a chat's notification goes once all of them are read,
    /// and is updated quietly while some are left.
    pub fn forget_read(&self, ui: &Rc<Ui>) {
        let store = ui.backend.store();
        let jids: Vec<String> = self.unseen.borrow().keys().cloned().collect();
        for jid in jids {
            let unread: HashSet<String> = match store.chat(&jid) {
                Ok(Some(c)) if c.unread > 0 => {
                    store.unread_incoming(&jid).unwrap_or_default().into_iter().map(|(id, _)| id).collect()
                }
                _ => HashSet::new(),
            };
            let (before, left) = {
                let mut unseen = self.unseen.borrow_mut();
                let Some(lines) = unseen.get_mut(&jid) else { continue };
                keep_unread(lines, &unread)
            };
            if left == 0 {
                self.withdraw_chat(&jid);
            } else if left < before && !self.late.borrow().contains(&jid) {
                self.send_chat(ui, &jid, true);
            }
        }
    }

    /// A chat has nothing unread (any more), here or on the phone: nor a
    /// notification, also not one from before the app was started this time.
    pub fn chat_read(&self, jid: &str) {
        if !self.clear.borrow().contains(jid) {
            self.withdraw_chat(jid);
        }
    }

    fn withdraw_chat(&self, jid: &str) {
        self.unseen.borrow_mut().remove(jid);
        self.late.borrow_mut().remove(jid);
        self.clear.borrow_mut().insert(jid.to_string());
        self.app.withdraw_notification(&chat_id(jid));
        if self.unseen.borrow().is_empty() {
            self.app.withdraw_notification(LATE_ID);
        }
    }

    // --------------------------------------------------------------- calls

    /// `who`: the caller, with the group's name for a group call.
    pub fn incoming_call(&self, ui: &Rc<Ui>, info: &CallInfo, who: &str) {
        // The focused window shows the call itself.
        if !self.enabled.get() || ui.window.is_active() {
            return;
        }
        let n = gio::Notification::new(&crate::dialogs::incoming_call_title(info));
        n.set_body(Some(who));
        n.set_priority(gio::NotificationPriority::Urgent);
        n.set_category(Some("call.incoming"));
        if let Some(icon) = avatar(ui, info.group_jid.as_deref().unwrap_or(&info.peer)) {
            n.set_icon(&icon);
        }
        let id = info.call_id.to_variant();
        n.set_default_action("app.show-window");
        n.add_button_with_target_value(&fl!("decline"), "app.decline-call", Some(&id));
        // As in the window: the camera only goes on when asked for.
        n.add_button_with_target_value(&fl!("call-voice"), "app.accept-call", Some(&id));
        if info.video {
            n.add_button_with_target_value(&fl!("call-video"), "app.accept-video-call", Some(&id));
        }
        self.calls.borrow_mut().insert(info.call_id.clone());
        self.app.send_notification(Some(&call_id(&info.call_id)), &n);
    }

    /// The call was answered or declined here.
    pub fn call_answered(&self, id: &str) {
        if self.calls.borrow_mut().remove(id) {
            self.app.withdraw_notification(&call_id(id));
        }
    }

    /// The call stopped ringing; a missed one says so.
    pub fn call_ended(&self, ui: &Rc<Ui>, id: &str) {
        self.call_answered(id);
        let Ok(Some(call)) = ui.backend.store().call(id) else { return };
        if !self.enabled.get()
            || ui.window.is_active()
            || call.from_me
            || call.result != CallResult::Missed
            || util::now() - call.timestamp > MISSED_CALL_SECS
        {
            return;
        }
        let n = gio::Notification::new(&fl!("call-missed", kind = if call.video { "video" } else { "voice" }));
        n.set_body(Some(&crate::sidebar::name_of_jid(ui, &call.peer)));
        n.set_category(Some("call.unanswered"));
        if let Some(icon) = avatar(ui, &call.peer) {
            n.set_icon(&icon);
        }
        n.set_default_action_and_target_value("app.open-chat", Some(&call.peer.to_variant()));
        self.calls.borrow_mut().insert(id.to_string());
        self.app.send_notification(Some(&call_id(id)), &n);
    }

    // ------------------------------------------------------------------ all

    /// The user is back at the window: what only led there has served.
    pub fn window_focused(&self) {
        self.app.withdraw_notification(LATE_ID);
    }

    /// For quitting: nobody would answer a click any more.
    pub fn withdraw_all(&self) {
        if let Some(id) = self.settle.take() {
            id.remove();
        }
        self.late.take();
        self.app.withdraw_notification(LATE_ID);
        for jid in self.unseen.take().into_keys() {
            self.app.withdraw_notification(&chat_id(&jid));
        }
        for id in self.calls.take() {
            self.app.withdraw_notification(&call_id(&id));
        }
    }
}

/// A message as a line of its chat's notification, with its author in a group.
/// Keeps the announced lines of messages still unread. Returns how many there
/// were and are.
fn keep_unread(lines: &mut Vec<(String, String)>, unread: &HashSet<String>) -> (usize, usize) {
    let before = lines.len();
    lines.retain(|(id, _)| unread.contains(id));
    (before, lines.len())
}

pub fn line(ui: &Ui, m: &ChatMessage) -> String {
    let text = util::one_line(&m.preview());
    let mut line = match &m.key.sender {
        Some(sender) => fl!("notification-group-line", name = ui.backend.store().display_name(sender), text = text),
        None => text,
    };
    if let Some((end, _)) = line.char_indices().nth(LINE_CHARS) {
        line.truncate(end);
        line.push('…');
    }
    line
}

/// The cached profile picture. The portal takes the picture itself, the other
/// services its file.
fn avatar(ui: &Ui, jid: &str) -> Option<gio::Icon> {
    if ui.backend.store().is_announcements_group(jid) {
        return Some(gio::ThemedIcon::new(&crate::avatars::megaphone_icon()).upcast());
    }
    if ui.backend.store().is_me(jid) {
        return Some(gio::ThemedIcon::new(crate::avatars::NOTE_ICON).upcast());
    }
    let (_, path, _) = ui.backend.store().avatar(jid)?;
    let path = path?;
    if ashpd::is_sandboxed() {
        let bytes = std::fs::read(&path).ok()?;
        return Some(gio::BytesIcon::new(&glib::Bytes::from_owned(bytes)).upcast());
    }
    let file = gio::File::for_path(&path);
    file.query_exists(gio::Cancellable::NONE).then(|| gio::FileIcon::new(&file).upcast())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serpents_core::{MessageStatus, MsgKey};

    #[test]
    fn who_gets_a_notification() {
        let chat = ChatSummary {
            jid: "1@s.whatsapp.net".into(),
            name: String::new(),
            kind: ChatKind::Direct,
            announcements: false,
            preview: String::new(),
            preview_sender: None,
            last_ts: 0,
            empty: false,
            unread: 1,
            pinned: 0,
            archived: false,
            muted_until: 0,
            favourite: false,
            locked: false,
            ephemeral: 0,
            parent: None,
            request: false,
        };
        let m = ChatMessage {
            key: MsgKey { chat: chat.jid.clone(), id: "A".into(), from_me: false, sender: None },
            sender_name: "A".into(),
            timestamp: 100,
            content: Content::Text { text: "hi".into(), link_title: None, link_description: None },
            styles: vec![],
            quoted: None,
            forwarded: false,
            status: MessageStatus::Delivered,
            starred: false,
            edited: false,
            revoked: false,
            pinned: false,
            reactions: vec![],
            poll_tally: vec![],
            media_path: None,
        };
        assert!(wanted(&chat, &m, false, 100));
        assert!(!wanted(&chat, &m, true, 100), "its chat is being looked at");
        let own = ChatMessage { key: MsgKey { from_me: true, ..m.key.clone() }, ..m.clone() };
        assert!(!wanted(&chat, &own, false, 100));
        let deleted = ChatMessage { content: Content::Notice { notice: Notice::Deleted }, ..m.clone() };
        assert!(!wanted(&chat, &deleted, false, 100));
        for quiet in [
            ChatSummary { unread: 0, ..chat.clone() },
            ChatSummary { archived: true, ..chat.clone() },
            ChatSummary { muted_until: -1, ..chat.clone() },
            ChatSummary { muted_until: 200, ..chat.clone() },
            ChatSummary { kind: ChatKind::Newsletter, ..chat.clone() },
        ] {
            assert!(!wanted(&quiet, &m, false, 100));
        }
        // A mute that has run out.
        assert!(wanted(&ChatSummary { muted_until: 50, ..chat }, &m, false, 100));
    }

    #[test]
    fn read_messages_leave_the_notification() {
        let line = |id: &str| (id.to_string(), format!("line {id}"));
        let mut lines = vec![line("A"), line("B"), line("C")];
        // Read on the phone up to B.
        assert_eq!(keep_unread(&mut lines, &HashSet::from(["C".to_string()])), (3, 1));
        assert_eq!(lines, [line("C")]);
        // Nothing read since.
        assert_eq!(keep_unread(&mut lines, &HashSet::from(["C".to_string()])), (1, 1));
        // All read.
        assert_eq!(keep_unread(&mut lines, &HashSet::new()), (1, 0));
    }
}
