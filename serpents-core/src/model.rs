//! Plain data types shared between the protocol layer and the UI. Addresses are
//! text that only the service understands (see [`crate::service`]).

use serde::{Deserialize, Serialize};
use crate::fl;

/// Identifies one message: chat, message id, whether we sent it and, in groups
/// and status, who did.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MsgKey {
    pub chat: String,
    pub id: String,
    pub from_me: bool,
    pub sender: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    Direct,
    Group,
    Community,
    Newsletter,
    Status,
    Broadcast,
}

/// Stored in place of "group" for a community's announcements group.
pub(crate) const ANNOUNCEMENTS: &str = "announcements";

impl ChatKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatKind::Direct => "direct",
            ChatKind::Group => "group",
            ChatKind::Community => "community",
            ChatKind::Newsletter => "newsletter",
            ChatKind::Status => "status",
            ChatKind::Broadcast => "broadcast",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "group" | ANNOUNCEMENTS => ChatKind::Group,
            "community" => ChatKind::Community,
            "newsletter" => ChatKind::Newsletter,
            "status" => ChatKind::Status,
            "broadcast" => ChatKind::Broadcast,
            _ => ChatKind::Direct,
        }
    }
}

/// Someone in the phone's address book, or known otherwise ([`Self::chosen`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedContact {
    /// The address their chat has (or would have).
    pub jid: String,
    pub name: String,
    /// Formatted; empty if not known, or if it is the `name`.
    pub number: String,
    /// Of someone who is not in the address book: the name they gave themselves.
    pub chosen: String,
}

impl SavedContact {
    /// Whether `query` (lower case) is in the name, or, written as a number
    /// ("0157 123", "+49 157"), in the phone number.
    pub fn matches(&self, query: &str) -> bool {
        let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let is_number = query.chars().all(|c| c.is_ascii_digit() || " +-/()".contains(c));
        // Without a saved name, the number is the name.
        let (number, wanted) = (digits(if self.number.is_empty() { &self.name } else { &self.number }), digits(query));
        let found = |d: &str| d.len() >= 3 && number.contains(d);
        // As it is, or with a leading 0 that stands for the country code.
        self.name.to_lowercase().contains(query) || self.is_called(query) || (is_number && (found(&wanted) || found(wanted.trim_start_matches('0'))))
    }
}

impl SavedContact {
    /// Whether `query` (lower case) is in the name they gave themselves.
    pub fn is_called(&self, query: &str) -> bool {
        self.chosen.to_lowercase().contains(query)
    }
}

/// One row of the chat list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub jid: String,
    pub name: String,
    pub kind: ChatKind,
    /// A community's announcements group.
    pub announcements: bool,
    pub preview: String,
    /// In a group: who wrote the message in `preview` (an address, or
    /// [`crate::info::ME`]); `None` for system messages.
    pub preview_sender: Option<String>,
    pub last_ts: i64,
    /// Nothing was written yet: there are no messages, or system messages only.
    pub empty: bool,
    pub unread: u32,
    /// When it was pinned (Unix time in milliseconds), 0: not pinned.
    pub pinned: i64,
    pub archived: bool,
    /// Unix seconds; `-1` = muted forever, `0` = not muted.
    pub muted_until: i64,
    pub favourite: bool,
    pub locked: bool,
    /// Disappearing-message timer in seconds, 0 = off.
    pub ephemeral: u32,
    /// For community subgroups: the parent community.
    pub parent: Option<String>,
    /// From someone we have not agreed to talk to yet (see
    /// [`crate::backend::Requests`]).
    pub request: bool,
}

impl ChatSummary {
    /// Someone there is no chat with yet, as if there were an empty one.
    pub fn without_messages(jid: &str) -> Self {
        Self {
            jid: jid.to_string(),
            name: String::new(),
            kind: crate::service::get().kind(jid),
            announcements: false,
            preview: String::new(),
            preview_sender: None,
            last_ts: 0,
            empty: true,
            unread: 0,
            pinned: 0,
            archived: false,
            muted_until: 0,
            favourite: false,
            locked: false,
            ephemeral: 0,
            parent: None,
            request: false,
        }
    }

    /// The order of the chat list: pinned chats first, the one
    /// pinned last on top, then the others by their newest message.
    pub fn list_order(a: &Self, b: &Self) -> std::cmp::Ordering {
        b.pinned.cmp(&a.pinned).then_with(|| if a.pinned > 0 { a.jid.cmp(&b.jid) } else { b.last_ts.cmp(&a.last_ts) })
    }

