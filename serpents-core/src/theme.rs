//! Themes: colours and a background picture for the app or a single chat,
//! kept as TOML files that can be passed on and loaded again.
//!
//! A theme file:
//!
//! ```toml
//! name = "Ocean"
//! # Icons in different colours, and each person's name and messages.
//! colored_icons = false
//! # Links in the colour of GNOME's palette that is seen best where they are, instead
//! # of the primary colour.
//! contrast_links = false
//!
//! [colors]
//! # Buttons, links, ticks and your own messages.
//! primary = "#1c71d8"
//! # Other people's messages and the chat background.
//! secondary = "#62a0ea"
//! # Optional: set exactly instead of derived from the two above.
//! # outgoing = "#c4dcf7"          your messages
//! # outgoing_text = "#000000"
//! # incoming = "#ffffff"          other people's messages
//! # incoming_text = "#000000"
//! # chat_background = "#e8f0fa"
//!
//! # The same keys again, used instead with the dark style.
//! [dark]
//! outgoing = "#1a3a5c"
//!
//! [background]
//! # Next to this file, or in it: "data:image/jpeg;base64,…" (as exported).
//! image = "ocean.jpg"
//! # How much the picture is faded towards the window colour, 0 to 1.
//! dim = 0.3
//! ```
//!
//! Colours are `#rgb`, `#rrggbb` or `#rrggbbaa`. Unknown keys are ignored, so
//! files written by newer versions still load.

use std::fmt;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::error::{Fault, Result};

/// Largest background picture accepted (also when embedded in a file).
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// A colour, `#rrggbbaa` when written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// From 0xRRGGBB; what is above that does not count.
    pub const fn from_u32(c: u32) -> Self {
        Self::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
    }

    /// Reads `#rgb`, `#rrggbb` or `#rrggbbaa`.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        match hex.len() {
            3 => {
                let n = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| v * 17);
                Some(Self::rgb(n(0)?, n(1)?, n(2)?))
            }
            6 => Some(Self::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(Self { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: byte(6)? }),
            _ => None,
        }
    }

    /// Relative luminance (WCAG), 0 (black) to 1 (white).
    pub fn luminance(self) -> f64 {
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// How well text in this colour is seen on `background`, as people perceive it (APCA,
    /// without its sign): 0 not at all, 1.06 black on white.
    pub fn contrast_on(self, background: Self) -> f64 {
        // Nearly black is hardly told from black.
        let seen = |c: Self| {
            let y = c.luminance();
            if y < 0.022 { y + (0.022 - y).powf(1.414) } else { y }
        };
        let (text, below) = (seen(self), seen(background));
        let apart = if below > text { below.powf(0.56) - text.powf(0.57) } else { text.powf(0.62) - below.powf(0.65) };
        (1.14 * apart - 0.027).max(0.0)
    }

    /// Black or white, whichever reads better on this colour.
    pub fn readable_text(self) -> Self {
        // Where both have the same contrast by `contrast_on`; the style files say the same.
        // WCAG's older measure (0.179) has black on medium blues and reds, where white is
        // easier to read.
        if self.luminance() > 0.342 { Self::rgb(0, 0, 0) } else { Self::rgb(255, 255, 255) }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)?;
        if self.a != 255 {
            write!(f, "{:02x}", self.a)?;
        }
        Ok(())
    }
}

impl Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Color::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("not a colour: {text:?} (use #rrggbb)")))
    }
}

/// A theme's colours; every one is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Colors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outgoing: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outgoing_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incoming: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incoming_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_background: Option<Color>,
}

