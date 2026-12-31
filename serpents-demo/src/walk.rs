//! Tries the whole UI, from outside, as someone in front of it would: opens
//! every page, chat and window, writes, reacts, calls. What is not as expected,
//! and every warning from GTK, is a failure. See `tools/walk.sh`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use adw::prelude::*;
use serpents_gtk::{glib, gtk};
use gtk::{gdk, gio};

use crate::content::{GARDEN_NEWS, GARDEN_TOOLS, HIKING, STRANGER};

static FAILURES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What only shows with the optional features: commands in menus.
const OPTIONAL: [&str; 13] = [
    "app.new-group", "app.new-community", "app.join-group", "app.starred", "app.lists", "conv.favourite",
    "composer.sticker",
    "composer.contact", "composer.location", "composer.poll", "composer.event", "app.new-call-link", "app.follow-channel",
];

pub fn failed() -> bool {
    !FAILURES.lock().unwrap().is_empty()
}

fn fail(what: impl Into<String>) {
    let what = what.into();
    eprintln!("FAILED  {what}");
    FAILURES.lock().unwrap().push(what);
}

fn check(what: &str, ok: bool) {
    if ok { eprintln!("ok      {what}") } else { fail(what) }
}

pub enum Walk {
    /// With all optional features.
    All,
    /// Without any.
    Plain,
    /// From the linking on.
    Link,
    /// Only how a long chat scrolls.
    Fling,
    /// Only how the app ends during a call.
    End,
}

/// Begins once the window is there, and ends the app.
pub fn start(what: Walk) {
    glib::log_set_writer_func(|level, fields| {
        let field = |key: &str| fields.iter().find(|f| f.key() == key).and_then(|f| f.value_str()).unwrap_or_default();
        // The walk's bus has no service for notifications, and its screen no
        // steady beat.
        let expected = ["org.freedesktop.Notifications", "gdk_frame_timings"].iter().any(|t| field("MESSAGE").contains(t));
        if !expected && matches!(level, glib::LogLevel::Critical | glib::LogLevel::Warning | glib::LogLevel::Error) {
            fail(format!("{}: {}", field("GLIB_DOMAIN"), field("MESSAGE")));
        }
        glib::LogWriterOutput::Handled
    });
    glib::spawn_future_local(async move {
        match what {
            Walk::All => walk(true).await,
            Walk::Plain => walk(false).await,
            Walk::Link => linking().await,
            Walk::Fling => fling().await,
            Walk::End => end_in_a_call().await,
        }
        let failures = FAILURES.lock().unwrap().len();
        eprintln!("{failures} failed");
        // The last one closed its window.
        if !matches!(what, Walk::End) {
            command("quit", None);
        }
    });
}

async fn pause(millis: u64) {
    glib::timeout_future(Duration::from_millis(millis)).await;
}

fn window() -> adw::ApplicationWindow {
    let app = gio::Application::default().and_downcast::<gtk::Application>().expect("the app");
    app.windows().into_iter().find_map(|w| w.downcast().ok()).expect("a window")
}

/// Every visible widget of a kind below `root`.
fn all_of<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Widget>) -> Vec<T> {
    all_of_hidden(root).into_iter().filter(|w: &T| w.is_mapped()).collect()
}

/// Those that are not shown, too.
fn all_of_hidden<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Widget>) -> Vec<T> {
    fn collect<T: IsA<gtk::Widget>>(w: &gtk::Widget, found: &mut Vec<T>) {
        if let Some(t) = w.downcast_ref::<T>() {
            found.push(t.clone());
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            collect(&c, found);
            child = c.next_sibling();
        }
    }
    let mut found = Vec::new();
    collect(root.upcast_ref(), &mut found);
    found
}

fn label(root: &impl IsA<gtk::Widget>, text: &str) -> Option<gtk::Label> {
    all_of::<gtk::Label>(root).into_iter().find(|l| l.text().contains(text))
}

/// Waits until `text` is to be read below `root`, also in a field.
async fn shows(root: &impl IsA<gtk::Widget>, text: &str) -> bool {
    for _ in 0..60 {
        if label(root, text).is_some() || all_of::<gtk::Text>(root).iter().any(|t| t.text().contains(text)) {
            return true;
        }
        pause(100).await;
    }
    false
}

fn button(root: &impl IsA<gtk::Widget>, icon_or_label: &str) -> Option<gtk::Button> {
    all_of::<gtk::Button>(root).into_iter().find(|b| {
        b.icon_name().is_some_and(|i| i.contains(icon_or_label)) || b.label().is_some_and(|l| l.contains(icon_or_label))
    })
}

fn command(name: &str, target: Option<&str>) {
    let app = gio::Application::default().expect("the app");
    if app.has_action(name) { app.activate_action(name, target.map(|t| t.to_variant()).as_ref()) } else { fail(format!("no command {name}")) }
}

/// Runs a command of the menu that belongs to what `at` is part of.
fn menu_command(at: &impl IsA<gtk::Widget>, name: &str) {
    if at.activate_action(name, None).is_err() {
        fail(format!("no command {name} here"));
    }
}

/// The commands in a menu and those below it.
fn commands(menu: &gio::MenuModel) -> Vec<String> {
    let mut found = Vec::new();
    for i in 0..menu.n_items() {
        found.extend(menu.item_attribute_value(i, "action", None).and_then(|v| v.get::<String>()));
        for link in ["submenu", "section"] {
            found.extend(menu.item_link(i, link).iter().flat_map(commands));
        }
    }
    found
}

/// No window in front any more.
async fn close_dialogs() {
    for _ in 0..20 {
        let Some(d) = window().visible_dialog() else { return };
        d.force_close();
        pause(50).await;
    }
    fail("a dialog stays open");
}

/// Opens a dialog with `open` and looks for `text` in it.
async fn dialog(what: &str, text: &str, open: impl FnOnce()) {
    open();
    for _ in 0..40 {
        if window().visible_dialog().is_some() {
            break;
        }
        pause(50).await;
    }
    match window().visible_dialog() {
        Some(d) => check(what, shows(&d, text).await),
        None => fail(format!("{what}: does not open")),
    }
    picture(what).await;
    close_dialogs().await;
}

/// The pages of the settings.
/// Each theme in the light and the dark style. (What GTK says about a style file counts as a
/// failure, too.)
async fn themes() {
    // One that says everything there is to say, to be tried with the others.
    let folder = std::path::PathBuf::from(std::env::var_os("DEMO_DATA_DIR").expect("its folder")).join("themes");
    let full = "name = 'Everything'\ncolored_icons = true\ncontrast_links = true\n[colors]\nprimary = '#813d9c'\nsecondary = '#26a269'\nincoming = '#fdf6d880'\noutgoing_text = '#ffff00'\nchat_background = '#ddeedd'\n[dark]\noutgoing = '#1a3a5c'\n";
    check("a theme of one's own", std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join("everything.toml"), full)).is_ok());
    let lemon = "name = 'Lemon'\ncolored_icons = true\n[colors]\nprimary = '#f6d32d'\n";
    check("and a light one", std::fs::write(folder.join("lemon.toml"), lemon).is_ok());
    command("preferences", None);
    pause(700).await;
    let (w, settings) = (window(), window_dialog());
    let settings = &settings;
    all_of::<adw::ViewStack>(settings).into_iter().next().expect("the pages").set_visible_child_name("appearance");
    check("the page of themes", shows(settings, "Everything").await);
    let choice = |class: &str| all_of::<gtk::CheckButton>(settings).into_iter().find(|c| c.has_css_class(class)).expect("a style");
    let numbers = || -> Vec<gdk::RGBA> { all_of::<gtk::Label>(&w).iter().filter(|l| l.has_css_class("unread-badge")).map(|l| l.color()).collect() };
    let (black, white) = (gdk::RGBA::BLACK, gdk::RGBA::WHITE);
    for style in ["dark", "light"] {
        choice(style).set_active(true);
        for (name, text) in [("Vivid", white), ("Teal", white), ("Ocean", white), ("Grape", white), ("Sunset", white), ("Everything", white), ("Lemon", black), ("System colours", white)] {
            let row = all_of::<adw::ActionRow>(settings).into_iter().find(|r| r.title() == name);
            let Some(check_button) = row.and_then(|r| r.activatable_widget()).and_downcast::<gtk::CheckButton>() else {
                fail(format!("no theme {name}"));
                continue;
            };
            check_button.set_active(true);
            pause(150).await;
            let seen = numbers();
            let right = |c: &gdk::RGBA| *c == text;
            check(&format!("{name}, {style}: {seen:?}"), !seen.is_empty() && seen.iter().all(right));
        }
    }
    choice("system").set_active(true);
    close_dialogs().await;
}

async fn settings(all: bool) {
    let folder = std::path::PathBuf::from(std::env::var_os("DEMO_DATA_DIR").expect("its folder")).join("themes");
    command("preferences", None);
    pause(700).await;
    let settings = window_dialog();
    let stack = all_of::<adw::ViewStack>(&settings).into_iter().next().expect("the pages");
    let pages: Vec<String> = stack.pages().iter::<glib::Object>().flatten().filter_map(|p| p.downcast::<adw::ViewStackPage>().ok()?.name()).map(|n| n.to_string()).collect();
    check(&format!("pages {pages:?}"), pages.starts_with(&["general".into(), "privacy".into(), "appearance".into()]));
    // The tabs are at the bottom, with more pages and with fewer.
    let bar = all_of::<adw::ViewSwitcherBar>(&settings).into_iter().find(|b| b.reveals());
    check("the tabs are at the bottom", bar.and_then(|b| b.compute_bounds(&settings)).is_some_and(|b| b.y() > settings.height() as f32 / 2.0));
    if all {
        profile(&settings, &stack).await;
    }
    stack.set_visible_child_name("privacy");
    // One page for what the app sends and for what the account shows.
    let both = shows(&settings, "Send read receipts").await && shows(&settings, "Blocked contacts").await;
    check("one privacy page", both && label(&settings, "Last seen").is_some() == all);
    // What the app sends goes by the switches at once.
    let typing = all_of::<adw::SwitchRow>(&settings).into_iter().find(|r| r.title() == "Send typing indicators").expect("the switch");
    let told = || crate::backend::PRIVACY.lock().unwrap().as_ref().map(|p| p.send_typing);
    typing.set_active(false);
    let off = told();
    typing.set_active(true);
    check("the app is told at once", (off, told()) == (Some(false), Some(true)));
    picture("settings privacy").await;
    stack.set_visible_child_name("appearance");
    check("the themes", shows(&settings, "Vivid").await);
    let edit = all_of::<gtk::Button>(&settings).into_iter().find(|b| b.tooltip_text().is_some_and(|t| t == "Edit a copy")).expect("a theme to edit");
    edit.emit_clicked();
    pause(700).await;
    let editor = window_dialog();
    let links = all_of::<adw::SwitchRow>(&editor).into_iter().find(|r| r.title() == "High-contrast links").expect("the links");
    check("Vivid's links", links.is_active());
    button(&editor, "Save").expect("a button to save").emit_clicked();
    pause(500).await;
    let file = folder.join("vivid-copy.toml");
    check("the copy is a file", std::fs::read_to_string(file).is_ok_and(|t| t.contains("contrast_links = true")) && shows(&settings, "Vivid (copy)").await);
    close_dialogs().await;
}

/// Saves what the window shows in the folder `DEMO_PICTURES`, if it is set.
async fn picture(name: &str) {
    picture_of(&window(), name).await;
}

async fn picture_of(widget: &impl IsA<gtk::Widget>, name: &str) {
    let Some(dir) = std::env::var_os("DEMO_PICTURES").map(PathBuf::from) else { return };
    pause(400).await;
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let mut node = None;
    // Empty while the widget is about to be laid out.
    for _ in 0..20 {
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, widget.width().into(), widget.height().into());
        node = snapshot.to_node();
        if node.is_some() {
            break;
        }
        pause(50).await;
    }
    let (Some(node), Some(renderer)) = (node, widget.native().and_then(|n| n.renderer())) else { return fail("nothing to draw") };
    let _ = std::fs::create_dir_all(&dir);
    if let Err(e) = renderer.render_texture(node, None).save_to_png(dir.join(format!("{}.png", name.replace(' ', "-")))) {
        fail(format!("picture {name}: {e}"));
    }
}

async fn open(chat: &str, text: &str) {
    command("open-chat", Some(chat));
    check(&format!("open {chat}"), shows(&window(), text).await);
}

