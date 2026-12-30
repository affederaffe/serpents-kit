//! Themes: the app's theme colours everything (windows, panes, dialogs,
//! chats); a chat can only have a background picture of its own. Also the
//! theme settings, the theme editor and the chat's picture picker.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serpents_core::theme::{Color, Colors, ImageChange, Theme, ThemeEntry, ThemeStore};

use crate::Ui;
use crate::i18n::fl;

/// Above `style.css` (application priority).
const PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1;

pub struct Themes {
    store: ThemeStore,
    /// The app's theme (an id), as saved in the settings.
    app_theme: RefCell<Option<String>>,
    /// The chat the chat area shows (for its own picture).
    chat: RefCell<Option<String>>,
    /// The style files (see [`Sheet`]), in their order, and which are in use.
    sheets: Vec<(Sheet, gtk::CssProvider, Cell<bool>)>,
    /// The variables that only a theme knows, and as they are now.
    values: gtk::CssProvider,
    set: RefCell<String>,
}

impl Themes {
    pub fn new(config: &serpents_core::Config) -> Self {
        let themes = Self {
            store: config.themes(),
            app_theme: RefCell::new(config.appearance.theme.clone()),
            chat: RefCell::default(),
            sheets: SHEETS.iter().map(|(sheet, text)| (*sheet, provider(text), Cell::default())).collect(),
            values: gtk::CssProvider::new(),
            set: RefCell::default(),
        };
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &themes.values, PRIORITY + SHEETS.len() as u32);
        }
        themes
    }

    /// Applies the themes now and whenever the light/dark style changes.
    pub fn connect(&self, ui: &Rc<Ui>) {
        self.apply(ui);
        let style = adw::StyleManager::default();
        style.connect_dark_notify(glib::clone!(
            #[strong] ui,
            move |_| ui.themes.apply(&ui)
        ));
        // Coloured icons keep away from it, and links may have to be seen on it.
        style.connect_accent_color_notify(glib::clone!(
            #[strong] ui,
            move |_| ui.themes.apply(&ui)
        ));
    }

    pub fn store(&self) -> &ThemeStore {
        &self.store
    }

    pub fn app_theme(&self) -> Option<String> {
        self.app_theme.borrow().clone()
    }

    /// Makes `id` the app's theme (`None`: the system's colours) and saves it.
    pub fn set_app_theme(&self, ui: &Rc<Ui>, id: Option<String>) {
        self.app_theme.replace(id.clone());
        let mut config = serpents_core::Config::default_for_user();
        config.appearance.theme = id;
        if let Err(e) = config.save_appearance() {
            ui.fail(fl!("could-not-save"), e);
        }
        self.apply(ui);
    }

    /// The chat area now shows `jid` (`None`: no chat).
    pub fn show_chat(&self, ui: &Rc<Ui>, jid: Option<&str>) {
        self.chat.replace(jid.map(str::to_string));
        self.apply(ui);
    }

    /// Gives a chat a background picture of its own (a copy of `picture` in
    /// the data directory), or (`None`) the app's again.
    pub fn set_chat_background(&self, ui: &Rc<Ui>, jid: &str, picture: Option<&Path>) {
        let store = ui.backend.store();
        let old = store.chat_background(jid);
        let new = match picture {
            Some(p) => match copy_background(&ui.backend.config().data_dir, jid, p) {
                Ok(copy) => Some(copy),
                Err(e) => return ui.error(&e),
            },
            None => None,
        };
        if let Err(e) = store.set_chat_background(jid, new.as_deref().and_then(Path::to_str)) {
            ui.error(&e);
        }
        if let Some(old) = old.filter(|o| new.as_deref() != Some(Path::new(o))) {
            let _ = std::fs::remove_file(old);
        }
        self.apply(ui);
    }

    /// Uses the style files the app's theme needs, sets its values, and shows the
    /// background picture: the open chat's own, or else the theme's.
    pub fn apply(&self, ui: &Rc<Ui>) {
        let dark = adw::StyleManager::default().is_dark();
        let app = self.app_theme().and_then(|id| self.store.get(&id));
        let theme = app.as_ref().map(|e| &e.theme);
        let wanted = sheets(theme, system_accent(), dark);
        if let Some(display) = gdk::Display::default() {
            for (place, (sheet, provider, used)) in self.sheets.iter().enumerate() {
                match (wanted.contains(sheet), used.replace(wanted.contains(sheet))) {
                    (true, false) => gtk::style_context_add_provider_for_display(&display, provider, PRIORITY + place as u32),
                    (false, true) => gtk::style_context_remove_provider_for_display(&display, provider),
                    _ => {}
                }
            }
        }
        let values = theme.map(|t| root(&values(t, system_accent(), dark))).unwrap_or_default();
        if *self.set.borrow() != values {
            self.values.load_from_string(&values);
            self.set.replace(values);
        }
        let own = self.chat.borrow().as_deref().and_then(|jid| ui.backend.store().chat_background(jid)).map(PathBuf::from).filter(|p| p.is_file());
        let dim = theme.map_or(serpents_core::theme::Background::default().dim, |t| t.background.dim);
        ui.chat.backdrop.show(own.as_deref().or(app.as_ref().and_then(|e| e.image.as_deref())), dim);
    }

    /// A theme was deleted: if it was the app's, the system's colours again.
    fn forget(&self, ui: &Rc<Ui>, id: &str) {
        if self.app_theme().as_deref() == Some(id) {
            self.set_app_theme(ui, None);
        } else {
            self.apply(ui);
        }
    }
}

// ----------------------------------------------------------------- style

/// A style file in `theme/`: which themes need it is in [`sheets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Base,
    Accent,
    Surfaces,
    SurfacesDark,
    Vivid,
    VividPeople,
    VividDark,
    VividOwn,
    VividOwnLight,
    Links,
}

/// Later ones come before earlier ones.
const SHEETS: [(Sheet, &str); 10] = [
    (Sheet::Base, include_str!("theme/base.css")),
    (Sheet::Accent, include_str!("theme/accent.css")),
    (Sheet::Surfaces, include_str!("theme/surfaces.css")),
    (Sheet::SurfacesDark, include_str!("theme/surfaces-dark.css")),
    (Sheet::Vivid, include_str!("theme/vivid.css")),
    (Sheet::VividPeople, include_str!("theme/vivid-people.css")),
    (Sheet::VividDark, include_str!("theme/vivid-dark.css")),
    (Sheet::VividOwn, include_str!("theme/vivid-own.css")),
    (Sheet::VividOwnLight, include_str!("theme/vivid-own-light.css")),
    (Sheet::Links, include_str!("theme/links.css")),
];

