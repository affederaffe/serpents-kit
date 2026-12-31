//! The interface between the UI and a messenger's library.
//!
//! [`Backend`] is what every messenger has. Everything else is a trait of its
//! own that the backend may offer, e.g. [`Backend::polls`]. A command for a
//! feature that is missing ends in [`Supported::supported`]'s error; the UI does not
//! offer it in the first place.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::media::Attachment;
use crate::store::Store;
use crate::{CallControl, ChatAction, Config, Fault, GroupAction, PrivacyConfig, Result, VideoEndpoints};
use crate::model::*;

/// A feature, or an error if the messenger lacks it.
pub trait Supported<T: ?Sized> {
    fn supported(self) -> Result<T>
    where
        T: Sized;
}

impl<T> Supported<T> for Option<T> {
    fn supported(self) -> Result<T> {
        self.ok_or_else(|| Fault::App.with("this messenger lacks the feature"))
    }
}

/// What every messenger can do. What only some can is behind an [`Option`]: the UI
/// leaves out what is not there.
#[async_trait]
pub trait Backend: Send + Sync {
    fn config(&self) -> &Config;
    /// Direct, synchronous access to the local cache (cheap SQLite reads).
    fn store(&self) -> &Store;
    /// The local cache as a shared handle, for queries on worker threads
    /// (e.g. `gio::spawn_blocking`), so they never run on the UI thread.
    fn shared_store(&self) -> Arc<Store>;
    fn own_jid(&self) -> Option<String>;
    /// Unlinks this device from the account and wipes the local session.
    /// Unlinks this device, then starts a fresh pairing session: a new QR code
    /// arrives as [`serpents_core::Event::QrCode`]. The local message cache stays.
    async fn logout(&self) -> Result<()>;
    /// Sends text, optionally as a reply to `quoted_id`.
    async fn send_text(&self, chat: &str, text: &str, quoted_id: Option<&str>) -> Result<String>;
    /// Uploads and sends an attachment. It is in the chat at once, as pending. Several
    /// may be sent at the same time: they are shown in the order of the calls, and only
    /// some of them uploaded at once.
    async fn send_attachment(&self, chat: &str, attachment: Attachment, quoted_id: Option<&str>) -> Result<String>;
    async fn react(&self, key: &MsgKey, emoji: &str) -> Result<()>;
    async fn edit(&self, key: &MsgKey, new_text: &str) -> Result<()>;
    /// Whether the service still takes an edit of this message: most do for some time
    /// only.
    fn can_edit(&self, message: &ChatMessage) -> bool {
        message.key.from_me && !message.revoked && matches!(message.content, Content::Text { .. })
    }
    /// Deletes for everyone (own messages; group admins also for others').
    async fn revoke(&self, key: &MsgKey) -> Result<()>;
    async fn delete_for_me(&self, key: &MsgKey) -> Result<()>;
    async fn forward(&self, key: &MsgKey, to: &str) -> Result<String>;
    /// Whether the file of a message can be had at all: stored here, or sent
    /// with the key to decrypt it (received view-once media is not).
    fn has_media_file(&self, key: &MsgKey) -> bool;
    /// Downloads and decrypts an attachment into the media directory. When
    /// the service no longer has it (expired after some weeks, or an old
    /// history link), asks the phone to upload it again, where the service
    /// knows that, and downloads that copy. Use it for explicit user
    /// actions only: each fallback wakes the phone.
    async fn download_media(&self, key: &MsgKey) -> Result<PathBuf>;
    /// Like [`Self::download_media`], but from the server only: never asks the phone.
    /// Fails with [`crate::Fault::MediaExpired`] when it is gone there. For
    /// automatic downloads (inline photos).
    async fn download_media_from_cdn(&self, key: &MsgKey) -> Result<PathBuf>;
    async fn send_activity(&self, chat: &str, activity: ChatActivity) -> Result<()>;
    async fn mark_read(&self, chat: &str) -> Result<()>;
    async fn subscribe_presence(&self, jid: &str) -> Result<()>;
    /// Whether the user is looking at the app: others see them online then, if
    /// they are to see it at all.
    async fn set_online(&self, online: bool) -> Result<()>;
    async fn chat_action(&self, chat: &str, action: ChatAction) -> Result<()>;
    async fn set_disappearing(&self, chat: &str, seconds: u32) -> Result<()>;
    /// The times after which messages can disappear, in seconds; 0: never.
    fn timers(&self) -> &[u32] {
        &[0, 86_400, 604_800, 7_776_000]
    }
    /// Asks the phone for `count` messages older than the oldest cached one.
    /// The answer arrives as [`crate::Event::HistoryLoaded`]. The phone must be
    /// online, and may limit how far back it answers.
    ///
    /// A chat may be filed here under another address than on the phone (see
    /// [`crate::service`]): with `via_alias`, the request names the
    /// chat by its other address. Returns `false` (and sends nothing) when there
    /// is no other address.
    async fn load_older(&self, chat: &str, count: i32, via_alias: bool) -> Result<bool>;
    /// Profile picture (preview size) for a contact, group or community,
    /// cached on disk for 24 hours. `None` if there is none or it is hidden.
    async fn avatar(&self, jid: &str) -> Result<Option<PathBuf>>;
    /// The profile picture of `jid` in full size (avatars use the small
    /// preview), saved next to the avatars and reused while the picture id is
    /// the same. `None` when there is none or it is hidden from us.
    async fn profile_picture_full(&self, jid: &str) -> Result<Option<PathBuf>>;
    /// Resolves a phone number to an address (None if not registered).
    async fn lookup_phone(&self, phone: &str) -> Result<Option<String>>;
    /// The address of a phone number (in international format).
    fn address_of_number(&self, number: &str) -> Result<String>;
    /// Whether `jid` (either address) is on the block list.
    async fn is_blocked(&self, jid: &str) -> Result<bool>;
    async fn set_blocked(&self, jid: &str, blocked: bool) -> Result<()>;
    async fn blocklist(&self) -> Result<Vec<String>>;
    /// View-once media was opened here: opened on the phone too, and, with
    /// read receipts on, for its sender.
    async fn mark_view_once_opened(&self, key: &MsgKey) -> Result<()>;
    /// Asks the phone for a message again: for a poll's votes (one from history
    /// arrived without them), or to learn whether view-once media was opened.
    /// Once per message per session; needs a later message as the anchor, and
    /// the phone online.
    async fn refresh_from_phone(&self, _chat: &str, _message: &str) -> Result<()> {
        Ok(())
    }
    /// The user changed what the app sends by itself: from now on, it goes by `privacy`.
    fn privacy_changed(&self, privacy: &PrivacyConfig);
    /// Whether others can see who is online.
    fn has_presence(&self) -> bool {
        true
    }
    /// Whether chats can be marked as favourites.
    fn has_favourites(&self) -> bool {
        false
    }

