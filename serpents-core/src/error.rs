//! What went wrong, in two parts: who it comes from ([`Fault`]), which decides
//! the short text people read, and the technical details, which are for the log.
//!
//! [`Error`] has no `Display`, so that every use says which of the two it
//! wants: [`Error::message`] or [`Error::detail`].

use crate::fl;

/// Who or what an error comes from, as far as people can do something about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    // The connection, and the service.
    Offline,
    NotLinked,
    /// Another installation uses the same link.
    Elsewhere,
    NoAnswer,
    /// The service's servers have a problem of their own.
    ServiceDown,
    Refused,
    NotAllowed,
    NotFound,
    TooMany,
    Banned,
    /// Changed by someone else at the same time.
    Changed,
    /// A group's only admin cannot leave before someone else is one.
    OnlyAdmin,
    /// No more chats can be pinned.
    PinsFull,
    StickerStore,
    /// The CDN no longer serves the attachment; only the phone can re-upload it.
    MediaExpired,
    /// The other person's devices.
    Recipient,

    // Our phone.
    PhoneSilent,
    PhoneLostFile,
    PhoneFailed,
    PhoneDamagedFile,

    // What was chosen or typed.
    Number,
    /// The service takes no linking code for this number.
    NumberRefused,
    /// A linking code is shown already.
    CodeShown,
    ListName,
    /// A profile without a name.
    Name,
    /// Not as usernames have to be.
    Username,
    UsernameTaken,
    StatusFile,
    /// A video longer than others can see.
    StatusTooLong,
    /// Turned off for the account, on the phone.
    StatusOff,
    NobodyChosen,
    GifFile,
    Picture,
    PictureTooLarge,
    PictureFormat,
    ThemeFile,
    ThemePicture,
    CallOver,
    MessageGone,
    /// The message came without a part it needs.
    MessageIncomplete,

    // This computer.
    DiskFull,
    FileGone,
    FileDenied,
    File,
    SavedData,
    /// Where the desktop keeps passwords: it is missing, or stays locked.
    Keyring,
    Sound,

    /// Anything else is the app's.
    App,
}

impl Fault {
    /// An error with this fault, and its details for the log.
    pub fn with(self, detail: impl Into<String>) -> Error {
        Error { fault: self, detail: detail.into() }
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        fault.with("")
    }
}

/// Errors as the UI gets them, so that it depends on no protocol library's.
#[derive(Debug, Clone)]
pub struct Error {
    pub fault: Fault,
    detail: String,
}

impl Error {
    /// One short sentence in the user's language (see [`crate::i18n`]). It fits
    /// on the one line of a toast.
    pub fn message(&self) -> String {
        let (service, app) = (crate::service::get().name(), crate::service::get().app());
        match self.fault {
            Fault::Offline => fl!("error-offline", service = service),
            Fault::NotLinked => fl!("error-not-linked", app = app),
            Fault::Elsewhere => fl!("error-elsewhere", app = app),
            Fault::NoAnswer => fl!("error-no-answer", service = service),
            Fault::ServiceDown => fl!("error-service-down", service = service),
            Fault::Refused => fl!("error-refused", service = service),
            Fault::NotAllowed => fl!("error-not-allowed", service = service),
            Fault::NotFound => fl!("error-not-found", service = service),
            Fault::TooMany => fl!("error-too-many", service = service),
            Fault::Banned => fl!("error-banned", service = service),
            Fault::Changed => fl!("error-changed"),
            Fault::OnlyAdmin => fl!("error-only-admin"),
            Fault::PinsFull => fl!("error-pins-full"),
            Fault::Name => fl!("error-name"),
            Fault::Username => fl!("error-username"),
            Fault::UsernameTaken => fl!("error-username-taken"),
            Fault::StickerStore => fl!("error-sticker-store", service = service),
            Fault::MediaExpired => fl!("error-media-expired", service = service),
            Fault::Recipient => fl!("error-recipient"),
            Fault::PhoneSilent => fl!("error-phone-silent", service = service),
            Fault::PhoneLostFile => fl!("error-phone-lost-file"),
            Fault::PhoneFailed => fl!("error-phone-failed"),
            Fault::PhoneDamagedFile => fl!("error-phone-damaged-file"),
            Fault::Number => fl!("error-number"),
            Fault::NumberRefused => fl!("error-number-refused", service = service),
            Fault::CodeShown => fl!("error-code-shown"),
            Fault::ListName => fl!("error-list-name"),
            Fault::StatusFile => fl!("error-status-file"),
            Fault::StatusTooLong => fl!("error-status-too-long"),
            Fault::StatusOff => fl!("error-status-off", service = crate::service::get().name()),
            Fault::NobodyChosen => fl!("error-nobody-chosen"),
            Fault::GifFile => fl!("error-gif-file"),
            Fault::Picture => fl!("error-picture"),
            Fault::PictureTooLarge => fl!("error-picture-too-large"),
            Fault::PictureFormat => fl!("error-picture-format"),
            Fault::ThemeFile => fl!("error-theme-file", app = app),
            Fault::ThemePicture => fl!("error-theme-picture"),
            Fault::CallOver => fl!("error-call-over"),
            Fault::MessageGone => fl!("error-message-gone", app = app),
            Fault::MessageIncomplete => fl!("error-message-incomplete"),
            Fault::DiskFull => fl!("error-disk-full"),
            Fault::FileGone => fl!("error-file-gone"),
            Fault::FileDenied => fl!("error-file-denied", app = app),
            Fault::File => fl!("error-file"),
            Fault::SavedData => fl!("error-saved-data", app = app),
            Fault::Keyring => fl!("error-keyring", app = app),
            Fault::Sound => fl!("error-sound"),
            Fault::App => fl!("error-app", app = app),
        }
    }

    /// The technical side, in English, for the log.
    pub fn detail(&self) -> String {
        if self.detail.is_empty() { format!("{:?}", self.fault) } else { format!("{:?}: {}", self.fault, self.detail) }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

fn saved_data(detail: String) -> Error {
    // SQLite's own words for it.
    let fault = if detail.contains("disk is full") { Fault::DiskFull } else { Fault::SavedData };
    fault.with(detail)
}

impl From<diesel::result::Error> for Error {
    fn from(e: diesel::result::Error) -> Self {
        saved_data(e.to_string())
    }
}

impl From<diesel::ConnectionError> for Error {
    fn from(e: diesel::ConnectionError) -> Self {
        saved_data(e.to_string())
    }
}

/// Files on this computer.
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind;
        let fault = match e.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Fault::DiskFull,
            ErrorKind::NotFound => Fault::FileGone,
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Fault::FileDenied,
            _ => Fault::File,
        };
        fault.with(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_details_are_only_for_the_log() {
        let e = Fault::NotAllowed.with("code=403 nope");
        assert_eq!(e.detail(), "NotAllowed: code=403 nope");
        assert_eq!(e.message(), "Service doesn’t allow you to do this.");
        assert_eq!(Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull)).fault, Fault::DiskFull);
    }

    /// A toast has one line.
    #[test]
    fn messages_are_short() {
        let all = include_str!("../i18n/en-US/serpents-core.ftl");
        let errors: Vec<_> = all.lines().filter_map(|l| l.strip_prefix("error-")?.split_once(" = ")).collect();
        assert!(errors.len() > 30, "{}", errors.len());
        for (id, text) in errors {
            let text = text.replace("{ $service }", "WhatsApp").replace("{ $app }", "Natter");
            assert!(text.chars().count() <= 63, "error-{id}: {} characters", text.chars().count());
            assert!(!text.contains('{'), "error-{id} has a part filled in");
        }
    }
}