/// From the code to scan to the chats, and the card about the first sync.
async fn linking() {
    pause(100).await;
    let w = window();
    check("the code", shows(&w, "Nothing to scan").await);
    let turning = || all_of::<adw::Spinner>(&w).len();
    check("nothing scanned yet", turning() == 0);
    picture("code").await;
    check("scanned", shows(&w, "Linked. Setting up").await && turning() == 1);
    picture("scanned").await;
    check("the chats", shows(&w, "Hiking club").await);
    check("sync begins", shows(&w, "Syncing messages: 0 messages").await);
    let bar = || all_of::<gtk::ProgressBar>(&w).into_iter().next();
    check("sync goes on", shows(&w, "Syncing messages: 1260 messages").await && bar().is_some_and(|b| (b.fraction() - 0.6).abs() < 0.01));
    picture("sync").await;
    check("sync ends", shows(&w, "2345 messages").await);
    pause(2_600).await;
    check("the card goes", bar().is_none() && label(&w, "Syncing").is_none());
    crate::backend::tell(serpents_core::Event::MediaSync { files: 30, all: 120, done: false });
    check("the files come", shows(&w, "Downloading media: 30 of 120").await && bar().is_some_and(|b| (b.fraction() - 0.25).abs() < 0.01));
    picture("media sync").await;
    crate::backend::tell(serpents_core::Event::MediaSync { files: 120, all: 120, done: true });
    pause(2_800).await;
    check("and the card goes", bar().is_none());
    check("unread numbers, coloured theme", unread(&w));
    picture("vivid chat list").await;
    open("person:carla", "Wrong chat").await;
    write(&w, "Our links: https://example.org/tickets and more").await;
    let on_red_or_blue = |b: &gtk::Button| all_of::<gtk::Image>(b).first().map(|i| (i.color().red(), i.color().green(), i.color().blue()));
    // Not its preview in the chat list.
    let message = |text: &str| all_of::<gtk::Label>(&w).into_iter().find(|l| l.is_selectable() && l.text().contains(text));
    check("the send icon is white on blue", button(&w, "-send-").and_then(|b| on_red_or_blue(&b)) == Some((1.0, 1.0, 1.0)));
    check("messages of others are black", message("Wrong chat, sorry").is_some_and(|l| l.color() == gdk::RGBA::BLACK));
    check("as our own messages are", message("Our links").is_some_and(|l| l.color() == gdk::RGBA::WHITE));
    let microphone = button(&w, "audio-input-microphone").expect("the microphone");
    if std::env::var_os("SERPENTS_MICROPHONE").is_some() {
        microphone.emit_clicked();
        pause(1_500).await;
        check("the microphone is white on red", on_red_or_blue(&microphone) == Some((1.0, 1.0, 1.0)));
        picture("vivid recording").await;
        button(&w, "user-trash").expect("a button to discard it").emit_clicked();
        pause(700).await;
    }
    picture("vivid links").await;

    // Unlinked: the connection ends first, which is not worth a word.
    let lost = || label(&w, "lost. Reconnecting").is_some();
    crate::backend::tell(serpents_core::Event::Disconnected);
    pause(1_000).await;
    crate::backend::tell(serpents_core::Event::LoggedOut { reason: "a test".into() });
    pause(3_500).await;
    check("no word about the connection", !lost());
    // It is, if it stays away.
    crate::backend::tell(serpents_core::Event::Disconnected);
    pause(4_600).await;
    check("the connection is lost", lost());
}

/// In the narrowest window, and with messages of long words, the buttons in the
/// title bar are all there.
/// The times that share a corner with a text: how many stand beside the last line and
/// how many below it. Neither they nor blank space can be selected with the text.
fn times(w: &adw::ApplicationWindow) -> (usize, usize) {
    let (mut beside, mut below) = (0, 0);
    for both in all_of::<gtk::Widget>(w).into_iter().filter(|b| b.type_().name() == "KitTimedText") {
        let text = both.first_child().and_downcast::<gtk::Label>().expect("the text");
        let time = both.last_child().expect("the time");
        let words = text.text();
        if words.trim_end() != words || words.contains('\u{FFFC}') {
            fail(format!("blank space after {words:?}"));
        }
        if all_of::<gtk::Label>(&time).iter().any(|l| l.is_selectable()) {
            fail(format!("the time of {words:?} can be selected"));
        }
        let (Some(at), Some(all)) = (time.compute_bounds(&both), text.compute_bounds(&both)) else { continue };
        if both.width() == 0 {
            continue;
        }
        if at.y() >= all.y() + all.height() {
            below += 1;
            continue;
        }
        beside += 1;
        let layout = text.layout();
        let mut lines = layout.iter();
        while lines.next_line() {}
        let (_, line) = lines.line_extents();
        let end = text.layout_offsets().0 + (line.x() + line.width()) / gtk::pango::SCALE;
        if end as f32 > at.x() {
            fail(format!("the time covers the end of {words:?}"));
        }
    }
    (beside, below)
}

async fn narrow(w: &adw::ApplicationWindow) {
    open("person:hugo", "Happy birthday").await;
    let list = label(w, "Happy birthday").and_then(|l| l.ancestor(gtk::ScrolledWindow::static_type())).and_downcast::<gtk::ScrolledWindow>().expect("the messages");
    let size = (w.width(), w.height());
    // Both sides stay as they are: building their rows anew takes long.
    let panes = all_of::<gtk::Widget>(w).into_iter().find(|p| p.type_().name() == "KitPanes").expect("the two panes");
    let rows = || all_of_hidden::<gtk::Label>(&panes).into_iter().filter(|l| l.has_css_class("heading") || l.is_selectable()).collect::<Vec<_>>();
    pause(1_500).await;
    let before = rows();
    let typing = || gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is::<gtk::TextView>() && f.is_mapped());
    all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box").grab_focus();
    w.set_default_size(360, size.1);
    pause(700).await;
    check("narrow", w.width() <= 400);
    check("only the chat", label(w, "Hiking club").is_none());
    check("whoever types goes on typing", typing());
    let after = rows();
    let anew = before.iter().filter(|l| !after.contains(l)).map(|l| l.text().chars().take(25).collect::<String>()).collect::<Vec<_>>();
    if !anew.is_empty() {
        fail(format!("rows built anew: {anew:?}"));
    }
    check("the same rows", before.len() > 10);
    let adj = list.vadjustment();
    let mut placed = (0, 0);
    for step in 0..30 {
        adj.set_value(f64::from(step) * adj.page_size() * 0.7);
        pause(120).await;
        let (beside, below) = times(w);
        placed = (placed.0 + beside, placed.1 + below);
        for row in all_of::<gtk::Widget>(w).into_iter().filter(|b| b.has_css_class("message-row")) {
            let least = row.measure(gtk::Orientation::Horizontal, -1).0;
            if least > 340 {
                let words = all_of::<gtk::Label>(&row).iter().map(|l| l.text().chars().take(25).collect::<String>()).collect::<Vec<_>>();
                fail(format!("a message {least} px wide: {words:?}"));
            }
        }
        if step == 1 {
            picture("narrow").await;
        }
        if outside(w) > 0 {
            fail("buttons outside the window");
        }
    }
    check("times beside and below the text", placed.0 > 0 && placed.1 > 0);
    // The chat list, also with many lists of one's own.
    let filters = all_of_hidden::<adw::ToggleGroup>(&panes).into_iter().next().expect("the filters");
    let more: Vec<adw::Toggle> = (0..12).map(|n| adw::Toggle::builder().label(format!("A list {n}")).build()).collect();
    more.iter().for_each(|t| filters.add(t.clone()));
    button(w, "go-previous").expect("the way back").emit_clicked();
    pause(700).await;
    check("the chat list, too", outside(w) == 0 && label(w, "Hiking club").is_some() && button(w, "go-previous").is_none());
    check("the keyboard is there, too", gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is_mapped()));
    picture("narrow chat list").await;
    panes.set_property("show-content", true);
    pause(700).await;
    check("the chat again", label(w, "Hiking club").is_none() && button(w, "go-previous").is_some());
    let keys = panes.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::EventControllerKey>().ok()).expect("the keys");
    check("Escape is a way back, too", keys.emit_by_name::<bool>("key-pressed", &[&gtk::glib::translate::IntoGlib::into_glib(gdk::Key::Escape), &0u32, &gdk::ModifierType::empty()]));
    pause(700).await;
    check("back in the list", label(w, "Hiking club").is_some());
    more.iter().for_each(|t| filters.remove(t));
    for _ in 0..20 {
        w.set_default_size(size.0, size.1);
        pause(300).await;
        if w.width() > 700 {
            break;
        }
    }
    pause(300).await;
    check("wide again", w.width() > 700 && button(w, "go-previous").is_none() && label(w, "Hiking club").is_some());
}

/// How many of the title bars' buttons are not in the window.
fn outside(w: &adw::ApplicationWindow) -> usize {
    let bars = all_of::<adw::HeaderBar>(w);
    if bars.is_empty() {
        fail("no title bar");
    }
    bars.iter().flat_map(all_of::<gtk::Button>).filter(|b| b.compute_bounds(w).is_none_or(|r| r.x() < 0.0 || r.x() + r.width() > w.width() as f32)).count()
}

/// The open chat is deleted: the start page is shown, as at the beginning.
async fn delete_a_chat(w: &adw::ApplicationWindow) {
    open("person:ivy", "Sorry, it is sold.").await;
    let text = all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box");
    text.buffer().set_text("Not sent");
    menu_command(&menu_button(w, "conv.info").expect("the chat's menu"), "conv.delete");
    pause(500).await;
    button(&window().visible_dialog().expect("the question"), "Delete").expect("its button").emit_clicked();
    pause(700).await;
    check("the start page", label(w, "Select a chat to start messaging").is_some() && label(w, "Sorry, it is sold").is_none());
    let menu = all_of::<gtk::MenuButton>(w).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "view-more-symbolic"));
    check("nor its menu", menu.is_some_and(|m| !m.is_sensitive()));
    check("without the chat", label(w, "000009").is_none() && text.buffer().char_count() == 0);
    picture("chat deleted").await;
    // Another one stays open when one is deleted elsewhere, on the phone, say.
    open("person:david", "From the small window").await;
    crate::backend::tell(serpents_core::Event::ChatRemoved("person:nobody".into()));
    pause(400).await;
    check("the open chat stays", label(w, "David Lindqvist").is_some() && text.is_mapped());
}

/// Files dropped on a chat wait there for the next message.
async fn drop_files(w: &adw::ApplicationWindow) {
    open("person:farid", "Farid Haddad").await;
    pause(400).await;
    let targets = || {
        all_of::<gtk::Widget>(w)
            .into_iter()
            .flat_map(|x| x.observe_controllers().iter::<glib::Object>().flatten().collect::<Vec<_>>())
            .filter_map(|c| c.downcast::<gtk::DropTarget>().ok())
            .filter(|t| t.formats().is_some_and(|f| f.contains_type(gdk::FileList::static_type())))
            .collect::<Vec<_>>()
    };
    let target = targets().into_iter().find(|t| t.widget().is_some_and(|x| !x.is::<gtk::TextView>())).expect("a place to drop files");
    let enter = || target.emit_by_name::<gdk::DragAction>("enter", &[&9f64, &9f64]);
    check("files are welcome", enter() == gdk::DragAction::COPY && shows(w, "Drop files here to attach them").await);
    picture("drop").await;
    target.emit_by_name::<()>("leave", &[]);
    check("gone again", label(w, "Drop files here").is_none());

    let dir = std::env::temp_dir().join(format!("kit-walk-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let files: Vec<gio::File> = ["Route.txt", "Tickets for the ferry.pdf"].iter().map(|name| {
        let path = dir.join(name);
        std::fs::write(&path, "made up").expect("a file");
        gio::File::for_path(path)
    }).collect();
    let throw = |files: &[gio::File]| {
        let list = glib::BoxedValue(gdk::FileList::from_array(files).to_value());
        target.emit_by_name::<bool>("drop", &[&list, &9f64, &9f64])
    };
    // What waits, and what was sent.
    let waits = || all_of::<gtk::Box>(w).into_iter().filter(|b| b.has_css_class("tray-file")).collect::<Vec<_>>();
    let sent = |name: &str| all_of::<gtk::Widget>(w).iter().any(|b| b.has_css_class("message-row") && label(b, name).is_some());
    check("dropped", throw(&files));
    pause(400).await;
    check("both wait", waits().len() == 2 && label(w, "7 bytes").is_some() && !sent("Route.txt"));
    throw(&files[..1]);
    pause(300).await;
    check("not twice", waits().len() == 2);
    picture("tray").await;
    check("a folder", throw(&[gio::File::for_path(&dir)]) && shows(w, "Only files on this computer").await && waits().len() == 2);
    open("person:hugo", "Happy birthday").await;
    check("not in another chat", waits().is_empty());
    open("person:farid", "Farid Haddad").await;
    pause(300).await;
    check("still there", waits().len() == 2);
    let route = waits().into_iter().find(|b| label(b, "Route.txt").is_some()).expect("the first");
    button(&route, "window-close").expect("its button").emit_clicked();
    pause(300).await;
    check("one left out", waits().len() == 1);

    let text = all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box");
    text.buffer().set_text("For Saturday");
    button(w, "-send-").expect("its button").emit_clicked();
    pause(700).await;
    check("sent, with the text", sent("Tickets for the ferry.pdf") && sent("For Saturday") && !sent("Route.txt"));
    check("nothing waits any more", waits().is_empty() && text.buffer().char_count() == 0);
    // Pasted files wait, too; text is still pasted as text.
    let paste = |value: glib::Value| {
        w.clipboard().set_content(Some(&gdk::ContentProvider::for_value(&value))).expect("the clipboard");
        text.grab_focus();
        text.emit_paste_clipboard();
    };
    paste(gdk::FileList::from_array(&files).to_value());
    for _ in 0..30 {
        pause(100).await;
        if waits().len() == 2 {
            break;
        }
    }
    check("pasted files", waits().len() == 2 && text.buffer().char_count() == 0);
    while let Some(first) = waits().first() {
        button(first, "window-close").expect("its button").emit_clicked();
        pause(100).await;
    }
    pause(200).await;
    let red = gdk::MemoryTexture::new(2, 2, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_static(&[200, 0, 0, 200, 0, 0, 200, 0, 0, 200, 0, 0]), 6);
    let red = red.upcast::<gdk::Texture>().to_value();
    paste(red.clone());
    pause(700).await;
    check("a pasted picture", waits().len() == 1 && label(w, "Picture 20").is_some());
    picture("pasted").await;
    button(&waits()[0], "window-close").expect("its button").emit_clicked();
    // The text box's own menu, opened as a right click does.
    let clicks: Vec<gtk::GestureClick> = text.observe_controllers().iter::<glib::Object>().flatten().filter_map(|c| c.downcast().ok()).collect();
    let click = clicks.into_iter().find(|c| c.button() == 3 && c.propagation_phase() == gtk::PropagationPhase::Capture).expect("the right click");
    // (This screen forgets a clipboard soon that nobody asked for with a key.)
    glib::source::idle_add_local_full(glib::Priority::HIGH_IDLE, glib::clone!(
        #[strong] w,
        move || {
            w.clipboard().set_content(Some(&gdk::ContentProvider::for_value(&red))).expect("the clipboard");
            glib::ControlFlow::Break
        }
    ));
    click.emit_by_name::<()>("pressed", &[&1i32, &5f64, &5f64]);
    text.activate_action("menu.popup", None).expect("its menu");
    pause(500).await;
    let entry = all_of_hidden::<gtk::Label>(&text).into_iter().find(|l| l.text() == "Paste" || l.text() == "_Paste");
    check("its menu pastes pictures", entry.is_some_and(|e| e.is_mapped() && e.is_sensitive()));
    all_of::<gtk::Popover>(&text).iter().for_each(|p| p.popdown());
    pause(200).await;
    paste("only words".to_value());
    pause(400).await;
    let buffer = text.buffer();
    check("pasted text", waits().is_empty() && buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) == "only words");
    buffer.set_text("");
    paste(gdk::FileList::from_array(&[gio::File::for_uri("https://example.org/a.png")]).to_value());
    pause(400).await;
    check("a link is not a file", waits().is_empty());
    buffer.set_text("");
    // Also without a word.
    throw(&files[..1]);
    pause(300).await;
    button(w, "-send-").expect("its button").emit_clicked();
    pause(700).await;
    check("sent alone", sent("Route.txt") && waits().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
    pause(300).await;
}