    fn link_by_code(&self) -> Option<&dyn LinkByCode> {
        None
    }
    fn groups(&self) -> Option<&dyn Groups> {
        None
    }
    fn communities(&self) -> Option<&dyn Communities> {
        None
    }
    fn channels(&self) -> Option<&dyn Channels> {
        None
    }
    fn folders(&self) -> Option<&dyn Folders> {
        None
    }
    fn stickers(&self) -> Option<&dyn Stickers> {
        None
    }
    fn stories(&self) -> Option<&dyn Stories> {
        None
    }
    fn polls(&self) -> Option<&dyn Polls> {
        None
    }
    fn events(&self) -> Option<&dyn Events> {
        None
    }
    fn stars(&self) -> Option<&dyn Stars> {
        None
    }
    fn pins(&self) -> Option<&dyn Pins> {
        None
    }
    fn contact_cards(&self) -> Option<&dyn ContactCards> {
        None
    }
    fn locations(&self) -> Option<&dyn Locations> {
        None
    }
    fn profile(&self) -> Option<&dyn Profile> {
        None
    }
    fn privacy(&self) -> Option<&dyn Privacy> {
        None
    }
    fn usernames(&self) -> Option<&dyn Usernames> {
        None
    }
    fn calls(&self) -> Option<&dyn Calls> {
        None
    }
    fn requests(&self) -> Option<&dyn Requests> {
        None
    }
    fn safety_numbers(&self) -> Option<&dyn SafetyNumbers> {
        None
    }
}

/// Chats that strangers began ([`ChatSummary::request`]): nobody learns that
/// they were read, and nothing can be written, until the user accepts.
#[async_trait]
pub trait Requests: Send + Sync {
    async fn accept_request(&self, chat: &str) -> Result<()>;
    /// Deletes the chat, and with `block`, keeps it from coming back.
    async fn decline_request(&self, chat: &str, block: bool) -> Result<()>;
}

/// Numbers that are the same on both sides only if nobody is in between.
#[async_trait]
pub trait SafetyNumbers: Send + Sync {
    /// `None` until there was a message.
    async fn safety_number(&self, person: &str) -> Result<Option<SafetyNumber>>;
    async fn set_verified(&self, person: &str, verified: bool) -> Result<()>;
}