impl Colors {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// These colours, with `over`'s where it has some.
    pub fn with(&self, over: &Colors) -> Colors {
        Colors {
            primary: over.primary.or(self.primary),
            secondary: over.secondary.or(self.secondary),
            outgoing: over.outgoing.or(self.outgoing),
            outgoing_text: over.outgoing_text.or(self.outgoing_text),
            incoming: over.incoming.or(self.incoming),
            incoming_text: over.incoming_text.or(self.incoming_text),
            chat_background: over.chat_background.or(self.chat_background),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Background {
    /// A file name beside the theme file, or a `data:` URI with the picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Fades the picture towards the window colour: 0 (not) to 1 (hidden).
    pub dim: f64,
}

impl Default for Background {
    fn default() -> Self {
        Self { image: None, dim: 0.3 }
    }
}

impl Background {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub name: String,
    /// Icons in different colours, and each person's name and messages.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub colored_icons: bool,
    /// Links in the colour of GNOME's palette that is seen best where they are; else
    /// they have the primary colour.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub contrast_links: bool,
    #[serde(skip_serializing_if = "Colors::is_empty")]
    pub colors: Colors,
    /// Used instead of `colors`, key by key, with the dark style.
    #[serde(skip_serializing_if = "Colors::is_empty")]
    pub dark: Colors,
    #[serde(skip_serializing_if = "Background::is_default")]
    pub background: Background,
}

impl Theme {
    /// The colours for the light or the dark style.
    pub fn colors_for(&self, dark: bool) -> Colors {
        if dark { self.colors.with(&self.dark) } else { self.colors.clone() }
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let mut theme: Theme = toml::from_str(text).map_err(|e| Fault::ThemeFile.with(e.message()))?;
        theme.name = theme.name.trim().chars().take(80).collect();
        theme.background.dim = if theme.background.dim.is_finite() { theme.background.dim.clamp(0.0, 1.0) } else { 0.3 };
        Ok(theme)
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!("# A theme for apps with serpents-kit: colours are #rrggbb; every key is in its README (Themes).\n{body}")
    }
}

/// A theme that is there: one that comes with it, or a file in the themes folder.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeEntry {
    /// `builtin:<name>` or the file's name without `.toml`.
    pub id: String,
    pub theme: Theme,
    /// The background picture as a local file, if the theme has one.
    pub image: Option<PathBuf>,
    pub builtin: bool,
}

/// The colourful one: coloured icons, names and messages, with the system's backgrounds
/// and accent colour. Our own messages have that colour then, so links need another.
fn vivid() -> ThemeEntry {
    ThemeEntry {
        id: "builtin:vivid".into(),
        theme: Theme { name: "Vivid".into(), colored_icons: true, contrast_links: true, ..Theme::default() },
        image: None,
        builtin: true,
    }
}

/// Themes that come with the app. Those with an accent colour of their own leave the
/// system's backgrounds as they are.
pub fn builtin() -> Vec<ThemeEntry> {
    let theme = |id: &str, name: &str, primary: u32| ThemeEntry {
        id: format!("builtin:{id}"),
        theme: Theme {
            name: name.into(),
            colors: Colors { primary: Some(Color::from_u32(primary)), ..Colors::default() },
            ..Theme::default()
        },
        image: None,
        builtin: true,
    };
    vec![
        vivid(),
        theme("teal", "Teal", 0x008a6e),
        theme("ocean", "Ocean", 0x1c71d8),
        theme("grape", "Grape", 0x813d9c),
        theme("sunset", "Sunset", 0xc64600),
    ]
}

/// The theme files in `<folder>/themes`.
#[derive(Debug, Clone)]
pub struct ThemeStore {
    dir: PathBuf,
}

impl ThemeStore {
    pub fn new(folder: &Path) -> Self {
        Self { dir: folder.join("themes") }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Built-in themes first, then the files, by name.
    pub fn list(&self) -> Vec<ThemeEntry> {
        let mut files: Vec<ThemeEntry> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let id = path.file_stem()?.to_str()?.to_string();
                (path.extension()? == "toml").then(|| self.get(&id))?
            })
            .collect();
        files.sort_by_key(|e| e.theme.name.to_lowercase());
        builtin().into_iter().chain(files).collect()
    }

    /// A theme by id; `None` if it is gone or unreadable.
    pub fn get(&self, id: &str) -> Option<ThemeEntry> {
        if id.starts_with("builtin:") {
            return builtin().into_iter().find(|e| e.id == id);
        }
        if !valid_id(id) {
            return None;
        }
        let text = std::fs::read_to_string(self.dir.join(format!("{id}.toml"))).ok()?;
        let theme = Theme::from_toml(&text).map_err(|e| log::warn!("theme {id}: {}", e.detail())).ok()?;
        let image = theme
            .background
            .image
            .as_deref()
            .filter(|name| valid_file_name(name))
            .map(|name| self.dir.join(name))
            .filter(|p| p.is_file());
        Some(ThemeEntry { id: id.to_string(), theme, image, builtin: false })
    }

    /// Saves `theme` under `id` (a new id if `None`), with `image` as its
    /// background picture: `Some(path)` copies that file in, `None` keeps the
    /// one it has, if any. Returns the id.
    pub fn save(&self, id: Option<&str>, theme: &Theme, image: Option<ImageChange>) -> Result<String> {
        std::fs::create_dir_all(&self.dir)?;
        let id = match id.filter(|i| valid_id(i)) {
            Some(i) => i.to_string(),
            None => self.new_id(&theme.name),
        };
        let mut theme = theme.clone();
        let old_image = self.get(&id).and_then(|e| e.image);
        match image {
            Some(ImageChange::Remove) => {
                theme.background.image = None;
                if let Some(old) = &old_image {
                    let _ = std::fs::remove_file(old);
                }
            }
            Some(ImageChange::Set(bytes, ext)) => {
                if bytes.len() > MAX_IMAGE_BYTES {
                    return Err(Fault::PictureTooLarge.into());
                }
                if let Some(old) = &old_image {
                    let _ = std::fs::remove_file(old);
                }
                let name = format!("{id}.{ext}");
                std::fs::write(self.dir.join(&name), bytes)?;
                theme.background.image = Some(name);
            }
            None => theme.background.image = old_image.and_then(|p| p.file_name()?.to_str().map(str::to_string)),
        }
        std::fs::write(self.dir.join(format!("{id}.toml")), theme.to_toml())?;
        Ok(id)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Ok(());
        }
        if let Some(image) = self.get(id).and_then(|e| e.image) {
            let _ = std::fs::remove_file(image);
        }
        Ok(std::fs::remove_file(self.dir.join(format!("{id}.toml")))?)
    }