/// The menu of the button beside a message: an icon with each entry, and nothing that has a
/// button there itself. Deleting asks for whom.
async fn message_menu(w: &adw::ApplicationWindow, all: bool) {
    let ours = by_the_door(w);
    let more = all_of_hidden::<gtk::MenuButton>(&line_of(&ours)).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "view-more-horizontal-symbolic")).expect("its menu's button");
    more.popup();
    pause(1_200).await;
    let menu = more.popover().expect("its menu");
    let entries: Vec<(String, bool)> = all_of::<gtk::Button>(&menu)
        .iter()
        .map(|b| (all_of::<gtk::Label>(b).first().map(|l| l.text().to_string()).unwrap_or_default(), all_of::<gtk::Image>(b).first().is_some_and(|i| i.icon_name().is_some())))
        .collect();
    let names: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    let expected: &[&str] = if all { &["Copy", "Forward", "Pin", "Star", "Info", "Delete"] } else { &["Copy", "Forward", "Info", "Delete"] };
    check(&format!("the message's menu: {names:?}"), names == expected && entries.iter().all(|e| e.1));
    picture_of(&menu, "message menu").await;
    more.popdown();
    pause(300).await;

    menu_command(&ours, "msg.delete");
    pause(1_000).await;
    let asks = window().visible_dialog().expect("the question");
    check("for whom to delete", ["Cancel", "Delete for me", "Delete for everyone"].iter().all(|t| button(&asks, t).is_some()));
    picture("delete a message").await;
    button(&asks, "Cancel").expect("a way out").emit_clicked();
    pause(700).await;
    check("still there", window().visible_dialog().is_none() && label(w, "by the door").is_some());
}

/// The menu above the search: an icon with each entry.
async fn main_menu(w: &adw::ApplicationWindow, all: bool) {
    let menu = all_of::<gtk::MenuButton>(w).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "open-menu-symbolic")).expect("the main menu");
    menu.popup();
    pause(700).await;
    picture_of(&menu.popover().expect("its menu"), "main menu").await;
    menu.popdown();
    pause(300).await;
    let there = entries(&menu);
    let names: Vec<&str> = there.iter().map(|e| e.label.as_str()).collect();
    let count = if all { 6 } else { 4 };
    check(&format!("the main menu: {names:?}"), there.len() == count && there.iter().all(|e| e.icon.is_some()));
}

/// The menu of a chat: an icon with each entry, and one for blocking, whichever applies.
async fn chat_menu(w: &adw::ApplicationWindow) {
    let menu = menu_button(w, "conv.pin").expect("the chat's menu");
    menu.popup();
    pause(700).await;
    picture_of(&menu.popover().expect("its menu"), "chat menu").await;
    menu.popdown();
    pause(300).await;
    let all = entries(&menu);
    // In a list of timers, only the chosen one has a mark.
    let without: Vec<&str> = all.iter().filter(|e| e.icon.is_none() && !e.command.starts_with("conv.timer")).map(|e| e.label.as_str()).collect();
    check(&format!("icons in the chat's menu, not with {without:?}"), without.is_empty() && all.len() > 8);
    check("nothing to clear a chat", !all.iter().any(|e| e.label.contains("Clear")));
    let blocking = || entries(&menu).into_iter().map(|e| e.label).filter(|l| l.contains("lock") && !l.contains("chat")).collect::<Vec<_>>();
    check(&format!("{:?}", blocking()), blocking() == ["Block"]);
    menu_command(&menu, "conv.block");
    pause(800).await;
    check(&format!("then {:?}", blocking()), blocking() == ["Unblock"]);
    menu_command(&menu, "conv.unblock");
    pause(800).await;
    check("and back", blocking() == ["Block"]);
}

/// The info window: what else is opened is a page of it, with a way back; a photo and a
/// picture of a person open in the same viewer, and it is there again afterwards.
async fn info_window(w: &adw::ApplicationWindow) {
    menu_command(&menu_button(w, "conv.info").expect("the chat's menu"), "conv.info");
    pause(1_000).await;
    let info = window_dialog();
    check("a larger window", info.width() >= 540);
    picture("contact info").await;
    let pages = all_of::<adw::NavigationView>(&info).into_iter().next().expect("its pages");
    button(&info, "See all").expect("the rest").emit_clicked();
    pause(1_000).await;
    let tabs = all_of::<adw::ViewStack>(&info).into_iter().next().expect("the tabs");
    let one = |w: &adw::ApplicationWindow| w.dialogs().n_items() == 1;
    check("another page, not another window", one(w) && pages.navigation_stack().n_items() == 2);
    picture("shared media").await;
    for (name, text) in [("audio", "Anna Berger"), ("links", "example.org"), ("files", "Packing list.txt")] {
        tabs.set_visible_child_name(name);
        check(&format!("shared {name}"), shows(&tabs, text).await || label(&tabs, "No ").is_some());
        picture(&format!("shared {name}")).await;
    }
    pages.pop();
    pause(700).await;
    check("back", pages.navigation_stack().n_items() == 1 && label(&info, "Anna Berger").is_some());

    // Someone who is not saved: their number, and smaller below it how they call themselves.
    close_dialogs().await;
    open("person:ivy", "Sorry, it is sold.").await;
    menu_command(&menu_button(w, "conv.info").expect("the chat's menu"), "conv.info");
    pause(1_000).await;
    let info = window_dialog();
    let (number, chosen) = (label(&info, "000009").expect("the number"), label(&info, "~Ivy"));
    let below = |a: &gtk::Label, b: &gtk::Label| a.compute_bounds(&info).zip(b.compute_bounds(&info)).is_some_and(|(a, b)| b.y() > a.y() && b.height() < a.height());
    check("the chosen name", chosen.is_some_and(|c| c.has_css_class("caption") && below(&number, &c)));
    picture("not saved").await;

    // Someone in a group.
    close_dialogs().await;
    open(HIKING, "River tour").await;
    menu_command(&menu_button(w, "conv.info").expect("the group's menu"), "conv.info");
    pause(1_200).await;
    let info = window_dialog();
    // Looking for one of them.
    let find = all_of::<gtk::ToggleButton>(&info).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "system-search-symbolic")).expect("the search");
    // Not the line in the header, "Group · 6 members".
    let title = all_of::<gtk::Label>(&info).into_iter().find(|l| l.text() == "6 members").expect("how many there are");
    let place = |x: &gtk::Widget| x.compute_bounds(&info).expect("a place");
    let (left, right) = (place(title.upcast_ref()), place(find.upcast_ref()));
    let level = (left.y() + left.height() / 2.0 - right.y() - right.height() / 2.0).abs();
    check(&format!("beside their number, at the right: {level:.0}"), level < 6.0 && right.x() > info.width() as f32 / 2.0);
    let there = |name: &str| all_of::<adw::ActionRow>(&info).iter().any(|r| r.title() == name);
    find.set_active(true);
    pause(300).await;
    let query = all_of::<gtk::SearchEntry>(&info).into_iter().next().expect("the field");
    query.set_text("emma");
    pause(500).await;
    check("one of them", there("Emma Novak") && !there("Anna Berger") && !there("Nobody found"));
    picture("search members").await;
    query.set_text("nobody at all");
    pause(500).await;
    check("none of them", !there("Emma Novak") && there("Nobody found"));
    find.set_active(false);
    pause(500).await;
    check("all of them", there("Emma Novak") && there("Anna Berger") && !there("Nobody found") && all_of::<gtk::SearchEntry>(&info).is_empty());
    let member = all_of::<adw::ActionRow>(&info).into_iter().find(|r| r.title() == "Anna Berger").expect("a member");
    let her_picture = all_of::<adw::Avatar>(&member).into_iter().next().expect("her picture");
    let click = her_picture.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureClick>().ok());
    match click {
        Some(c) => c.emit_by_name::<()>("released", &[&1i32, &5.0f64, &5.0f64]),
        None => member.emit_activate(),
    }
    pause(1_200).await;
    let pages = all_of::<adw::NavigationView>(&info).into_iter().next().expect("its pages");
    check("a member in the group's window", one(w) && pages.navigation_stack().n_items() == 2 && label(&info, "+49 15550 000001").is_some());
    picture("a member").await;

    // Her picture, over all of it.
    let large = all_of::<adw::Avatar>(&info).into_iter().find(|a| a.size() > 100).expect("her large picture");
    let click = large.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureClick>().ok()).expect("it can be clicked");
    click.emit_by_name::<()>("released", &[&1i32, &5.0f64, &5.0f64]);
    pause(1_200).await;
    picture("profile picture").await;
    match all_of::<gtk::Button>(w).into_iter().find(|b| b.widget_name() == "lightbox-close") {
        Some(close) => {
            check("over everything", window().visible_dialog().is_none() && button(w, "zoom-in").is_some());
            close.emit_clicked();
            pause(1_000).await;
            check("the window is back", one(w) && pages.navigation_stack().n_items() == 2 && label(&info, "+49 15550 000001").is_some());
        }
        // Without a picture there is nothing to show.
        None => fail("no viewer"),
    }
    picture("info again").await;
    close_dialogs().await;
    // Which of her messages are in view depends on the time of day.
    open("person:anna", "Anna Berger").await;
    pause(1_000).await;
}

/// A chat with a draft, on top if that is wanted.
async fn drafts_first(w: &adw::ApplicationWindow) {
    open("person:ben", "Ben Okafor").await;
    let text = all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box");
    text.buffer().set_text("Unfinished");
    open(HIKING, "Hiking club").await;
    pause(500).await;
    // Those in the list, from the top.
    let order = || {
        let mut rows: Vec<(f32, String)> = all_of::<gtk::Widget>(w)
            .into_iter()
            .filter(|r| r.has_css_class("chat-row"))
            .filter_map(|r| Some((r.compute_bounds(w)?.y(), all_of::<gtk::Label>(&r).into_iter().find(|l| l.has_css_class("heading"))?.text().into())))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|r| r.1).collect::<Vec<String>>()
    };
    let before = order();
    command("preferences", None);
    pause(700).await;
    let switch = all_of::<adw::SwitchRow>(&window_dialog()).into_iter().find(|r| r.title() == "Chats with drafts on top").expect("the switch");
    check("off at first", !switch.is_active());
    switch.set_active(true);
    pause(500).await;
    let during = order();
    let place = |rows: &[String]| rows.iter().position(|r| r == "Ben Okafor");
    check(&format!("the draft goes up: {:?}, then {during:?}", place(&before)), place(&during).is_some_and(|p| p == 1 || p == 2) && place(&before) != place(&during) && during[0] == "Hiking club");
    picture("drafts on top").await;
    switch.set_active(false);
    pause(500).await;
    check("and back", order() == before);
    close_dialogs().await;
}