/// Linking with a code typed on the phone, instead of a QR code.
#[async_trait]
pub trait LinkByCode: Send + Sync {
    /// Requests an 8-character pairing code for "Link with phone number".
    async fn request_pair_code(&self, phone: &str) -> Result<String>;
}

/// Groups, and changing them.
#[async_trait]
pub trait Groups: Send + Sync {
    /// Whether groups can be made and changed here, not only looked at.
    fn can_change_groups(&self) -> bool {
        true
    }
    async fn create_group(&self, subject: &str, participants: Vec<String>) -> Result<String>;
    async fn group_info(&self, jid: &str) -> Result<GroupInfo>;
    async fn group_action(&self, jid: &str, action: GroupAction) -> Result<Option<String>>;
}

/// Groups of groups.
#[async_trait]
pub trait Communities: Send + Sync {
    async fn create_community(&self, name: &str, description: Option<String>) -> Result<String>;
    async fn deactivate_community(&self, jid: &str) -> Result<()>;
    async fn community_subgroups(&self, jid: &str) -> Result<Vec<(String, String)>>;
    /// A community's groups as known here, without asking the server: the
    /// ones we are in.
    fn cached_community_groups(&self, community: &str) -> Vec<CommunityGroup>;
    /// All groups of a community: the announcements group, the ones we are
    /// in and the ones we may join (not those hidden from non-members).
    async fn community_groups(&self, community: &str) -> Result<Vec<CommunityGroup>>;
    /// What a group of a community shows before joining: name, creator, date
    /// and members.
    async fn community_group_preview(&self, community: &str, group: &str) -> Result<GroupPreview>;
    /// Joins a group of a community we are in.
    async fn join_community_group(&self, community: &str, group: &str) -> Result<JoinOutcome>;
    async fn create_subgroup(&self, community: &str, name: &str) -> Result<()>;
}

/// Public channels to follow.
#[async_trait]
pub trait Channels: Send + Sync {
    async fn channels(&self) -> Result<Vec<Channel>>;
    async fn channel_posts(&self, jid: &str, count: u32) -> Result<Vec<ChannelPost>>;
    /// Follows a channel by its link or address.
    async fn follow_channel(&self, link_or_jid: &str) -> Result<Channel>;
    async fn unfollow_channel(&self, jid: &str) -> Result<()>;
    async fn react_channel_post(&self, jid: &str, server_id: u64, emoji: &str) -> Result<()>;
}

/// Lists of chats, made by the user.
#[async_trait]
pub trait Folders: Send + Sync {
    /// Custom lists from the cache (kept in sync through app state).
    fn lists(&self) -> Vec<ChatList>;
    /// Creates a custom list (synced to the phone).
    async fn create_list(&self, name: &str, chats: Vec<String>) -> Result<String>;
    async fn rename_list(&self, id: &str, name: &str) -> Result<()>;
    async fn delete_list(&self, id: &str) -> Result<()>;
    async fn set_in_list(&self, id: &str, chat: &str, member: bool) -> Result<()>;
}

/// A sticker pack to look at, installed or not.
#[derive(Debug, Clone, PartialEq)]
pub struct StickerPackView {
    pub info: StickerPackInfo,
    /// Its stickers' pictures, for [`Stickers::sticker_image`].
    pub stickers: Vec<String>,
}

/// Stickers and packs of them.
#[async_trait]
pub trait Stickers: Send + Sync {
    /// The sticker of a sticker message (registered if it was not yet).
    fn sticker_of_message(&self, key: &MsgKey) -> Option<Sticker>;
    /// The size of a sticker message's file, in bytes, as its sender gave it;
    /// 0 if unknown.
    fn sticker_size(&self, key: &MsgKey) -> u64;
    /// The file of a sticker, downloaded once and kept. Fails with
    /// [`crate::Fault::MediaExpired`] if it is gone from the server.
    async fn sticker_file(&self, hash: &str) -> Result<PathBuf>;
    /// Sends a sticker the app knows (recent, favourite, from a pack or a message).
    /// Uploaded afresh from the kept file, so it works however old the
    /// original upload is; the file and so its identity stay the same.
    async fn send_sticker(&self, chat: &str, hash: &str, quoted_id: Option<&str>) -> Result<String>;
    /// Adds a sticker to the favourites, or removes it, on all linked devices.
    async fn set_sticker_favourite(&self, hash: &str, favourite: bool) -> Result<()>;
    /// Drops a sticker from the recents, on all linked devices.
    async fn remove_recent_sticker(&self, hash: &str) -> Result<()>;
    /// The packs of the service's sticker store, with those already installed marked.
    async fn sticker_store(&self) -> Result<Vec<StickerPackInfo>>;
    /// Installs a store pack: its stickers appear in the sticker panel.
    async fn install_sticker_pack(&self, id: &str) -> Result<()>;
    fn uninstall_sticker_pack(&self, id: &str) -> Result<()>;
    /// An image of the sticker store (a pack icon), by its id.
    async fn sticker_image(&self, id: &str) -> Result<Vec<u8>>;