    /// Reads a theme file from anywhere and keeps a copy; its picture may be
    /// beside it or in it. Returns the new id.
    pub fn import(&self, path: &Path) -> Result<String> {
        let text = std::fs::read_to_string(path)?;
        let mut theme = Theme::from_toml(&text)?;
        if theme.name.is_empty() {
            theme.name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Theme").to_string();
        }
        let image = match theme.background.image.take() {
            None => None,
            Some(uri) if uri.starts_with("data:") => Some(decode_data_uri(&uri)?),
            Some(name) => {
                let beside = path.parent().unwrap_or(Path::new(".")).join(&name);
                if !valid_file_name(&name) || !beside.is_file() {
                    return Err(Fault::ThemePicture.with(format!("{name:?}")));
                }
                let bytes = std::fs::read(&beside)?;
                Some((bytes, image_extension(&name)?))
            }
        };
        let image = image.map(|(bytes, ext)| ImageChange::Set(bytes, ext));
        self.save(None, &theme, image)
    }

    /// The theme as one file to pass on, its picture in it.
    pub fn export(&self, id: &str) -> Result<String> {
        let entry = self.get(id).ok_or_else(|| Fault::FileGone.with(format!("theme {id}")))?;
        let mut theme = entry.theme;
        theme.background.image = match entry.image {
            Some(path) => {
                let bytes = std::fs::read(&path)?;
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("jpeg");
                let mime = mime_guess::from_ext(ext).first_or_octet_stream();
                Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
            }
            None => None,
        };
        Ok(theme.to_toml())
    }

    fn new_id(&self, name: &str) -> String {
        let mut slug: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        slug.truncate(40);
        if slug.is_empty() || !valid_id(&slug) {
            slug = "theme".into();
        }
        let mut id = slug.clone();
        let mut n = 2;
        while self.dir.join(format!("{id}.toml")).exists() {
            id = format!("{slug}-{n}");
            n += 1;
        }
        id
    }
}

/// A change to a theme's background picture.
#[derive(Debug, Clone)]
pub enum ImageChange {
    /// The picture's bytes and its file extension.
    Set(Vec<u8>, String),
    Remove,
}

impl ImageChange {
    /// The picture in `path`.
    pub fn from_file(path: &Path) -> Result<Self> {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let ext = image_extension(name)?;
        let bytes = std::fs::read(path)?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(Fault::PictureTooLarge.into());
        }
        Ok(Self::Set(bytes, ext))
    }
}

/// A file name without folders, safe to join to the themes folder.
fn valid_file_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\']) && name.len() <= 120
}

fn valid_id(id: &str) -> bool {
    valid_file_name(id) && id.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

fn image_extension(name: &str) -> Result<String> {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => Ok(ext),
        _ => Err(Fault::PictureFormat.with(format!("{name:?}"))),
    }
}

