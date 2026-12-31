//! A backend without a service: what is sent stays here, and people answer
//! with a fixed line.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use async_trait::async_trait;
use serpents_core::backend::*;
use serpents_core::media::{AttachKind, Attachment};
use serpents_core::store::{CUSTOM_LIST, ChatFlag, MessageFlag, Store};
use serpents_core::*;

use crate::content::{self, GARDEN, GARDEN_BEES, GARDEN_NEWS, text};
use crate::pictures;
use crate::service::{ME, STORIES};

pub struct Demo {
    inner: Arc<Inner>,
    /// Offers the optional features, too.
    all: bool,
}

struct Inner {
    config: Config,
    store: Arc<Store>,
    events: Sender<Event>,
    count: AtomicU32,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    blocked: BTreeSet<String>,
    groups: HashMap<String, GroupInfo>,
    verified: BTreeSet<String>,
    privacy: HashMap<PrivacyCategory, String>,
    follows: bool,
    profile: OwnProfile,
    username: Option<OwnUsername>,
    /// Calls going on, and who is called.
    calls: HashMap<String, String>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// What the UI last said the app may send, for the walk.
pub static PRIVACY: Mutex<Option<PrivacyConfig>> = Mutex::new(None);

/// The way to the UI, for the walk.
static EVENTS: std::sync::OnceLock<Sender<Event>> = std::sync::OnceLock::new();

/// As if `event` had come from the service.
pub fn tell(event: Event) {
    if let Some(events) = EVENTS.get() {
        let _ = events.try_send(event);
    }
}

/// The call there was last.
static CALL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The other person in the call turns their camera on or off.
pub fn peer_camera(on: bool) {
    let call_id = CALL.lock().map(|c| c.clone()).unwrap_or_default();
    tell(Event::CallPeerVideo { call_id, video: if on { PeerVideo::On } else { PeerVideo::Off } });
}

impl Demo {
    /// With made-up chats in an empty data folder; `linked`: without asking
    /// for a code to be scanned first.
    pub fn start(config: Config, all: bool, linked: bool) -> Result<(Self, Receiver<Event>)> {
        std::fs::create_dir_all(config.media_dir())?;
        let store = Arc::new(Store::open(&config.cache_db())?);
        if store.chats()?.is_empty() {
            content::fill(&store, now(), all)?;
            // The panel shows recent and favourite ones it has the file of.
            for n in 0..6 {
                let hash = format!("sticker:{n}");
                store.set_sticker_path(&hash, &make_file(&config.media_dir(), &hash)?.to_string_lossy())?;
            }
        }
        store.set_own(ME);
        let (events, received) = async_channel::unbounded();
        let _ = EVENTS.set(events.clone());
        let state = State { groups: groups(&store), follows: true, profile: OwnProfile { name: "Mara".into(), family_name: "Lind".into(), about: "Outside, probably".into() }, ..State::default() };
        let inner = Arc::new(Inner { config, store, events, count: AtomicU32::new(0), state: Mutex::new(state) });
        if linked { inner.connected() } else { inner.link() }
        Ok((Self { inner, all }, received))
    }