    /// Whether packs go around among people: whoever got a sticker, or a link, can look at
    /// its pack and add it. The rest is for that.
    fn shares_packs(&self) -> bool {
        false
    }
    /// The pack of a sticker message.
    fn pack_of_message(&self, _key: &MsgKey) -> Option<String> {
        None
    }
    /// The pack a link is about.
    fn pack_in_link(&self, _link: &str) -> Option<String> {
        None
    }
    async fn look_at_pack(&self, _id: &str) -> Result<StickerPackView> {
        None.supported()
    }
}

/// Whom a status can go to at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusAudience {
    pub id: String,
    /// Empty for [`AudienceKind::Mine`]: the UI has a name for it.
    pub name: String,
    pub kind: AudienceKind,
    /// How many people that are.
    pub people: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudienceKind {
    /// The list for everybody one knows.
    Mine,
    List,
    Group,
}

/// How a text status looks. Colours are 0xAARRGGBB.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLook {
    pub text: u32,
    /// The background, from the first to the last colour, each with its place from 0 to 1;
    /// one alone is all of it.
    pub colors: Vec<(f32, u32)>,
    /// Where to, in degrees: 0 up, 90 to the right.
    pub angle: u32,
    pub bold: bool,
}

/// Statuses that go after a day.
#[async_trait]
pub trait Stories: Send + Sync {
    /// Whom one can go to, if the account has lists for that; `None`: to people picked
    /// each time. What is chosen (the ids, or people) is the `audience` of a new one.
    async fn audiences(&self) -> Result<Option<Vec<StatusAudience>>> {
        Ok(None)
    }
    /// Whether it is known who has seen ours, by the receipts for them.
    fn knows_viewers(&self) -> bool {
        false
    }
    /// The user has seen one.
    async fn status_viewed(&self, _key: &MsgKey) -> Result<()> {
        Ok(())
    }
    /// How a text looks, if its author chose that.
    fn look(&self, _key: &MsgKey) -> Option<StatusLook> {
        None
    }
    /// Whether one can answer it, in the chat with its author.
    fn takes_reply(&self, _key: &MsgKey) -> bool {
        false
    }
    async fn reply_to_status(&self, _key: &MsgKey, _text: &str) -> Result<()> {
        None.supported()
    }
    /// Posts a text status visible only to `audience` (explicit allowlist).
    async fn post_text_status(&self, text: &str, background_argb: u32, audience: Vec<String>) -> Result<()>;
    /// Posts a photo or video status visible only to `audience`.
    async fn post_media_status(&self, path: PathBuf, caption: Option<String>, audience: Vec<String>) -> Result<()>;
    /// Deletes one of our status updates for everyone who received it.
    async fn revoke_status(&self, id: &str) -> Result<()>;
}

/// Polls in chats.
#[async_trait]
pub trait Polls: Send + Sync {
    async fn create_poll(&self, chat: &str, question: &str, options: Vec<String>, multiple: bool) -> Result<()>;
    async fn vote_poll(&self, key: &MsgKey, chosen: Vec<String>) -> Result<()>;
}

/// Appointments in chats.
#[async_trait]
pub trait Events: Send + Sync {
    /// Creates an event in `chat`.
    async fn create_event(&self, chat: &str, event: NewEvent) -> Result<()>;
    /// Cancels one of our events by editing it with `is_canceled = true`.
    async fn cancel_event(&self, key: &MsgKey) -> Result<()>;
}

/// Marking messages to find them again.
#[async_trait]
pub trait Stars: Send + Sync {
    async fn star(&self, key: &MsgKey, starred: bool) -> Result<()>;
}

/// Pinning messages at the top of their chat.
#[async_trait]
pub trait Pins: Send + Sync {
    /// Pins (`Some(duration)`) or unpins (`None`) a message in its chat.
    async fn pin_message(&self, key: &MsgKey, duration: Option<PinDuration>) -> Result<()>;
    /// For how long one can choose.
    fn durations(&self) -> &[PinDuration] {
        &[PinDuration::Day, PinDuration::Week, PinDuration::Month]
    }
}