/// What others see of the user: as it is with the service, and changed.
async fn profile(settings: &adw::Dialog, stack: &adw::ViewStack) {
    stack.set_visible_child_name("profile");
    pause(500).await;
    let focus = settings.root().and_then(|r| r.focus());
    check(&format!("no field has the focus: {:?}", focus.as_ref().map(|f| f.type_().name())), focus.is_some_and(|f| f.is::<adw::Avatar>()));
    let field = |title: &str| all_of::<adw::EntryRow>(settings).into_iter().find(|r| r.title() == title).expect("a field");
    let texts = [field("First name").text(), field("Last name").text(), field("About").text()];
    check(&format!("the profile: {texts:?}"), texts == ["Mara", "Lind", "Outside, probably"]);
    // While it is edited, it can be applied or left as it was.
    let last = field("Last name");
    let suffix = |icon: &str| button(&last, icon);
    check("nothing to apply", suffix("object-select").is_none() && suffix("window-close").is_none());
    last.set_text("Li");
    picture("editing the profile").await;
    suffix("window-close").expect("a way to cancel").emit_clicked();
    check("as before", last.text() == "Lind" && suffix("object-select").is_none());
    last.set_text("Lindqvist");
    suffix("object-select").expect("a way to apply").emit_clicked();
    pause(400).await;
    check("applied", last.text() == "Lindqvist" && suffix("object-select").is_none());
    // The username has two fields, which take only what can be in them.
    let row = all_of::<adw::PreferencesRow>(settings).into_iter().find(|r| r.title() == "Username").expect("the username");
    check("in the card, above the link", row.parent().is_some_and(|p| p.is::<gtk::ListBox>()) && row.index() == 0);
    let parts = all_of::<gtk::Entry>(&row);
    let (name, number) = (&parts[0], &parts[1]);
    let texts = || (name.text().to_string(), number.text().to_string());
    name.set_text("m a");
    let apply = button(&row, "object-select").expect("a way to apply");
    check("too short", texts().0 == "ma" && !apply.is_sensitive() && name.has_css_class("error") && label(&row, "The name needs").is_some());
    number.set_text("x7");
    name.set_text("mara");
    check("half a number", texts() == ("mara".into(), "7".into()) && !apply.is_sensitive() && number.has_css_class("error") && label(&row, "The number needs").is_some());
    picture("username wrong").await;
    name.set_text("mara_l.17");
    check("both at once", texts() == ("mara_l".into(), "17".into()) && apply.is_sensitive() && label(&row, "3 to 32").is_some());
    button(&row, "window-close").expect("a way to cancel").emit_clicked();
    check("nothing chosen", texts() == (String::new(), String::new()) && !apply.is_visible());
    name.set_text("mara");
    apply.emit_clicked();
    pause(600).await;
    check("a username", texts() == ("mara".into(), "42".into()) && !apply.is_visible() && shows(settings, "https://example.org/#mara").await);
    let code = all_of::<gtk::Widget>(settings).into_iter().find(|w| w.type_().name() == "KitQrCode");
    check("its code", code.is_some_and(|c| c.height() > 100));
    picture("profile").await;
    let scroller = row.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().expect("a scroller");
    scroller.vadjustment().set_value(10_000.0);
    pause(300).await;
    picture("username").await;
}

/// Pinned messages, in the bar above the others.
async fn pins(w: &adw::ApplicationWindow) {
    let bar = || all_of::<gtk::Box>(w).into_iter().find(|b| b.has_css_class("pin-bar"));
    check("nothing is pinned", bar().is_none());
    menu_command(&by_the_door(w), "msg.pin-day");
    check("a pinned message", shows(w, "Pinned message").await && bar().is_some_and(|b| label(&b, "You: ").is_some() && label(&b, "by the door").is_some()));
    picture("pinned message").await;
    menu_command(&message(w, "Another line"), "msg.pin-week");
    pause(600).await;
    let shown = |text: &str| bar().is_some_and(|b| label(&b, text).is_some());
    check("the last one first", shown("Pinned message 1 of 2") && shown("Another line"));
    let go = || all_of::<gtk::Button>(&bar().expect("the bar")).into_iter().find(|b| !b.has_css_class("circular")).expect("the one to go there").emit_clicked();
    go();
    pause(600).await;
    check("then the next", shown("Pinned message 2 of 2") && shown("by the door"));
    for left in [true, false] {
        button(&bar().expect("the bar"), "window-close").expect("a button to unpin").emit_clicked();
        pause(700).await;
        check("unpinned", bar().is_some() == left);
    }
}

/// A selection goes with a click elsewhere, but not with one on it.
async fn selections(w: &adw::ApplicationWindow) {
    let click = w.observe_controllers().iter::<glib::Object>().flatten().filter_map(|c| c.downcast::<gtk::GestureClick>().ok()).find(|c| c.name().is_some_and(|n| n == "let-go")).expect("what sees the clicks");
    let press = |on: &gtk::Widget| {
        let b = on.compute_bounds(w).expect("its place");
        click.emit_by_name::<()>("pressed", &[&1i32, &f64::from(b.x() + b.width() / 2.0), &f64::from(b.y() + b.height() / 2.0)]);
    };
    let header: gtk::Widget = all_of::<adw::HeaderBar>(w).into_iter().max_by_key(|h| h.width()).expect("a title bar").upcast();
    let emoji: gtk::Widget = all_of::<gtk::MenuButton>(w).into_iter().find(|b| b.icon_name().is_some_and(|i| i.contains("face-smile"))).expect("the emojis").upcast();
    let text = all_of::<gtk::Label>(w).into_iter().rfind(|l| l.is_selectable() && l.text().len() > 3).expect("a message");
    for elsewhere in [&header, &emoji] {
        press(text.upcast_ref());
        text.select_region(0, 3);
        press(text.upcast_ref());
        check("selected text stays when clicked", text.selection_bounds().is_some());
        text.grab_focus();
        text.select_region(0, 3);
        press(elsewhere);
        check("and goes with a click elsewhere", text.selection_bounds().is_none());
        check("without a caret left there", !text.has_focus() && !text.is_focus());
    }
    let field = all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box");
    let written = field.buffer();
    field.grab_focus();
    written.set_text("Something");
    written.select_range(&written.start_iter(), &written.end_iter());
    press(&emoji);
    check("an emoji can take its place", written.has_selection());
    press(&header);
    check("what one writes is no longer selected, either", !written.has_selection() && written.char_count() == 9);
    written.set_text("");
}

/// The menus on screen can be opened, and what they offer can be chosen.
async fn menus_work(w: &adw::ApplicationWindow) {
    let mut seen = 0;
    for button in all_of::<gtk::MenuButton>(w).into_iter().filter(|b| b.menu_model().is_some() || b.icon_name().is_some_and(|i| i == "view-more-symbolic" || i == "open-menu-symbolic")) {
        let icon = button.icon_name().unwrap_or_default();
        button.popup();
        pause(400).await;
        let Some(popover) = button.popover() else { continue };
        let entries: Vec<(String, bool)> = all_of::<gtk::Label>(&popover).iter().map(|l| (l.text().to_string(), l.is_sensitive())).collect();
        let off: Vec<&String> = entries.iter().filter(|e| !e.1).map(|e| &e.0).collect();
        check(&format!("menu {icon}: {} entries", entries.len()), !entries.is_empty() && off.is_empty());
        if !off.is_empty() {
            eprintln!("        cannot be chosen: {off:?}");
        }
        if icon.contains("mail-attachment") {
            seen += 1;
            picture_of(&popover, "attach menu").await;
        }
        button.popdown();
        pause(200).await;
    }
    check("files can be added", seen == 1);
}

/// One that only the phone has: a click gets it, but only the next one enlarges it.
async fn old_photo(w: &adw::ApplicationWindow) {
    let list = label(w, "by the door").and_then(|l| l.ancestor(gtk::ScrolledWindow::static_type())).and_downcast::<gtk::ScrolledWindow>().expect("the messages");
    // Again and again: until the chat has settled, it goes back to its end.
    let mut frame = None;
    for _ in 0..12 {
        list.vadjustment().set_value(0.0);
        pause(400).await;
        frame = label(w, "One the phone has").and_then(|l| {
            std::iter::successors(l.parent(), |p| p.parent()).find_map(|p| all_of::<gtk::Overlay>(&p).into_iter().find(|o| o.has_css_class("image-message")))
        });
        if frame.is_some() {
            break;
        }
    }
    let frame = frame.expect("the photo");
    let photo = all_of::<gtk::Picture>(&frame).into_iter().next().expect("its picture");
    let waits = || all_of::<gtk::Stack>(&frame).iter().any(|s| s.visible_child_name().as_deref() == Some("button"));
    let click = || {
        let clicks = photo.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureClick>().ok()).expect("a click");
        clicks.emit_by_name::<()>("released", &[&1i32, &5f64, &5f64]);
    };
    let enlarged = || all_of::<gtk::Widget>(w).iter().any(|p| p.has_css_class("lightbox"));
    check("an old photo", waits() && photo.has_css_class("blurred"));
    click();
    pause(1_200).await;
    check("it is here", !waits() && !photo.has_css_class("blurred"));
    check("and not enlarged", !enlarged());
    click();
    pause(700).await;
    check("enlarged when clicked", enlarged());
    all_of::<gtk::Button>(w).into_iter().find(|b| b.widget_name() == "lightbox-close").expect("the way back").emit_clicked();
    pause(400).await;
    check("and back in the chat", !enlarged());
    let end = list.vadjustment();
    end.set_value(end.upper() - end.page_size());
    check("down again", shows(w, "by the door").await);
}

/// Whether the open chat is the one with this name.
fn header_shows(w: &adw::ApplicationWindow, name: &str) -> bool {
    all_of::<adw::HeaderBar>(w).iter().any(|h| label(h, name).is_some())
}

/// Ctrl+K, with the keys only.
async fn go_to(w: &adw::ApplicationWindow, keys: &crate::fling::Touchpad) {
    const CTRL: u32 = 0xffe3;
    const DOWN: u32 = 0xff54;
    const UP: u32 = 0xff52;
    const RETURN: u32 = 0xff0d;
    const ESCAPE: u32 = 0xff1b;
    let open_dialog = || w.visible_dialog().filter(|d| d.widget_name() == "go-to");
    keys.key_with(CTRL, u32::from('k')).await;
    pause(700).await;
    let dialog = open_dialog().expect("the dialog");
    let list = all_of::<gtk::ListView>(&dialog).into_iter().next().expect("its list");
    let selection = list.model().and_downcast::<gtk::SingleSelection>().expect("one selected");
    check(&format!("Ctrl+K: {} chats", selection.n_items()), selection.n_items() > 5 && selection.selected() == 0);
    picture("go to").await;
    // The middle of the window.
    let b = all_of::<gtk::SearchEntry>(&dialog)[0].compute_bounds(w).expect("a place");
    check("in the middle", (b.x() + b.width() / 2.0 - w.width() as f32 / 2.0).abs() < 4.0);
    for key in [DOWN, DOWN, UP] {
        keys.key(key).await;
    }
    check("up and down", selection.selected() == 1);
    for letter in "anna".chars() {
        keys.key(u32::from(letter)).await;
    }
    pause(900).await;
    let named = all_of::<gtk::Label>(&list).iter().any(|l| l.text() == "Anna Berger");
    check("typed", all_of::<gtk::SearchEntry>(&dialog)[0].text() == "anna" && selection.selected() == 0 && named);
    picture("go to anna").await;
    keys.key(RETURN).await;
    pause(900).await;
    check("Return goes there", open_dialog().is_none() && header_shows(w, "Anna Berger"));
    let writes = gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is::<gtk::TextView>());
    check("and one can write", writes);
    // A message in another chat.
    keys.key_with(CTRL, u32::from('k')).await;
    pause(400).await;
    let field = all_of::<gtk::SearchEntry>(&open_dialog().expect("again"))[0].clone();
    field.set_text("rucksack");
    pause(900).await;
    keys.key(RETURN).await;
    pause(900).await;
    let found = all_of::<gtk::Widget>(w).into_iter().filter(|r| r.has_css_class("found")).any(|r| label(&r, "ucksack").is_some());
    check("to a message", open_dialog().is_none() && found);
    for close in [ESCAPE, 0] {
        keys.key_with(CTRL, u32::from('k')).await;
        pause(500).await;
        check("open again", open_dialog().is_some());
        if close == 0 { keys.key_with(CTRL, u32::from('k')).await } else { keys.key(close).await }
        pause(500).await;
        check("closed", open_dialog().is_none());
    }
}

