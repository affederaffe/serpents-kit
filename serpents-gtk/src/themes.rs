//! Themes: the app's theme colours everything (windows, panes, dialogs,
//! chats); a chat can only have a background picture of its own. Also the
//! theme settings, the theme editor and the chat's picture picker.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serpents_core::theme::{Color, Colors, ImageChange, ThemeEntry, ThemeStore};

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
    app_css: gtk::CssProvider,
    chat_css: gtk::CssProvider,
}

impl Themes {
    pub fn new(config: &serpents_core::Config) -> Self {
        let themes = Self {
            store: config.themes(),
            app_theme: RefCell::new(config.appearance.theme.clone()),
            chat: RefCell::default(),
            app_css: gtk::CssProvider::new(),
            chat_css: gtk::CssProvider::new(),
        };
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &themes.app_css, PRIORITY);
            gtk::style_context_add_provider_for_display(&display, &themes.chat_css, PRIORITY);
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
        // Coloured icons keep away from it.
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

    /// Writes both style sheets: the app's theme for everything, and the open
    /// chat's own picture.
    pub fn apply(&self, ui: &Rc<Ui>) {
        let dark = adw::StyleManager::default().is_dark();
        let app = self.app_theme().and_then(|id| self.store.get(&id));
        self.app_css.load_from_string(&app.as_ref().map(|e| app_css(e, dark)).unwrap_or_default());
        let own = self.chat.borrow().as_deref().and_then(|jid| ui.backend.store().chat_background(jid)).filter(|p| Path::new(p).is_file());
        let dim = app.map_or(serpents_core::theme::Background::default().dim, |e| e.theme.background.dim);
        self.chat_css.load_from_string(&own.map(|p| chat_css(Path::new(&p), dim)).unwrap_or_default());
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

fn css_color(c: Color) -> String {
    format!("rgb({} {} {} / {:.3})", c.r, c.g, c.b, f64::from(c.a) / 255.0)
}

/// The accent colour: libadwaita's variables, as it derives them itself.
fn accent(primary: Color) -> String {
    format!(
        "--accent-bg-color: {}; --accent-fg-color: {}; \
         --accent-color: oklab(from var(--accent-bg-color) var(--standalone-color-oklab));",
        css_color(primary),
        css_color(primary.readable_text()),
    )
}

/// libadwaita's surface colours, which the secondary colour tints: the name
/// (as a CSS variable, and as a named colour where libadwaita has one), the
/// light and the dark default (as libadwaita 1.10 defines them), and how
/// strongly it is tinted. Every background libadwaita draws is one of these,
/// or mixed from them (disabled controls: window and view).
const SURFACES: [(&str, bool, &str, &str, u32); 14] = [
    ("window-bg-color", true, "#fafafb", "#222226", 8),
    ("view-bg-color", true, "#ffffff", "#1d1d20", 8),
    ("headerbar-bg-color", true, "#ffffff", "#2e2e32", 10),
    // Header bars of windows not in front (libadwaita: the window colour).
    ("headerbar-backdrop-color", true, "#fafafb", "#222226", 8),
    ("sidebar-bg-color", true, "#ebebed", "#2e2e32", 14),
    ("sidebar-backdrop-color", true, "#f2f2f4", "#28282c", 12),
    ("secondary-sidebar-bg-color", true, "#f3f3f5", "#28282c", 10),
    ("secondary-sidebar-backdrop-color", true, "#f6f6fa", "#252529", 8),
    // Boxed lists and cards: the rows of the settings and other dialogs.
    ("card-bg-color", true, "#ffffff", "rgb(255 255 255 / 8%)", 8),
    ("dialog-bg-color", true, "#fafafb", "#36363a", 8),
    ("popover-bg-color", true, "#ffffff", "#36363a", 8),
    ("thumbnail-bg-color", true, "#ffffff", "#39393d", 8),
    ("overview-bg-color", false, "#f3f3f5", "#28282c", 10),
    // The selected button of a toggle group (the chat filters).
    ("active-toggle-bg-color", false, "#ffffff", "rgb(255 255 255 / 20%)", 12),
];

/// The colours of a colourful theme's icons, for the light and the dark style.
const TINTS: [(&str, &str, &str); 7] = [
    ("blue", "#1a6fe0", "#6cb0ff"),
    ("green", "#128a3e", "#4be07f"),
    ("yellow", "#c47a00", "#ffd23d"),
    ("orange", "#d2560a", "#ffa04d"),
    ("red", "#dc1f3a", "#ff7285"),
    ("pink", "#d41c8b", "#ff7ccb"),
    ("teal", "#0a8596", "#45dcec"),
];

/// Coloured icons (widgets with a class `tint-…`, see [`crate::util::tint`]),
/// the pages at the bottom of the window and of the settings, people's names
/// and messages. `accent`: the accent colour, which the unread numbers have.
fn colorful_css(colors: &Colors, accent: Color, dark: bool) -> String {
    let mut css = String::from(":root {");
    for (name, light, night) in TINTS {
        css.push_str(&format!(" --tint-{name}: {};", if dark { night } else { light }));
    }
    css.push_str(" }\n");
    for (name, ..) in TINTS {
        // Not the menu of a menu button.
        css.push_str(&format!(
            "image.tint-{name}, button.tint-{name} image, menubutton.tint-{name} > button image {{ color: var(--tint-{name}); }}\n"
        ));
    }
    for (i, name) in ["blue", "green", "orange", "pink", "teal", "red"].iter().enumerate() {
        css.push_str(&format!("viewswitcher > button:nth-child({}) image {{ color: var(--tint-{name}); }}\n", i + 1));
    }
    // A person's messages in their colour; the name, on them, in a shade that
    // is still easy to read (4.5:1, as for the own messages below).
    let (percent, shade) = if dark { (12, "l") } else { (10, "min(l, 0.47)") };
    for (i, (name, ..)) in TINTS.iter().enumerate().take(crate::util::SENDER_COLORS) {
        css.push_str(&format!("label.sender-{i} {{ color: oklch(from var(--tint-{name}) {shade} c h); }}\n"));
        if colors.incoming.is_none() {
            css.push_str(&format!(
                ".bubble.sender-{i}:not(.sticker) {{ background-color: color-mix(in srgb, var(--tint-{name}) {percent}%, var(--view-bg-color)); }}\n"
            ));
        }
    }
    // Our own in the accent colour, stronger, with white text; what is in the
    // accent colour elsewhere is white on it.
    if colors.outgoing.is_none() {
        css.push_str(
            ":root { --own-bubble: oklch(from var(--accent-bg-color) min(l, 0.54) calc(c * 1.25) h); }\n\
             .bubble.outgoing:not(.sticker) { background-color: var(--own-bubble); color: white; \
             --accent-color: white; --accent-bg-color: white; --accent-fg-color: var(--own-bubble); --dim-opacity: 80%; }\n\
             .bubble.outgoing:not(.sticker) label.quote-sender, .bubble.outgoing:not(.sticker) .ticks.failed { color: white; }\n\
             .bubble.outgoing:not(.sticker) .ticks { opacity: 0.9; }\n\
             .bubble.outgoing.replying { outline-color: var(--own-bubble); }\n",
        );
    }
    for (mark, name) in mark_tints(accent, dark) {
        css.push_str(&format!("image.{mark} {{ color: var(--tint-{name}); }}\n"));
    }
    css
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
    let hue_of = |name: &str| TINTS.iter().find(|t| t.0 == name).and_then(|t| Color::parse(if dark { t.2 } else { t.1 })).and_then(hue);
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

/// A background picture faded towards the window colour by `dim` (0–1).
fn picture_css(picture: &Path, dim: f64) -> String {
    // A file URI is percent-encoded: no quote can end the string early.
    let uri = gio::File::for_path(picture).uri().replace(['"', '\\'], "");
    let veil = format!("color-mix(in srgb, var(--window-bg-color) {}%, transparent)", (dim * 100.0).round());
    format!(
        "background-image: linear-gradient({veil}, {veil}), url(\"{uri}\"); \
         background-size: cover; background-position: center; background-repeat: no-repeat; "
    )
}

/// The app's theme, for every window, pane and dialog: the primary colour as
/// the accent colour, the secondary one tinting the surfaces, the bubbles,
/// and the chats' background colour and picture.
fn app_css(entry: &ThemeEntry, dark: bool) -> String {
    let colors: Colors = entry.theme.colors_for(dark);
    let mut css = String::new();
    let mut root = String::new();
    if let Some(p) = colors.primary {
        css.push_str(&format!("@define-color accent_bg_color {};\n@define-color accent_fg_color {};\n", css_color(p), css_color(p.readable_text())));
        root.push_str(&accent(p));
    }
    if let Some(s) = colors.secondary {
        for (name, named, light, night, percent) in SURFACES {
            let tinted = format!("color-mix(in srgb, {} {percent}%, {})", css_color(s), if dark { night } else { light });
            root.push_str(&format!(" --{name}: {tinted};"));
            // Widgets that use the named colour, and libadwaita's own
            // variables, which are defined from them.
            if named {
                css.push_str(&format!("@define-color {} {tinted};\n", name.replace('-', "_")));
            }
        }
    }
    if !root.is_empty() {
        css.push_str(&format!(":root {{ {root} }}\n"));
    }
    let bubble = |selector: &str, fill: Option<Color>, mix: Option<Color>, percent: u32, text: Option<Color>| {
        let background = match (fill, mix) {
            (Some(c), _) => Some(css_color(c)),
            (None, Some(c)) => Some(format!("color-mix(in srgb, {} {percent}%, var(--view-bg-color))", css_color(c))),
            (None, None) => None,
        };
        let text = text.or(fill.map(Color::readable_text));
        let mut rule = String::new();
        if let Some(b) = background {
            rule.push_str(&format!("background-color: {b}; "));
        }
        if let Some(t) = text {
            rule.push_str(&format!("color: {}; ", css_color(t)));
        }
        if rule.is_empty() { String::new() } else { format!("{selector} {{ {rule}}}\n") }
    };
    css.push_str(&bubble(".bubble.outgoing:not(.sticker)", colors.outgoing, colors.primary, 25, colors.outgoing_text));
    css.push_str(&bubble(".bubble:not(.outgoing):not(.sticker)", colors.incoming, colors.secondary, 14, colors.incoming_text));
    let mut backdrop = String::new();
    match (colors.chat_background, colors.secondary) {
        (Some(c), _) => backdrop.push_str(&format!("background-color: {}; ", css_color(c))),
        (None, Some(c)) => {
            backdrop.push_str(&format!("background-color: color-mix(in srgb, {} 10%, var(--window-bg-color)); ", css_color(c)))
        }
        (None, None) => {}
    }
    if let Some(image) = &entry.image {
        backdrop.push_str(&picture_css(image, entry.theme.background.dim));
    }
    if !backdrop.is_empty() {
        css.push_str(&format!(".chat-backdrop {{ {backdrop}}}\n"));
    }
    if entry.theme.colored_icons {
        css.push_str(&colorful_css(&colors, colors.primary.unwrap_or_else(system_accent), dark));
    }
    css
}

/// The open chat's own background picture, over the app theme's.
fn chat_css(picture: &Path, dim: f64) -> String {
    format!(".kit-chat .chat-backdrop {{ {}}}\n", picture_css(picture, dim))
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
    use serpents_core::theme::Theme;

    fn entry(colors: Colors, image: Option<&str>) -> ThemeEntry {
        ThemeEntry {
            id: "t".into(),
            theme: Theme { name: "T".into(), colors, ..Theme::default() },
            image: image.map(Into::into),
            builtin: false,
        }
    }

    #[test]
    fn the_app_theme_styles_everything_and_a_chat_only_its_picture() {
        let blue = Color::rgb(0x1c, 0x71, 0xd8);
        let teal = Color::rgb(0x26, 0xa2, 0x69);
        let colors = Colors { primary: Some(blue), secondary: Some(teal), ..Colors::default() };
        let app = app_css(&entry(colors, None), false);
        // Accent and surfaces for every window, pane and dialog.
        assert!(app.contains(":root {"), "{app}");
        assert!(app.contains("--accent-bg-color: rgb(28 113 216 / 1.000)"), "{app}");
        assert!(app.contains("--accent-fg-color: rgb(255 255 255 / 1.000)"), "{app}");
        for surface in [
            "window-bg-color",
            "view-bg-color",
            "sidebar-bg-color",
            "dialog-bg-color",
            "headerbar-bg-color",
            "headerbar-backdrop-color",
            "popover-bg-color",
            "card-bg-color",
            "active-toggle-bg-color",
        ] {
            assert!(app.contains(&format!("--{surface}: color-mix(in srgb, rgb(38 162 105 / 1.000)")), "{surface}: {app}");
        }
        // Also as libadwaita's named colours, which some widgets use.
        assert!(app.contains("@define-color card_bg_color color-mix(in srgb, rgb(38 162 105 / 1.000) 8%, #ffffff);"), "{app}");
        assert!(!app.contains("@define-color active_toggle"), "{app}");
        // Bubbles and the chat background, not limited to one chat.
        assert!(app.contains("\n.bubble.outgoing:not(.sticker) { background-color: color-mix(in srgb, rgb(28 113 216 / 1.000) 25%"), "{app}");
        assert!(app.contains("\n.chat-backdrop { background-color"), "{app}");
        assert!(!app.contains(".kit-chat"), "{app}");
        // The dark style tints the dark surfaces.
        assert!(app_css(&entry(Colors { secondary: Some(teal), ..Colors::default() }, None), true).contains("#222226"));
        assert_eq!(app_css(&entry(Colors::default(), None), false), "");

        // Set exactly: the text gets a readable colour of its own.
        let colors = Colors { incoming: Some(Color::rgb(0x20, 0x20, 0x20)), ..Colors::default() };
        let app = app_css(&entry(colors, Some("/tmp/my \"pic\".jpg")), false);
        assert!(app.contains("background-color: rgb(32 32 32 / 1.000); color: rgb(255 255 255 / 1.000);"), "{app}");
        assert!(app.contains("url(\"file:///tmp/my%20%22pic%22.jpg\")") || app.contains("url(\"file:///tmp/my%20pic.jpg\")"), "{app}");
        assert!(app.contains("var(--window-bg-color) 30%"), "{app}");

        // A chat: its picture, nothing else.
        let chat = chat_css(Path::new("/data/chat-backgrounds/a.jpg"), 0.3);
        assert!(chat.starts_with(".kit-chat .chat-backdrop { background-image:"), "{chat}");
        assert!(!chat.contains("color:") && !chat.contains("--accent") && !chat.contains("bubble"), "{chat}");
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