    fn offer<T>(&self, feature: T) -> Option<T> {
        self.all.then_some(feature)
    }
}

fn groups(store: &Store) -> HashMap<String, GroupInfo> {
    let chats = store.chats().unwrap_or_default();
    chats
        .into_iter()
        .filter(|c| matches!(c.kind, ChatKind::Group | ChatKind::Community))
        .map(|c| {
            let of = if c.kind == ChatKind::Community { GARDEN_NEWS } else { &c.jid };
            let participants = store.members_of(of).unwrap_or_default();
            let participants = participants.iter().map(|p| participant(store, p, p == "person:anna" || p == ME)).collect();
            let info = GroupInfo {
                jid: c.jid.clone(),
                subject: c.name,
                description: (c.jid == content::HIKING).then(|| "Tours for everyone, every other weekend.".into()),
                owner: Some("person:anna".into()),
                created: now() - 9 * content::DAY,
                participants,
                announce_only: c.announcements,
                locked: false,
                approval_required: false,
                ephemeral: c.ephemeral,
                is_community: c.kind == ChatKind::Community,
                parent: c.parent,
            };
            (c.jid, info)
        })
        .collect()
}

fn participant(store: &Store, who: &str, admin: bool) -> Participant {
    Participant { jid: who.into(), name: store.display_name(who), admin, super_admin: false }
}

/// What a file of the demo's messages is: `photo:<width>x<height>:<seed>`,
/// `melody:<seconds>`, `sticker:<number>`, `list`, or a path.
fn make_file(dir: &Path, name: &str) -> Result<PathBuf> {
    let parts: Vec<&str> = name.split(':').collect();
    let number = |i: usize| parts.get(i).and_then(|p| p.parse().ok()).unwrap_or(1u32);
    let (data, ending) = match parts[0] {
        "photo" => {
            let (w, h) = parts[1].split_once('x').unwrap_or(("800", "600"));
            (pictures::jpeg(&pictures::landscape(w.parse().unwrap_or(800), h.parse().unwrap_or(600), number(2))), "jpg")
        }
        "melody" => (pictures::melody(number(1)), "wav"),
        "sticker" => (pictures::sticker(number(1)), "png"),
        "list" => (b"Packing list\n\n- water\n- a jacket\n- something for the picnic\n".to_vec(), "txt"),
        content::EXPIRED => return Err(Fault::MediaExpired.into()),
        _ => return Ok(name.into()),
    };
    let path = dir.join(format!("{}.{ending}", name.replace(':', "-")));
    if !path.exists() {
        std::fs::write(&path, data)?;
    }
    Ok(path)
}

impl Inner {
    fn emit(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn id(&self, what: &str) -> String {
        format!("{what}-{}-{}", now(), self.count.fetch_add(1, Ordering::Relaxed))
    }

    fn connected(&self) {
        self.emit(Event::Connected { own_jid: ME.into(), push_name: "Robin".into() });
    }

    /// Shows a code, and is linked after a while, as if it had been scanned.
    fn link(self: &Arc<Self>) {
        self.emit(Event::QrCode { code: "This is only a demo".into(), valid_secs: 5 });
        self.later(5_000, |me| me.emit(Event::PairSuccess));
        self.later(7_500, |me| me.connected());
        let sync = |messages, percent, done| Event::HistorySync { messages, percent, done };
        for (after, event) in [
            (7_600, sync(0, None, false)),
            (10_000, sync(140, Some(20), false)),
            (11_500, sync(1_260, Some(60), false)),
            (13_000, sync(2_345, Some(100), true)),
        ] {
            self.later(after, move |me| me.emit(event));
        }
    }

    fn later(self: &Arc<Self>, millis: u64, then: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(millis));
            then(&me);
        });
    }

    fn chat_changed(&self, chat: &str) {
        if let Ok(Some(c)) = self.store.chat(chat) {
            self.emit(Event::ChatUpdated(c));
        }
    }

    fn changed(&self, chat: &str, id: &str) {
        if let Ok(Some(m)) = self.store.message(chat, id) {
            self.emit(Event::MessageChanged(m));
        }
    }

    fn add(&self, m: ChatMessage, file: Option<&str>, unread: i64) -> Result<String> {
        let (chat, id) = (m.key.chat.clone(), m.key.id.clone());
        self.store.ensure_chat(&chat, None, self.store.kind_of(&chat))?;
        self.store.insert_message(&m, file.map(str::as_bytes))?;
        self.store.bump_chat_with(&m, unread)?;
        self.emit(Event::NewMessage(m));
        self.chat_changed(&chat);
        Ok(id)
    }

    /// Sends, and lets the other person read it and answer.
    fn send(self: &Arc<Self>, chat: &str, content: Content, quoted: Option<&str>, file: Option<&str>) -> Result<String> {
        let mut m = content::message(&self.store, chat, &self.id("sent"), ME, now(), content);
        m.status = MessageStatus::Sent;
        m.quoted = quoted.and_then(|id| self.store.message(chat, id).ok().flatten()).map(|q| Quoted {
            id: q.key.id,
            sender: if q.key.from_me { None } else { q.key.sender.or(Some(chat.into())) },
            preview: q.content.summary().to_stored(),
        });
        let id = self.add(m, file, 0)?;
        for (after, status) in [(300, MessageStatus::Delivered), (700, MessageStatus::Read)] {
            let (chat, id) = (chat.to_string(), id.clone());
            self.later(after, move |me| {
                let _ = me.store.raise_status(&chat, &id, status);
                me.changed(&chat, &id);
            });
        }
        let who = match self.store.kind_of(chat) {
            ChatKind::Direct if chat != ME => chat.to_string(),
            ChatKind::Group => "person:ben".to_string(),
            _ => return Ok(id),
        };
        let activity = |activity| Event::Activity { chat: chat.into(), sender: who.clone(), activity };
        let (typing, paused) = (activity(ChatActivity::Typing), activity(ChatActivity::Paused));
        self.later(900, move |me| me.emit(typing));
        let chat = chat.to_string();
        self.later(1_800, move |me| {
            me.emit(paused);
            let answer = content::message(&me.store, &chat, &me.id("answer"), &who, now(), text("Sounds good!"));
            let _ = me.add(answer, None, 1);
        });
        Ok(id)
    }

    fn file(&self, key: &MsgKey, ask_phone: bool) -> Result<PathBuf> {
        let name = self.store.raw_message(&key.chat, &key.id)?.ok_or(Fault::MessageGone)?;
        let name = String::from_utf8_lossy(&name);
        let name = match name.strip_prefix(content::ON_PHONE) {
            Some(_) if !ask_phone => return Err(Fault::MediaExpired.into()),
            Some(name) => name,
            None => &name,
        };
        let path = make_file(&self.config.media_dir(), name)?;
        self.store.set_media_path(&key.chat, &key.id, &path.to_string_lossy())?;
        Ok(path)
    }

    /// The call log, and the call's line in its chat.
    fn call_line(&self, id: &str) {
        self.emit(Event::CallsChanged);
        let Ok(Some(call)) = self.store.call(id) else { return };
        if let Ok(Some(line)) = self.store.message(&call.peer, &serpents_core::store::call_line_id(id)) {
            self.emit(Event::NewMessage(line));
            self.chat_changed(&call.peer);
        }
    }

    fn ring(self: &Arc<Self>, peer: &str, video: bool) -> Result<String> {
        let id = self.id("call");
        self.state().calls.insert(id.clone(), peer.to_string());
        if let Ok(mut call) = CALL.lock() {
            call.clone_from(&id);
        }
        let group = self.store.kind_of(peer) == ChatKind::Group;
        self.store.upsert_call(&CallRecord { id: id.clone(), peer: peer.into(), from_me: true, video, group, result: CallResult::Ringing, timestamp: now(), duration: 0 })?;
        self.call_line(&id);
        for (after, phase) in [(500, CallPhase::Ringing), (2_000, CallPhase::Connected)] {
            let call_id = id.clone();
            self.later(after, move |me| {
                if me.state().calls.contains_key(&call_id) {
                    me.emit(Event::CallPhase { call_id: call_id.clone(), phase });
                    if phase == CallPhase::Connected {
                        let _ = me.store.finish_call(&call_id, CallResult::Connected, 0, true);
                        me.call_line(&call_id);
                    }
                }
            });
        }
        Ok(id)
    }

    fn group(&self, jid: &str, change: impl FnOnce(&mut GroupInfo)) -> Result<()> {
        let mut state = self.state();
        let group = state.groups.get_mut(jid).ok_or(Fault::NotFound)?;
        change(group);
        let members: Vec<String> = group.participants.iter().map(|p| p.jid.clone()).collect();
        self.store.set_group_members(jid, &members)?;
        self.store.ensure_chat(jid, Some(&group.subject), self.store.kind_of(jid))?;
        drop(state);
        self.emit(Event::GroupChanged(jid.into()));
        self.chat_changed(jid);
        Ok(())
    }

    fn new_group(&self, address: String, subject: &str, members: Vec<String>, parent: Option<&str>) -> Result<String> {
        let kind = self.store.kind_of(&address);
        self.store.ensure_chat(&address, Some(subject), kind)?;
        self.store.set_chat_kind(&address, kind, parent)?;
        let mut members = members;
        members.push(ME.into());
        self.store.set_group_members(&address, &members)?;
        self.store.bump_chat(&address, None, "", now(), 0)?;
        self.state().groups.extend(groups(&self.store).into_iter().filter(|(jid, _)| *jid == address));
        self.emit(Event::ChatsReloaded);
        Ok(address)
    }
}