/// What GNOME's and KDE's searches ask, over D-Bus.
async fn desktop_search(w: &adw::ApplicationWindow) {
    let app = gio::Application::default().expect("the app");
    let Some(bus) = app.dbus_connection() else { return fail("no D-Bus".to_string()) };
    let me = bus.unique_name();
    let base = format!("/{}/SearchProvider", app.application_id().unwrap_or_default().replace('.', "/").replace('-', "_"));
    let ask = async |path: &str, interface: &str, method: &str, values: Option<glib::Variant>| {
        match bus.call_future(me.as_deref(), path, interface, method, values.as_ref(), None, gio::DBusCallFlags::NONE, 5_000).await {
            Ok(v) => Some(v),
            Err(e) => {
                fail(format!("{method}: {e}"));
                None
            }
        }
    };
    let gnome = async |method: &str, values: glib::Variant| ask(&base, "org.gnome.Shell.SearchProvider2", method, Some(values)).await;
    let ids = |v: Option<glib::Variant>| v.map(|v| v.child_value(0).get::<Vec<String>>().unwrap_or_default()).unwrap_or_default();
    let first = ids(gnome("GetInitialResultSet", (vec!["ber"],).to_variant()).await);
    let next = ids(gnome("GetSubsearchResultSet", (first.clone(), vec!["berger", "ann"]).to_variant()).await);
    check(&format!("GNOME finds {first:?}, then {next:?}"), first.contains(&"person:anna".into()) && next == ["person:anna"]);
    let by_own_name = ids(gnome("GetInitialResultSet", (vec!["ivy"],).to_variant()).await);
    check("by the name they chose", by_own_name == ["person:ivy"]);
    let metas = gnome("GetResultMetas", (vec!["person:anna"],).to_variant()).await.expect("metas");
    let meta = glib::VariantDict::new(Some(&metas.child_value(0).child_value(0)));
    check("with name and picture", meta.lookup::<String>("name").ok().flatten().as_deref() == Some("Anna Berger") && meta.contains("icon") && meta.contains("description"));
    gnome("ActivateResult", ("person:anna", vec!["ann"], 0u32).to_variant()).await;
    pause(700).await;
    check("GNOME opens the chat", header_shows(w, "Anna Berger"));
    let kde = "org.kde.krunner1";
    let matches = ask("/runner", kde, "Match", Some(("carla ros",).to_variant())).await.expect("matches").child_value(0);
    check("KDE finds one", matches.n_children() == 1 && matches.child_value(0).child_value(1).get::<String>().as_deref() == Some("Carla Rossi"));
    ask("/runner", kde, "Actions", None).await;
    ask("/runner", kde, "Run", Some(("person:carla", "").to_variant())).await;
    pause(700).await;
    check("KDE opens the chat", header_shows(w, "Carla Rossi"));
    gnome("LaunchSearch", (vec!["ben"], 0u32).to_variant()).await;
    pause(700).await;
    let search = w.visible_dialog().filter(|d| d.widget_name() == "go-to");
    check("more in the app", search.is_some_and(|d| all_of::<gtk::SearchEntry>(&d)[0].text() == "ben"));
    close_dialogs().await;
}

/// Answering from a notification, and going on without the window.
async fn reply_and_background(w: &adw::ApplicationWindow) {
    let small = || gtk::Window::list_toplevels().into_iter().filter_map(|t| t.downcast::<adw::Window>().ok()).find(|t| t.is_visible());
    // The number at a chat in the list.
    let badge = |name: &str| {
        // The list can be beside the window.
        let named = |r: &gtk::Widget| all_of_hidden::<gtk::Label>(r).iter().any(|l| l.text() == name);
        let row = all_of_hidden::<gtk::Widget>(w).into_iter().find(|r| r.has_css_class("chat-row") && named(r))?;
        let number = all_of_hidden::<gtk::Label>(&row).into_iter().find(|l| l.has_css_class("unread-badge"))?;
        number.text().parse::<u32>().ok()
    };
    open("person:anna", "Anna Berger").await;
    check("nothing new from him", badge("David Lindqvist").is_none());
    command("reply", Some("person:david"));
    pause(700).await;
    let window = small().expect("the small window");
    check("reply window", shows(&window, "The tent is dry again.").await && label(&window, "David Lindqvist").is_some());
    picture_of(&window, "reply").await;
    let field = all_of::<gtk::TextView>(&window).into_iter().next().expect("its text box");
    field.buffer().set_text("From the small window");
    button(&window, "-send-").expect("its button").emit_clicked();
    pause(700).await;
    check("it closes", small().is_none());
    // He answers. Once more from there: that is not looked at the chat.
    pause(2_300).await;
    check("his answer is new", badge("David Lindqvist") == Some(1));
    command("reply", Some("person:david"));
    pause(700).await;
    let window = small().expect("the small window");
    all_of::<gtk::TextView>(&window).into_iter().next().expect("its text box").buffer().set_text("And again");
    button(&window, "-send-").expect("its button").emit_clicked();
    pause(700).await;
    check("the chat stays unread", badge("David Lindqvist") == Some(1));
    // The same for a chat that is opened while another window has the focus.
    command("reply", Some("person:david"));
    pause(900).await;
    if !w.is_active() {
        open("person:david", "From the small window").await;
        pause(500).await;
        check("unread behind another window", badge("David Lindqvist").is_some());
        small().expect("the small window").close();
        pause(800).await;
        check("read in front", !w.is_active() || badge("David Lindqvist").is_none());
    } else {
        small().expect("the small window").close();
        pause(300).await;
    }
    open("person:david", "And again").await;
    pause(500).await;
    check("looked at, it is read", !w.is_active() || badge("David Lindqvist").is_none());

    // A stranger's request opens the app instead.
    if label(w, "~Jo").is_some() {
        command("reply", Some(STRANGER));
        pause(500).await;
        check("no reply to strangers", small().is_none() && shows(w, "wants to write").await);
    }

    command("preferences", None);
    pause(700).await;
    let settings = window_dialog();
    let row = |title: &str| all_of::<adw::SwitchRow>(&settings).into_iter().find(|r| r.title() == title);
    check("the settings", shows(&settings, "Keep running when the window is closed").await);
    let switch = row("Keep running when the window is closed").expect("the switch");
    switch.set_active(true);
    close_dialogs().await;
    // An answer comes into the open chat while the window is not in front.
    open("person:david", "And again").await;
    pause(2_500).await;
    let before = badge("David Lindqvist");
    write(w, "Are you there?").await;
    w.close();
    pause(300).await;
    check("the window is gone", !w.is_visible() && !w.is_active());
    pause(2_300).await;
    command("reply", Some("person:david"));
    pause(700).await;
    let there = badge("David Lindqvist");
    check(&format!("unread while nobody looks: {before:?}, then {there:?}"), there.is_some());
    if let Some(small) = small() {
        small.close();
    }
    command("show-window", None);
    pause(900).await;
    check("and back", w.is_visible() && label(w, "Hiking club").is_some());
    check(&format!("read once it is in front: {}", w.is_active()), !w.is_active() || badge("David Lindqvist").is_none());
}

/// The bubble in which a message is edited.
async fn edit(w: &adw::ApplicationWindow, old: &str, new: &str) {
    let message = label(w, old).expect("our message");
    menu_command(&message, "msg.edit");
    pause(1_200).await;
    let layer = || all_of::<gtk::Widget>(w).into_iter().find(|b| b.type_().name() == "KitEditBubble");
    let bubble = layer().expect("the bubble to edit in");
    let card = bubble.first_child().expect("its card");
    let (at, of) = (card.compute_bounds(w).expect("the card"), message.compute_bounds(w).expect("the message"));
    let apart = at.y() > of.y() + of.height() || at.y() + at.height() < of.y();
    check("the bubble is beside the message", apart && at.x() >= 0.0 && at.x() + at.width() <= w.width() as f32);
    let text = all_of::<gtk::TextView>(&bubble).into_iter().next().expect("its text box");
    check("it has the text", text.buffer().property::<String>("text") == old);
    picture("edit").await;
    text.buffer().set_text(new);
    button(&bubble, "object-select").expect("a button to save").emit_clicked();
    pause(600).await;
    check("the bubble is gone", layer().is_none());
}

/// Whether the unread numbers are there, and white.
fn unread(w: &adw::ApplicationWindow) -> bool {
    let numbers: Vec<gtk::Label> = all_of::<gtk::Label>(w).into_iter().filter(|l| l.has_css_class("unread-badge")).collect();
    !numbers.is_empty() && numbers.iter().all(|l| l.color().red() + l.color().green() + l.color().blue() == 3.0)
}