    /// Whether `name` is a name, not empty or a partly hidden number.
    pub fn has_name(&self) -> bool {
        !self.name.is_empty() && !crate::service::get().is_placeholder(&self.name)
    }

    pub fn is_muted(&self, now: i64) -> bool {
        self.muted_until == -1 || self.muted_until > now
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MessageStatus {
    Pending,
    Sent,
    Delivered,
    Read,
    Played,
    Failed,
}

impl MessageStatus {
    pub fn as_i64(self) -> i64 {
        self as i64
    }

    pub fn from_i64(v: i64) -> Self {
        match v {
            0 => Self::Pending,
            1 => Self::Sent,
            2 => Self::Delivered,
            3 => Self::Read,
            4 => Self::Played,
            _ => Self::Failed,
        }
    }
}

/// Decoded message body. Media carries metadata only; the bytes are fetched
/// on demand with [`crate::backend::Backend::download_media`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Text {
        text: String,
    },
    Image {
        caption: Option<String>,
        mime: String,
        width: u32,
        height: u32,
        thumbnail: Vec<u8>,
        view_once: bool,
        /// File size in bytes (0 if unknown).
        size: u64,
    },
    Video {
        caption: Option<String>,
        mime: String,
        seconds: u32,
        thumbnail: Vec<u8>,
        gif: bool,
        view_once: bool,
        /// File size in bytes (0 if unknown).
        size: u64,
    },
    Audio {
        seconds: u32,
        voice_note: bool,
        mime: String,
        /// Loudness samples (0–100) sent with voice notes; empty if unknown.
        waveform: Vec<u8>,
        view_once: bool,
    },
    Document {
        file_name: String,
        mime: String,
        size: u64,
        caption: Option<String>,
        pages: u32,
    },
    Sticker {
        animated: bool,
        thumbnail: Vec<u8>,
    },
    Contact {
        display_name: String,
        vcard: String,
    },
    Location {
        latitude: f64,
        longitude: f64,
        name: Option<String>,
        address: Option<String>,
        live: bool,
    },
    Poll {
        question: String,
        options: Vec<String>,
        selectable: u32,
    },
    Event {
        name: String,
        description: Option<String>,
        start_ts: i64,
        end_ts: Option<i64>,
        location: Option<String>,
        call_link: Option<String>,
        cancelled: bool,
    },
    /// System line ("You created this group", "Messages are now disappearing").
    System {
        text: String,
    },
    /// A fixed line in place of a message, worded in the user's language when
    /// shown (the cache keeps what it means, not its words).
    Notice {
        notice: Notice,
    },
    /// An invitation to join a group.
    /// A system message: who joined, what changed, … (see [`crate::info`]).
    Info(crate::info::Info),
    /// A call with this chat (from the call log), placed by us if the
    /// message is ours.
    Call {
        video: bool,
        result: CallResult,
        /// Seconds talked.
        duration: i64,
    },
    /// View-once media the service did not send here, only word that it came:
    /// it opens on the phone alone, and of what kind it is is not known.
    ViewOnce,
    GroupInvite {
        name: String,
        caption: Option<String>,
    },
    Unsupported {
        kind: String,
    },
}

impl Content {
    /// Summary text for the chat list. Kept whole (newlines included): the UI
    /// flattens it to one ellipsized line and shows the full text as tooltip.
    pub fn preview(&self) -> String {
        self.summary().text()
    }

