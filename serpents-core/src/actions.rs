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
    /// Where the other person's pictures go, while our camera is off.
    ReceiveVideo(async_channel::Sender<RemoteVideoFrame>),
    /// Mark our video as screen sharing (the UI swaps the capture source).
    ScreenShare(bool),
    Hangup,
    Reject,
}

/// A picture of a video, as the backend wants it ([`crate::backend::CallAbilities`]).
#[derive(Clone)]
pub enum VideoData {
    /// An H.264 access unit (Annex-B); a decoder can start at a keyframe.
    H264 { data: Vec<u8>, keyframe: bool },
    /// Not encoded: red, green, blue and alpha of each pixel, a byte each.
    Rgba { width: u32, height: u32, data: Vec<u8> },
}

impl std::fmt::Debug for VideoData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::H264 { data, keyframe } => write!(f, "H264({} bytes, keyframe: {keyframe})", data.len()),
            Self::Rgba { width, height, .. } => write!(f, "Rgba({width}×{height})"),
        }
    }
}

/// A received picture.
#[derive(Debug, Clone)]
pub struct RemoteVideoFrame {
    pub picture: VideoData,
    /// Quarter turns (0..3) as the sender's camera is held.
    pub orientation: u8,
    /// Who sent it, in a group call.
    pub sender: Option<String>,
}

/// The UI's side of the pictures: those going out, and those coming in.
#[derive(Debug, Clone)]
pub struct VideoEndpoints {
    pub outgoing: async_channel::Receiver<VideoData>,
    pub incoming: async_channel::Sender<RemoteVideoFrame>,
}