/// The floating call: its size, and the pictures in it (made up, see `tools/walk.sh`).
async fn call_window(w: &adw::ApplicationWindow) {
    let of_type = |name: &'static str| all_of::<gtk::Widget>(w).into_iter().find(move |p| p.type_().name() == name);
    let panel = of_type("KitCallFrame").expect("the call");
    let size = || (panel.width(), panel.height());
    let voice = size();
    check("a small window without pictures", voice.0 < 330 && voice.1 < 400);
    let right = panel.compute_bounds(w).map_or(0.0, |b| b.x() + b.width());
    check("at the right", right > w.width() as f32 - 40.0);
    // Larger and smaller by its corner, in both directions.
    let layer = panel.parent().expect("what it is on");
    let drag = layer.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureDrag>().ok()).expect("what moves it");
    let resize = async |dx: f64, dy: f64| {
        let b = panel.compute_bounds(w).expect("the panel");
        drag.emit_by_name::<()>("drag-begin", &[&f64::from(b.x() + b.width() - 9.0), &f64::from(b.y() + b.height() - 9.0)]);
        drag.emit_by_name::<()>("drag-update", &[&dx, &dy]);
        drag.emit_by_name::<()>("drag-end", &[&dx, &dy]);
        pause(1_100).await;
    };
    let b = panel.compute_bounds(w).expect("the panel");
    drag.emit_by_name::<()>("drag-begin", &[&f64::from(b.x() + 60.0), &f64::from(b.y() + 20.0)]);
    drag.emit_by_name::<()>("drag-update", &[&-200.0f64, &0.0f64]);
    drag.emit_by_name::<()>("drag-end", &[&-200.0f64, &0.0f64]);
    pause(1_100).await;
    resize(80.0, 90.0).await;
    check(&format!("larger without pictures: {:?} from {voice:?}", size()), size() == (voice.0 + 80, voice.1 + 90));
    picture("call larger").await;
    resize(-80.0, -90.0).await;
    check(&format!("and smaller: {:?}", size()), size() == voice);
    let mute = button(w, "audio-input-microphone").filter(|b| b.is_ancestor(&panel)).or_else(|| all_of::<gtk::Button>(&panel).into_iter().find(|b| b.has_css_class("call-mute"))).expect("the mute button");
    let color = || all_of::<gtk::Image>(&mute).first().map(|i| i.color()).expect("its icon");
    let before = color();
    mute.emit_clicked();
    pause(1_200).await;
    check("muted is seen", color() != before && mute.icon_name().is_some_and(|i| i.contains("disabled")));
    picture("call muted").await;
    mute.emit_clicked();
    let stop = button(w, "call-stop").expect("the button to hang up");
    check("white on red", all_of::<gtk::Image>(&stop).first().is_some_and(|i| i.color().red() + i.color().green() + i.color().blue() == 3.0));
    if std::env::var_os("SERPENTS_CAMERA").is_none() {
        return;
    }
    let camera = all_of::<gtk::ToggleButton>(&panel).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "camera-video-symbolic")).expect("the camera button");
    camera.emit_clicked();
    pause(3_000).await;
    let with_pictures = size();
    check("larger with pictures", with_pictures.0 > voice.0 && with_pictures.1 > voice.1);
    let stage = of_type("KitCallStage").expect("the pictures");
    let tiles = || {
        let mut all: Vec<gtk::Widget> = stage.observe_children().iter::<glib::Object>().flatten().filter_map(|c| c.downcast().ok()).collect();
        all.retain(|t: &gtk::Widget| t.is_visible());
        all.sort_by_key(|t| -t.width() * t.height());
        all
    };
    let shown = tiles();
    check("two pictures", shown.len() == 2);
    let (large, small) = (&shown[0], &shown[1]);
    let at = |t: &gtk::Widget| t.compute_bounds(&stage).expect("on the stage");
    let (l, s) = (at(large), at(small));
    let middle = s.x() + s.width() / 2.0;
    check("the small one is below, in the middle", s.y() >= l.y() + l.height() && (middle - stage.width() as f32 / 2.0).abs() < 2.0);
    picture("call video").await;
    // Moved to every corner: as large as before.
    let drag = w.content().and_then(|c| {
        all_of::<gtk::Overlay>(&c).into_iter().find(|o| panel.parent().as_ref() == Some(o.upcast_ref())).and_then(|o| o.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureDrag>().ok()))
    }).expect("what moves it");
    let head = panel.compute_bounds(w).expect("the panel");
    drag.emit_by_name::<()>("drag-begin", &[&f64::from(head.x() + 60.0), &f64::from(head.y() + 20.0)]);
    // A closed hand while it is held, an open one before and after.
    let hand = || all_of::<gtk::Box>(&panel).into_iter().find(|b| b.has_css_class("call-panel-header")).and_then(|b| b.cursor()?.name()).unwrap_or_default();
    check("a closed hand", hand() == "grabbing");
    for (dx, dy) in [(-300.0, 0.0), (400.0, 0.0), (400.0, 500.0), (-900.0, 500.0), (-200.0, 40.0)] {
        drag.emit_by_name::<()>("drag-update", &[&dx, &dy]);
        pause(1_100).await;
        check(&format!("as large as before, moved by {dx}, {dy}"), size() == with_pictures);
    }
    drag.emit_by_name::<()>("drag-end", &[&-200.0f64, &40.0f64]);
    check("it moved", panel.compute_bounds(w).is_some_and(|b| b.x() != head.x()));
    check("an open hand", hand() == "grab");
    // Dragged far beyond every edge, it covers no bar.
    let place = || panel.compute_bounds(w).expect("the panel");
    let edge = |bar: gtk::Widget| bar.compute_bounds(w).map(|b| (b.y(), b.y() + b.height())).expect("a bar");
    let bars = |top: bool| all_of::<gtk::Widget>(w).into_iter().filter(move |b| b.type_().name() == if top { "AdwHeaderBar" } else { "AdwViewSwitcherBar" });
    let under = bars(true).map(|b| edge(b).1).fold(0.0, f32::max);
    let over = bars(false).map(|b| edge(b).0).fold(w.height() as f32, f32::min);
    let move_to = async |dx: f64, dy: f64| {
        let from = place();
        drag.emit_by_name::<()>("drag-begin", &[&f64::from(from.x() + 60.0), &f64::from(from.y() + 20.0)]);
        drag.emit_by_name::<()>("drag-update", &[&dx, &dy]);
        drag.emit_by_name::<()>("drag-end", &[&dx, &dy]);
        pause(1_100).await;
    };
    move_to(3_000.0, -3_000.0).await;
    check(&format!("below the bar at the top: {} from {under}", place().y()), place().y() >= under && under > 30.0);
    // At the right it stays, whatever the window's size.
    let right = |w: &adw::ApplicationWindow| w.width() as f32 - place().x() - place().width();
    let (gap, before) = (right(w), (w.width(), w.height()));
    for (width, height) in [(1_250, 850), (900, 700), before] {
        w.set_default_size(width, height);
        pause(1_500).await;
        check(&format!("still at the right with a width of {}: {}", w.width(), right(w)), w.width() == width && (right(w) - gap).abs() < 1.5 && gap < 40.0);
    }
    move_to(0.0, 3_000.0).await;
    check(&format!("above the bar at the bottom: {} to {over}", place().y() + place().height()), place().y() + place().height() <= over);
    // From two sides to one and back it stays at that height, at every moment: the panes
    // change, and are hidden for a moment, but the bars are where they were.
    for width in [660, before.0] {
        let mut seen: Vec<i32> = Vec::new();
        w.set_default_size(width, before.1);
        for _ in 0..90 {
            if let Some(b) = panel.compute_bounds(w) {
                seen.push((b.y() + b.height()).round() as i32);
            }
            pause(20).await;
        }
        seen.dedup();
        check(&format!("no jump on the way to a width of {width}: {seen:?}"), seen.len() == 1 && w.width() == width);
    }
    move_to(-150.0, -3_000.0).await;
    // Smaller by its corner.
    let corner = panel.compute_bounds(w).expect("the panel");
    drag.emit_by_name::<()>("drag-begin", &[&f64::from(corner.x() + corner.width() - 9.0), &f64::from(corner.y() + corner.height() - 9.0)]);
    drag.emit_by_name::<()>("drag-update", &[&-2_000.0f64, &-60.0f64]);
    drag.emit_by_name::<()>("drag-end", &[&-2_000.0f64, &-60.0f64]);
    pause(1_200).await;
    let narrow = size();
    check(&format!("narrow: {narrow:?}"), narrow.0 < 300 && narrow.1 < with_pictures.1);
    picture("call narrow").await;
    // A click on the small one.
    let click = small.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureClick>().ok()).expect("a click");
    click.emit_by_name::<()>("released", &[&1i32, &5f64, &5f64]);
    pause(1_200).await;
    check("the clicked one is large", tiles()[0] == *small && size() == narrow);
    picture("call swapped").await;
    // The camera off and on again: each time as large as it was so. (The other person's
    // is off, too, or there would still be a picture.)
    crate::backend::peer_camera(false);
    camera.emit_clicked();
    pause(1_500).await;
    check("as small as before", size() == voice);
    camera.emit_clicked();
    pause(2_500).await;
    check("and as large", size() == narrow);
    if std::env::var_os("SERPENTS_SCREEN").is_some() {
        sharing(w, &panel, &camera).await;
    }
    if camera.is_active() {
        camera.emit_clicked();
    }
    pause(600).await;
}

/// The screen in place of the camera, until one of the two sides ends it. The made-up
/// screen ends by itself after some seconds, as when the desktop stops it.
async fn sharing(w: &adw::ApplicationWindow, panel: &gtk::Widget, camera: &gtk::ToggleButton) {
    let screen = all_of::<gtk::ToggleButton>(panel).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "video-display-symbolic")).expect("the screen button");
    // What is on: the screen, the camera.
    let becomes = async |on: (bool, bool)| {
        for _ in 0..100 {
            if (screen.is_active(), camera.is_active()) == on && screen.is_sensitive() && camera.is_sensitive() {
                return true;
            }
            pause(100).await;
        }
        false
    };
    let share = async || {
        screen.emit_clicked();
        becomes((true, false)).await
    };
    check("the camera is on", becomes((false, true)).await);
    check("the screen instead of the camera", share().await);
    pause(1_000).await;
    picture("shared screen").await;
    screen.emit_clicked();
    check("the camera again", becomes((false, true)).await && label(w, "Screen sharing has ended").is_none());
    check("shared once more", share().await);
    check("ended from outside", becomes((false, true)).await && shows(w, "Screen sharing has ended").await);
    check("and once more", share().await);
    camera.emit_clicked();
    check("the camera instead of the screen", becomes((false, true)).await);
    // Without the camera there is nothing to go back to.
    camera.emit_clicked();
    check("nothing on", becomes((false, false)).await);
    check("only the screen", share().await);
    check("ended from outside, too", becomes((false, false)).await);
    check("shared as the call ends", share().await);
}

/// A voice message, of a sound made up for it (see `tools/walk.sh`).
async fn record(w: &adw::ApplicationWindow) {
    if std::env::var_os("SERPENTS_MICROPHONE").is_none() {
        return;
    }
    let notes = || all_of::<gtk::DrawingArea>(w).into_iter().filter(|a| a.has_css_class("waveform") && a.ancestor(gtk::ListView::static_type()).is_some()).count();
    // Not one like "10:02", the time of a message.
    let running = |time: &str| all_of::<gtk::Label>(w).iter().any(|l| l.text() == time);
    let before = notes();
    let begin = || button(w, "audio-input-microphone").expect("the microphone").emit_clicked();
    begin();
    pause(2_600).await;
    check("the time", running("0:02"));
    let place = |b: &gtk::Button| b.compute_bounds(w).map_or(0.0, |b| b.x());
    let (microphone, discard) = (button(w, "audio-input-microphone").expect("it"), button(w, "user-trash").expect("a button to discard it"));
    check("the microphone is at the other end", place(&microphone) < place(&discard) - 300.0);
    picture("recording").await;
    discard.emit_clicked();
    pause(700).await;
    check("discarded", notes() == before && !running("0:02"));
    check("and in its place again", button(w, "audio-input-microphone").is_some_and(|b| place(&b) > 600.0));
    begin();
    pause(1_500).await;
    button(w, "-send-").expect("the button to send").emit_clicked();
    pause(1_500).await;
    check("sent", notes() > before);
}

/// The edge between the chat list and the chat.
async fn widths(w: &adw::ApplicationWindow) {
    let panes = all_of::<gtk::Widget>(w).into_iter().find(|p| p.type_().name() == "KitPanes").expect("the two panes");
    let list = all_of::<gtk::SearchEntry>(&panes).into_iter().next().expect("the search");
    let was = list.width();
    let wide = |px: i32| {
        panes.set_property("sidebar-width", px);
        pause(1_100)
    };
    wide(500).await;
    check("a wider list", list.width() > was + 100);
    picture("wide list").await;
    wide(5_000).await;
    check("the chat keeps some room", outside(w) == 0 && button(w, "audio-input-microphone").is_some());
    wide(10).await;
    check("and the list", list.width() > 100);
    wide(0).await;
    check("as at first", list.width() == was);

    // Whether it fills the screen is remembered.
    let saved = || {
        let file = PathBuf::from(std::env::var_os("DEMO_DATA_DIR").expect("its folder")).join("appearance.json");
        std::fs::read_to_string(file).is_ok_and(|t| t.contains("\"maximized\": true"))
    };
    let before = saved();
    w.maximize();
    pause(1_000).await;
    let during = saved();
    w.unmaximize();
    pause(1_000).await;
    check(&format!("a maximised window is remembered: {before}, {during}, {}", saved()), !before && during && !saved());
}

/// A message of the open chat, perhaps scrolled out of sight.
fn message(w: &adw::ApplicationWindow, text: &str) -> gtk::Label {
    all_of_hidden::<gtk::Label>(w).into_iter().find(|l| l.is_selectable() && l.text().contains(text)).expect("a message")
}

/// Our message to Anna, perhaps scrolled out of sight: how much is below it depends on
/// the time, as there is a date between messages of two days.
fn by_the_door(w: &adw::ApplicationWindow) -> gtk::Label {
    all_of_hidden::<gtk::Label>(w).into_iter().find(|l| l.is_selectable() && l.text().contains("by the door")).expect("our message")
}

fn window_dialog() -> adw::Dialog {
    window().visible_dialog().expect("a dialog")
}

/// The card can be closed, and stays away.
async fn close_the_sync_card(w: &adw::ApplicationWindow) {
    crate::backend::tell(serpents_core::Event::HistorySync { messages: 1, percent: None, done: false });
    check("sync card", shows(w, "Syncing messages: 1 message").await);
    let card = all_of::<gtk::Box>(w).into_iter().find(|b| b.has_css_class("sync-card")).expect("the card");
    button(&card, "window-close").expect("its button").emit_clicked();
    pause(500).await;
    crate::backend::tell(serpents_core::Event::HistorySync { messages: 1, percent: None, done: false });
    pause(500).await;
    check("closed for good", label(w, "Syncing").is_none());
}