fn provider(css: &str) -> gtk::CssProvider {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(css);
    provider
}

fn sheets(theme: Option<&Theme>, system_accent: Color, dark: bool) -> Vec<Sheet> {
    let mut used = vec![Sheet::Base];
    let Some(theme) = theme else { return used };
    let colors = theme.colors_for(dark);
    let mut add = |sheet, needed: bool| {
        if needed {
            used.push(sheet);
        }
    };
    add(Sheet::Accent, colors.primary.is_some());
    add(Sheet::Surfaces, colors.secondary.is_some());
    add(Sheet::SurfacesDark, colors.secondary.is_some() && dark);
    add(Sheet::Vivid, theme.colored_icons);
    add(Sheet::VividPeople, theme.colored_icons && colors.incoming.is_none());
    add(Sheet::VividDark, theme.colored_icons && dark);
    add(Sheet::VividOwn, theme.colored_icons && colors.outgoing.is_none());
    add(Sheet::VividOwnLight, theme.colored_icons && colors.outgoing.is_none() && is_light(colors.primary.unwrap_or(system_accent)));
    add(Sheet::Links, theme.contrast_links);
    used
}

/// Whether text on this colour is black.
fn is_light(c: Color) -> bool {
    c.readable_text() == Color::rgb(0, 0, 0)
}

/// The variables the style files leave to the theme: only colours, no rules.
fn values(theme: &Theme, system_accent: Color, dark: bool) -> Vec<(String, Color)> {
    let on = Backgrounds::of(theme, system_accent, dark);
    let c = theme.colors_for(dark);
    let mut values: Vec<(String, Color)> = Vec::new();
    let mut set = |name: &str, color: Option<Color>| values.extend(color.map(|c| (name.to_string(), c)));
    set("theme-primary", c.primary.map(|_| on.accent));
    set("theme-secondary", c.secondary);
    set("chat-background", c.chat_background);
    // What lies below a colour that lets something through counts for the text on it.
    let text = |background: Option<Color>, seen: Color| background.filter(|b| b.a != 255).map(|_| seen.readable_text());
    set("own-message", c.outgoing);
    set("own-message-text", c.outgoing_text.or_else(|| text(c.outgoing, on.outgoing)));
    set("others-message", c.incoming);
    set("others-message-text", c.incoming_text.or_else(|| text(c.incoming, on.incoming).or(c.incoming.map(Color::readable_text))));
    // Where each person has a colour.
    set("theme-others-text", c.incoming_text);
    if theme.contrast_links {
        set("link-window", Some(link_color(on.window)));
        set("link-own", Some(link_color(on.outgoing)));
        set("link-others", Some(link_color(on.incoming)));
        for (i, background) in on.senders.iter().enumerate() {
            set(&format!("link-person-{i}"), Some(link_color(*background)));
        }
    }
    if theme.colored_icons {
        for (mark, tint) in mark_tints(on.accent, dark) {
            set(mark, tint_color(tint, dark));
        }
    }
    values
}

/// GTK takes the values of variables only as CSS.
fn root(values: &[(String, Color)]) -> String {
    if values.is_empty() {
        return String::new();
    }
    let values: String = values.iter().map(|(name, color)| format!(" --{name}: {color};")).collect();
    format!(":root {{{values} }}")
}

/// libadwaita's colours for windows and for lists and texts, light and dark, and how much
/// of the secondary colour `theme/surfaces.css` puts into them, in percent.
const WINDOW: (u32, u32) = (0xfafafb, 0x222226);
const VIEW: (u32, u32) = (0xffffff, 0x1d1d20);
const SURFACE_SHARE: u32 = 8;

/// The colours of a colourful theme's icons, for the light and the dark style: those of
/// `theme/vivid.css` and `theme/vivid-dark.css`.
const TINTS: [(&str, &str, &str); 7] = [
    ("blue", "#1a6fe0", "#6cb0ff"),
    ("green", "#128a3e", "#4be07f"),
    ("yellow", "#c47a00", "#ffd23d"),
    ("orange", "#d2560a", "#ffa04d"),
    ("red", "#dc1f3a", "#ff7285"),
    ("pink", "#d41c8b", "#ff7ccb"),
    ("teal", "#0a8596", "#45dcec"),
];

fn tint_color(name: &str, dark: bool) -> Option<Color> {
    TINTS.iter().find(|t| t.0 == name).and_then(|t| Color::parse(if dark { t.2 } else { t.1 }))
}

// ----------------------------------------------------------------- links

/// The colours of GNOME's palette (https://developer.gnome.org/hig/reference/palette.html),
/// without its greys: a link in one of those would look like text.
const PALETTE: [u32; 35] = [
    0x99c1f1, 0x62a0ea, 0x3584e4, 0x1c71d8, 0x1a5fb4, // blue
    0x8ff0a4, 0x57e389, 0x33d17a, 0x2ec27e, 0x26a269, // green
    0xf9f06b, 0xf8e45c, 0xf6d32d, 0xf5c211, 0xe5a50a, // yellow
    0xffbe6f, 0xffa348, 0xff7800, 0xe66100, 0xc64600, // orange
    0xf66151, 0xed333b, 0xe01b24, 0xc01c28, 0xa51d2d, // red
    0xdc8add, 0xc061cb, 0x9141ac, 0x813d9c, 0x613583, // purple
    0xcdab8f, 0xb5835a, 0x986a44, 0x865e3c, 0x63452c, // brown
];

/// The colour of GNOME's palette that is seen best on `background`.
fn link_color(background: Color) -> Color {
    let palette = PALETTE.map(Color::from_u32);
    palette.into_iter().max_by(|a, b| a.contrast_on(background).total_cmp(&b.contrast_on(background))).unwrap_or(palette[0])
}

/// `percent` of `a` in `b`, as CSS's `color-mix(in srgb, …)`.
fn mix(a: Color, percent: u32, b: Color) -> Color {
    let part = |a: u8, b: u8| ((u32::from(a) * percent + u32::from(b) * (100 - percent)) as f64 / 100.0).round() as u8;
    Color::rgb(part(a.r, b.r), part(a.g, b.g), part(a.b, b.b))
}