fn decode_data_uri(uri: &str) -> Result<(Vec<u8>, String)> {
    let (head, data) = uri.split_once(',').ok_or_else(|| Fault::ThemeFile.with("broken picture"))?;
    let mime = head.trim_start_matches("data:").trim_end_matches(";base64");
    let ext = match mime {
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/png" => "png",
        "image/webp" => "webp",
        _ => return Err(Fault::ThemeFile.with(format!("its picture is {mime:?}"))),
    };
    if data.len() > MAX_IMAGE_BYTES * 4 / 3 + 4 {
        return Err(Fault::PictureTooLarge.into());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| Fault::ThemeFile.with(e.to_string()))?;
    Ok((bytes, ext.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_what_is_seen_better() {
        let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255));
        // The values that APCA gives.
        assert!((black.contrast_on(white) - 1.06).abs() < 0.01 && (white.contrast_on(black) - 1.08).abs() < 0.01);
        assert_eq!(white.contrast_on(white), 0.0);
        for grey in (0..=255).map(|g| Color::rgb(g, g, g)) {
            let better = if black.contrast_on(grey) > white.contrast_on(grey) { black } else { white };
            assert_eq!(grey.readable_text(), better, "{grey}");
        }
        assert_eq!(Color::from_u32(0x3584e4).readable_text(), white);
        assert_eq!(Color::from_u32(0xf6d32d).readable_text(), black);
    }

    #[test]
    fn coloured_icons_are_kept_in_files() {
        let vivid = builtin().into_iter().find(|e| e.id == "builtin:vivid").unwrap().theme;
        assert_eq!(Theme::from_toml(&vivid.to_toml()).unwrap(), vivid);
        assert!(Theme::from_toml("name = 'x'\ncolored_icons = true").unwrap().colored_icons);
        // Off unless said so, and then not in the file.
        let plain = Theme::from_toml("name = 'x'").unwrap();
        assert!(!plain.colored_icons && !plain.to_toml().contains("colored_icons"));
        // Links are a choice of their own.
        assert!(vivid.contrast_links && !plain.contrast_links && !plain.to_toml().contains("links"));
        assert!(!Theme::from_toml("colored_icons = true").unwrap().contrast_links);
    }

    #[test]
    fn colours_read_and_written() {
        assert_eq!(Color::parse("#1c71d8"), Some(Color::rgb(0x1c, 0x71, 0xd8)));
        assert_eq!(Color::parse("#fff"), Some(Color::rgb(255, 255, 255)));
        assert_eq!(Color::parse("#00000080").map(|c| c.a), Some(0x80));
        for bad in ["1c71d8", "#1c71d", "#ggg", "#1c71d8;}", "red", "#ffé"] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
        assert_eq!(Color::rgb(0x1c, 0x71, 0xd8).to_string(), "#1c71d8");
        assert_eq!(Color { a: 0x80, ..Color::rgb(0, 0, 0) }.to_string(), "#00000080");
        assert_eq!(Color::rgb(255, 255, 0).readable_text(), Color::rgb(0, 0, 0));
        assert_eq!(Color::rgb(0x1c, 0x40, 0x80).readable_text(), Color::rgb(255, 255, 255));
    }

    #[test]
    fn theme_files() {
        let text = r##"
            name = "  Ocean  "
            future_key = 1
            [colors]
            primary = "#1c71d8"
            [dark]
            primary = "#99c1f1"
            outgoing = "#1a3a5c"
            [background]
            dim = 7.0
        "##;
        let theme = Theme::from_toml(text).unwrap();
        assert_eq!(theme.name, "Ocean");
        assert_eq!(theme.background.dim, 1.0);
        assert_eq!(theme.colors_for(false).primary, Color::parse("#1c71d8"));
        assert_eq!(theme.colors_for(true).primary, Color::parse("#99c1f1"));
        assert_eq!(theme.colors_for(false).outgoing, None);
        assert_eq!(Theme::from_toml(&theme.to_toml()).unwrap(), theme);
        let error = Theme::from_toml("[colors]\nprimary = \"blue\"").unwrap_err();
        assert!(error.fault == Fault::ThemeFile && error.detail().contains("not a colour"), "{error:?}");
    }

    #[test]
    fn saved_exported_and_imported() {
        let dir = std::env::temp_dir().join(format!("kit-test-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ThemeStore::new(&dir);
        let theme = Theme { name: "My Theme!".into(), ..builtin()[1].theme.clone() };
        let picture = ImageChange::Set(b"\xff\xd8not really".to_vec(), "jpeg".into());
        let id = store.save(None, &theme, Some(picture)).unwrap();
        assert_eq!(id, "my-theme");
        assert_eq!(store.save(None, &theme, None).unwrap(), "my-theme-2");
        let entry = store.get(&id).unwrap();
        assert_eq!(std::fs::read(entry.image.as_ref().unwrap()).unwrap(), b"\xff\xd8not really");
        // Renamed: the picture stays.
        let renamed = Theme { name: "Renamed".into(), ..entry.theme.clone() };
        store.save(Some(&id), &renamed, None).unwrap();
        assert!(store.get(&id).unwrap().image.is_some());
        // One file with the picture in it, loaded again as a new theme.
        let shared = dir.join("shared.toml");
        std::fs::write(&shared, store.export(&id).unwrap()).unwrap();
        let copy = store.import(&shared).unwrap();
        let copy = store.get(&copy).unwrap();
        assert_eq!(copy.theme.name, "Renamed");
        assert_eq!(copy.theme.colors, theme.colors);
        assert_eq!(std::fs::read(copy.image.unwrap()).unwrap(), b"\xff\xd8not really");
        // A picture outside the theme folder is not taken.
        std::fs::write(&shared, "name = \"x\"\n[background]\nimage = \"../secret.jpg\"\n").unwrap();
        assert!(store.import(&shared).is_err());
        assert!(store.get("../x").is_none());
        let names: Vec<_> = store.list().into_iter().filter(|e| !e.builtin).map(|e| e.theme.name).collect();
        assert_eq!(names, ["My Theme!", "Renamed", "Renamed"]);
        store.delete(&id).unwrap();
        assert!(store.get(&id).is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}