    /// What [`Content::preview`] says, without its words: kept in the cache
    /// (chat list, quotes) and worded when shown.
    pub fn summary(&self) -> Summary {
        match self {
            Content::Text { text, .. } => Summary::Text(text.clone()),
            c if c.is_view_once() => Summary::ViewOnce(c.view_once_kind().into()),
            Content::Image { caption, .. } => Summary::Photo(caption.clone()),
            Content::Video { caption, gif: true, .. } => Summary::Gif(caption.clone()),
            Content::Video { caption, .. } => Summary::Video(caption.clone()),
            Content::Audio { voice_note: true, seconds, .. } => Summary::Voice(*seconds),
            Content::Audio { .. } => Summary::Audio,
            Content::Document { file_name, .. } => Summary::Document(file_name.clone()),
            Content::Sticker { .. } => Summary::Sticker,
            Content::Contact { display_name, .. } => Summary::Contact(display_name.clone()),
            Content::Location { name, .. } => Summary::Location(name.clone()),
            Content::Poll { question, .. } => Summary::Poll(question.clone()),
            Content::Event { name, .. } => Summary::Event(name.clone()),
            Content::System { text } => Summary::Text(text.clone()),
            Content::Notice { notice } => Summary::Notice(*notice),
            Content::ViewOnce => Summary::ViewOnce("other".into()),
            Content::Info(info) => Summary::Info { info: info.clone(), names: Default::default() },
            Content::Call { video, result, .. } => Summary::Call { video: *video, result: *result },
            Content::GroupInvite { name, .. } => Summary::GroupInvite(name.clone()),
            Content::Unsupported { kind } => Summary::Unsupported(kind.clone()),
        }
    }

    /// What a search finds a message by: its text, caption, names and the like.
    pub fn searchable(&self) -> Vec<&str> {
        fn some<'a>(texts: &[Option<&'a str>]) -> Vec<&'a str> {
            texts.iter().copied().flatten().collect()
        }
        match self {
            c if c.is_view_once() => Vec::new(),
            Content::Text { text } => some(&[Some(text)]),
            Content::Image { caption, .. } | Content::Video { caption, .. } => some(&[caption.as_deref()]),
            Content::Document { file_name, caption, .. } => some(&[caption.as_deref(), Some(file_name)]),
            Content::Contact { display_name, .. } => vec![display_name],
            Content::Location { name, address, .. } => some(&[name.as_deref(), address.as_deref()]),
            Content::Poll { question, options, .. } => std::iter::once(question).chain(options).map(String::as_str).collect(),
            Content::Event { name, description, location, .. } => {
                some(&[Some(name), description.as_deref(), location.as_deref()])
            }
            Content::GroupInvite { name, caption } => some(&[caption.as_deref(), Some(name)]),
            _ => Vec::new(),
        }
    }

    /// A photo, video or voice message that can be opened only once.
    pub fn is_view_once(&self) -> bool {
        matches!(
            self,
            Content::Image { view_once: true, .. }
                | Content::Video { view_once: true, .. }
                | Content::Audio { view_once: true, .. }
                | Content::ViewOnce
        )
    }

    /// Marks media as view-once (it came in a view-once wrapper).
    pub fn set_view_once(&mut self) {
        if let Content::Image { view_once, .. } | Content::Video { view_once, .. } | Content::Audio { view_once, .. } = self {
            *view_once = true;
        }
    }

    /// The kind of view-once media, as the `kind` of its texts: photo, video,
    /// voice or other.
    pub fn view_once_kind(&self) -> &'static str {
        match self {
            Content::Image { .. } => "photo",
            Content::Video { .. } => "video",
            Content::Audio { .. } => "voice",
            _ => "other",
        }
    }

    pub fn is_media(&self) -> bool {
        matches!(
            self,
            Content::Image { .. }
                | Content::Video { .. }
                | Content::Audio { .. }
                | Content::Document { .. }
                | Content::Sticker { .. }
        )
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Content::Text { text, .. } => Some(text),
            Content::Image { caption, .. }
            | Content::Video { caption, .. }
            | Content::Document { caption, .. } => caption.as_deref(),
            _ => None,
        }
    }
}

/// A fixed line in place of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    /// Deleted for everyone by its sender.
    Deleted,
    /// Deleted for everyone by us.
    YouDeleted,
    /// A call (in the chat's history).
    Call,
}

impl Notice {
    pub fn text(self) -> String {
        match self {
            Notice::Deleted => fl!("message-deleted"),
            Notice::YouDeleted => fl!("you-deleted-message"),
            Notice::Call => fl!("call-message"),
        }
    }
}

/// A message's one-line summary as data (see [`Content::summary`]), stored in
/// the cache so it can be worded in whatever language is active when shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Summary {
    Text(String),
    Photo(Option<String>),
    Gif(Option<String>),
    Video(Option<String>),
    Voice(u32),
    Audio,
    Document(String),
    Sticker,
    Contact(String),
    Location(Option<String>),
    Poll(String),
    Event(String),
    Notice(Notice),
    GroupInvite(String),
    Unsupported(String),
    /// View-once media, by kind (see [`Content::view_once_kind`]).
    ViewOnce(String),
    /// Someone's status (story) that is over, or was never here.
    Story,
    /// A call; missed ones say so.
    Call { video: bool, result: CallResult },
    /// A system message, with the names it needs (address, (name, is us)),
    /// taken when it was stored.
    Info {
        info: crate::info::Info,
        names: std::collections::BTreeMap<String, (String, bool)>,
    },
}