/// The colour of our own messages with coloured icons, as `theme/vivid-own.css` has it.
fn own_bubble(accent: Color) -> Color {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (linear(accent.r), linear(accent.g), linear(accent.b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let light = (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s).min(0.54);
    let a = (1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s) * 1.25;
    let b = (0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s) * 1.25;
    let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (light - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let back = |c: f64| {
        let c = c.clamp(0.0, 1.0);
        ((if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
    };
    Color::rgb(
        back(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        back(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        back(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
    )
}

/// How much of the accent colour is in our own messages (`theme/base.css`; with a theme's
/// own primary colour, `theme/accent.css`), and of the secondary colour in those of others
/// (`theme/surfaces.css`), in percent.
const OWN_SHARE: (u32, u32) = (18, 25);
const OTHERS_SHARE: u32 = 14;

/// The same for a person's colour in their messages (`theme/vivid-people.css`).
fn tint_share(dark: bool) -> u32 {
    if dark { 12 } else { 10 }
}

/// What one sees where `c` lets something of `below` through.
fn over(c: Color, below: Color) -> Color {
    mix(Color::rgb(c.r, c.g, c.b), (u32::from(c.a) * 100 + 127) / 255, below)
}

/// The colours that text stands on, as they are seen: to choose colours for links and
/// marks, which CSS cannot. The rest is up to the style files.
struct Backgrounds {
    accent: Color,
    window: Color,
    outgoing: Color,
    incoming: Color,
    /// By the class `sender-…`, where each person's messages have a colour.
    senders: Vec<Color>,
}

impl Backgrounds {
    fn of(theme: &Theme, system_accent: Color, dark: bool) -> Self {
        let colors = theme.colors_for(dark);
        let colorful = theme.colored_icons;
        let surface = |(light, night): (u32, u32)| {
            let plain = Color::from_u32(if dark { night } else { light });
            colors.secondary.map_or(plain, |s| mix(s, SURFACE_SHARE, plain))
        };
        let (window, view) = (surface(WINDOW), surface(VIEW));
        let accent = over(colors.primary.unwrap_or(system_accent), window);
        let outgoing = match colors.outgoing {
            Some(c) => over(c, window),
            None if colorful && is_light(accent) => accent,
            None if colorful => own_bubble(accent),
            None => mix(accent, if colors.primary.is_some() { OWN_SHARE.1 } else { OWN_SHARE.0 }, view),
        };
        let incoming = match (colors.incoming, colors.secondary) {
            (Some(c), _) => over(c, window),
            (None, Some(s)) => mix(s, OTHERS_SHARE, view),
            // A card; in the dark style it only lightens what is below it.
            (None, None) if dark => mix(Color::rgb(255, 255, 255), 8, window),
            (None, None) => Color::rgb(255, 255, 255),
        };
        let tints = TINTS.iter().take(if colorful && colors.incoming.is_none() { crate::util::SENDER_COLORS } else { 0 });
        let senders = tints.filter_map(|(_, light, night)| Color::parse(if dark { night } else { light })).map(|c| mix(c, tint_share(dark), view)).collect();
        Self { accent, window, outgoing, incoming, senders }
    }
}

/// The marks of a chat in the list, beside its unread number, with the colours
/// that suit them, best first.
const MARKS: [(&str, [&str; 4]); 3] = [
    ("mark-pinned", ["orange", "yellow", "pink", "blue"]),
    ("mark-muted", ["red", "pink", "orange", "blue"]),
    ("mark-timer", ["teal", "green", "blue", "yellow"]),
];
/// Colours less than this apart (in degrees of hue) look alike at that size.
const APART: f64 = 30.0;

/// Which colour each mark gets, so that it is not taken for the unread number in
/// the accent colour, nor for another mark.
fn mark_tints(accent: Color, dark: bool) -> [(&'static str, &'static str); 3] {
    let hue_of = |name: &str| tint_color(name, dark).and_then(hue);
    let mut taken: Vec<f64> = hue(accent).into_iter().collect();
    MARKS.map(|(mark, names)| {
        // How far a colour is from the nearest one taken.
        let distance = |name: &&str| {
            let h = hue_of(name).unwrap_or_default();
            taken.iter().map(|t| { let d = (h - t).abs(); d.min(360.0 - d) }).fold(360.0, f64::min)
        };
        let name = names.into_iter().find(|n| distance(n) >= APART).unwrap_or_else(|| {
            names.into_iter().max_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(names[0])
        });
        taken.extend(hue_of(name));
        (mark, name)
    })
}

/// The hue in degrees; `None` for greys.
fn hue(c: Color) -> Option<f64> {
    let (r, g, b) = (f64::from(c.r), f64::from(c.g), f64::from(c.b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let range = max - min;
    if range < 20.0 {
        return None;
    }
    let sixth = if max == r { (g - b) / range } else if max == g { (b - r) / range + 2.0 } else { (r - g) / range + 4.0 };
    Some((sixth * 60.0).rem_euclid(360.0))
}

/// The accent colour chosen in the desktop's settings.
fn system_accent() -> Color {
    let c = adw::StyleManager::default().accent_color_rgba();
    let byte = |c: f32| (c * 255.0).round() as u8;
    Color::rgb(byte(c.red()), byte(c.green()), byte(c.blue()))
}

/// Copies a picture for a chat's background into the data directory (the
/// original may move); a new name each time, so the window loads it anew.
fn copy_background(data_dir: &Path, jid: &str, picture: &Path) -> serpents_core::Result<PathBuf> {
    let size = std::fs::metadata(picture)?.len();
    if size as usize > serpents_core::theme::MAX_IMAGE_BYTES {
        return Err(serpents_core::Fault::PictureTooLarge.into());
    }
    let dir = data_dir.join("chat-backgrounds");
    std::fs::create_dir_all(&dir)?;
    let clean: String = jid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let ext = picture.extension().and_then(|e| e.to_str()).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("img");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let copy = dir.join(format!("{clean}-{stamp}.{ext}"));
    std::fs::copy(picture, &copy)?;
    Ok(copy)
}

// -------------------------------------------------------------- settings

/// Shows the themes anew after a change.
type Refill = Rc<dyn Fn()>;

/// The "Appearance" settings page: the density, the app's theme, and the themes to edit,
/// pass on and load.
pub fn settings_page(ui: &Rc<Ui>, dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(fl!("appearance")).icon_name("applications-graphics-symbolic").name("appearance").build();
    let group = adw::PreferencesGroup::builder().title(fl!("app-theme")).description(fl!("app-theme-description", app = crate::app_name())).build();
    let tools = adw::PreferencesGroup::new();
    let new = adw::ButtonRow::builder().title(fl!("new-theme")).start_icon_name("list-add-symbolic").build();
    let import = adw::ButtonRow::builder().title(fl!("import-theme")).start_icon_name("document-open-symbolic").build();
    let folder = adw::ButtonRow::builder().title(fl!("open-themes-folder")).start_icon_name("folder-open-symbolic").build();
    tools.add(&new);
    tools.add(&import);
    tools.add(&folder);
    let layout = adw::PreferencesGroup::new();
    layout.add(&crate::density::row(ui));
    page.add(&layout);
    group.add(&crate::style_switch::row());
    page.add(&group);
    page.add(&tools);

    let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let refill: Rc<RefCell<Option<Refill>>> = Rc::default();
    let fill: Refill = {
        Rc::new(glib::clone!(
            #[strong] ui,
            #[strong] group,
            #[strong] rows,
            #[strong] dialog,
            #[strong] refill,
            move || {
                for row in rows.borrow_mut().drain(..) {
                    group.remove(&row);
                }
                let again = refill.borrow().clone().expect("set below");
                let current = ui.themes.app_theme();
                let leader = gtk::CheckButton::new();
                let system = theme_row(&ui, None, &fl!("system-colors"), &fl!("system-colors-subtitle"), current.is_none(), &leader);
                leader.connect_toggled(glib::clone!(
                    #[strong] ui,
                    move |b| {
                        if b.is_active() {
                            ui.themes.set_app_theme(&ui, None);
                        }
                    }
                ));
                group.add(&system);
                rows.borrow_mut().push(system.upcast());
                for entry in ui.themes.store().list() {
                    let check = gtk::CheckButton::new();
                    check.set_group(Some(&leader));
                    let subtitle = if entry.builtin { fl!("builtin-theme", app = crate::app_name()) } else { String::new() };
                    let row = theme_row(&ui, Some(&entry), &entry.theme.name, &subtitle, current.as_deref() == Some(entry.id.as_str()), &check);
                    check.connect_toggled(glib::clone!(
                        #[strong] ui,
                        #[strong(rename_to = id)] entry.id,
                        move |b| {
                            if b.is_active() {
                                ui.themes.set_app_theme(&ui, Some(id.clone()));
                            }
                        }
                    ));
                    add_theme_buttons(&ui, &dialog, &row, &entry, again.clone());
                    group.add(&row);
                    rows.borrow_mut().push(row.upcast());
                }
            }
        ))
    };
    refill.replace(Some(fill.clone()));
    fill();

    new.connect_activated(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        #[strong] fill,
        move |_| editor(&ui, &dialog, None, fill.clone())
    ));
    import.connect_activated(glib::clone!(
        #[strong] ui,
        #[strong] fill,
        move |_| import_theme(&ui, fill.clone())
    ));
    folder.connect_activated(glib::clone!(
        #[strong] ui,
        move |_| {
            let dir = ui.themes.store().dir().to_path_buf();
            let _ = std::fs::create_dir_all(&dir);
            // As a file: the portal takes no `file:` links.
            crate::util::open_file(&ui, &dir);
        }
    ));
    page
}

/// A theme with its colours and a check button to choose it.
fn theme_row(ui: &Rc<Ui>, entry: Option<&ThemeEntry>, title: &str, subtitle: &str, active: bool, check: &gtk::CheckButton) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(title).as_str()).activatable_widget(check).build();
    if !subtitle.is_empty() {
        row.set_subtitle(&glib::markup_escape_text(subtitle));
    }
    check.set_active(active);
    check.set_valign(gtk::Align::Center);
    row.add_prefix(check);
    row.add_prefix(&swatch(ui, entry));
    row
}

/// The theme's two colours (and whether it has a picture), small.
fn swatch(_ui: &Rc<Ui>, entry: Option<&ThemeEntry>) -> gtk::Widget {
    let area = gtk::DrawingArea::new();
    area.set_content_width(36);
    area.set_content_height(24);
    area.set_valign(gtk::Align::Center);
    let dark = adw::StyleManager::default().is_dark();
    let (colors, picture, colorful) = match entry {
        Some(e) => (e.theme.colors_for(dark), e.image.is_some(), e.theme.colored_icons),
        None => (Colors::default(), false, false),
    };
    area.set_draw_func(move |area, cr, w, h| {
        let fallback = area.color();
        let rgb = |c: Option<Color>| match c {
            Some(c) => (f64::from(c.r) / 255.0, f64::from(c.g) / 255.0, f64::from(c.b) / 255.0),
            None => (f64::from(fallback.red()), f64::from(fallback.green()), f64::from(fallback.blue())),
        };
        let r = f64::from(h) / 2.0 - 1.0;
        // One with coloured icons: some of their colours above and below.
        if colorful {
            for (i, (_, light, night)) in [TINTS[5], TINTS[2], TINTS[1], TINTS[3]].into_iter().enumerate() {
                let (red, green, blue) = rgb(Color::parse(if dark { night } else { light }));
                cr.set_source_rgba(red, green, blue, 1.0);
                let (x, y) = (f64::from(w) / 2.0 + if i % 2 == 0 { -4.0 } else { 4.0 }, if i < 2 { 4.0 } else { f64::from(h) - 4.0 });
                cr.arc(x, y, 4.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
        }
        let r = if colorful { r - 3.0 } else { r };
        // Without colours of its own, it has the system's accent colour.
        let system = system_accent();
        let (first, second) = if colorful {
            (colors.primary.or(Some(system)), colors.secondary.or(Color::parse(if dark { TINTS[6].2 } else { TINTS[6].1 })))
        } else {
            (colors.primary, colors.secondary)
        };
        for (i, c) in [first, second].into_iter().enumerate() {
            let (red, green, blue) = rgb(c);
            cr.set_source_rgba(red, green, blue, if c.is_some() { 1.0 } else { 0.25 });
            cr.arc(r + 1.0 + i as f64 * (f64::from(w) - 2.0 * r - 2.0), f64::from(h) / 2.0, r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
        if picture {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
            cr.arc(f64::from(w) / 2.0, f64::from(h) / 2.0, 3.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    });
    area.upcast()
}

fn add_theme_buttons(ui: &Rc<Ui>, dialog: &adw::PreferencesDialog, row: &adw::ActionRow, entry: &ThemeEntry, refill: Refill) {
    let button = |icon: &str, tooltip: String| {
        let b = gtk::Button::from_icon_name(icon);
        b.set_tooltip_text(Some(&tooltip));
        b.set_valign(gtk::Align::Center);
        b.add_css_class("flat");
        row.add_suffix(&b);
        b
    };
    // A built-in theme is edited as a copy.
    let edit = button("document-edit-symbolic", if entry.builtin { fl!("customize-theme") } else { fl!("edit-theme") });
    edit.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        #[strong] entry,
        #[strong] refill,
        move |_| editor(&ui, &dialog, Some(&entry), refill.clone())
    ));
    if entry.builtin {
        return;
    }
    let export = button("document-save-as-symbolic", fl!("export-theme"));
    export.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] entry,
        move |_| export_theme(&ui, &entry)
    ));
    let delete = button("user-trash-symbolic", fl!("delete-theme"));
    delete.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        #[strong] entry,
        move |_| {
            let alert = adw::AlertDialog::new(Some(&fl!("delete-theme-question", name = entry.theme.name.as_str())), Some(&fl!("delete-theme-body", app = crate::app_name())));
            alert.add_responses(&[("cancel", &fl!("cancel")), ("delete", &fl!("delete"))]);
            alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            alert.connect_response(Some("delete"), glib::clone!(
                #[strong] ui,
                #[strong] entry,
                #[strong] refill,
                move |_, _| {
                    if let Err(err) = ui.themes.store().delete(&entry.id) {
                        ui.error(&err);
                    }
                    ui.themes.forget(&ui, &entry.id);
                    refill();
                }
            ));
            alert.present(Some(&dialog));
        }
    ));
}

fn import_theme(ui: &Rc<Ui>, refill: Refill) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&fl!("theme-files")));
            filter.add_suffix("toml");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder().title(fl!("import-theme")).filters(&filters).default_filter(&filter).build();
            let Ok(file) = dialog.open_future(Some(&ui.window)).await else { return };
            let Some(path) = file.path() else { return };
            match ui.themes.store().import(&path) {
                Ok(_) => {
                    ui.toast(fl!("theme-imported"));
                    refill();
                }
                Err(e) => ui.error(&e),
            }
        }
    ));
}

