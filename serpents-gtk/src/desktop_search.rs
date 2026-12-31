//! Chats in the desktop's own search: typing someone's name in GNOME's overview, or in
//! KRunner, offers to open the chat with them.
//!
//! Each desktop asks its own way, over D-Bus: GNOME as `org.gnome.Shell.SearchProvider2`,
//! KDE as `org.kde.krunner1`. The files that tell them of the app are installed with it
//! (`<id>.search-provider.ini` and `<id>.krunner.desktop`). Another desktop does not ask,
//! and nothing here needs either of them.
//!
//! If the app does not run, D-Bus starts it as a service (`<id>.service`): without a
//! window and without a connection, only to look into the database, and it ends soon after.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use serpents_core::store::Store;
use serpents_core::{ChatKind, Config, SavedContact};

use crate::Ui;
use crate::i18n::fl;

const GNOME: &str = r#"<node><interface name="org.gnome.Shell.SearchProvider2">
<method name="GetInitialResultSet"><arg type="as" name="terms" direction="in"/><arg type="as" name="results" direction="out"/></method>
<method name="GetSubsearchResultSet"><arg type="as" name="previous_results" direction="in"/><arg type="as" name="terms" direction="in"/><arg type="as" name="results" direction="out"/></method>
<method name="GetResultMetas"><arg type="as" name="identifiers" direction="in"/><arg type="aa{sv}" name="metas" direction="out"/></method>
<method name="ActivateResult"><arg type="s" name="identifier" direction="in"/><arg type="as" name="terms" direction="in"/><arg type="u" name="timestamp" direction="in"/></method>
<method name="LaunchSearch"><arg type="as" name="terms" direction="in"/><arg type="u" name="timestamp" direction="in"/></method>
</interface></node>"#;
const KDE: &str = r#"<node><interface name="org.kde.krunner1">
<method name="Actions"><arg type="a(sss)" name="matches" direction="out"/></method>
<method name="Match"><arg type="s" name="query" direction="in"/><arg type="a(sssida{sv})" name="matches" direction="out"/></method>
<method name="Run"><arg type="s" name="matchId" direction="in"/><arg type="s" name="actionId" direction="in"/></method>
<method name="SetActivationToken"><arg type="s" name="token" direction="in"/></method>
<method name="Teardown"/>
</interface></node>"#;
/// Where KRunner asks; for GNOME it is below the app's own path.
const KDE_PATH: &str = "/runner";

/// Neither shows more.
const MOST: usize = 10;
/// How long the app stays, in milliseconds, when it was only started to be asked.
const LINGER: u32 = 10_000;

thread_local! {
    static UI: RefCell<Weak<Ui>> = RefCell::default();
    /// From KRunner, before it says what to open: lets the window come to the front.
    static TOKEN: RefCell<Option<String>> = RefCell::default();
}

/// The database, opened only to look into it while there is no window.
static STORE: Mutex<Option<Arc<Store>>> = Mutex::new(None);

