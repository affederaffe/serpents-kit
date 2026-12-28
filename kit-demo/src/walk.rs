//! Tries the whole UI, from outside, as someone in front of it would: opens
//! every page, chat and window, writes, reacts, calls. What is not as expected,
//! and every warning from GTK, is a failure. See `tools/walk.sh`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use adw::prelude::*;
use kit_gtk::{glib, gtk};
use gtk::gio;

use crate::content::{GARDEN_NEWS, GARDEN_TOOLS, HIKING};

static FAILURES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What only shows with the optional features: commands in menus.
const OPTIONAL: [&str; 20] = [
    "app.new-group", "app.new-community", "app.join-group", "app.starred", "app.lists", "conv.favourite", "chat.favourite",
    "chat.new-list", "msg.star", "msg.pin-day", "msg.pin-week", "msg.pin-month", "msg.sticker-favourite", "composer.sticker",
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

/// Begins once the window is there, and ends the app.
pub fn start(all: bool) {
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
        walk(all).await;
        let failures = FAILURES.lock().unwrap().len();
        eprintln!("{failures} failed");
        window().close();
        gio::Application::default().expect("the app").quit();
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
    fn collect<T: IsA<gtk::Widget>>(w: &gtk::Widget, found: &mut Vec<T>) {
        if !w.is_mapped() {
            return;
        }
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

async fn walk(all: bool) {
    pause(100).await;
    let w = window();

    // The chat list, and the pages beside it.
    check("chat list", shows(&w, "Hiking club").await && shows(&w, "Anna Berger").await && shows(&w, "+49 15550 000009").await);
    check("lists of chats", !all || label(&w, "Outdoors").is_some());
    picture("chat list").await;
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
        ("person:grace", "Counting 159"),
        (GARDEN_NEWS, "The water is back on"),
        (GARDEN_TOOLS, "Who has the long rake?"),
        // Someone there is no chat with yet.
        ("person:farid", "Farid Haddad"),
        (HIKING, "River tour"),
    ] {
        open(chat, text).await;
    }
    picture("group chat").await;
    check("poll", shows(&w, "Which day suits you?").await);
    let hiking = label(&w, "Could someone pick me up").expect("a message");
    menu_command(&hiking, "msg.react-0");
    check("reaction", shows(&w, "👍").await);
    match menu_button(&w, "conv.info") {
        Some(menu) if all => dialog("group info", "Emma Novak", || menu_command(&menu, "conv.info")).await,
        menu => check("no group info", !all && menu.is_none()),
    }

    open("person:anna", "by the door").await;
    picture("direct chat").await;
    let ours = label(&w, "by the door").expect("our message");
    dialog("message info", "Read", || menu_command(&ours, "msg.info")).await;
    let menu = menu_button(&w, "conv.info").expect("the chat's menu");
    dialog("contact info", "Anna Berger", || menu_command(&menu, "conv.info")).await;
    write(&w, "A line from the walk").await;
    check("an answer", shows(&w, "Sounds good!").await);
    menu_command(&label(&w, "A line from the walk").expect("our message"), "msg.edit");
    pause(200).await;
    write(&w, "Another line").await;
    check("edited", shows(&w, "edited").await && label(&w, "A line from the walk").is_none());
    if all {
        for name in ["msg.star", "msg.pin-day"] {
            // Drawn anew each time.
            menu_command(&label(&w, "by the door").expect("our message"), name);
            pause(300).await;
        }
        dialog("starred messages", "by the door", || command("starred", None)).await;
    }

    // Finding a message.
    command("search", None);
    let field = all_of::<gtk::SearchEntry>(&w).into_iter().next().expect("the search");
    field.set_text("rucksack");
    check("search", shows(&stack, "rucksack").await);
    field.set_text("");

    // The menus only offer what there is.
    let mut offered: Vec<String> = all_of::<gtk::MenuButton>(&w).iter().filter_map(|b| b.menu_model()).flat_map(|m| commands(&m)).collect();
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

    // Windows. The texts are the headings they have.
    dialog("settings", if all { "Last seen" } else { "Blocked contacts" }, || command("preferences", None)).await;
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
            ("post-status", "status"),
        ] {
            dialog(name, text, || command(name, None)).await;
        }
        features(&w).await;
    }
    pause(300).await;
}

/// The menu button whose menu has `command`.
fn menu_button(root: &impl IsA<gtk::Widget>, command: &str) -> Option<gtk::MenuButton> {
    all_of::<gtk::MenuButton>(root)
        .into_iter()
        .find(|b| b.menu_model().is_some_and(|m| commands(&m).iter().any(|c| c == command)))
}

/// Types into the open chat, and sends.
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

/// What not every messenger has.
async fn features(w: &adw::ApplicationWindow) {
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

    button(w, "call-start").expect("the call button").emit_clicked();
    check("call", shows(w, "Connected").await);
    picture("call").await;
    match button(w, "call-stop") {
        Some(b) => b.emit_clicked(),
        None => fail("no button to hang up"),
    }
    pause(500).await;
    check("the call is over", button(w, "call-stop").is_none());

    // A channel's posts.
    let stack = all_of::<adw::ViewStack>(w).into_iter().next().expect("the pages");
    stack.set_visible_child_name("channels");
    pause(300).await;
    let list = all_of::<gtk::ListBoxRow>(&stack).into_iter().next().expect("the channel");
    list.activate();
    check("channel", shows(w, "Swifts sleep while they fly.").await);
    picture("channel").await;
}