fn export_theme(ui: &Rc<Ui>, entry: &ThemeEntry) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[strong] entry,
        async move {
            let text = match ui.themes.store().export(&entry.id) {
                Ok(t) => t,
                Err(e) => return ui.error(&e),
            };
            let name = format!("{}.toml", entry.theme.name.replace(['/', '\\'], "-"));
            let dialog = gtk::FileDialog::builder().title(fl!("export-theme")).initial_name(name).build();
            let Ok(file) = dialog.save_future(Some(&ui.window)).await else { return };
            let saved = file
                .replace_contents_future(text.into_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION)
                .await;
            match saved {
                Ok(_) => ui.toast(fl!("theme-exported")),
                Err((_, e)) => ui.fail(fl!("export-failed"), e),
            }
        }
    ));
}

// ---------------------------------------------------------------- editor

/// A colour that may be left to the theme's defaults: a switch and a colour button.
struct ColorRow {
    row: adw::ActionRow,
    switch: gtk::Switch,
    button: gtk::ColorDialogButton,
}

impl ColorRow {
    fn new(title: &str, subtitle: &str, value: Option<Color>, fallback: Color) -> Self {
        let row = adw::ActionRow::builder().title(title).build();
        if !subtitle.is_empty() {
            row.set_subtitle(subtitle);
        }
        let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
        button.set_valign(gtk::Align::Center);
        button.set_rgba(&to_rgba(value.unwrap_or(fallback)));
        let switch = gtk::Switch::builder().active(value.is_some()).valign(gtk::Align::Center).build();
        switch.bind_property("active", &button, "sensitive").sync_create().build();
        row.add_suffix(&button);
        row.add_suffix(&switch);
        row.set_activatable_widget(Some(&switch));
        Self { row, switch, button }
    }

