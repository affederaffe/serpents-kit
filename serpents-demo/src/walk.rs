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
pub fn start(all: bool, link: bool) {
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
        if link { linking().await } else { walk(all).await }
        let failures = FAILURES.lock().unwrap().len();
        eprintln!("{failures} failed");
        command("quit", None);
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
    picture("vivid chat list").await;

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
async fn narrow(w: &adw::ApplicationWindow) {
    open("person:hugo", "Happy birthday").await;
    let list = label(w, "Happy birthday").and_then(|l| l.ancestor(gtk::ScrolledWindow::static_type())).and_downcast::<gtk::ScrolledWindow>().expect("the messages");
    let size = (w.width(), w.height());
    w.set_default_size(360, size.1);
    pause(700).await;
    check("narrow", w.width() <= 400);
    let adj = list.vadjustment();
    for step in 0..30 {
        adj.set_value(f64::from(step) * adj.page_size() * 0.7);
        pause(120).await;
        for row in all_of::<gtk::Box>(w).into_iter().filter(|b| b.has_css_class("message-row")) {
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
    // The chat list, also with many lists of one's own.
    let split = all_of::<adw::NavigationSplitView>(w).into_iter().next().expect("the two panes");
    let filters = split.sidebar().and_then(|s| all_of_hidden::<adw::ToggleGroup>(&s).into_iter().next()).expect("the filters");
    let more: Vec<adw::Toggle> = (0..12).map(|n| adw::Toggle::builder().label(format!("A list {n}")).build()).collect();
    more.iter().for_each(|t| filters.add(t.clone()));
    split.set_show_content(false);
    pause(700).await;
    check("the chat list, too", outside(w) == 0 && label(w, "Hiking club").is_some());
    picture("narrow chat list").await;
    more.iter().for_each(|t| filters.remove(t));
    w.set_default_size(size.0, size.1);
    pause(500).await;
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
    let sent = |name: &str| all_of::<gtk::Box>(w).iter().any(|b| b.has_css_class("message-row") && label(b, name).is_some());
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
    // Also without a word.
    throw(&files[..1]);
    pause(300).await;
    button(w, "-send-").expect("its button").emit_clicked();
    pause(700).await;
    check("sent alone", sent("Route.txt") && waits().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
    pause(300).await;
}

/// The menus on screen can be opened, and what they offer can be chosen.
async fn menus_work(w: &adw::ApplicationWindow) {
    let mut seen = 0;
    for button in all_of::<gtk::MenuButton>(w).into_iter().filter(|b| b.menu_model().is_some()) {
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

/// Answering from a notification, and going on without the window.
async fn reply_and_background(w: &adw::ApplicationWindow) {
    let small = || gtk::Window::list_toplevels().into_iter().filter_map(|t| t.downcast::<adw::Window>().ok()).find(|t| t.is_visible());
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
    open("person:david", "From the small window").await;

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
    // It is on the page about the app; both are there at once, but one is shown.
    if row("Keep running when the window is closed").is_none() {
        let stack = all_of::<adw::ViewStack>(&settings).into_iter().next();
        stack.inspect(|s| s.set_visible_child_name("app"));
        pause(400).await;
    }
    let switch = row("Keep running when the window is closed").expect("the switch");
    switch.set_active(true);
    close_dialogs().await;
    w.close();
    pause(300).await;
    check("the window is gone", !w.is_visible());
    command("show-window", None);
    pause(500).await;
    check("and back", w.is_visible() && label(w, "Hiking club").is_some());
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
    menus_work(&w).await;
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

    drop_files(&w).await;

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

    close_the_sync_card(&w).await;
    narrow(&w).await;
    reply_and_background(&w).await;

    delete_a_chat(&w).await;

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
    // A stranger's request: no text box until it is accepted.
    let writable = || all_of::<gtk::TextView>(w).iter().any(|t| t.is_editable());
    open(STRANGER, "bicycle").await;
    check("a request", shows(w, "wants to write to you").await && !writable());
    picture("request").await;
    button(w, "Accept").expect("the accept button").emit_clicked();
    pause(500).await;
    check("accepted", writable() && button(w, "Accept").is_none());

    open("person:anna", "by the door").await;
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
    menu_command(&label(w, "by the door").expect("our message"), "msg.forward");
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