impl Summary {
    /// The summary in the user's language.
    pub fn text(&self) -> String {
        match self {
            Summary::Text(t) => t.clone(),
            Summary::Photo(c) => with_caption(&fl!("preview-photo"), c),
            Summary::Gif(c) => with_caption(&fl!("preview-gif"), c),
            Summary::Video(c) => with_caption(&fl!("preview-video"), c),
            Summary::Voice(seconds) => fl!("preview-voice-message", duration = fmt_duration(*seconds)),
            Summary::Audio => fl!("preview-audio"),
            Summary::Document(name) => format!("📄 {name}"),
            Summary::Sticker => fl!("preview-sticker"),
            Summary::Contact(name) => format!("👤 {name}"),
            Summary::Location(name) => format!("📍 {}", name.clone().unwrap_or_else(|| fl!("preview-location"))),
            Summary::Poll(q) => format!("📊 {q}"),
            Summary::Event(name) => format!("📅 {name}"),
            Summary::Notice(n) => n.text(),
            Summary::GroupInvite(name) => fl!("group-invitation", name = name.as_str()),
            Summary::Unsupported(_) => fl!("preview-unsupported"),
            Summary::Story => fl!("preview-story", stories = crate::service::stories()),
            Summary::ViewOnce(kind) => fl!("preview-view-once", kind = kind.as_str()),
            Summary::Call { video, result } => {
                let kind = if *video { "video" } else { "voice" };
                if result.is_missed() {
                    fl!("preview-missed-call", kind = kind)
                } else {
                    fl!("preview-call", kind = kind)
                }
            }
            Summary::Info { info, names } => {
                let name = |j: &str| match names.get(j) {
                    Some((n, _)) => n.clone(),
                    // Never an internal id.
                    None if crate::service::get().is_main(j) => fl!("unknown-contact"),
                    None => crate::service::get().user(j).to_string(),
                };
                let is_me = |j: &str| names.get(j).is_some_and(|(_, me)| *me);
                info.text(&crate::info::InfoContext { name: &name, is_me: &is_me, community: false })
            }
        }
    }

    /// The form kept in the cache.
    pub fn to_stored(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Reads a cached summary (empty for a chat without messages).
    pub fn from_stored(stored: &str) -> Summary {
        serde_json::from_str(stored).unwrap_or_else(|_| Summary::Text(stored.to_string()))
    }
}

fn with_caption(label: &str, caption: &Option<String>) -> String {
    match caption {
        Some(c) if !c.is_empty() => format!("{label} · {c}"),
        _ => label.to_string(),
    }
}

pub fn fmt_duration(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quoted {
    pub id: String,
    pub sender: Option<String>,
    /// The quoted message's [`Summary`] in its stored form; [`Quoted::text`]
    /// words it.
    pub preview: String,
}

impl Quoted {
    /// The quoted message's summary in the user's language.
    pub fn text(&self) -> String {
        Summary::from_stored(&self.preview).text()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    pub sender: String,
    pub emoji: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub who: String,
    /// When (Unix seconds), 0: not, or not known.
    pub delivered: i64,
    pub read: i64,
    pub played: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollTally {
    pub option: String,
    pub voters: Vec<String>,
}

/// How a part of a message's text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextStyle {
    Bold,
    Italic,
    Strikethrough,
    Monospace,
    /// Hidden until one asks to see it.
    Spoiler,
}

/// From `start` to before `end`, in bytes of [`Content::text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyledRange {
    pub start: usize,
    pub end: usize,
    pub style: TextStyle,
}

/// `text` with everything that is hidden until asked for made unreadable.
pub fn without_spoilers(text: &str, styles: &[StyledRange]) -> String {
    let hidden = |at: usize| styles.iter().any(|s| s.style == TextStyle::Spoiler && (s.start..s.end).contains(&at));
    text.char_indices().map(|(at, c)| if hidden(at) && !c.is_whitespace() { '▒' } else { c }).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub key: MsgKey,
    pub sender_name: String,
    pub timestamp: i64,
    pub content: Content,
    /// Of the content's text.
    pub styles: Vec<StyledRange>,
    pub quoted: Option<Quoted>,
    pub forwarded: bool,
    pub status: MessageStatus,
    pub starred: bool,
    pub edited: bool,
    pub revoked: bool,
    pub pinned: bool,
    pub reactions: Vec<Reaction>,
    pub poll_tally: Vec<PollTally>,
    /// Local path once the attachment was downloaded.
    pub media_path: Option<String>,
}

/// What became of a view-once photo or video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewOnceState {
    Unopened,
    Opened,
    /// Never opened within two weeks.
    Expired,
}

impl ChatMessage {
    /// What [`Content::summary`] says, without giving away what is hidden.
    pub fn summary(&self) -> Summary {
        if self.styles.iter().all(|s| s.style != TextStyle::Spoiler) {
            return self.content.summary();
        }
        let mut content = self.content.clone();
        match &mut content {
            Content::Text { text, .. }
            | Content::Image { caption: Some(text), .. }
            | Content::Video { caption: Some(text), .. }
            | Content::Document { caption: Some(text), .. } => *text = without_spoilers(text, &self.styles),
            _ => {}
        }
        content.summary()
    }