async fn walk(all: bool) {
    pause(100).await;
    let w = window();

    let logo = all_of::<adw::StatusPage>(&w).into_iter().any(|p| p.icon_name() == gio::Application::default().and_then(|a| a.application_id()));
    let known = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&w)).has_icon(&gio::Application::default().and_then(|a| a.application_id()).unwrap_or_default());
    check("the app's logo at the start", logo && known);
    let of_the_chat = || all_of::<gtk::MenuButton>(&w).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "view-more-symbolic")).expect("the chat's menu");
    check("no menu without a chat", !of_the_chat().is_sensitive());
    main_menu(&w, all).await;
    picture("start").await;

    // The chat list, and the pages beside it.
    check("chat list", shows(&w, "Hiking club").await && shows(&w, "Anna Berger").await && shows(&w, "+49 15550 000009").await);
    check("lists of chats", !all || label(&w, "Outdoors").is_some());
    // GNOME's blue: black is seen better on it. The same with every theme.
    check("unread numbers", unread(&w));
    picture("chat list").await;
    themes().await;
    check("call buttons only with calls", all == button(&w, "camera-video").is_some());
    let stack = all_of::<adw::ViewStack>(&w).into_iter().next().expect("the pages");
    let pages = stack.pages();
    let names: Vec<String> = (0..pages.n_items()).filter_map(|i| pages.item(i).and_downcast::<adw::ViewStackPage>()?.name()).map(Into::into).collect();
    let expected: &[&str] = if all { &["chats", "calls", "status", "channels", "communities"] } else { &["chats"] };
    check(&format!("pages {names:?}"), names == expected);
    for (page, text) in [("calls", "Ben Okafor"), ("status", "Emma Novak"), ("channels", "Birds of the week"), ("communities", "Tool shed")] {
        if all {
            stack.set_visible_child_name(page);
            let shown = stack.visible_child().expect("a page");
            check(&format!("page {page}"), shows(&shown, text).await);
            picture(&format!("page {page}")).await;
        }
    }
    stack.set_visible_child_name("chats");

    // Chats of every kind.
    for (chat, text) in [
        ("person:ben", "Thursday it is."),
        ("person:carla", "Wrong chat"),
        ("person:david", "The tent is dry again."),
        ("person:ivy", "Sorry, it is sold."),
        ("person:hugo", "Happy birthday"),
        ("person:me", "Library card"),
        ("person:grace", "Counting 600"),
        (GARDEN_NEWS, "The water is back on"),
        (GARDEN_TOOLS, "Who has the long rake?"),
        // Someone there is no chat with yet.
        ("person:farid", "Farid Haddad"),
        (HIKING, "River tour"),
    ] {
        open(chat, text).await;
        times(&w);
    }
    // Hidden, or without a size, until the window is drawn again.
    for _ in 0..40 {
        if times(&w).0 > 0 {
            break;
        }
        pause(100).await;
    }
    check("times beside the text", times(&w).0 > 0);
    picture("group chat").await;
    open("person:me", "Library card").await;
    let note = all_of::<adw::Avatar>(&w).into_iter().filter(|a| a.icon_name().is_some_and(|i| i == "x-office-document-symbolic")).count();
    check("note to self", label(&w, "Note to self").is_some() && note >= 2 && label(&w, "Message yourself").is_none());
    picture("note to self").await;
    open("person:david", "not a word").await;
    picture("hidden text").await;
    let secret = label(&w, "not a word").expect("the message");
    check("hidden text", !secret.text().contains("kayak") && secret.text().contains('▒') && secret.text().contains("boats.example.org"));
    check("it can be clicked", secret.emit_by_name::<bool>("activate-link", &[&"spoiler:"]));
    check("shown", shows(&w, "he gets a kayak").await);
    picture("shown text").await;
    open(HIKING, "River tour").await;
    check("poll", shows(&w, "Which day suits you?").await);
    check("the newest messages", shows(&w, "Could someone pick me up").await);
    let hiking = label(&w, "Could someone pick me up").expect("a message");
    menu_command(&hiking, "msg.react-0");
    check("reaction", shows(&w, "👍").await);
    match menu_button(&w, "conv.info") {
        Some(menu) if all => dialog("group info", "Emma Novak", || menu_command(&menu, "conv.info")).await,
        menu => check("no group info", !all && menu.is_none()),
    }

    open("person:anna", "by the door").await;
    picture("direct chat").await;
    old_photo(&w).await;
    selections(&w).await;
    menus_work(&w).await;
    let ours = label(&w, "by the door").expect("our message");
    dialog("message info", "Read", || menu_command(&ours, "msg.info")).await;
    let menu = menu_button(&w, "conv.info").expect("the chat's menu");
    dialog("contact info", "Anna Berger", || menu_command(&menu, "conv.info")).await;
    write(&w, "A line from the walk").await;
    check("an answer", shows(&w, "Sounds good!").await);
    edit(&w, "A line from the walk", "Another line").await;
    check("edited", shows(&w, "edited").await && label(&w, "A line from the walk").is_none());
    // Beside a message.
    let beside = |of: &gtk::Label, icon: &str| {
        all_of_hidden::<gtk::Button>(&line_of(of)).into_iter().find(|b| b.icon_name().is_some_and(|i| i == icon) && b.has_css_class("circular"))
    };
    let edits = |of: &gtk::Label| beside(of, "document-edit-symbolic").is_some();
    let download = |of: &gtk::Label| beside(of, "folder-download-symbolic");
    let list = download(&label(&w, "Packing list.txt").expect("a file"));
    check("files can be downloaded, texts cannot", list.is_some() && download(&by_the_door(&w)).is_none());
    if let Some(b) = list {
        let windows = gtk::Window::list_toplevels().len();
        b.emit_clicked();
        pause(1_500).await;
        let asks = gtk::Window::list_toplevels();
        check("where to is asked", asks.len() > windows && b.is_sensitive());
        for chooser in asks.into_iter().filter_map(|t| t.downcast::<gtk::Window>().ok()).filter(|t| t.transient_for().is_some()) {
            chooser.close();
        }
        pause(500).await;
    }
    check("an old message is not edited any more", !edits(&by_the_door(&w)) && edits(&message(&w, "Another line")));
    message_menu(&w, all).await;
    chat_menu(&w).await;
    if all {
        info_window(&w).await;
    }
    record(&w).await;
    widths(&w).await;
    if all {
        menu_command(&by_the_door(&w), "msg.star");
        pause(300).await;
        pins(&w).await;
        dialog("starred messages", "by the door", || command("starred", None)).await;
    }

    drop_files(&w).await;

    // Finding a message.
    command("search", None);
    let field = all_of::<gtk::SearchEntry>(&w).into_iter().next().expect("the search");
    field.set_text("rucksack");
    check("search", shows(&stack, "rucksack").await);
    // By the name they chose, people who are only known by their number: with a chat, and
    // without one.
    field.set_text("");
    // Not in the open chat only.
    if let Some(all) = all_of::<gtk::Button>(&stack).into_iter().find(|b| b.parent().is_some_and(|p| p.has_css_class("search-chip"))) {
        all.emit_clicked();
        pause(300).await;
    }
    field.set_text("ivy");
    check("a chat by the chosen name", shows(&stack, "000009").await);
    // Return opens the first, also before the list has followed.
    field.set_text("carla");
    field.emit_by_name::<()>("activate", &[]);
    pause(700).await;
    check("Return opens the first chat", header_shows(&w, "Carla Rossi"));
    field.set_text("sandoval");
    check("a stranger by the chosen name", shows(&stack, "000010").await && label(&stack, "~Kim Sandoval").is_some());
    picture("search by the chosen name").await;
    field.set_text("");

    // The menus only offer what there is.
    let mut offered: Vec<String> = all_of::<gtk::MenuButton>(&w).iter().filter_map(|b| b.menu_model()).flat_map(|m| commands(&m)).collect();
    let with_icons = all_of::<gtk::MenuButton>(&w).into_iter().filter(|b| b.icon_name().is_some_and(|i| i == "view-more-symbolic" || i == "open-menu-symbolic"));
    offered.extend(with_icons.flat_map(|b| entries(&b).into_iter().map(|e| e.command)));
    offered.sort();
    offered.dedup();
    check("menus found", offered.iter().any(|c| c == "app.preferences") && offered.iter().any(|c| c == "composer.document"));
    let app = gio::Application::default().expect("the app");
    for name in offered.iter().filter_map(|c| c.strip_prefix("app.")) {
        check(&format!("command {name}"), app.has_action(name));
    }
    if !all {
        check("no optional commands", !offered.iter().any(|c| OPTIONAL.contains(&c.as_str())));
        check("no call buttons", button(&w, "call-start").is_none() && button(&w, "camera-video").is_none());
    }

    close_the_sync_card(&w).await;
    desktop_search(&w).await;
    narrow(&w).await;
    reply_and_background(&w).await;

    delete_a_chat(&w).await;

    // Windows. The texts are the headings they have.
    dialog("settings", "Show notifications", || command("preferences", None)).await;
    drafts_first(&w).await;
    settings(all).await;
    dialog("about", "Demo", || command("about", None)).await;
    dialog("new chat", "Phone number", || command("new-chat", None)).await;
    if all {
        for (name, text) in [
            ("new-group", "Group name"),
            ("new-community", "New community"),
            ("join-group", "Join"),
            ("lists", "Outdoors"),
            ("follow-channel", "channel"),
            ("join-call-link", "call"),
            ("post-status", "Text story"),
        ] {
            dialog(name, text, || command(name, None)).await;
        }
        features(&w).await;
        stories(&w).await;
        // The app ends during a call.
        button(&w, "call-start").expect("the call button").emit_clicked();
        check("a last call", shows(&w, "Ringing").await);
    }
    pause(300).await;
}

/// A call with everything on, and the app is closed: `tools/walk.sh` sees whether it ends
/// as it should.
/// Up through a chat with endless lines in it, to its beginning.
async fn endless(w: &adw::ApplicationWindow, touchpad: &crate::fling::Touchpad) {
    use crate::fling::Watch;
    open("person:hugo", "Happy birthday").await;
    pause(1_500).await;
    let list = all_of::<gtk::ListView>(w).into_iter().find(|l| l.has_css_class("message-list")).expect("the messages");
    let more = || all_of_hidden::<gtk::Button>(&list).into_iter().find(|b| b.label().is_some_and(|l| l == "Read more"));
    let watch = Watch::new(&list);
    let (mut seen, mut flings) = (false, 0);
    while flings < 25 && label(&list, "Before 239").is_none() {
        touchpad.fling(-60.0, 14).await;
        pause(900).await;
        seen |= more().is_some();
        flings += 1;
    }
    let slowest = |watch: &Watch| watch.frames.borrow().windows(2).map(|f| (f[1].at - f[0].at) / 1000).max().unwrap_or(0);
    let gap = slowest(&watch);
    check(&format!("past endless lines to the first message in {flings} flings, {gap} ms at the slowest"), seen && flings < 25 && gap < 700);
    drop(watch);
    // And back to them; all of one is read.
    let adj = list.vadjustment().expect("it scrolls");
    let in_view = || more().and_then(|b| b.compute_bounds(&list)).is_some_and(|b| (50.0..list.height() as f32 - 50.0).contains(&b.y()));
    for _ in 0..80 {
        if in_view() {
            break;
        }
        adj.set_value(adj.value() + 250.0);
        pause(120).await;
    }
    let long = || all_of_hidden::<gtk::Label>(&list).into_iter().filter(|l| l.text().starts_with("8==")).map(|l| l.text().len()).max().unwrap_or(0);
    check("their beginning", long() == 3_000);
    picture("endless line").await;
    let watch = Watch::new(&list);
    let mut lengths = Vec::new();
    for _ in 0..8 {
        let Some(b) = more() else { break };
        b.emit_clicked();
        pause(900).await;
        lengths.push(long());
    }
    let gap = slowest(&watch);
    check(&format!("more of them: {lengths:?}, {gap} ms at the slowest"), lengths.iter().any(|l| *l >= 20_002) && gap < 3_000);
}

async fn fling() {
    use crate::fling::{Touchpad, Watch, report};
    pause(500).await;
    let w = window();
    open("person:grace", "Counting 600").await;
    pause(2_000).await;
    let list = all_of::<gtk::ListView>(&w).into_iter().find(|l| l.has_css_class("message-list")).expect("the messages");
    let touchpad = match Touchpad::new().await {
        Ok(t) => t,
        Err(e) => return fail(format!("no touchpad: {e}")),
    };
    touchpad.point(800.0, 450.0).await;
    pause(500).await;
    // Keys only get to the window in front, so this is here: the profile's fields do not
    // take the focus, and the settings close with Escape all the same.
    // The first key only makes the keyboard known.
    touchpad.key(0xffe1).await;
    pause(300).await;
    command("preferences", None);
    pause(900).await;
    all_of::<adw::ViewStack>(&window_dialog()).into_iter().next().expect("the pages").set_visible_child_name("profile");
    pause(700).await;
    let focus = gtk::prelude::RootExt::focus(&w);
    touchpad.key(0xff1b).await;
    pause(900).await;
    check(&format!("Escape closes the settings, with the focus on {:?}", focus.as_ref().map(|f| f.type_().name())), focus.is_some_and(|f| f.is::<adw::Avatar>()) && w.is_active() && w.visible_dialog().is_none());

    // Nor does it close the group's info while one looks for a member, but the search.
    open(HIKING, "Hiking club").await;
    menu_command(&menu_button(&w, "conv.info").expect("the group's menu"), "conv.info");
    pause(1_000).await;
    let info = window_dialog();
    let find = all_of_hidden::<gtk::ToggleButton>(&info).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "system-search-symbolic")).expect("the search");
    find.set_active(true);
    pause(600).await;
    let field = all_of::<gtk::SearchEntry>(&info).into_iter().next().and_then(|f| f.compute_bounds(&info)).map_or(0.0, |b| b.y());
    picture("looking for a member").await;
    touchpad.key(0xff1b).await;
    pause(600).await;
    check(&format!("Escape ends the search ({field:.0} px from the top)"), !find.is_active() && w.visible_dialog().is_some() && (1.0..300.0).contains(&field));
    close_dialogs().await;
    open("person:grace", "Counting 600").await;
    pause(1_500).await;

    go_to(&w, &touchpad).await;
    open("person:grace", "Counting 600").await;
    pause(1_500).await;

    // To the very top at once, as with the scroll bar: what was seen there stays in its
    // place when older messages come in above it.
    let adj = list.vadjustment().expect("it scrolls");
    for n in 1..=2 {
        adj.set_value(adj.lower());
        pause(60).await;
        let watch = Watch::new(&list);
        pause(1_500).await;
        let r = report(&watch.frames.borrow(), 1);
        check(&format!("older messages at the top {n}: {r:.0?}"), r.lost == 0 && r.way.abs() < 60.0 && adj.value() > 500.0);
    }
    for (what, dy, times) in [("up", -40.0, 5), ("down", 40.0, 4)] {
        for n in 1..=times {
            let watch = Watch::new(&list);
            touchpad.fling(dy, 12).await;
            let from = watch.frames.borrow().len();
            pause(3_000).await;
            let r = report(&watch.frames.borrow(), from);
            eprintln!("        {what} {n}: {r:.0?}");
            // Where messages come in, the list goes on as before: a fling is so long and no
            // longer, and shows everything on its way.
            check(&format!("fling {what} {n}"), r.lost == 0 && (300.0..4_500.0).contains(&r.way.abs()));
            if std::env::var_os("DEMO_FRAMES").is_some() {
                let f = watch.frames.borrow();
                eprintln!("  {}", f.iter().map(|f| f.moved.map_or("-".into(), |m| format!("{m:.0}"))).collect::<Vec<_>>().join(" "));
            }
        }
    }
    endless(&w, &touchpad).await;
}