glib::wrapper! {
    pub struct Application(ObjectSubclass<imp::Application>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl Application {
    pub fn new(id: &str, flags: gio::ApplicationFlags) -> Self {
        glib::Object::builder().property("application-id", id).property("flags", flags).property("inactivity-timeout", LINGER).build()
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Application {
        objects: RefCell<Vec<gio::RegistrationId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "KitApplication";
        type Type = super::Application;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        /// Before the app has its name on the bus: who asks for it finds everything there.
        fn dbus_register(&self, connection: &gio::DBusConnection, path: &str) -> Result<(), glib::Error> {
            self.parent_dbus_register(connection, path)?;
            for (xml, path) in [(GNOME, format!("{path}/SearchProvider")), (KDE, KDE_PATH.to_string())] {
                match serve(&self.obj(), connection, xml, &path) {
                    Ok(id) => self.objects.borrow_mut().push(id),
                    Err(e) => log::warn!("not in the desktop's search: {e}"),
                }
            }
            Ok(())
        }

        fn dbus_unregister(&self, connection: &gio::DBusConnection, path: &str) {
            for id in self.objects.take() {
                let _ = connection.unregister_object(id);
            }
            self.parent_dbus_unregister(connection, path);
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}
}

/// The window is there: it opens what is chosen, and its database is asked.
pub fn window_opened(app: &adw::Application, ui: &Rc<Ui>) {
    UI.with_borrow_mut(|u| *u = Rc::downgrade(ui));
    STORE.lock().unwrap_or_else(|e| e.into_inner()).take();
    app.set_inactivity_timeout(0);
}

fn serve(app: &Application, connection: &gio::DBusConnection, xml: &str, path: &str) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(xml)?;
    let interface = node.interfaces().first().expect("one interface").clone();
    connection
        .register_object(path, &interface)
        .method_call(glib::clone!(
            #[weak] app,
            move |_, _, _, _, method, values, call| {
                // It stays for as long as it takes, and a little longer.
                let stay = app.hold();
                let (app, method) = (app.clone(), method.to_string());
                call.return_future_local(async move {
                    let _stay = stay;
                    Ok(answer(&app, &method, &values).await)
                });
            }
        ))
        .build()
}

async fn answer(app: &Application, method: &str, values: &glib::Variant) -> Option<glib::Variant> {
    let texts = |i: usize| values.child_value(i).get::<Vec<String>>().unwrap_or_default();
    let text = |i: usize| values.child_value(i).get::<String>().unwrap_or_default();
    match method {
        "GetInitialResultSet" => Some((ids(look(texts(0)).await),).to_variant()),
        "GetSubsearchResultSet" => Some((ids(look(texts(1)).await),).to_variant()),
        "GetResultMetas" => {
            let wanted = texts(0);
            let metas = with_store(move |store| {
                let everyone = everyone(store);
                let one = |id: &String| everyone.iter().find(|f| f.jid == *id).map(|f| f.meta(store));
                (wanted.iter().filter_map(one).collect::<Vec<_>>(),).to_variant()
            });
            Some(metas.await.unwrap_or_else(|| (Vec::<glib::VariantDict>::new(),).to_variant()))
        }
        "ActivateResult" => {
            open(app, |ui| ui.chat.open(ui, &text(0)));
            None
        }
        "LaunchSearch" => {
            open(app, |ui| crate::go_to::show(ui, &texts(0).join(" ")));
            None
        }
        "Match" => {
            let terms = text(0).split_whitespace().map(str::to_string).collect();
            let matches = with_store(move |store| (found(everyone(store), terms).iter().map(|f| f.for_kde(store)).collect::<Vec<_>>(),).to_variant());
            Some(matches.await.unwrap_or_else(|| (Vec::<Match>::new(),).to_variant()))
        }
        "Actions" => Some((Vec::<(String, String, String)>::new(),).to_variant()),
        "SetActivationToken" => {
            TOKEN.set(Some(text(0)));
            None
        }
        "Run" => {
            open(app, |ui| ui.chat.open(ui, &text(0)));
            None
        }
        _ => None,
    }
}

/// Brings up the window, or starts what is behind it first.
fn open(app: &Application, then: impl FnOnce(&Rc<Ui>)) {
    if UI.with_borrow(|u| u.upgrade()).is_none() {
        app.activate();
    }
    let Some(ui) = UI.with_borrow(|u| u.upgrade()) else { return };
    if let Some(token) = TOKEN.take() {
        ui.window.set_startup_id(&token);
    }
    ui.window.present();
    // Not over a dialog, nor before there is an account.
    if ui.root.visible_child_name().as_deref() == Some("main") {
        ui.close_dialogs();
        then(&ui);
    }
}

/// Runs `look` with the database on a worker thread. `None` if there is nothing to look
/// into, or the user does not want it.
async fn with_store<T: Send + 'static>(look: impl FnOnce(&Store) -> T + Send + 'static) -> Option<T> {
    let of_window = UI.with_borrow(|u| u.upgrade()).map(|ui| ui.backend.shared_store());
    gio::spawn_blocking(move || {
        let config = Config::default_for_user();
        if !config.privacy.desktop_search || !(crate::app().linked)(&config) {
            return None;
        }
        let store = match of_window {
            Some(store) => store,
            None => {
                let mut kept = STORE.lock().unwrap_or_else(|e| e.into_inner());
                if kept.is_none() {
                    match (crate::app().open)(&config) {
                        Ok(store) => *kept = Some(Arc::new(store)),
                        Err(e) => log::warn!("not in the desktop's search: {}", e.detail()),
                    }
                }
                kept.clone()?
            }
        };
        Some(look(&store))
    })
    .await
    .ok()
    .flatten()
}

async fn look(terms: Vec<String>) -> Vec<Found> {
    with_store(move |store| found(everyone(store), terms)).await.unwrap_or_default()
}

fn ids(found: Vec<Found>) -> Vec<String> {
    found.into_iter().map(|f| f.jid).collect()
}

/// For KRunner: id, text, icon, how well it fits (100: exactly, 50: somewhat), in what
/// order (up to 1), and more.
type Match = (String, String, String, i32, f64, glib::VariantDict);

/// A chat, or someone to write to.
#[derive(Debug)]
struct Found {
    jid: String,
    kind: ChatKind,
    who: SavedContact,
}

/// Everybody who can be found: the chats as they are in the list, then the rest of the
/// address book. Not the locked chats, nor who is only known from a group.
fn everyone(store: &Store) -> Vec<Found> {
    let names = store.names().ok();
    let strangers: std::collections::HashMap<String, String> =
        names.iter().flat_map(|n| n.strangers()).map(|c| (c.jid, c.chosen)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut all = Vec::new();
    for c in store.chats().unwrap_or_default() {
        if !matches!(c.kind, ChatKind::Direct | ChatKind::Group) {
            continue;
        }
        // Nothing written yet: only if they are in the address book, below.
        if !c.locked && c.empty && c.kind == ChatKind::Direct && c.pinned == 0 {
            continue;
        }
        seen.insert(c.jid.clone());
        if c.locked {
            continue;
        }
        let name = crate::sidebar::chat_name(store, names.as_ref(), &c);
        let number = if c.kind == ChatKind::Direct && !store.is_me(&c.jid) { store.phone_number(&c.jid) } else { None };
        let who = SavedContact {
            jid: c.jid.clone(),
            number: number.filter(|n| *n != name).unwrap_or_default(),
            chosen: strangers.get(&c.jid).cloned().unwrap_or_default(),
            name,
        };
        all.push(Found { jid: c.jid, kind: c.kind, who });
    }
    let saved = store.saved_contacts().unwrap_or_default().into_iter().filter(|c| !seen.contains(&c.jid) && !store.is_me(&c.jid));
    all.extend(saved.map(|who| Found { jid: who.jid.clone(), kind: ChatKind::Direct, who }));
    all
}

/// Those with all of `terms`, the best first: whose name begins like this, then with a word
/// that does, and among them as in the chat list.
fn found(everyone: Vec<Found>, terms: Vec<String>) -> Vec<Found> {
    let terms: Vec<String> = terms.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let whole = terms.join(" ");
    let mut found: Vec<Found> = everyone.into_iter().filter(|f| terms.iter().all(|t| f.who.matches(t))).collect();
    found.sort_by_cached_key(|f| {
        let names = [f.who.name.to_lowercase(), f.who.chosen.to_lowercase()];
        let begins = names.iter().any(|n| n.starts_with(&whole));
        let word = names.iter().any(|n| n.split_whitespace().any(|w| w.starts_with(&terms[0])));
        (!begins, !word)
    });
    found.truncate(MOST);
    found
}

impl Found {
    /// Below the name: a number, or how someone calls themselves.
    fn detail(&self) -> String {
        match () {
            () if self.kind == ChatKind::Group => fl!("group-chat"),
            () if !self.who.chosen.is_empty() && !self.who.name.contains(&self.who.chosen) => format!("~{}", self.who.chosen),
            () if !self.who.number.is_empty() => self.who.number.clone(),
            () => fl!("open-chat"),
        }
    }

    fn themed(&self) -> &'static str {
        if self.kind == ChatKind::Group { "system-users-symbolic" } else { "avatar-default-symbolic" }
    }

    /// As GNOME wants to know it.
    fn meta(&self, store: &Store) -> glib::VariantDict {
        let meta = glib::VariantDict::new(None);
        meta.insert("id", &self.jid);
        meta.insert("name", &self.who.name);
        meta.insert("description", self.detail());
        let icon = crate::notify::picture(store, &self.jid).unwrap_or_else(|| gio::ThemedIcon::new(self.themed()).upcast());
        if let Some(icon) = IconExt::serialize(&icon) {
            meta.insert_value("icon", &icon);
        }
        meta
    }

    fn for_kde(&self, store: &Store) -> Match {
        let more = glib::VariantDict::new(None);
        more.insert("subtext", self.detail());
        more.insert("category", crate::app_name());
        if let Some(pixels) = store.avatar(&self.jid).and_then(|(_, path, _)| pixels(path?.as_ref())) {
            more.insert_value("icon-data", &pixels);
        }
        (self.jid.clone(), self.who.name.clone(), self.themed().to_string(), 50, 0.8, more)
    }
}

/// A small picture: width, height, length of a row, transparency, bits, channels, bytes.
fn pixels(path: &std::path::Path) -> Option<glib::Variant> {
    let p = gtk::gdk_pixbuf::Pixbuf::from_file_at_size(path, 64, 64).ok()?;
    let bytes = glib::Variant::array_from_fixed_array(p.read_pixel_bytes().as_ref());
    let parts = [p.width().to_variant(), p.height().to_variant(), p.rowstride().to_variant(), p.has_alpha().to_variant(), p.bits_per_sample().to_variant(), p.n_channels().to_variant(), bytes];
    Some(glib::Variant::tuple_from_iter(parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn someone(name: &str, number: &str, chosen: &str) -> Found {
        Found { jid: name.into(), kind: ChatKind::Direct, who: SavedContact { jid: name.into(), name: name.into(), number: number.into(), chosen: chosen.into() } }
    }

    #[test]
    fn the_best_come_first() {
        let all = || vec![
            someone("Johanna Berg", "+49 15550 000001", ""),
            someone("Ben Hannover", "", ""),
            someone("Hanna", "", ""),
            someone("+49 15550 000002", "", "Hannah Doe"),
        ];
        let names = |terms: &[&str]| found(all(), terms.iter().map(|t| t.to_string()).collect()).into_iter().map(|f| f.jid).collect::<Vec<_>>();
        assert_eq!(names(&["hann"]), ["Hanna", "+49 15550 000002", "Ben Hannover", "Johanna Berg"]);
        assert_eq!(names(&["Berg", "jo"]), ["Johanna Berg"]);
        assert_eq!(names(&["000001"]), ["Johanna Berg"]);
        assert!(names(&["", " "]).is_empty() && names(&["hanna", "nobody"]).is_empty());
    }

    #[test]
    fn as_the_desktops_ask_for_it() {
        for (xml, method) in [(GNOME, "GetResultMetas"), (KDE, "Match")] {
            let node = gio::DBusNodeInfo::for_xml(xml).unwrap();
            assert!(node.interfaces()[0].lookup_method(method).is_some());
        }
        assert_eq!((Vec::<Match>::new(),).to_variant().type_().as_str(), "(a(sssida{sv}))");
        assert_eq!((Vec::<glib::VariantDict>::new(),).to_variant().type_().as_str(), "(aa{sv})");
    }
}