    /// The same in the user's language.
    pub fn preview(&self) -> String {
        self.summary().text()
    }

    /// The state of view-once media at `now` (Unix seconds), by WhatsApp's
    /// rules: opened once its status is "played". `None` for anything else.
    pub fn view_once_state(&self, now: i64) -> Option<ViewOnceState> {
        const EXPIRES_AFTER: i64 = 14 * 24 * 60 * 60;
        self.content.is_view_once().then(|| match self.status {
            MessageStatus::Played => ViewOnceState::Opened,
            _ if now - self.timestamp >= EXPIRES_AFTER => ViewOnceState::Expired,
            _ => ViewOnceState::Unopened,
        })
    }
}

/// A group of a community, as the communities tab lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommunityGroup {
    pub jid: String,
    pub name: String,
    /// The community's announcements group (every member is in it).
    pub announcements: bool,
    /// We are in it.
    pub member: bool,
    pub participants: Option<u32>,
}

/// What can be seen of a community's group before joining it.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPreview {
    pub jid: String,
    pub name: String,
    pub description: Option<String>,
    pub creator: Option<String>,
    /// Unix seconds.
    pub created: Option<i64>,
    /// Its members, as the app files them; possibly not all of them.
    pub members: Vec<String>,
    /// How many members it has.
    pub count: u32,
}

/// The result of asking to join a community's group.
#[derive(Debug, Clone, PartialEq)]
pub enum JoinOutcome {
    Joined(String),
    /// The group's admins must approve.
    Requested,
}

/// A list of chats the user made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatList {
    pub id: String,
    pub name: String,
    pub color: i32,
    pub chats: Vec<String>,
}

/// A sticker the app knows of: from a message, a favourite, the recents or an
/// installed sticker pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Sticker {
    /// Base64 SHA-256 of the sticker file: what makes it the same sticker
    /// (favourites and recents are keyed by it).
    pub hash: String,
    pub animated: bool,
    /// Lottie stickers (`application/was`) the app cannot draw.
    pub lottie: bool,
    pub favourite: bool,
    /// The installed pack it belongs to.
    pub pack: Option<String>,
    pub emojis: Vec<String>,
    /// The downloaded file, once fetched.
    pub path: Option<String>,
}

/// A sticker pack (from the sticker store).
#[derive(Debug, Clone, PartialEq)]
pub struct StickerPackInfo {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: Option<String>,
    pub animated: bool,
    /// The pack's icon (PNG), once fetched; may be empty.
    pub tray: Vec<u8>,
    /// Where to fetch the icon from (see [`crate::backend::Stickers::sticker_image`]).
    pub tray_id: Option<String>,
    pub installed: bool,
}

/// An event to create in a chat.
#[derive(Debug, Clone)]
pub struct NewEvent {
    pub name: String,
    pub description: Option<String>,
    /// Start and end, Unix seconds.
    pub start: i64,
    pub end: Option<i64>,
    pub location: Option<String>,
    /// Attach a new video call link.
    pub with_call_link: bool,
}