/// Sending someone's name and number.
#[async_trait]
pub trait ContactCards: Send + Sync {
    async fn send_contact(&self, chat: &str, display_name: &str, phone: &str) -> Result<String>;
}

/// Sending a place.
#[async_trait]
pub trait Locations: Send + Sync {
    async fn send_location(&self, chat: &str, lat: f64, lon: f64, name: Option<String>) -> Result<String>;
}

/// What others see of the account.
#[async_trait]
pub trait Profile: Send + Sync {
    /// What others see of us now.
    async fn own_profile(&self) -> Result<OwnProfile>;
    /// Whether a name has two parts here: `family_name` is one of its own then.
    fn has_family_name(&self) -> bool {
        false
    }
    /// Sets our name: sent to the server and to our other devices.
    async fn set_name(&self, name: &str, family_name: &str) -> Result<()>;
    async fn set_about(&self, text: &str) -> Result<()>;
    /// Whether there is a mood beside the "about" text.
    fn has_mood(&self) -> bool {
        false
    }
    /// The new-style "about" mood with an expiry (`None` = until changed).
    async fn set_mood(&self, _text: &str, _emoji: Option<String>, _hours: Option<u64>) -> Result<()> {
        Err(Fault::NotAllowed.into())
    }
    async fn set_profile_picture(&self, path: PathBuf) -> Result<()>;
    /// The person's "about" text, if they share it with us.
    async fn about(&self, jid: &str) -> Result<Option<String>>;
}

/// Privacy settings the service keeps.
#[async_trait]
pub trait Privacy: Send + Sync {
    /// Current server-side privacy settings as (category, wire value).
    async fn privacy_settings(&self) -> Result<Vec<(PrivacyCategory, String)>>;
    async fn set_privacy(&self, category: PrivacyCategory, value: &str) -> Result<()>;
    async fn set_default_disappearing(&self, seconds: u32) -> Result<()>;
}

/// People found by a name of their own.
#[async_trait]
pub trait Usernames: Send + Sync {
    async fn lookup_username(&self, username: &str) -> Result<Option<String>>;
    /// Whether the user can have such a name, set it here, and share it.
    fn can_have_one(&self) -> bool {
        false
    }
    async fn own_username(&self) -> Result<Option<OwnUsername>> {
        Ok(None)
    }
    /// Whether this can be the first part of a username, which is `name.number`.
    fn is_name(&self, _name: &str) -> bool {
        false
    }
    /// And the second part.
    fn is_number(&self, _number: &str) -> bool {
        false
    }
    /// Gets a name for the user, who has another one no longer. Without a number in
    /// `wanted`, the service adds one.
    async fn set_username(&self, _wanted: &str) -> Result<OwnUsername> {
        Err(Fault::NotAllowed.into())
    }
    async fn remove_username(&self) -> Result<()> {
        Err(Fault::NotAllowed.into())
    }
    /// Another link for the same name: the old one leads nowhere then.
    async fn renew_username_link(&self) -> Result<OwnUsername> {
        Err(Fault::NotAllowed.into())
    }
}

/// What calls can do besides sound and pictures between two people.
#[derive(Debug, Clone, Copy)]
pub struct CallAbilities {
    pub groups: bool,
    pub links: bool,
    /// Emoji sent to the others in the call.
    pub reactions: bool,
    /// More people can be brought into a call.
    pub invites: bool,
    /// The other person's camera can be on without ours.
    pub one_way_video: bool,
    /// Pictures are exchanged as [`crate::VideoData::Rgba`], not as H.264.
    pub raw_video: bool,
}

/// Voice and video calls.
#[async_trait]
pub trait Calls: Send + Sync {
    fn abilities(&self) -> CallAbilities {
        CallAbilities { groups: true, links: true, reactions: true, invites: true, one_way_video: false, raw_video: false }
    }
    async fn create_call_link(&self, video: bool) -> Result<String>;
    /// Starts a 1:1 call; pass video endpoints for a video call.
    async fn start_call(&self, peer: &str, video: Option<VideoEndpoints>) -> Result<String>;
    /// Starts a group call that rings every member of `group`.
    async fn start_group_call(&self, group: &str, video: Option<VideoEndpoints>) -> Result<String>;
    /// Joins a call link (waits in the waiting room if approval is required).
    async fn join_call_link(&self, link: &str, video: Option<VideoEndpoints>) -> Result<String>;
    /// Answers a ringing call, with video if endpoints are given.
    async fn accept_call(&self, call_id: &str, video: Option<VideoEndpoints>) -> Result<()>;
    async fn call_control(&self, call_id: &str, control: CallControl) -> Result<()>;
}
