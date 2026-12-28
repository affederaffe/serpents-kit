//! What can be attached to a message.

use std::path::PathBuf;

/// An attachment to send.
#[derive(Debug, Clone)]
pub struct Attachment {
    pub path: PathBuf,
    pub kind: AttachKind,
    pub caption: Option<String>,
    pub view_once: bool,
    /// Length of a voice note, in seconds.
    pub seconds: u32,
}

/// What kind of attachment the user picked in the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachKind {
    /// Photo or video, detected from the file type.
    Media,
    Document,
    /// Plain audio file (not a voice note).
    Audio,
    /// Recorded voice note (Ogg/Opus).
    VoiceNote,
    /// Image converted to a 512×512 WebP sticker.
    Sticker,
    /// Short MP4 played as a looping GIF (local file, no GIPHY).
    Gif,
}