/// What two people compare to be sure that nobody is between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyNumber {
    /// To be read out: digits only.
    pub digits: String,
    /// To be scanned: what the QR code holds.
    pub code: Vec<u8>,
    /// The user compared it, and it was right.
    pub verified: bool,
}

/// Group or community details for the info pane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupInfo {
    pub jid: String,
    pub subject: String,
    pub description: Option<String>,
    pub owner: Option<String>,
    pub created: i64,
    pub participants: Vec<Participant>,
    pub announce_only: bool,
    pub locked: bool,
    pub approval_required: bool,
    pub ephemeral: u32,
    pub is_community: bool,
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Participant {
    pub jid: String,
    pub name: String,
    pub admin: bool,
    pub super_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Channel {
    pub jid: String,
    pub name: String,
    pub description: Option<String>,
    pub subscribers: u64,
    pub verified: bool,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelPost {
    pub server_id: u64,
    pub timestamp: i64,
    pub content: Content,
    pub reactions: Vec<(String, u64)>,
}

/// Someone's status updates of the last 24 hours, oldest first.
#[derive(Debug, Clone)]
pub struct PersonStatuses {
    /// Their address: the LID where it is known.
    pub who: String,
    pub from_me: bool,
    pub updates: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusUpdate {
    pub key: MsgKey,
    pub sender_name: String,
    pub timestamp: i64,
    pub content: Content,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatActivity {
    Typing,
    Recording,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinDuration {
    Day,
    Week,
    Month,
    /// Until someone unpins it.
    Forever,
}

impl PinDuration {
    /// In seconds; `None`: without an end.
    pub fn seconds(self) -> Option<u32> {
        const DAY: u32 = 24 * 60 * 60;
        match self {
            PinDuration::Day => Some(DAY),
            PinDuration::Week => Some(7 * DAY),
            PinDuration::Month => Some(30 * DAY),
            PinDuration::Forever => None,
        }
    }
}

/// Privacy setting categories exposed in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivacyCategory {
    LastSeen,
    Online,
    ProfilePhoto,
    About,
    Groups,
    ReadReceipts,
    Calls,
    Messages,
}

impl PrivacyCategory {
    pub const ALL: [PrivacyCategory; 8] = [
        PrivacyCategory::LastSeen,
        PrivacyCategory::Online,
        PrivacyCategory::ProfilePhoto,
        PrivacyCategory::About,
        PrivacyCategory::Groups,
        PrivacyCategory::ReadReceipts,
        PrivacyCategory::Calls,
        PrivacyCategory::Messages,
    ];

    pub fn label(self) -> String {
        match self {
            PrivacyCategory::LastSeen => fl!("privacy-last-seen"),
            PrivacyCategory::Online => fl!("privacy-online"),
            PrivacyCategory::ProfilePhoto => fl!("privacy-profile-photo"),
            PrivacyCategory::About => fl!("privacy-about"),
            PrivacyCategory::Groups => fl!("privacy-groups"),
            PrivacyCategory::ReadReceipts => fl!("privacy-read-receipts"),
            PrivacyCategory::Calls => fl!("privacy-calls"),
            PrivacyCategory::Messages => fl!("privacy-messages"),
        }
    }

    /// Wire values valid for this category, in display order.
    pub fn values(self) -> &'static [&'static str] {
        match self {
            PrivacyCategory::LastSeen
            | PrivacyCategory::ProfilePhoto
            | PrivacyCategory::About
            | PrivacyCategory::Groups => &["all", "contacts", "none"],
            PrivacyCategory::Online => &["all", "match_last_seen"],
            PrivacyCategory::ReadReceipts => &["all", "none"],
            PrivacyCategory::Calls => &["all", "known", "contacts"],
            PrivacyCategory::Messages => &["all", "contacts"],
        }
    }
}

pub fn privacy_value_label(value: &str) -> String {
    match value {
        "all" => fl!("privacy-everyone"),
        "contacts" => fl!("privacy-my-contacts"),
        "none" => fl!("privacy-nobody"),
        "contact_blacklist" => fl!("privacy-my-contacts-except"),
        "match_last_seen" => fl!("privacy-same-as-last-seen"),
        "known" => fl!("privacy-known-numbers"),
        _ => fl!("privacy-other"),
    }
}

/// How a call ended, as the call log shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallResult {
    /// Still ringing (or no outcome reported yet).
    Ringing,
    Connected,
    Missed,
    Rejected,
    /// Placed by us and given up before anyone answered.
    Cancelled,
    AcceptedElsewhere,
    Unavailable,
    Failed,
}

impl CallResult {
    pub fn as_str(self) -> &'static str {
        match self {
            CallResult::Ringing => "ringing",
            CallResult::Connected => "connected",
            CallResult::Missed => "missed",
            CallResult::Rejected => "rejected",
            CallResult::Cancelled => "cancelled",
            CallResult::AcceptedElsewhere => "accepted_elsewhere",
            CallResult::Unavailable => "unavailable",
            CallResult::Failed => "failed",
        }
    }

    /// Not answered by us: someone's call we missed.
    pub fn is_missed(self) -> bool {
        matches!(self, CallResult::Missed)
    }

    /// The call's line in its chat: a title ("Missed voice call") and what
    /// became of it ("2 min 5 s", "No answer"). `from_me`: placed by us.
    pub fn line(self, video: bool, from_me: bool, duration: i64) -> (String, String) {
        let kind = if video { "video" } else { "voice" };
        let title = match (from_me, self) {
            (false, CallResult::Missed | CallResult::Cancelled) => fl!("call-line-missed", kind = kind),
            (false, CallResult::Rejected) => fl!("call-line-declined", kind = kind),
            (true, _) => fl!("call-line-outgoing", kind = kind),
            (false, _) => fl!("call-line-incoming", kind = kind),
        };
        let detail = match self {
            CallResult::Connected if duration > 0 => call_duration(duration),
            CallResult::Connected => fl!("call-line-connected"),
            CallResult::AcceptedElsewhere => fl!("call-line-elsewhere"),
            CallResult::Ringing => fl!("call-line-ringing"),
            CallResult::Missed | CallResult::Cancelled if !from_me => fl!("call-line-call-back"),
            CallResult::Missed => fl!("call-line-no-answer"),
            CallResult::Rejected if from_me => fl!("call-line-declined-by-them"),
            CallResult::Rejected => fl!("call-line-call-back"),
            CallResult::Cancelled => fl!("call-line-cancelled"),
            CallResult::Unavailable => fl!("call-line-unavailable"),
            CallResult::Failed => fl!("call-line-failed"),
        };
        (title, detail)
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "connected" => CallResult::Connected,
            "missed" => CallResult::Missed,
            "rejected" => CallResult::Rejected,
            "cancelled" => CallResult::Cancelled,
            "accepted_elsewhere" => CallResult::AcceptedElsewhere,
            "unavailable" => CallResult::Unavailable,
            "failed" => CallResult::Failed,
            _ => CallResult::Ringing,
        }
    }
}

