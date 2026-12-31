use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Where the app keeps its state and how strict it is about privacy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Directory holding `session.db` (protocol keys), `<app>.db` (message cache)
    /// and `media/` (downloaded attachments).
    pub data_dir: PathBuf,
    pub privacy: PrivacyConfig,
    pub appearance: AppearanceConfig,
}

/// How the app looks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// The app's theme (an id from [`crate::theme::ThemeStore`]); `None`: the
    /// system's colours.
    pub theme: Option<String>,
    pub density: Density,
    pub style: Style,
    /// The chat list's width in pixels, if the user chose one.
    pub sidebar_width: Option<i32>,
    /// Whether the window fills the screen.
    pub maximized: bool,
    /// Chats with something written but not sent come right after the pinned ones.
    pub drafts_first: bool,
}

/// Light or dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// As the desktop is.
    #[default]
    System,
    Light,
    Dark,
}

/// How much space there is between the parts of the interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Standard,
    Spacious,
}

/// Privacy switches: what the app sends where that has a functional trade-off,
/// and what notifications reveal on this computer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    /// Announce "online" when the window is focused. Off means the app never sends
    /// `presence available` (nobody sees you online, typing still works).
    pub announce_online: bool,
    /// Send read receipts when a chat is opened.
    pub send_read_receipts: bool,
    /// Send typing/recording indicators.
    pub send_typing: bool,
    /// Show desktop notifications.
    pub notifications: bool,
    /// Show what messages say in them, not only that there are some.
    pub notification_text: bool,
    /// Go on without a window when it is closed, so that messages still arrive.
    pub background: bool,
    /// Offer chats in the desktop's own search.
    pub desktop_search: bool,
    /// Switches only one app has, by a name of its own ([`Self::extra`]).
    #[serde(flatten)]
    pub extra: BTreeMap<String, bool>,
}

impl PrivacyConfig {
    /// One of the app's own switches; `default` until it is changed.
    pub fn extra(&self, key: &str, default: bool) -> bool {
        self.extra.get(key).copied().unwrap_or(default)
    }
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            announce_online: true,
            send_read_receipts: true,
            send_typing: true,
            notifications: true,
            notification_text: true,
            background: false,
            desktop_search: true,
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Default location: `$<APP>_DATA_DIR` if set, else `$XDG_DATA_HOME/<app>`
    /// (usually `~/.local/share/<app>`).
    pub fn default_for_user() -> Self {
        let id = crate::service::get().id();
        let data_dir = std::env::var_os(format!("{}_DATA_DIR", id.to_uppercase()))
            .map(PathBuf::from)
            .or_else(|| directories::ProjectDirs::from("io.github", id, id).map(|d| d.data_dir().to_path_buf()))
            .unwrap_or_else(|| PathBuf::from(format!(".{id}")));
        let mut config = Self {
            data_dir,
            privacy: PrivacyConfig::default(),
            appearance: AppearanceConfig::default(),
        };
        if let Ok(text) = std::fs::read_to_string(config.settings_path())
            && let Ok(privacy) = serde_json::from_str(&text) {
                config.privacy = privacy;
            }
        if let Ok(text) = std::fs::read_to_string(config.appearance_path())
            && let Ok(appearance) = serde_json::from_str(&text) {
                config.appearance = appearance;
            }
        config
    }

    pub fn session_db(&self) -> PathBuf {
        self.data_dir.join("session.db")
    }

    pub fn cache_db(&self) -> PathBuf {
        self.data_dir.join(format!("{}.db", crate::service::get().id()))
    }

    pub fn media_dir(&self) -> PathBuf {
        self.data_dir.join("media")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data_dir.join("privacy.json")
    }

    pub fn appearance_path(&self) -> PathBuf {
        self.data_dir.join("appearance.json")
    }

    /// The theme files: the same ones for all apps with this UI, see [`crate::shared`].
    pub fn themes(&self) -> crate::theme::ThemeStore {
        crate::theme::ThemeStore::new(&crate::shared::dir("serpents-kit").unwrap_or_else(|| self.data_dir.clone()))
    }

    pub fn save_appearance(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        let text = serde_json::to_string_pretty(&self.appearance).map_err(std::io::Error::other)?;
        std::fs::write(self.appearance_path(), text)
    }

    /// Persists [`PrivacyConfig`]; applied on the next start.
    pub fn save_privacy(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        let text = serde_json::to_string_pretty(&self.privacy).map_err(std::io::Error::other)?;
        std::fs::write(self.settings_path(), text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_saved_before_an_option_existed_are_kept() {
        let saved = r#"{ "announce_online": false, "send_typing": false }"#;
        let config: PrivacyConfig = serde_json::from_str(saved).unwrap();
        assert!(!config.announce_online && !config.send_typing);
        assert!(config.notifications && config.notification_text && config.send_read_receipts && !config.background);
    }

    #[test]
    fn an_apps_own_switches_are_kept_beside_the_others() {
        let mut config = PrivacyConfig::default();
        assert!(config.extra("flags", true) && !config.extra("flags", false));
        config.extra.insert("flags".into(), false);
        let saved = serde_json::to_string(&config).unwrap();
        assert!(saved.contains(r#""flags":false"#), "{saved}");
        let config: PrivacyConfig = serde_json::from_str(&saved).unwrap();
        assert!(!config.extra("flags", true) && config.send_typing);
        assert_eq!(config.extra.len(), 1);
    }
}