    fn value(&self) -> Option<Color> {
        self.switch.is_active().then(|| from_rgba(&self.button.rgba()))
    }
}

fn to_rgba(c: Color) -> gdk::RGBA {
    gdk::RGBA::new(f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0, f32::from(c.a) / 255.0)
}

fn from_rgba(c: &gdk::RGBA) -> Color {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color { r: byte(c.red()), g: byte(c.green()), b: byte(c.blue()), a: byte(c.alpha()) }
}

/// Creates a theme (`entry` `None`), edits one, or makes a copy of a built-in
/// one; `refill` shows the result in the list.
fn editor(ui: &Rc<Ui>, parent: &impl IsA<gtk::Widget>, entry: Option<&ThemeEntry>, refill: Refill) {
    let mut theme = entry.map(|e| e.theme.clone()).unwrap_or_default();
    let editing = entry.filter(|e| !e.builtin).map(|e| e.id.clone());
    if entry.is_some_and(|e| e.builtin) {
        theme.name = fl!("copy-of-theme", name = theme.name.as_str());
    }
    if theme.name.is_empty() {
        theme.name = fl!("new-theme-name");
    }
    let page = adw::PreferencesPage::new();
    let names = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title(fl!("theme-name")).text(&theme.name).build();
    names.add(&name);
    page.add(&names);

    let colors = adw::PreferencesGroup::builder().title(fl!("theme-colors")).description(fl!("theme-colors-description")).build();
    let c = &theme.colors;
    let accent = Color::rgb(0x35, 0x84, 0xe4);
    let primary = ColorRow::new(&fl!("primary-color"), &fl!("primary-color-subtitle"), c.primary, accent);
    let secondary = ColorRow::new(&fl!("secondary-color"), &fl!("secondary-color-subtitle"), c.secondary, Color::rgb(0x99, 0xc1, 0xf1));
    colors.add(&primary.row);
    colors.add(&secondary.row);
    let more = adw::ExpanderRow::builder().title(fl!("more-colors")).subtitle(fl!("more-colors-subtitle")).build();
    let white = Color::rgb(255, 255, 255);
    let black = Color::rgb(0, 0, 0);
    let outgoing = ColorRow::new(&fl!("your-messages"), "", c.outgoing, Color::rgb(0xd9, 0xe8, 0xfb));
    let outgoing_text = ColorRow::new(&fl!("your-messages-text"), "", c.outgoing_text, black);
    let incoming = ColorRow::new(&fl!("others-messages"), "", c.incoming, white);
    let incoming_text = ColorRow::new(&fl!("others-messages-text"), "", c.incoming_text, black);
    let chat_background = ColorRow::new(&fl!("chat-background-color"), "", c.chat_background, Color::rgb(0xf0, 0xf0, 0xf0));
    for r in [&outgoing, &outgoing_text, &incoming, &incoming_text, &chat_background] {
        more.add_row(&r.row);
    }
    more.set_expanded([c.outgoing, c.outgoing_text, c.incoming, c.incoming_text, c.chat_background].iter().any(Option::is_some));
    colors.add(&more);
    let colored = adw::SwitchRow::builder().title(fl!("colored-icons")).subtitle(fl!("colored-icons-subtitle")).active(theme.colored_icons).build();
    colors.add(&colored);
    let links = adw::SwitchRow::builder().title(fl!("contrast-links")).subtitle(fl!("contrast-links-subtitle")).active(theme.contrast_links).build();
    colors.add(&links);
    page.add(&colors);

    let background = adw::PreferencesGroup::builder().title(fl!("background-picture")).build();
    let picture = adw::ActionRow::builder().title(fl!("background-picture")).build();
    let choose = gtk::Button::builder().label(fl!("choose")).valign(gtk::Align::Center).build();
    let remove = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(fl!("remove-picture")).valign(gtk::Align::Center).build();
    remove.add_css_class("flat");
    picture.add_suffix(&choose);
    picture.add_suffix(&remove);
    let dim = adw::SpinRow::builder()
        .title(fl!("fade-picture"))
        .subtitle(fl!("fade-picture-subtitle"))
        .adjustment(&gtk::Adjustment::new((theme.background.dim * 100.0).round(), 0.0, 100.0, 5.0, 10.0, 0.0))
        .build();
    background.add(&picture);
    background.add(&dim);
    page.add(&background);
    // `None`: unchanged.
    let change: Rc<RefCell<Option<ImageChange>>> = Rc::default();
    let has_picture = entry.and_then(|e| e.image.as_ref()).is_some();
    let show_picture = glib::clone!(
        #[strong] picture,
        #[strong] remove,
        #[strong] dim,
        move |name: Option<String>| {
            picture.set_subtitle(&name.clone().unwrap_or_else(|| fl!("no-picture")));
            remove.set_sensitive(name.is_some());
            dim.set_sensitive(name.is_some());
        }
    );
    show_picture(has_picture.then(|| fl!("picture-set")));
    choose.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] change,
        #[strong] show_picture,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] change,
                #[strong] show_picture,
                async move {
                    let filter = gtk::FileFilter::new();
                    filter.set_name(Some(&fl!("pictures")));
                    for mime in ["image/jpeg", "image/png", "image/webp"] {
                        filter.add_mime_type(mime);
                    }
                    let filters = gio::ListStore::new::<gtk::FileFilter>();
                    filters.append(&filter);
                    let dialog = gtk::FileDialog::builder().filters(&filters).default_filter(&filter).build();
                    let Ok(file) = dialog.open_future(Some(&ui.window)).await else { return };
                    let Some(path) = file.path() else { return };
                    match ImageChange::from_file(&path) {
                        Ok(c) => {
                            change.replace(Some(c));
                            show_picture(path.file_name().map(|n| n.to_string_lossy().into_owned()));
                        }
                        Err(e) => ui.error(&e),
                    }
                }
            ));
        }
    ));
    let show = show_picture;
    remove.connect_clicked(glib::clone!(
        #[strong] change,
        move |_| {
            change.replace(Some(ImageChange::Remove));
            show(None);
        }
    ));
    if !theme.dark.is_empty() {
        let note = adw::PreferencesGroup::builder().description(fl!("theme-dark-colors-kept")).build();
        page.add(&note);
    }

    let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    let cancel = gtk::Button::with_label(&fl!("cancel"));
    let save = gtk::Button::with_label(&fl!("save"));
    save.add_css_class("suggested-action");
    header.pack_start(&cancel);
    header.pack_end(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    let title = if editing.is_some() { fl!("edit-theme") } else { fl!("new-theme") };
    let dialog = adw::Dialog::builder().title(title).content_width(460).content_height(640).child(&toolbar).build();
    cancel.connect_clicked(glib::clone!(
        #[strong] dialog,
        move |_| {
            dialog.close();
        }
    ));
    save.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong] dialog,
        move |_| {
            let mut theme = theme.clone();
            theme.name = name.text().trim().to_string();
            if theme.name.is_empty() {
                theme.name = fl!("new-theme-name");
            }
            theme.colors = Colors {
                primary: primary.value(),
                secondary: secondary.value(),
                outgoing: outgoing.value(),
                outgoing_text: outgoing_text.value(),
                incoming: incoming.value(),
                incoming_text: incoming_text.value(),
                chat_background: chat_background.value(),
            };
            theme.colored_icons = colored.is_active();
            theme.contrast_links = links.is_active();
            theme.background.dim = dim.value() / 100.0;
            // A copy of a built-in theme has no picture yet: nothing to keep.
            match ui.themes.store().save(editing.as_deref(), &theme, change.take()) {
                Ok(_) => {
                    ui.themes.apply(&ui);
                    refill();
                    dialog.close();
                }
                Err(e) => ui.error(&e),
            }
        }
    ));
    dialog.present(Some(parent));
}

