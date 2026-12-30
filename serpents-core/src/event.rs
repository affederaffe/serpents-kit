use crate::error::Error;
use crate::model::{CallInfo, ChatActivity, ChatMessage, ChatSummary, MsgKey, StatusUpdate};

/// What the phone says about the rest of a chat's history after a batch
/// from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryEnd {
    /// More messages remain on the phone.
    MoreOnPhone,
    /// Nothing older on the phone: the chat's beginning.
    Complete,
    /// More remain, but the phone does not give this device access to them.
    NoAccess,
    /// The phone serves nothing older on demand (it stops about a year back);
    /// the rest is only on the phone. A batch may still come with this.
    OnDemandLimit,
    /// The answer did not say.
    Unknown,
}

/// What the other person's camera in a call is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerVideo {
    On,
    Off,
    Paused,
}

/// How far a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    /// At the other end.
    Ringing,
    /// Both can hear each other.
    Connected,
    /// The connection was lost, and is being made again.
    Reconnecting,
}

/// Everything the UI needs to react to. Delivered on the channel that comes from
/// the app's library when it starts.
#[derive(Debug, Clone)]
pub enum Event {
    /// Render this as a QR code; it rotates roughly every 20 seconds.
    QrCode { code: String, valid_secs: u64 },
    /// The code was scanned and the phone accepted the link; the session is being
    /// set up. If that fails, another [`Event::QrCode`] follows.
    PairSuccess,
    Connected { own_jid: String, push_name: String },
    /// Our profile name changed (on the phone, or set here).
    OwnNameChanged { name: String },
    Disconnected,
    /// The session was removed (from the phone or by logging out).
    LoggedOut { reason: String },
    /// History sync, group list or app-state sync changed many chats at once.
    ChatsReloaded,
    ChatUpdated(ChatSummary),
    ChatRemoved(String),
    NewMessage(ChatMessage),
    /// Reaction, edit, revoke, receipt, star, pin or poll vote changed a message.
    MessageChanged(ChatMessage),
    MessageRemoved(MsgKey),
    Activity { chat: String, sender: String, activity: ChatActivity },
    Presence { jid: String, online: bool, last_seen: Option<i64> },
    StatusPosted(StatusUpdate),
    /// Several at once, with the history.
    StatusesChanged,
    GroupChanged(String),
    IncomingCall(CallInfo),
    CallEnded { call_id: String, reason: String },
    /// Participants waiting for approval to join a call link (as admin).
    CallWaitingRoom { call_id: String, users: Vec<(String, String)> },
    /// The peer asks to turn the call into a video call.
    CallVideoRequest { call_id: String },
    /// With [`CallPhase::Connected`] the call's line in its chat is to change, too
    /// ([`crate::CallResult::Connected`], without a duration): it then shows the time.
    CallPhase { call_id: String, phase: CallPhase },
    /// Media connected, hand raised, reaction, screen share, roster change…
    CallUpdate { call_id: String, text: String },
    /// The encoder should send a keyframe soon.
    CallKeyframeNeeded { call_id: String },
    /// The other person's camera went on, off or was paused.
    CallPeerVideo { call_id: String, video: PeerVideo },
    /// Someone in the call sent an emoji reaction.
    CallReaction { call_id: String, name: String, emoji: String },
    /// A profile picture changed; drop cached images of this JID.
    AvatarChanged(String),
    /// Favourite or recent stickers, or the installed packs, changed.
    StickersChanged,
    /// The call log changed.
    CallsChanged,
    /// Custom lists or favourites changed.
    ListsChanged,
    /// The phone answered a request for older messages of `chat` (or pushed some).
    HistoryLoaded { chat: String, end: HistoryEnd },
    /// The first sync after linking goes on: `messages` came by now, all in all;
    /// `percent` of it is done, if that is known.
    HistorySync { messages: u64, percent: Option<u32>, done: bool },
    /// The files of the first sync are fetched: `files` of `all` by now.
    MediaSync { files: u64, all: u64, done: bool },
    /// A non-fatal error worth a toast.
    Error(Error),
}