/// "45 s", "2 min 5 s", "1 h 3 min".
fn call_duration(seconds: i64) -> String {
    let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if h > 0 {
        fl!("call-duration-hours", hours = h, minutes = m)
    } else if m > 0 {
        fl!("call-duration-minutes", minutes = m, seconds = s)
    } else {
        fl!("call-duration-seconds", seconds = s)
    }
}

/// One entry of the call log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallRecord {
    pub id: String,
    /// The other person, or the group for a group call.
    pub peer: String,
    pub from_me: bool,
    pub video: bool,
    pub group: bool,
    pub result: CallResult,
    /// Start of the call (unix seconds).
    pub timestamp: i64,
    /// Seconds talked; 0 for calls that did not connect.
    pub duration: i64,
}

/// An incoming or ongoing call as the UI sees it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallInfo {
    pub call_id: String,
    /// For group calls: the group, so the UI can show its name.
    pub group_jid: Option<String>,
    pub peer: String,
    pub peer_name: String,
    pub video: bool,
    pub group: bool,
}

/// What one can look for among all that was sent in a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// Photos and videos.
    Media,
    /// Voice messages, too.
    Audio,
    Links,
    Files,
}

/// What others see of the account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnProfile {
    pub name: String,
    /// Empty if it is part of `name` (see `Profile::has_family_name`).
    pub family_name: String,
    pub about: String,
}

/// A name by which one can be found without a phone number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnUsername {
    pub name: String,
    /// Leads to a chat with the user: to share, also as a QR code. `None`: there is none yet.
    pub link: Option<String>,
}
