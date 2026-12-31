//! What the rest needs to know about the messenger service: its name, and what
//! its addresses mean. An app serves one, set before anything else is used.
//!
//! Addresses are text that only the service understands. A person may have
//! several (WhatsApp: a LID and a phone number; Signal: an account id and one
//! for the number); one of them, the *main* one, is what their chat is filed
//! under once it is known.

use std::sync::OnceLock;

use crate::model::ChatKind;

pub trait Service: Send + Sync {
    /// The app, in lower case: names its data folder and its database.
    fn id(&self) -> &'static str;
    /// The app, as people read it.
    fn app(&self) -> &'static str;
    /// The service, as people read it.
    fn name(&self) -> &'static str;

    /// What kind of chat an address belongs to.
    fn kind(&self, address: &str) -> ChatKind;
    /// The chat that everyone's statuses (stories) are filed under.
    fn status_chat(&self) -> &'static str;
    /// An address without the part that names a device.
    fn bare(&self, address: &str) -> String;
    /// What two spellings of one address have in common.
    fn user<'a>(&self, address: &'a str) -> &'a str;
    /// Whether this is a person's main address, if they have several.
    fn is_main(&self, address: &str) -> bool;
    /// The digits of the phone number, if the address is one.
    fn phone_number<'a>(&self, address: &'a str) -> Option<&'a str>;
    /// The addresses of people in the database, as patterns for `LIKE`: the
    /// main ones, and those that are phone numbers.
    fn people(&self) -> (&'static str, &'static str);
    /// Whether some text is an address, not a name.
    fn is_address(&self, text: &str) -> bool;
    /// A stand-in the service gives for a name (WhatsApp: a partly hidden
    /// number).
    fn is_placeholder(&self, _name: &str) -> bool {
        false
    }
    /// Whether what goes after a day is called a story there, not a status.
    fn says_stories(&self) -> bool {
        false
    }
    /// Whether people who are not saved are shown by the name they gave
    /// themselves, as it is. Otherwise by their number, and that name with a `~`.
    fn trusts_own_names(&self) -> bool {
        false
    }
    /// For how many days a file is got without being asked for, as the service's own apps
    /// do: about as long as its servers keep one. Older ones come with a click.
    fn media_days(&self) -> i64 {
        30
    }
}

/// Since when files are got by themselves, at `now` (Unix seconds).
pub fn media_since(now: i64) -> i64 {
    now - get().media_days() * 86_400
}

/// For the texts that name them: whether this service says "story" or "status".
pub fn stories() -> &'static str {
    if get().says_stories() { "yes" } else { "no" }
}

static SERVICE: OnceLock<&'static dyn Service> = OnceLock::new();

/// Sets the service of this app; the first call counts.
pub fn set(service: &'static dyn Service) {
    let _ = SERVICE.set(service);
}

pub fn get() -> &'static dyn Service {
    #[cfg(test)]
    set(&tests::Test);
    *SERVICE.get().expect("the service is set at the start")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Addresses like WhatsApp's.
    pub struct Test;

    impl Service for Test {
        fn id(&self) -> &'static str {
            "test"
        }
        fn app(&self) -> &'static str {
            "App"
        }
        fn name(&self) -> &'static str {
            "Service"
        }
        fn kind(&self, a: &str) -> ChatKind {
            match a.split_once('@').map_or("", |(_, server)| server) {
                "g.us" => ChatKind::Group,
                "newsletter" => ChatKind::Newsletter,
                "broadcast" if a == self.status_chat() => ChatKind::Status,
                _ => ChatKind::Direct,
            }
        }
        fn status_chat(&self) -> &'static str {
            "status@broadcast"
        }
        fn bare(&self, a: &str) -> String {
            a.split_once('@').map_or(a.to_string(), |(user, server)| format!("{}@{server}", user.split(':').next().unwrap_or(user)))
        }
        fn user<'a>(&self, a: &'a str) -> &'a str {
            a.split(['@', ':']).next().unwrap_or_default()
        }
        fn is_main(&self, a: &str) -> bool {
            a.ends_with("@lid")
        }
        fn phone_number<'a>(&self, a: &'a str) -> Option<&'a str> {
            a.ends_with("@s.whatsapp.net").then(|| self.user(a))
        }
        fn people(&self) -> (&'static str, &'static str) {
            ("%@lid", "%@s.whatsapp.net")
        }
        fn is_address(&self, text: &str) -> bool {
            text.contains('@')
        }
        fn is_placeholder(&self, name: &str) -> bool {
            name.trim_start().starts_with('+') && name.contains(['∙', '•', '·'])
        }
    }
}
