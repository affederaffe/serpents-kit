//! What the UI can ask for, and the pictures of a call.

/// Chat-level actions synced to all devices through app state.
#[derive(Debug, Clone, Copy)]
pub enum ChatAction {
    Archive(bool),
    Pin(bool),
    /// `Some(-1)` = forever, `Some(unix_secs)` = until, `None` = unmute.
    Mute(Option<i64>),
    MarkUnread,
    Lock(bool),
    Favourite(bool),
    Clear,
    Delete,
    Block(bool),
}

#[derive(Debug, Clone)]
pub enum GroupAction {
    Subject(String),
    Description(Option<String>),
    AnnounceOnly(bool),
    Locked(bool),
    ApprovalRequired(bool),
    InviteLink { reset: bool },
    Add(Vec<String>),
    Remove(Vec<String>),
    Promote(Vec<String>),
    Demote(Vec<String>),
    Leave,
    Join(String),
}

#[derive(Debug, Clone)]
pub enum CallControl {
    Mute(bool),
    RaiseHand(bool),
    React(String),
    RequireApproval(bool),
    Admit(String),
    Deny(String),
    /// Add someone to an ongoing group call (shows as an invite).
    Invite(String),
    /// Ring a group member who has not joined yet.
    Ring(String),
    /// Turn on our camera (or upgrade a voice call to video).
    StartVideo(VideoEndpoints),
    /// Accept the peer's request to switch to video.
    AcceptVideo(VideoEndpoints),
    StopVideo,
    /// Mark our video as screen sharing (the UI swaps the capture source).
    ScreenShare(bool),
    Hangup,
    Reject,
}

/// A received H.264 access unit (Annex-B).
#[derive(Debug, Clone)]
pub struct RemoteVideoFrame {
    pub data: Vec<u8>,
    /// A decoder can start here.
    pub keyframe: bool,
    /// Quarter turns (0..3) as the sender's camera is held.
    pub orientation: u8,
    /// Who sent it, in a group call.
    pub sender: Option<String>,
}

/// The UI's side of the pictures: encoded H.264 access units going out
/// (Annex-B byte stream, one per item), and those coming in.
#[derive(Debug, Clone)]
pub struct VideoEndpoints {
    pub outgoing: async_channel::Receiver<Vec<u8>>,
    pub incoming: async_channel::Sender<RemoteVideoFrame>,
}
