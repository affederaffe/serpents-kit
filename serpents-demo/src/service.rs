//! The demo's addresses: `person:anna` (a phone number of theirs is
//! `tel:4915550000001`), `group:hiking`, `community:garden`, `channel:birds`.
//! Not like any real service's, so that nothing in the UI can rely on those.

use serpents_core::ChatKind;
use serpents_core::service::Service;

pub const ME: &str = "person:me";
pub const STORIES: &str = "stories";

pub struct Demo;

impl Service for Demo {
    fn id(&self) -> &'static str {
        "demo"
    }
    fn app(&self) -> &'static str {
        "Demo"
    }
    fn name(&self) -> &'static str {
        "Example"
    }
    fn kind(&self, address: &str) -> ChatKind {
        match address.split(':').next() {
            Some("group") => ChatKind::Group,
            Some("community") => ChatKind::Community,
            Some("channel") => ChatKind::Newsletter,
            Some(STORIES) => ChatKind::Status,
            _ => ChatKind::Direct,
        }
    }
    fn says_stories(&self) -> bool {
        true
    }
    fn status_chat(&self) -> &'static str {
        STORIES
    }
    fn bare(&self, address: &str) -> String {
        address.split('/').next().unwrap_or_default().to_string()
    }
    fn user<'a>(&self, address: &'a str) -> &'a str {
        address.split_once(':').map_or(address, |(_, user)| user)
    }
    fn is_main(&self, address: &str) -> bool {
        address.starts_with("person:")
    }
    fn phone_number<'a>(&self, address: &'a str) -> Option<&'a str> {
        address.strip_prefix("tel:")
    }
    fn people(&self) -> (&'static str, &'static str) {
        ("person:%", "tel:%")
    }
    fn is_address(&self, text: &str) -> bool {
        text == STORIES || ["person:", "tel:", "group:", "community:", "channel:"].iter().any(|p| text.starts_with(p))
    }
}