// ------------------------------------------------------------ chat picker

/// In a chat's info: its background picture, the app theme's or its own,
/// with a small preview and buttons to choose one and to go back.
pub fn background_group(ui: &Rc<Ui>, jid: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(fl!("chat-background")).description(fl!("chat-background-description", app = crate::app_name())).build();
    let row = adw::ActionRow::builder().title(fl!("chat-background")).build();
    let preview = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).width_request(64).height_request(40).valign(gtk::Align::Center).build();
    preview.add_css_class("chat-background-preview");
    preview.set_overflow(gtk::Overflow::Hidden);
    row.add_prefix(&preview);
    let choose = gtk::Button::builder().label(fl!("chat-background-choose")).valign(gtk::Align::Center).build();
    let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text(fl!("chat-background-reset")).valign(gtk::Align::Center).build();
    reset.add_css_class("flat");
    row.add_suffix(&choose);
    row.add_suffix(&reset);
    group.add(&row);

    let show = {
        Rc::new(glib::clone!(
            #[strong] ui,
            #[to_owned] jid,
            #[weak] row,
            #[weak] preview,
            #[weak] reset,
            move || {
                let own = ui.backend.store().chat_background(&jid).filter(|p| Path::new(p).is_file());
                preview.set_filename(own.as_deref());
                preview.set_visible(own.is_some());
                row.set_subtitle(&if own.is_some() { fl!("chat-background-own") } else { fl!("chat-background-none") });
                reset.set_visible(own.is_some());
            }
        ))
    };
    show();

    choose.connect_clicked(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        #[strong] show,
        move |b| {
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] jid,
                #[strong] show,
                #[strong] b,
                async move {
                    let filter = gtk::FileFilter::new();
                    filter.set_name(Some(&fl!("pictures")));
                    for mime in ["image/jpeg", "image/png", "image/webp"] {
                        filter.add_mime_type(mime);
                    }
                    let filters = gio::ListStore::new::<gtk::FileFilter>();
                    filters.append(&filter);
                    let dialog = gtk::FileDialog::builder().filters(&filters).default_filter(&filter).build();
                    let parent = b.root().and_downcast::<gtk::Window>();
                    let Ok(file) = dialog.open_future(parent.as_ref()).await else { return };
                    let Some(path) = file.path() else { return };
                    ui.themes.set_chat_background(&ui, &jid, Some(&path));
                    show();
                }
            ));
        }
    ));
    reset.connect_clicked(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        move |_| {
            ui.themes.set_chat_background(&ui, &jid, None);
            show();
        }
    ));
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(colors: Colors) -> Theme {
        Theme { name: "T".into(), colors, ..Theme::default() }
    }

    fn css(sheet: Sheet) -> &'static str {
        SHEETS.iter().find(|(s, _)| *s == sheet).unwrap().1
    }

    const BLUE: Color = Color::from_u32(0x3584e4);

    #[test]
    fn a_theme_uses_the_files_it_needs() {
        use Sheet::*;
        assert_eq!(sheets(None, BLUE, true), [Base]);
        assert_eq!(sheets(Some(&theme(Colors::default())), BLUE, true), [Base]);
        let both = Colors { primary: Some(BLUE), secondary: Some(BLUE), ..Colors::default() };
        assert_eq!(sheets(Some(&theme(both.clone())), BLUE, false), [Base, Accent, Surfaces]);
        assert_eq!(sheets(Some(&theme(both)), BLUE, true), [Base, Accent, Surfaces, SurfacesDark]);
        // Those with an accent colour of their own leave backgrounds alone.
        for entry in serpents_core::theme::builtin() {
            for dark in [false, true] {
                let used = sheets(Some(&entry.theme), BLUE, dark);
                assert!(!used.contains(&Surfaces), "{}", entry.id);
                assert_eq!(used.contains(&Accent), entry.id != "builtin:vivid");
                assert_eq!(used.contains(&VividDark), dark && entry.id == "builtin:vivid");
            }
        }
        // What a theme says itself about messages comes before the colourful ones.
        let colorful = |colors| Theme { colored_icons: true, ..theme(colors) };
        assert_eq!(sheets(Some(&colorful(Colors::default())), BLUE, false), [Base, Vivid, VividPeople, VividOwn]);
        assert_eq!(sheets(Some(&colorful(Colors { incoming: Some(BLUE), outgoing: Some(BLUE), ..Colors::default() })), BLUE, false), [Base, Vivid]);
        // A light accent colour, whoever says it.
        let lemon = Color::from_u32(0xf6d32d);
        assert!(sheets(Some(&colorful(Colors { primary: Some(lemon), ..Colors::default() })), BLUE, false).contains(&VividOwnLight));
        assert!(sheets(Some(&colorful(Colors::default())), lemon, false).contains(&VividOwnLight));
        // In the order in which they are loaded.
        assert!(SHEETS.iter().map(|(s, _)| *s as usize).eq(0..SHEETS.len()));
    }

    /// Whatever is in the accent colour has the same text on it, our own messages too.
    #[test]
    fn one_text_colour_for_an_accent_colour() {
        let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255));
        let vivid = |primary| Theme { colored_icons: true, ..theme(Colors { primary: Some(primary), ..Colors::default() }) };
        // GNOME's accent colours and the themes' own, and light ones.
        let gnome = [0x3584e4, 0x2190a4, 0x3a944a, 0xc88800, 0xed5b00, 0xe62d42, 0xd56199, 0x9141ac, 0x6f8396, 0x008a6e, 0x1c71d8, 0x813d9c, 0xc64600];
        let light = [0xf6d32d, 0x8ff0a4, 0x99c1f1, 0xffffff, 0xffbe6f];
        for (colors, text) in [(&gnome[..], white), (&light[..], black)] {
            for accent in colors.iter().map(|c| Color::from_u32(*c)) {
                for dark in [false, true] {
                    let on = Backgrounds::of(&vivid(accent), BLUE, dark);
                    assert_eq!((on.accent.readable_text(), on.outgoing.readable_text()), (text, text), "{accent}");
                }
            }
        }
        // The files have the same limit.
        assert_eq!(css(Sheet::Base).matches("calc((0.342 - (r * 0.2126").count(), 3);
        assert_eq!(Color::rgb(159, 159, 159).readable_text(), black);
        assert_eq!(Color::rgb(158, 158, 158).readable_text(), white);
    }

    #[test]
    fn only_values_are_made_here() {
        let of = |colors, dark| root(&values(&theme(colors), BLUE, dark));
        assert_eq!(of(Colors::default(), false), "");
        assert_eq!(of(Colors { primary: Some(BLUE), secondary: Some(BLUE), ..Colors::default() }, false), ":root { --theme-primary: #3584e4; --theme-secondary: #3584e4; }");
        // What a theme says itself; and colours that are hardly there.
        let own = |outgoing: &str, text| Colors { outgoing: Color::parse(outgoing), outgoing_text: text, ..Colors::default() };
        assert_eq!(of(own("#c4dcf7", None), false), ":root { --own-message: #c4dcf7; }");
        assert_eq!(of(own("#ffffff", Some(BLUE)), false), ":root { --own-message: #ffffff; --own-message-text: #3584e4; }");
        assert_eq!(of(own("#ffffff10", None), true), ":root { --own-message: #ffffff10; --own-message-text: #ffffff; }");
        assert_eq!(of(Colors { incoming: Some(Color::rgb(32, 32, 32)), ..Colors::default() }, false), ":root { --others-message: #202020; --others-message-text: #ffffff; }");
        // Every name is one that a file knows.
        let everything = Colors { primary: Some(BLUE), secondary: Some(BLUE), outgoing_text: Some(BLUE), incoming_text: Some(BLUE), chat_background: Some(BLUE), ..Colors::default() };
        let full = Theme { colored_icons: true, contrast_links: true, ..theme(everything) };
        let all = values(&full, BLUE, false);
        assert_eq!(all.iter().filter(|(n, _)| n.starts_with("link-")).count(), 3 + crate::util::SENDER_COLORS);
        for (name, _) in all {
            assert!(SHEETS.iter().any(|(_, css)| css.contains(&format!("var(--{name}")) || css.contains(&format!("--{name}:"))), "{name}");
        }
    }

    /// The numbers that are here and there.
    #[test]
    fn the_files_say_the_same() {
        for (name, light, night) in TINTS {
            assert!(css(Sheet::Vivid).contains(&format!("--tint-{name}: {light};")), "{name}");
            assert!(css(Sheet::VividDark).contains(&format!("--tint-{name}: {night};")), "{name}");
        }
        for (i, (name, ..)) in TINTS.iter().enumerate().take(crate::util::SENDER_COLORS) {
            assert!(css(Sheet::VividPeople).contains(&format!(".bubble.sender-{i} {{\n  --person: var(--tint-{name});")), "{name}");
            assert!(css(Sheet::Links).contains(&format!("--link-person-{i}")));
        }
        for (mark, _) in MARKS {
            assert!(css(Sheet::Vivid).contains(&format!("image.{mark} {{\n  color: var(--{mark});")), "{mark}");
        }
        let share = |of: &str, percent: u32, into: &str| format!("color-mix(in srgb, var(--{of}) {percent}%, {into})");
        assert!(css(Sheet::Base).contains(&share("accent-bg-color", OWN_SHARE.0, "var(--view-bg-color)")));
        assert!(css(Sheet::Accent).contains(&share("accent-bg-color", OWN_SHARE.1, "var(--view-bg-color)")));
        assert!(css(Sheet::Surfaces).contains(&share("theme-secondary", OTHERS_SHARE, "var(--view-bg-color)")));
        assert!(css(Sheet::Surfaces).contains(&share("theme-secondary", SURFACE_SHARE, "@window_bg_color")));
        assert!(css(Sheet::Surfaces).contains(&share("theme-secondary", SURFACE_SHARE, "@view_bg_color")));
        assert!(css(Sheet::VividPeople).contains(&format!("--person-share: {}%;", tint_share(false))));
        assert!(css(Sheet::VividDark).contains(&format!("--person-share: {}%;", tint_share(true))));
    }

    #[test]
    fn contrast_links_are_seen_everywhere() {
        let gnome = |c: Color| PALETTE.contains(&(u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)));
        // GNOME's accent colours, on our own bubbles in either way.
        for accent in ["#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396"] {
            let accent = Color::parse(accent).unwrap();
            let own = own_bubble(accent);
            for background in [own, mix(accent, 18, Color::from_u32(VIEW.0)), mix(accent, 18, Color::from_u32(VIEW.1))] {
                let link = link_color(background);
                // What APCA asks for so that text of this size is easy to read.
                assert!(gnome(link) && link.contrast_on(background) >= 0.6, "{link} on {background}: {}", link.contrast_on(background));
            }
        }
        // As CSS computes it (within rounding).
        let own = own_bubble(BLUE);
        assert!(own.b > 200 && own.r < 60, "{own}");
    }

    #[test]
    fn marks_differ_from_the_unread_number_and_each_other() {
        // The accent colours GNOME offers, and two themes' own.
        for accent in ["#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396", "#c64600", "#008a6e", "#808080"] {
            let accent = Color::parse(accent).unwrap();
            for dark in [false, true] {
                let marks = mark_tints(accent, dark);
                let mut hues: Vec<f64> = marks.iter().map(|(_, n)| TINTS.iter().find(|t| t.0 == *n).unwrap()).filter_map(|t| hue(Color::parse(if dark { t.2 } else { t.1 }).unwrap())).collect();
                hues.extend(hue(accent));
                for (i, a) in hues.iter().enumerate() {
                    for b in &hues[..i] {
                        let d = (a - b).abs();
                        assert!(d.min(360.0 - d) >= APART, "{accent:?}, dark {dark}: {marks:?} {hues:?}");
                    }
                }
            }
        }
        // With GNOME's blue, teal would be close.
        assert_eq!(mark_tints(Color::rgb(0x35, 0x84, 0xe4), false), [("mark-pinned", "orange"), ("mark-muted", "red"), ("mark-timer", "green")]);
    }

    #[test]
    fn a_chat_picture_is_copied_under_a_new_name() {
        let dir = std::env::temp_dir().join(format!("kit-backgrounds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("beach.jpg");
        std::fs::write(&original, b"jpeg").unwrap();
        let copy = copy_background(&dir, "100000000001@s.whatsapp.net", &original).unwrap();
        assert!(copy.starts_with(dir.join("chat-backgrounds")));
        assert!(copy.file_name().unwrap().to_str().unwrap().starts_with("100000000001_s.whatsapp.net-"));
        assert_eq!(copy.extension().unwrap(), "jpg");
        assert_eq!(std::fs::read(&copy).unwrap(), b"jpeg");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