#[async_trait]
impl Requests for Demo {
    async fn accept_request(&self, chat: &str) -> Result<()> {
        self.inner.store.set_chat_flag(chat, ChatFlag::Request, 0)?;
        self.inner.chat_changed(chat);
        Ok(())
    }
    async fn decline_request(&self, chat: &str, block: bool) -> Result<()> {
        if block {
            self.set_blocked(chat, true).await?;
        }
        self.chat_action(chat, ChatAction::Delete).await
    }
}

#[async_trait]
impl SafetyNumbers for Demo {
    async fn safety_number(&self, person: &str) -> Result<Option<SafetyNumber>> {
        let digits = (0..60).map(|i| char::from(b'0' + ((i * 7 + person.len()) % 10) as u8)).collect();
        Ok(Some(SafetyNumber { digits, code: vec![0, 159, 200, 7], verified: self.inner.state().verified.contains(person) }))
    }
    async fn set_verified(&self, person: &str, verified: bool) -> Result<()> {
        let list = &mut self.inner.state().verified;
        if verified { list.insert(person.into()) } else { list.remove(person) };
        Ok(())
    }
}

#[async_trait]
impl Backend for Demo {
    fn config(&self) -> &Config {
        &self.inner.config
    }
    fn store(&self) -> &Store {
        &self.inner.store
    }
    fn shared_store(&self) -> Arc<Store> {
        self.inner.store.clone()
    }
    fn own_jid(&self) -> Option<String> {
        Some(ME.into())
    }
    async fn logout(&self) -> Result<()> {
        self.inner.emit(Event::LoggedOut { reason: "asked to".into() });
        self.inner.link();
        Ok(())
    }
    async fn send_text(&self, chat: &str, words: &str, quoted_id: Option<&str>) -> Result<String> {
        self.inner.send(chat, text(words), quoted_id, None)
    }
    async fn send_attachment(&self, chat: &str, attachment: Attachment, quoted_id: Option<&str>) -> Result<String> {
        let Attachment { path, kind, caption, view_once, seconds } = attachment;
        let size = std::fs::metadata(&path)?.len();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let content = match kind {
            AttachKind::Media => {
                let (width, height) = image::image_dimensions(&path).map_err(|e| Fault::Picture.with(e.to_string()))?;
                Content::Image { caption, mime: "image/jpeg".into(), width, height, thumbnail: vec![], view_once, size }
            }
            AttachKind::Audio | AttachKind::VoiceNote => {
                Content::Audio { seconds, voice_note: kind == AttachKind::VoiceNote, mime: "audio/ogg".into(), waveform: vec![], view_once }
            }
            AttachKind::Sticker => Content::Sticker { animated: false, thumbnail: vec![] },
            AttachKind::Gif => Content::Video { caption, mime: "video/mp4".into(), seconds: 0, thumbnail: vec![], gif: true, view_once, size },
            AttachKind::Document => Content::Document { file_name: name, mime: "application/octet-stream".into(), size, caption, pages: 0 },
        };
        self.inner.send(chat, content, quoted_id, Some(&path.to_string_lossy()))
    }
    async fn react(&self, key: &MsgKey, emoji: &str) -> Result<()> {
        self.inner.store.set_reaction(&key.chat, &key.id, info::ME, emoji)?;
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
    fn can_edit(&self, m: &ChatMessage) -> bool {
        m.key.from_me && !m.revoked && matches!(m.content, Content::Text { .. }) && m.timestamp > now() - 86_400
    }
    async fn edit(&self, key: &MsgKey, new_text: &str) -> Result<()> {
        self.inner.store.replace_content(&key.chat, &key.id, &text(new_text), None)?;
        self.inner.store.preview_edited(&key.chat, &key.id)?;
        self.inner.changed(&key.chat, &key.id);
        self.inner.chat_changed(&key.chat);
        Ok(())
    }
    async fn revoke(&self, key: &MsgKey) -> Result<()> {
        self.inner.store.set_message_flag(&key.chat, &key.id, MessageFlag::Revoked, 1)?;
        self.inner.store.replace_content(&key.chat, &key.id, &Content::Notice { notice: Notice::YouDeleted }, None)?;
        self.inner.store.preview_edited(&key.chat, &key.id)?;
        self.inner.changed(&key.chat, &key.id);
        self.inner.chat_changed(&key.chat);
        Ok(())
    }
    async fn delete_for_me(&self, key: &MsgKey) -> Result<()> {
        self.inner.store.delete_message(&key.chat, &key.id)?;
        self.inner.emit(Event::MessageRemoved(key.clone()));
        Ok(())
    }
    async fn forward(&self, key: &MsgKey, to: &str) -> Result<String> {
        let m = self.inner.store.message(&key.chat, &key.id)?.ok_or(Fault::MessageGone)?;
        let file = self.inner.store.raw_message(&key.chat, &key.id)?.map(|f| String::from_utf8_lossy(&f).into_owned());
        self.inner.send(to, m.content, None, file.as_deref())
    }
    fn has_media_file(&self, key: &MsgKey) -> bool {
        matches!(self.inner.store.raw_message(&key.chat, &key.id), Ok(Some(_)))
    }
    async fn download_media(&self, key: &MsgKey) -> Result<PathBuf> {
        self.inner.file(key, true).map_err(|e| if e.fault == Fault::MediaExpired { Fault::PhoneLostFile.into() } else { e })
    }
    async fn download_media_from_cdn(&self, key: &MsgKey) -> Result<PathBuf> {
        self.inner.file(key, false)
    }
    async fn send_activity(&self, _chat: &str, _activity: ChatActivity) -> Result<()> {
        Ok(())
    }
    async fn mark_read(&self, chat: &str) -> Result<()> {
        self.inner.store.set_chat_flag(chat, ChatFlag::Unread, 0)?;
        self.inner.chat_changed(chat);
        Ok(())
    }
    async fn subscribe_presence(&self, jid: &str) -> Result<()> {
        let online = jid == "person:anna";
        self.inner.emit(Event::Presence { jid: jid.into(), online, last_seen: (!online).then(|| now() - 40 * content::MINUTE) });
        Ok(())
    }
    fn privacy_changed(&self, privacy: &PrivacyConfig) {
        *PRIVACY.lock().unwrap() = Some(privacy.clone());
    }
    async fn set_online(&self, _online: bool) -> Result<()> {
        Ok(())
    }
    async fn chat_action(&self, chat: &str, action: ChatAction) -> Result<()> {
        let flag = |flag, value| self.inner.store.set_chat_flag(chat, flag, value);
        match action {
            ChatAction::Archive(on) => flag(ChatFlag::Archived, on.into())?,
            ChatAction::Pin(on) => flag(ChatFlag::Pinned, if on { now() * 1000 } else { 0 })?,
            ChatAction::Mute(until) => flag(ChatFlag::MutedUntil, until.unwrap_or(0))?,
            ChatAction::MarkUnread => flag(ChatFlag::Unread, 1)?,
            ChatAction::Lock(on) => flag(ChatFlag::Locked, on.into())?,
            ChatAction::Favourite(on) => flag(ChatFlag::Favourite, on.into())?,
            ChatAction::Block(on) => return self.set_blocked(chat, on).await,
            ChatAction::Delete => {
                self.inner.store.delete_chat(chat)?;
                self.inner.emit(Event::ChatRemoved(chat.into()));
            }
        }
        self.inner.chat_changed(chat);
        Ok(())
    }
    async fn set_disappearing(&self, chat: &str, seconds: u32) -> Result<()> {
        self.inner.store.set_chat_flag(chat, ChatFlag::Ephemeral, seconds.into())?;
        let line = info::Info::new(info::InfoKind::Disappearing).actor(Some(ME.into())).value(seconds.to_string());
        self.inner.add(content::message(&self.inner.store, chat, &self.inner.id("info"), ME, now(), Content::Info(line)), None, 0)?;
        Ok(())
    }
    async fn load_older(&self, chat: &str, _count: i32, via_alias: bool) -> Result<bool> {
        self.inner.emit(Event::HistoryLoaded { chat: chat.into(), end: HistoryEnd::Complete });
        Ok(!via_alias)
    }
    async fn avatar(&self, jid: &str) -> Result<Option<PathBuf>> {
        // Some have a picture, others do not.
        let seed = match jid {
            "person:anna" => 3,
            "person:carla" => 1,
            "person:farid" => 2,
            content::HIKING => 0,
            _ => return Ok(None),
        };
        make_file(&self.inner.config.media_dir(), &format!("photo:320x320:{seed}")).map(Some)
    }
    async fn profile_picture_full(&self, jid: &str) -> Result<Option<PathBuf>> {
        self.avatar(jid).await
    }
    async fn lookup_phone(&self, phone: &str) -> Result<Option<String>> {
        let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        Ok(content::PEOPLE.iter().find(|p| p.2 == digits).map(|p| p.0.into()))
    }
    fn address_of_number(&self, number: &str) -> Result<String> {
        let digits: String = number.chars().filter(char::is_ascii_digit).collect();
        if digits.len() < 7 { Err(Fault::Number.into()) } else { Ok(format!("tel:{digits}")) }
    }
    async fn is_blocked(&self, jid: &str) -> Result<bool> {
        Ok(self.inner.state().blocked.contains(jid))
    }
    async fn set_blocked(&self, jid: &str, blocked: bool) -> Result<()> {
        let list = &mut self.inner.state().blocked;
        if blocked { list.insert(jid.into()) } else { list.remove(jid) };
        Ok(())
    }
    async fn blocklist(&self) -> Result<Vec<String>> {
        Ok(self.inner.state().blocked.iter().cloned().collect())
    }
    async fn mark_view_once_opened(&self, key: &MsgKey) -> Result<()> {
        self.inner.store.raise_status(&key.chat, &key.id, MessageStatus::Played)?;
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
    fn has_favourites(&self) -> bool {
        self.all
    }

    fn link_by_code(&self) -> Option<&dyn LinkByCode> {
        self.offer(self)
    }
    fn groups(&self) -> Option<&dyn Groups> {
        self.offer(self)
    }
    fn communities(&self) -> Option<&dyn Communities> {
        self.offer(self)
    }
    fn channels(&self) -> Option<&dyn Channels> {
        self.offer(self)
    }
    fn folders(&self) -> Option<&dyn Folders> {
        self.offer(self)
    }
    fn stickers(&self) -> Option<&dyn Stickers> {
        self.offer(self)
    }
    fn stories(&self) -> Option<&dyn Stories> {
        self.offer(self)
    }
    fn polls(&self) -> Option<&dyn Polls> {
        self.offer(self)
    }
    fn events(&self) -> Option<&dyn Events> {
        self.offer(self)
    }
    fn stars(&self) -> Option<&dyn Stars> {
        self.offer(self)
    }
    fn requests(&self) -> Option<&dyn Requests> {
        self.offer(self)
    }
    fn safety_numbers(&self) -> Option<&dyn SafetyNumbers> {
        self.offer(self)
    }
    fn pins(&self) -> Option<&dyn Pins> {
        self.offer(self)
    }
    fn contact_cards(&self) -> Option<&dyn ContactCards> {
        self.offer(self)
    }
    fn locations(&self) -> Option<&dyn Locations> {
        self.offer(self)
    }
    fn profile(&self) -> Option<&dyn Profile> {
        self.offer(self)
    }
    fn privacy(&self) -> Option<&dyn Privacy> {
        self.offer(self)
    }
    fn usernames(&self) -> Option<&dyn Usernames> {
        self.offer(self)
    }
    fn calls(&self) -> Option<&dyn Calls> {
        self.offer(self)
    }
}

#[async_trait]
impl LinkByCode for Demo {
    async fn request_pair_code(&self, phone: &str) -> Result<String> {
        self.address_of_number(phone).map(|_| "DEMO-1234".into())
    }
}

#[async_trait]
impl Groups for Demo {
    async fn create_group(&self, subject: &str, participants: Vec<String>) -> Result<String> {
        self.inner.new_group(self.inner.id("group:new"), subject, participants, None)
    }
    async fn group_info(&self, jid: &str) -> Result<GroupInfo> {
        Ok(self.inner.state().groups.get(jid).cloned().ok_or(Fault::NotFound)?)
    }
    async fn group_action(&self, jid: &str, action: GroupAction) -> Result<Option<String>> {
        let store = &self.inner.store;
        let admins = |who: Vec<String>, admin: bool| move |g: &mut GroupInfo| g.participants.iter_mut().filter(|p| who.contains(&p.jid)).for_each(|p| p.admin = admin);
        match action {
            GroupAction::InviteLink { .. } => return Ok(Some("https://example.org/join/demo".into())),
            GroupAction::Join(_) => return Err(Fault::NotFound.into()),
            GroupAction::Subject(s) => self.inner.group(jid, |g| g.subject = s)?,
            GroupAction::Description(d) => self.inner.group(jid, |g| g.description = d)?,
            GroupAction::AnnounceOnly(on) => self.inner.group(jid, |g| g.announce_only = on)?,
            GroupAction::Locked(on) => self.inner.group(jid, |g| g.locked = on)?,
            GroupAction::ApprovalRequired(on) => self.inner.group(jid, |g| g.approval_required = on)?,
            GroupAction::Add(who) => self.inner.group(jid, |g| g.participants.extend(who.iter().map(|p| participant(store, p, false))))?,
            GroupAction::Remove(who) => self.inner.group(jid, |g| g.participants.retain(|p| !who.contains(&p.jid)))?,
            GroupAction::Promote(who) => self.inner.group(jid, admins(who, true))?,
            GroupAction::Demote(who) => self.inner.group(jid, admins(who, false))?,
            GroupAction::Leave => self.inner.group(jid, |g| g.participants.retain(|p| p.jid != ME))?,
        }
        Ok(None)
    }
}

#[async_trait]
impl Communities for Demo {
    async fn create_community(&self, name: &str, _description: Option<String>) -> Result<String> {
        self.inner.new_group(self.inner.id("community:new"), name, vec![], None)
    }
    async fn deactivate_community(&self, jid: &str) -> Result<()> {
        self.inner.store.delete_chat(jid)?;
        self.inner.emit(Event::ChatRemoved(jid.into()));
        Ok(())
    }
    async fn community_subgroups(&self, jid: &str) -> Result<Vec<(String, String)>> {
        Ok(self.cached_community_groups(jid).into_iter().map(|g| (g.jid, g.name)).collect())
    }
    fn cached_community_groups(&self, community: &str) -> Vec<CommunityGroup> {
        let chats = self.inner.store.chats().unwrap_or_default();
        chats
            .into_iter()
            .filter(|c| c.parent.as_deref() == Some(community))
            .map(|c| CommunityGroup {
                participants: Some(self.inner.store.group_member_count(&c.jid)),
                jid: c.jid,
                name: c.name,
                announcements: c.announcements,
                member: true,
            })
            .collect()
    }
    async fn community_groups(&self, community: &str) -> Result<Vec<CommunityGroup>> {
        let mut groups = self.cached_community_groups(community);
        if community == GARDEN && !groups.iter().any(|g| g.jid == GARDEN_BEES) {
            groups.push(CommunityGroup { jid: GARDEN_BEES.into(), name: "Bee keepers".into(), announcements: false, member: false, participants: Some(6) });
        }
        Ok(groups)
    }
    async fn community_group_preview(&self, _community: &str, group: &str) -> Result<GroupPreview> {
        Ok(GroupPreview {
            jid: group.into(),
            name: "Bee keepers".into(),
            description: Some("Four hives behind the shed.".into()),
            creator: Some("person:farid".into()),
            created: Some(now() - 100 * content::DAY),
            members: vec!["person:farid".into(), "person:grace".into()],
            count: 6,
        })
    }
    async fn join_community_group(&self, community: &str, group: &str) -> Result<JoinOutcome> {
        self.inner.new_group(group.into(), "Bee keepers", vec!["person:farid".into(), "person:grace".into()], Some(community)).map(JoinOutcome::Joined)
    }
    async fn create_subgroup(&self, community: &str, name: &str) -> Result<()> {
        self.inner.new_group(self.inner.id("group:sub"), name, vec![], Some(community)).map(|_| ())
    }
}

#[async_trait]
impl Channels for Demo {
    async fn channels(&self) -> Result<Vec<Channel>> {
        Ok(if self.inner.state().follows { vec![content::channel()] } else { vec![] })
    }
    async fn channel_posts(&self, _jid: &str, _count: u32) -> Result<Vec<ChannelPost>> {
        Ok(content::posts(now()))
    }
    async fn follow_channel(&self, _link_or_jid: &str) -> Result<Channel> {
        self.inner.state().follows = true;
        Ok(content::channel())
    }
    async fn unfollow_channel(&self, _jid: &str) -> Result<()> {
        self.inner.state().follows = false;
        Ok(())
    }
    async fn react_channel_post(&self, _jid: &str, _server_id: u64, _emoji: &str) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl Folders for Demo {
    fn lists(&self) -> Vec<ChatList> {
        self.inner.store.lists().unwrap_or_default()
    }
    async fn create_list(&self, name: &str, chats: Vec<String>) -> Result<String> {
        if name.trim().is_empty() {
            return Err(Fault::ListName.into());
        }
        let n = self.inner.store.max_list_id()? + 1;
        let id = n.to_string();
        self.inner.store.upsert_list(&id, name, n as i32, n as i32, CUSTOM_LIST)?;
        for chat in chats {
            self.inner.store.set_list_member(&id, &chat, true)?;
        }
        self.inner.emit(Event::ListsChanged);
        Ok(id)
    }
    async fn rename_list(&self, id: &str, name: &str) -> Result<()> {
        self.inner.store.upsert_list(id, name, 0, 0, CUSTOM_LIST)?;
        self.inner.emit(Event::ListsChanged);
        Ok(())
    }
    async fn delete_list(&self, id: &str) -> Result<()> {
        self.inner.store.delete_list(id)?;
        self.inner.emit(Event::ListsChanged);
        Ok(())
    }
    async fn set_in_list(&self, id: &str, chat: &str, member: bool) -> Result<()> {
        self.inner.store.set_list_member(id, chat, member)?;
        self.inner.emit(Event::ListsChanged);
        Ok(())
    }
}

#[async_trait]
impl Stickers for Demo {
    fn sticker_of_message(&self, key: &MsgKey) -> Option<Sticker> {
        let hash = self.inner.store.raw_message(&key.chat, &key.id).ok()??;
        self.inner.store.sticker(&String::from_utf8_lossy(&hash)).ok()?
    }
    fn sticker_size(&self, _key: &MsgKey) -> u64 {
        4_000
    }
    async fn sticker_file(&self, hash: &str) -> Result<PathBuf> {
        let path = make_file(&self.inner.config.media_dir(), hash)?;
        self.inner.store.set_sticker_path(hash, &path.to_string_lossy())?;
        Ok(path)
    }
    async fn send_sticker(&self, chat: &str, hash: &str, quoted_id: Option<&str>) -> Result<String> {
        self.inner.store.set_sticker_recent(hash, now())?;
        self.inner.send(chat, Content::Sticker { animated: false, thumbnail: vec![] }, quoted_id, Some(hash))
    }
    async fn set_sticker_favourite(&self, hash: &str, favourite: bool) -> Result<()> {
        self.inner.store.set_sticker_favourite(hash, favourite, now())?;
        self.inner.emit(Event::StickersChanged);
        Ok(())
    }
    async fn remove_recent_sticker(&self, hash: &str) -> Result<()> {
        self.inner.store.set_sticker_recent(hash, 0)?;
        self.inner.emit(Event::StickersChanged);
        Ok(())
    }
    async fn sticker_store(&self) -> Result<Vec<StickerPackInfo>> {
        let here = self.inner.store.sticker_packs()?;
        Ok(content::packs().into_iter().map(|(p, _)| StickerPackInfo { installed: here.iter().any(|h| h.id == p.id), ..p }).collect())
    }
    async fn install_sticker_pack(&self, id: &str) -> Result<()> {
        let (pack, stickers) = content::packs().into_iter().find(|(p, _)| p.id == id).ok_or(Fault::StickerStore)?;
        self.inner.store.save_sticker_pack(&pack, &stickers)?;
        self.inner.emit(Event::StickersChanged);
        Ok(())
    }
    fn uninstall_sticker_pack(&self, id: &str) -> Result<()> {
        self.inner.store.remove_sticker_pack(id)?;
        self.inner.emit(Event::StickersChanged);
        Ok(())
    }
    async fn sticker_image(&self, id: &str) -> Result<Vec<u8>> {
        let number = id.strip_prefix("sticker:").and_then(|n| n.parse().ok()).ok_or(Fault::StickerStore)?;
        Ok(pictures::sticker(number))
    }
    fn shares_packs(&self) -> bool {
        true
    }
    fn pack_of_message(&self, key: &MsgKey) -> Option<String> {
        let hash = self.inner.store.raw_message(&key.chat, &key.id).ok()??;
        let hash = String::from_utf8(hash).ok()?;
        content::packs().into_iter().find(|(_, s)| s.iter().any(|(r, _)| r.hash == hash)).map(|(p, _)| p.id)
    }
    fn pack_in_link(&self, link: &str) -> Option<String> {
        let id = link.strip_prefix("https://example.org/stickers/")?;
        content::packs().into_iter().find(|(p, _)| p.id == id).map(|(p, _)| p.id)
    }
    async fn look_at_pack(&self, id: &str) -> Result<StickerPackView> {
        let (info, stickers) = content::packs().into_iter().find(|(p, _)| p.id == id).ok_or(Fault::StickerStore)?;
        let installed = self.inner.store.sticker_packs()?.iter().any(|p| p.id == id);
        Ok(StickerPackView { info: StickerPackInfo { installed, ..info }, stickers: stickers.into_iter().map(|(r, _)| r.hash).collect() })
    }
}

impl Demo {
    fn post(&self, content: Content, file: Option<&str>, color: Option<u32>, audience: &[String]) -> Result<()> {
        let m = content::message(&self.inner.store, STORIES, &self.inner.id("story"), ME, now(), content);
        if let Some(color) = color {
            self.inner.store.set_note(&format!("color {}", m.key.id), &color.to_string())?;
        }
        self.inner.store.record_status(&m.key.id, audience)?;
        self.inner.store.insert_message(&m, file.map(str::as_bytes))?;
        self.inner.emit(Event::StatusesChanged);
        Ok(())
    }
}

#[async_trait]
impl Stories for Demo {
    async fn audiences(&self) -> Result<Option<Vec<StatusAudience>>> {
        let list = |id: &str, name: &str, kind, people| StatusAudience { id: id.into(), name: name.into(), kind, people };
        Ok(Some(vec![
            list("list:mine", "", AudienceKind::Mine, 9),
            list("list:family", "Family", AudienceKind::List, 3),
            list("list:nobody", "Book club", AudienceKind::List, 0),
            list(content::HIKING, "Hiking club", AudienceKind::Group, 6),
        ]))
    }
    fn knows_viewers(&self) -> bool {
        true
    }
    async fn status_viewed(&self, key: &MsgKey) -> Result<()> {
        self.inner.store.raise_status(&key.chat, &key.id, MessageStatus::Played)?;
        self.inner.emit(Event::StatusesChanged);
        Ok(())
    }
    fn look(&self, key: &MsgKey) -> Option<StatusLook> {
        let look = |text, colors, angle| Some(StatusLook { text, colors, angle, bold: false });
        if let Some(color) = self.inner.store.note(&format!("color {}", key.id)).and_then(|c| c.parse().ok()) {
            return look(0xFFFF_FFFF, vec![(0.0, color)], 0);
        }
        // The texts of others.
        (!key.from_me).then(|| look(0xFFFF_FFFF, vec![(0.0, 0xFF1A_5FB4), (1.0, 0xFF61_3583)], 160))?
    }
    fn takes_reply(&self, key: &MsgKey) -> bool {
        key.sender.as_deref() == Some("person:emma")
    }
    async fn reply_to_status(&self, key: &MsgKey, words: &str) -> Result<()> {
        let to = key.sender.clone().ok_or(Fault::MessageGone)?;
        self.inner.send(&to, text(words), None, None).map(|_| ())
    }
    async fn post_text_status(&self, words: &str, background_argb: u32, audience: Vec<String>) -> Result<()> {
        self.post(text(words), None, Some(background_argb), &audience)
    }
    async fn post_media_status(&self, path: PathBuf, caption: Option<String>, audience: Vec<String>) -> Result<()> {
        let (width, height) = image::image_dimensions(&path).map_err(|e| Fault::StatusFile.with(e.to_string()))?;
        self.post(Content::Image { caption, mime: "image/jpeg".into(), width, height, thumbnail: vec![], view_once: false, size: 0 }, Some(&path.to_string_lossy()), None, &audience)
    }
    async fn revoke_status(&self, id: &str) -> Result<()> {
        self.inner.store.delete_message(STORIES, id)?;
        self.inner.emit(Event::StatusesChanged);
        Ok(())
    }
}

#[async_trait]
impl Polls for Demo {
    async fn create_poll(&self, chat: &str, question: &str, options: Vec<String>, multiple: bool) -> Result<()> {
        let selectable = if multiple { 0 } else { 1 };
        self.inner.send(chat, Content::Poll { question: question.into(), options, selectable }, None, None).map(|_| ())
    }
    async fn vote_poll(&self, key: &MsgKey, chosen: Vec<String>) -> Result<()> {
        self.inner.store.set_poll_vote(&key.chat, &key.id, ME, &chosen)?;
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
}

#[async_trait]
impl Events for Demo {
    async fn create_event(&self, chat: &str, event: NewEvent) -> Result<()> {
        let NewEvent { name, description, start, end, location, with_call_link } = event;
        let call_link = with_call_link.then(|| "https://example.org/call/demo".into());
        let content = Content::Event { name, description, start_ts: start, end_ts: end, location, call_link, cancelled: false };
        self.inner.send(chat, content, None, None).map(|_| ())
    }
    async fn cancel_event(&self, key: &MsgKey) -> Result<()> {
        let mut m = self.inner.store.message(&key.chat, &key.id)?.ok_or(Fault::MessageGone)?;
        if let Content::Event { cancelled, .. } = &mut m.content {
            *cancelled = true;
        }
        self.inner.store.replace_content(&key.chat, &key.id, &m.content, None)?;
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
}

#[async_trait]
impl Stars for Demo {
    async fn star(&self, key: &MsgKey, starred: bool) -> Result<()> {
        self.inner.store.set_message_flag(&key.chat, &key.id, MessageFlag::Starred, starred.into())?;
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
}

#[async_trait]
impl Pins for Demo {
    async fn pin_message(&self, key: &MsgKey, duration: Option<PinDuration>) -> Result<()> {
        match duration {
            Some(d) => {
                let until = d.seconds().map_or(0, |s| now() + i64::from(s));
                for gone in self.inner.store.pin_message(&key.chat, &key.id, now(), until)? {
                    self.inner.changed(&gone.chat, &gone.id);
                }
            }
            None => {
                self.inner.store.unpin_message(&key.chat, &key.id)?;
            }
        }
        self.inner.changed(&key.chat, &key.id);
        Ok(())
    }
}

#[async_trait]
impl ContactCards for Demo {
    async fn send_contact(&self, chat: &str, display_name: &str, phone: &str) -> Result<String> {
        let vcard = format!("BEGIN:VCARD\nVERSION:3.0\nFN:{display_name}\nTEL:{phone}\nEND:VCARD");
        self.inner.send(chat, Content::Contact { display_name: display_name.into(), vcard }, None, None)
    }
}

#[async_trait]
impl Locations for Demo {
    async fn send_location(&self, chat: &str, lat: f64, lon: f64, name: Option<String>) -> Result<String> {
        self.inner.send(chat, Content::Location { latitude: lat, longitude: lon, name, address: None, live: false }, None, None)
    }
}

#[async_trait]
impl Profile for Demo {
    async fn own_profile(&self) -> Result<OwnProfile> {
        Ok(self.inner.state().profile.clone())
    }
    fn has_family_name(&self) -> bool {
        true
    }
    async fn set_name(&self, name: &str, family_name: &str) -> Result<()> {
        let mut state = self.inner.state();
        state.profile = OwnProfile { name: name.into(), family_name: family_name.into(), ..state.profile.clone() };
        drop(state);
        self.inner.emit(Event::OwnNameChanged { name: format!("{name} {family_name}").trim().into() });
        Ok(())
    }
    async fn set_about(&self, text: &str) -> Result<()> {
        self.inner.state().profile.about = text.into();
        Ok(())
    }
    fn has_mood(&self) -> bool {
        true
    }
    async fn set_mood(&self, _text: &str, _emoji: Option<String>, _hours: Option<u64>) -> Result<()> {
        Ok(())
    }
    async fn set_profile_picture(&self, _path: PathBuf) -> Result<()> {
        Ok(())
    }
    async fn about(&self, jid: &str) -> Result<Option<String>> {
        Ok((jid == "person:anna").then(|| "Outside".into()))
    }
}

#[async_trait]
impl Privacy for Demo {
    async fn privacy_settings(&self) -> Result<Vec<(PrivacyCategory, String)>> {
        let state = self.inner.state();
        Ok(PrivacyCategory::ALL.iter().map(|c| (*c, state.privacy.get(c).cloned().unwrap_or_else(|| "all".into()))).collect())
    }
    async fn set_privacy(&self, category: PrivacyCategory, value: &str) -> Result<()> {
        self.inner.state().privacy.insert(category, value.into());
        Ok(())
    }
    async fn set_default_disappearing(&self, _seconds: u32) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl Usernames for Demo {
    async fn lookup_username(&self, username: &str) -> Result<Option<String>> {
        Ok((username.trim_start_matches('@') == "grace").then(|| "person:grace".into()))
    }
    fn can_have_one(&self) -> bool {
        true
    }
    async fn own_username(&self) -> Result<Option<OwnUsername>> {
        Ok(self.inner.state().username.clone())
    }
    fn is_name(&self, name: &str) -> bool {
        name.len() >= 3 && !name.starts_with(|c: char| c.is_ascii_digit())
    }
    fn is_number(&self, number: &str) -> bool {
        number.len() >= 2
    }
    async fn set_username(&self, wanted: &str) -> Result<OwnUsername> {
        let name = if wanted.contains('.') { wanted.into() } else { format!("{wanted}.42") };
        let mine = OwnUsername { name, link: Some(format!("https://example.org/#{wanted}")) };
        self.inner.state().username = Some(mine.clone());
        Ok(mine)
    }
    async fn remove_username(&self) -> Result<()> {
        self.inner.state().username = None;
        Ok(())
    }
    async fn renew_username_link(&self) -> Result<OwnUsername> {
        let mut state = self.inner.state();
        let mine = state.username.as_mut().ok_or(Fault::NotFound)?;
        mine.link = Some(format!("https://example.org/#{}-again", mine.name));
        Ok(mine.clone())
    }
}

/// The other person's camera: colours that move, until nobody looks any more.
fn film(to: async_channel::Sender<RemoteVideoFrame>) {
    std::thread::spawn(move || {
        for n in 0u32.. {
            let (width, height) = (320u32, 180u32);
            let data = (0..width * height).flat_map(|i| [(i % width + n) as u8, (i / width) as u8, 160, 255]).collect();
            let frame = RemoteVideoFrame { picture: VideoData::Rgba { width, height, data }, orientation: 0, sender: None };
            if to.send_blocking(frame).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[async_trait]
impl Calls for Demo {
    fn abilities(&self) -> serpents_core::backend::CallAbilities {
        serpents_core::backend::CallAbilities { groups: true, links: true, reactions: true, invites: true, one_way_video: true, raw_video: true }
    }
    async fn create_call_link(&self, _video: bool) -> Result<String> {
        Ok("https://example.org/call/demo".into())
    }
    async fn start_call(&self, peer: &str, video: Option<VideoEndpoints>) -> Result<String> {
        self.inner.ring(peer, video.is_some())
    }
    async fn start_group_call(&self, group: &str, video: Option<VideoEndpoints>) -> Result<String> {
        self.inner.ring(group, video.is_some())
    }
    async fn join_call_link(&self, _link: &str, _video: Option<VideoEndpoints>) -> Result<String> {
        Err(Fault::CallOver.into())
    }
    async fn accept_call(&self, _call_id: &str, _video: Option<VideoEndpoints>) -> Result<()> {
        Ok(())
    }
    async fn call_control(&self, call_id: &str, control: CallControl) -> Result<()> {
        if let CallControl::ReceiveVideo(to) | CallControl::StartVideo(VideoEndpoints { incoming: to, .. }) = &control {
            film(to.clone());
        }
        if matches!(control, CallControl::Hangup | CallControl::Reject) && self.inner.state().calls.remove(call_id).is_some() {
            self.inner.store.finish_call(call_id, CallResult::Connected, 3, false)?;
            self.inner.call_line(call_id);
            self.inner.emit(Event::CallEnded { call_id: call_id.into(), reason: "ended".into() });
        }
        Ok(())
    }
}