async fn end_in_a_call() {
    pause(500).await;
    let w = window();
    open("person:anna", "See you on Saturday").await;
    button(&w, "call-start").expect("the call button").emit_clicked();
    check("ringing", shows(&w, "Ringing").await);
    check("the time talked", shows(&w, "0:01").await);
    let toggle = |icon: &str| all_of::<gtk::ToggleButton>(&w).into_iter().find(|b| b.icon_name().is_some_and(|i| i == icon)).expect("a button of the call");
    toggle("camera-video-symbolic").emit_clicked();
    pause(1_500).await;
    toggle("video-display-symbolic").emit_clicked();
    pause(1_500).await;
    check("the screen is shared", toggle("video-display-symbolic").is_active());
    w.close();
    check("the window goes at once", !w.is_visible());
}

/// The menu of the open chat, if it offers `command`.
fn menu_button(root: &impl IsA<gtk::Widget>, command: &str) -> Option<gtk::MenuButton> {
    let menu = all_of::<gtk::MenuButton>(root).into_iter().find(|b| b.icon_name().is_some_and(|i| i == "view-more-symbolic"))?;
    entries(&menu).iter().any(|e| e.command == command).then_some(menu)
}

struct MenuEntry {
    label: String,
    icon: Option<String>,
    command: String,
}

/// What there is in a menu with icons, also in its submenus.
fn entries(button: &gtk::MenuButton) -> Vec<MenuEntry> {
    button.popup();
    let popover = button.popover();
    button.popdown();
    let rows = popover.iter().flat_map(all_of_hidden::<gtk::Button>);
    rows.map(|b| MenuEntry {
        label: all_of_hidden::<gtk::Label>(&b).first().map(|l| l.text().into()).unwrap_or_default(),
        icon: all_of_hidden::<gtk::Image>(&b).first().and_then(|i| i.icon_name()).map(Into::into),
        command: b.action_name().map(Into::into).unwrap_or_default(),
    })
    .collect()
}

/// The buttons beside a message, which are made when it gets the pointer or the focus.
fn line_of(message: &gtk::Label) -> gtk::Widget {
    let mut row = message.parent();
    while let Some(r) = row.clone().filter(|r| !r.has_css_class("message-row")) {
        row = r.parent();
    }
    let row = row.expect("its row");
    row.child_focus(gtk::DirectionType::TabForward);
    row
}

async fn write(w: &adw::ApplicationWindow, text: &str) {
    let field = all_of::<gtk::TextView>(w).into_iter().find(|t| t.is_editable()).expect("the text box");
    field.buffer().set_text(text);
    button(w, "-send-").expect("the send button").emit_clicked();
    check(&format!("send “{text}”"), shows(w, text).await);
    let kept = field.buffer();
    check("the text box is empty again", kept.text(&kept.start_iter(), &kept.end_iter(), false).is_empty());
}

/// How many stickers the open chat shows.
fn drawn(w: &adw::ApplicationWindow) -> usize {
    all_of::<gtk::Overlay>(w).iter().filter(|o| o.has_css_class("sticker-message")).count()
}

/// Seeing, answering and posting stories.
async fn stories(w: &adw::ApplicationWindow) {
    let stack = all_of::<adw::ViewStack>(w).into_iter().next().expect("the pages");
    stack.set_visible_child_name("status");
    check("the page of stories", shows(&stack, "Emma Novak").await && shows(&stack, "My story").await);
    let row = |who: &str| all_of::<adw::ActionRow>(&stack).into_iter().find(|r| r.title() == who).expect("someone's stories");
    let is_new = |who: &str| label(&row(who), "New").is_some();
    check("new stories", is_new("Emma Novak") && is_new("Farid Haddad") && !is_new("My story"));
    picture("stories").await;

    WidgetExt::activate(&row("Emma Novak"));
    check("a photo story", shows(w, "Good morning!").await);
    let field = || all_of::<gtk::Entry>(w).into_iter().find(|e| e.has_css_class("status-reply"));
    check("its text box", field().is_some_and(|f| f.placeholder_text().is_some_and(|t| t == "Reply to Emma Novak")));
    picture("photo story").await;
    if let Some(b) = button(w, "go-next") {
        b.emit_clicked();
    }
    check("a text story", shows(w, "Tea first.").await);
    let words = label(w, "Tea first.").expect("its text");
    check("its colours", words.attributes().is_some());
    if let Some(f) = field() {
        f.grab_focus();
        f.set_text("Coffee!");
        pause(1_000).await;
        // Time stands still while one writes.
        check("paused for writing", button(w, "media-playback-start").is_some());
        picture("text story").await;
        f.emit_activate();
    }
    check("answered", shows(w, "Reply sent").await);
    if let Some(b) = button(w, "window-close") {
        b.emit_clicked();
    }
    pause(1_000).await;
    check("seen stories", !is_new("Emma Novak") && is_new("Farid Haddad"));
    // Without any: a word about it, which is no row.
    let list = all_of::<gtk::ListBox>(&stack).into_iter().next().expect("their list");
    check("rows only of people", list.observe_children().iter::<glib::Object>().flatten().all(|c| c.is::<gtk::ListBoxRow>()));

    // Ours: who saw it.
    WidgetExt::activate(&row("My story"));
    check("ours", shows(w, "On the train").await && field().is_none());
    match button(w, "1 view") {
        Some(b) => b.emit_clicked(),
        None => fail("nobody saw it"),
    }
    pause(1_000).await;
    let info = window().visible_dialog().expect("who saw it");
    check("who saw it", ["Viewed · 1", "Anna Berger", "Not viewed yet · 1", "Ben Okafor"].iter().all(|t| label(&info, t).is_some()));
    picture("who saw a story").await;
    close_dialogs().await;
    if let Some(b) = button(w, "window-close") {
        b.emit_clicked();
    }
    pause(500).await;

    // A new one: its text and colour, then for whom.
    command("post-status", None);
    pause(1_000).await;
    let d = window().visible_dialog().expect("the editor");
    let next = button(&d, "Next").expect("the button to go on");
    check("nothing to post yet", !next.is_sensitive());
    let text = all_of::<gtk::TextView>(&d).into_iter().next().expect("the text");
    text.buffer().set_text(&format!("Violets{}", "!".repeat(800)));
    all_of::<gtk::ToggleButton>(&d).into_iter().find(|b| b.has_css_class("status-color-2")).expect("a colour").set_active(true);
    pause(800).await;
    check("no more than 700 letters", text.buffer().char_count() == 700);
    text.buffer().set_text("Violets are violet");
    pause(300).await;
    picture("new story").await;
    next.emit_clicked();
    check("for whom", shows(&window(), "Share with").await);
    pause(500).await;
    let d = window().visible_dialog().expect("the lists");
    let post = button(&d, "Post").expect("the button to post");
    check("nobody chosen yet", !post.is_sensitive() && label(&d, "Group · 6 people").is_some());
    picture("for whom").await;
    let family = all_of::<adw::ActionRow>(&d).into_iter().find(|r| r.title() == "Family").expect("a list");
    family.emit_activate();
    all_of::<gtk::CheckButton>(&family).into_iter().next().expect("its box").set_active(true);
    pause(300).await;
    post.emit_clicked();
    check("posted", shows(&stack, "2 updates").await);

    stack.set_visible_child_name("chats");
    open("person:emma", "Coffee!").await;
}

/// How many tabs the sticker panel has when it is opened now.
fn sticker_tabs(stickers: &gtk::MenuButton) -> usize {
    stickers.popup();
    let count = stickers.popover().map_or(0, |p| all_of_hidden::<gtk::ToggleButton>(&p).len());
    stickers.popdown();
    count
}

/// What not every messenger has.
async fn features(w: &adw::ApplicationWindow) {
    // A stranger's request: no text box until it is accepted.
    let writable = || all_of::<gtk::TextView>(w).iter().any(|t| t.is_editable());
    open(STRANGER, "bicycle").await;
    check("a request", shows(w, "wants to write to you").await && !writable());
    picture("request").await;
    button(w, "Accept").expect("the accept button").emit_clicked();
    pause(500).await;
    check("accepted", writable() && button(w, "Accept").is_none());

    open("person:anna", "See you on Saturday").await;
    menu_command(&menu_button(w, "conv.info").expect("the chat's menu"), "conv.info");
    pause(1_000).await;
    let info = window().visible_dialog().expect("her info");
    let row = all_of::<adw::ActionRow>(&info).into_iter().find(|r| r.title() == "Safety number");
    check("safety number", row.is_some());
    if let Some(row) = row {
        check("not verified", row.subtitle().is_some_and(|s| s == "Not verified"));
        row.emit_activate();
        pause(1_000).await;
        let number = window().visible_dialog().expect("the number");
        check("its digits", label(&number, "18529").is_some());
        picture("safety number").await;
        all_of::<adw::SwitchRow>(&number).into_iter().next().expect("the switch").set_active(true);
        pause(300).await;
        check("verified", row.subtitle().is_some_and(|s| s == "Verified"));
    }
    close_dialogs().await;

    // Whom to forward to: those saved; others only when looked for; no addresses.
    menu_command(&by_the_door(w), "msg.forward");
    pause(800).await;
    let picker = window().visible_dialog().expect("the picker");
    check("saved people", label(&picker, "Farid Haddad").is_some() && label(&picker, "+49").is_some());
    check("nobody else", label(&picker, "Jo").is_none() && label(&picker, "000009").is_none());
    check("no addresses", label(&picker, "person:").is_none() && label(&picker, "tel:").is_none());
    picture("picker").await;
    let field = all_of::<gtk::SearchEntry>(&picker).into_iter().next().expect("its search");
    field.set_text("jo");
    check("others when looked for", shows(&picker, "Jo").await && label(&picker, "Farid").is_none());
    close_dialogs().await;

    let stickers = all_of::<gtk::MenuButton>(w).into_iter().find(|b| b.icon_name().is_some_and(|i| i.contains("-sticker-"))).expect("the stickers");
    stickers.popup();
    pause(1_000).await;
    let panel = stickers.popover().expect("the panel");
    check("stickers", all_of::<gtk::FlowBoxChild>(&panel).len() >= 6);
    picture_of(&panel, "stickers").await;
    let before = drawn(w);
    all_of::<gtk::Button>(&panel).into_iter().find(|b| b.has_css_class("sticker-item")).expect("a sticker").emit_clicked();
    pause(800).await;
    check("send a sticker", drawn(w) > before);
    stickers.popdown();
    // A pack someone wrote of: looked at, added, removed.
    write(w, "Look: https://example.org/stickers/more").await;
    let link = all_of::<gtk::Label>(w).into_iter().rfind(|l| l.is_selectable() && l.text().contains("stickers/more")).expect("the link");
    let tabs = || sticker_tabs(&stickers);
    let before = tabs();
    for (button_text, there) in [("Add to my stickers", before + 1), ("Remove from my stickers", before)] {
        link.emit_by_name::<bool>("activate-link", &[&"https://example.org/stickers/more"]);
        pause(1_200).await;
        let pack = window().visible_dialog().expect("the pack");
        check("the pack of a link", shows(&pack, "More faces").await && all_of::<gtk::FlowBoxChild>(&pack).len() == 4);
        picture("sticker pack").await;
        button(&pack, button_text).expect("its button").emit_clicked();
        pause(1_000).await;
        check(button_text, window().visible_dialog().is_none() && tabs() == there);
    }

    button(w, "call-start").expect("the call button").emit_clicked();
    check("ringing", shows(w, "Ringing").await);
    check("the time talked", shows(w, "0:02").await);
    // The same in the chat, where it was ringing before; it goes on.
    let line = || all_of::<gtk::Button>(w).into_iter().rfind(|b| b.has_css_class("call-line")).and_then(|b| all_of::<gtk::Label>(&b).last().map(|l| l.text().to_string())).unwrap_or_default();
    let seconds = |t: &str| t.strip_prefix("0:").and_then(|s| s.parse::<u32>().ok());
    let before = line();
    pause(2_200).await;
    check(&format!("the time in the chat: {before}, then {}", line()), seconds(&before).zip(seconds(&line())).is_some_and(|(a, b)| b >= a + 2 && b <= a + 4));
    picture("call in the chat").await;
    call_window(w).await;
    picture("call").await;
    match button(w, "call-stop") {
        Some(b) => b.emit_clicked(),
        None => fail("no button to hang up"),
    }
    pause(500).await;
    check("the call is over", button(w, "call-stop").is_none());
    check(&format!("how long it took: {}", line()), line() == "3 s");

    // A channel's posts.
    let stack = all_of::<adw::ViewStack>(w).into_iter().next().expect("the pages");
    stack.set_visible_child_name("channels");
    pause(300).await;
    let list = all_of::<gtk::ListBoxRow>(&stack).into_iter().next().expect("the channel");
    list.activate();
    check("channel", shows(w, "Swifts sleep while they fly.").await);
    picture("channel").await;
}
