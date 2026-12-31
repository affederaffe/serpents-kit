//! Left pane: chat list with search and filters, plus the Calls, Status,
//! Channels and Communities pages.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serpents_core::backend::{Backend, Supported};
use serpents_core::{ChatAction, ChatKind, ChatSummary};

use crate::{Ui, dialogs, util};
use crate::i18n::fl;
use crate::icon_menu::Entry;
use crate::sync_card::SyncCard;

pub struct Sidebar {
    pub root: adw::ToolbarView,
    pub header: adw::HeaderBar,
    /// The pages, at the bottom.
    pub switcher: adw::ViewSwitcherBar,
    stack: adw::ViewStack,
    search: gtk::SearchEntry,
    pub sync: Rc<SyncCard>,
    /// The only chat searched, if one is; its picture is in the search bar.
    search_in: RefCell<Option<String>>,
    search_chip: adw::Bin,
    /// What the last search was for (chat, text) and found.
    found: RefCell<(SearchKey, Vec<SideEntry>)>,
    filter: adw::ToggleGroup,
    /// The chats (and message search hits) as a recycling list: only the rows on
    /// screen exist as widgets.
    chat_list: gtk::ListView,
    chat_model: gio::ListStore,
    chat_selection: gtk::SingleSelection,
    /// Set while the selection is changed by code, not by a click.
    selecting: Cell<bool>,
    /// The next redraw shows a different set (filter or search changed): start
    /// at the top instead of keeping the scroll position.
    to_top: Cell<bool>,
    /// The Calls page: favourites, then the call log.
    calls_box: gtk::Box,
    status_list: gtk::ListBox,
    channel_list: gtk::ListBox,
    community_list: gtk::ListBox,
    /// The groups of each community, from the server (once per session).
    community_groups: RefCell<std::collections::HashMap<String, Vec<serpents_core::CommunityGroup>>>,
    /// Communities whose groups are being fetched.
    community_loading: RefCell<std::collections::HashSet<String>>,
    /// Communities whose groups could not be fetched (offline): asked again
    /// on the next reload, not on every redraw.
    community_failed: RefCell<std::collections::HashSet<String>>,
    /// Communities folded up in the tree.
    collapsed: RefCell<std::collections::HashSet<String>>,
    chats: RefCell<Vec<ChatSummary>>,
    /// The phone's address book, for the search.
    contacts: RefCell<Vec<serpents_core::SavedContact>>,
    lists: RefCell<Vec<serpents_core::ChatList>>,
    /// Chat name per JID, computed with the chats on a worker thread, so
    /// redrawing the list does no database lookups on the UI thread.
    names: RefCell<std::collections::HashMap<String, String>>,
    /// The same for who wrote the groups' last messages.
    senders: RefCell<std::collections::HashMap<String, String>>,
    /// Unsent composer text per chat.
    drafts: RefCell<std::collections::HashMap<String, String>>,
    drafts_first: Cell<bool>,
    /// Bumped per reload / per search, so late worker results are dropped.
    reload_generation: Cell<u64>,
    search_generation: Cell<u64>,
    /// Return was pressed in the search, and nothing found yet: the first that is.
    open_when_found: Cell<bool>,
    /// The next redraw replaces every row, not only the changed ones.
    rebuild_all: Cell<bool>,
    /// These pages do not show the latest: built when they are next shown.
    calls_old: Cell<bool>,
    communities_old: Cell<bool>,
    /// How many chats the list holds: at the start only what fits on the
    /// screen, so that it is there at once.
    rows: Cell<usize>,
}

/// More than fit on the screen at the start; and how many follow at a time.
const FIRST_ROWS: usize = 24;

/// The chat searched, if only one, and the text.
type SearchKey = (Option<String>, String);

/// One row of the chat list.
#[derive(Clone, PartialEq)]
pub enum SideEntry {
    /// `sender`: who wrote the last message, in a group.
    Chat { chat: Box<ChatSummary>, name: String, sender: Option<String> },
    /// Found in the address book, without a chat above.
    Contact(serpents_core::SavedContact),
    /// A message search hit: opens its chat at the message. `title`: the chat,
    /// or who wrote it when one chat is searched.
    Hit { chat: String, id: String, ts: i64, title: String, text: String, query: String },
    /// No message found in the chat.
    Nothing,
}

/// The chat list's fixed filters: name, label.
fn fixed_filters(backend: &dyn Backend) -> Vec<(&'static str, String)> {
    let mut filters = vec![("all", fl!("filter-all")), ("unread", fl!("filter-unread"))];
    if backend.has_favourites() {
        filters.push(("favourites", fl!("filter-favourites")));
    }
    if backend.groups().is_some() {
        filters.push(("groups", fl!("filter-groups")));
    }
    filters.push(("archived", fl!("filter-archived")));
    filters
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new();
    s.set_vexpand(true);
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_child(Some(child));
    s
}

fn list() -> gtk::ListBox {
    let l = gtk::ListBox::new();
    l.add_css_class("navigation-sidebar");
    l.set_selection_mode(gtk::SelectionMode::Single);
    l
}

/// Says that there is nothing in `list`: not a row, which one could click or select. It is
/// shown for as long as there are no rows.
fn nothing_in(list: &gtk::ListBox, title: &str, description: Option<&str>, icon: &str) {
    let page = adw::StatusPage::builder().title(title).icon_name(icon).build();
    page.set_description(description);
    list.set_placeholder(Some(&page));
}

fn page_with_button(label: &str, action: &str, list: &gtk::ListBox) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let button = gtk::Button::with_label(label);
    button.set_action_name(Some(action));
    button.add_css_class("pill");
    button.set_margin_start(12);
    button.set_margin_end(12);
    button.set_margin_top(6);
    b.append(&button);
    b.append(&scrolled(list));
    b
}

impl Sidebar {
    /// Only with what `backend` can do.
    pub fn new(backend: &dyn Backend) -> Self {
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(crate::app_name(), "")));
        let new_menu = gio::Menu::new();
        new_menu.append(Some(&fl!("new-chat")), Some("app.new-chat"));
        let change_groups = backend.groups().is_some_and(|g| g.can_change_groups());
        if change_groups {
            new_menu.append(Some(&fl!("new-group")), Some("app.new-group"));
        }
        if backend.communities().is_some() {
            new_menu.append(Some(&fl!("new-community")), Some("app.new-community"));
        }
        if change_groups {
            new_menu.append(Some(&fl!("join-group-by-link")), Some("app.join-group"));
        }
        let new_button = gtk::MenuButton::builder().icon_name("list-add-symbolic").menu_model(&new_menu).tooltip_text(fl!("new")).build();
        util::tint(&new_button, "green");
        header.pack_start(&new_button);

        let mut main_menu = Vec::new();
        if backend.stars().is_some() {
            main_menu.push(Entry::new(fl!("starred-messages"), "starred-symbolic", "yellow", "app.starred"));
        }
        if backend.folders().is_some() {
            main_menu.push(Entry::new(fl!("chat-lists"), "view-list-symbolic", "green", "app.lists"));
        }
        main_menu.extend([
            Entry::new(fl!("settings"), "emblem-system-symbolic", "blue", "app.preferences"),
            Entry::new(fl!("about-app", app = crate::app_name()), "help-about-symbolic", "teal", "app.about"),
            Entry::new(fl!("log-out"), "system-log-out-symbolic", "orange", "app.logout"),
            Entry::new(fl!("quit"), "application-exit-symbolic", "red", "app.quit"),
        ]);
        let menu_button = gtk::MenuButton::builder().icon_name("open-menu-symbolic").primary(true).build();
        // Its widgets are made when it is first opened.
        menu_button.set_create_popup_func(move |b| {
            if b.popover().is_none() {
                b.set_popover(Some(&crate::icon_menu::popover(&main_menu)));
            }
        });
        header.pack_end(&menu_button);

        let stack = adw::ViewStack::new();

        // --- Chats
        let search = gtk::SearchEntry::builder().placeholder_text(fl!("search-chats-placeholder")).build();
        search.set_hexpand(true);
        let search_chip = adw::Bin::new();
        search_chip.set_valign(gtk::Align::Center);
        search_chip.set_visible(false);
        // Looks like one entry, with room for the chat's picture.
        let search_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        search_bar.add_css_class("search-bar");
        search_bar.set_margin_start(12);
        search_bar.set_margin_end(12);
        search_bar.append(&search_chip);
        search_bar.append(&search);
        // Labels in full: what does not fit is scrolled to.
        let filter = adw::ToggleGroup::builder().can_shrink(false).build();
        for (name, label) in fixed_filters(backend) {
            filter.add(adw::Toggle::builder().name(name).label(label).build());
        }
        filter.set_active_name(Some("all"));
        filter.add_css_class("round");
        filter.set_margin_start(12);
        filter.set_margin_end(12);
        let chat_model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let chat_selection = gtk::SingleSelection::builder()
            .model(&chat_model)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let chat_list = gtk::ListView::new(Some(chat_selection.clone()), None::<gtk::ListItemFactory>);
        chat_list.add_css_class("navigation-sidebar");
        let chats_page = gtk::Box::new(gtk::Orientation::Vertical, 6);
        chats_page.append(&search_bar);
        let sync = SyncCard::new();
        sync.root.set_margin_start(12);
        sync.root.set_margin_end(12);
        chats_page.append(&sync.root);
        let filters = gtk::ScrolledWindow::builder().child(&filter).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).build();
        // A mouse wheel only turns up and down.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        wheel.connect_scroll(glib::clone!(
            #[weak] filters,
            #[upgrade_or] glib::Propagation::Proceed,
            move |wheel, _, by| {
                if by == 0.0 {
                    return glib::Propagation::Proceed;
                }
                let step = if wheel.unit() == gtk::gdk::ScrollUnit::Wheel { 60.0 } else { 1.0 };
                let at = filters.hadjustment();
                at.set_value(at.value() + by * step);
                glib::Propagation::Stop
            }
        ));
        filters.add_controller(wheel);
        chats_page.append(&filters);
        chats_page.append(&scrolled(&chat_list));
        stack.add_titled_with_icon(&chats_page, Some("chats"), &fl!("tab-chats"), "user-available-symbolic");

        let calls_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        calls_box.set_margin_bottom(12);
        let calls_page = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let call_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        call_buttons.set_homogeneous(true);
        call_buttons.set_margin_start(12);
        call_buttons.set_margin_end(12);
        call_buttons.set_margin_top(6);
        for (label, action) in [(fl!("new-call-link"), "app.new-call-link"), (fl!("join-call-link"), "app.join-call-link")] {
            let b = gtk::Button::with_label(&label);
            b.set_action_name(Some(action));
            b.add_css_class("pill");
            call_buttons.append(&b);
        }
        call_buttons.set_visible(backend.calls().is_some_and(|c| c.abilities().links));
        calls_page.append(&call_buttons);
        calls_page.append(&scrolled(&calls_box));
        if backend.calls().is_some() {
            stack.add_titled_with_icon(&calls_page, Some("calls"), &fl!("tab-calls"), "call-start-symbolic");
        }

        let status_list = list();
        let status_page = page_with_button(&fl!("post-text-status", stories = serpents_core::service::stories()), "app.post-status", &status_list);
        let media_status = gtk::Button::with_label(&fl!("post-media-status", stories = serpents_core::service::stories()));
        media_status.set_action_name(Some("app.post-media-status"));
        media_status.add_css_class("pill");
        media_status.set_margin_start(12);
        media_status.set_margin_end(12);
        status_page.insert_child_after(&media_status, status_page.first_child().as_ref());
        if backend.stories().is_some() {
            stack.add_titled_with_icon(&status_page, Some("status"), &fl!("tab-status", stories = serpents_core::service::stories()), "radio-checked-symbolic");
        }

        let channel_list = list();
        let channel_page = page_with_button(&fl!("follow-channel"), "app.follow-channel", &channel_list);
        if backend.channels().is_some() {
            stack.add_titled_with_icon(&channel_page, Some("channels"), &fl!("tab-channels"), "network-wireless-symbolic");
        }

        let community_list = list();
        // A thin line between one community (with its groups) and the next.
        community_list.set_header_func(|row, before| {
            let line = before.filter(|_| row.widget_name().starts_with("community:")).map(|_| {
                let line = gtk::Separator::new(gtk::Orientation::Horizontal);
                line.add_css_class("tree-line");
                line
            });
            row.set_header(line.as_ref());
        });
        let community_page = page_with_button(&fl!("new-community"), "app.new-community", &community_list);
        if backend.communities().is_some() {
            stack.add_titled_with_icon(&community_page, Some("communities"), &fl!("tab-communities"), "system-users-symbolic");
        }

        let switcher = adw::ViewSwitcherBar::builder().stack(&stack).reveal(stack.pages().n_items() > 1).build();
        let root = adw::ToolbarView::new();
        root.add_top_bar(&header);
        root.set_content(Some(&stack));
        root.add_bottom_bar(&switcher);

        Self {
            root,
            header,
            switcher,
            stack,
            search,
            sync,
            search_in: RefCell::default(),
            search_chip,
            found: RefCell::default(),
            filter,
            chat_list,
            chat_model,
            chat_selection,
            selecting: Cell::new(false),
            to_top: Cell::new(false),
            calls_box,
            status_list,
            channel_list,
            community_list,
            community_groups: RefCell::default(),
            community_loading: RefCell::default(),
            community_failed: RefCell::default(),
            collapsed: RefCell::default(),
            chats: RefCell::new(Vec::new()),
            contacts: RefCell::default(),
            names: RefCell::default(),
            senders: RefCell::default(),
            drafts: RefCell::default(),
            drafts_first: Cell::new(serpents_core::Config::default_for_user().appearance.drafts_first),
            reload_generation: Cell::new(0),
            rebuild_all: Cell::new(false),
            open_when_found: Cell::new(false),
            calls_old: Cell::new(true),
            communities_old: Cell::new(true),
            rows: Cell::new(FIRST_ROWS),
            search_generation: Cell::new(0),
            lists: RefCell::new(Vec::new()),
        }
    }

    /// Builds chat rows on demand; a click (selection) opens the chat.
    fn connect_chat_list(&self, ui: &Rc<Ui>) {
        self.chat_list.set_factory(Some(&factory(ui)));


        self.chat_selection.connect_selection_changed(glib::clone!(
            #[weak] ui,
            move |sel, _, _| {
                if ui.sidebar.selecting.get() {
                    return;
                }
                let Some(obj) = sel.selected_item().and_downcast::<glib::BoxedAnyObject>() else { return };
                let entry = obj.borrow::<SideEntry>().clone();
                open_entry(&ui, &entry);
            }
        ));
        // Return (or a double click) on what is selected already: a message that
        // was found is shown once more.
        self.chat_list.connect_activate(glib::clone!(
            #[weak] ui,
            move |list, pos| {
                let Some(obj) = list.model().and_then(|m| m.item(pos)).and_downcast::<glib::BoxedAnyObject>() else { return };
                let entry = obj.borrow::<SideEntry>().clone();
                if matches!(entry, SideEntry::Hit { .. }) {
                    open_entry(&ui, &entry);
                }
            }
        ));
    }

    /// Replaces the list's entries in one change, keeping the scroll position
    /// and the open chat selected.
    fn set_chat_entries(&self, ui: &Ui, entries: Vec<SideEntry>) {
        let position = if self.to_top.replace(false) { 0.0 } else { self.scroll_position() };
        // Only the rows that changed are replaced: the list keeps about 200 rows
        // built, and rebuilding them all for one new message took a tenth of a
        // second. (After the chat lists changed, every row's menu differs.)
        let old: Vec<glib::BoxedAnyObject> =
            (0..self.chat_model.n_items()).filter_map(|i| self.chat_model.item(i).and_downcast()).collect();
        let (prefix, suffix) = if self.rebuild_all.replace(false) {
            (0, 0)
        } else {
            let same = |o: &glib::BoxedAnyObject, n: &SideEntry| *o.borrow::<SideEntry>() == *n;
            let prefix = old.iter().zip(&entries).take_while(|(o, n)| same(o, n)).count();
            let rest = old.len().min(entries.len()) - prefix;
            let suffix = old.iter().rev().zip(entries.iter().rev()).take(rest).take_while(|(o, n)| same(o, n)).count();
            (prefix, suffix)
        };
        let changed = entries.len() - prefix - suffix;
        let items: Vec<glib::BoxedAnyObject> =
            entries.into_iter().skip(prefix).take(changed).map(glib::BoxedAnyObject::new).collect();
        self.selecting.set(true);
        let removed = (old.len() - prefix - suffix) as u32;
        if removed > 0 || !items.is_empty() {
            self.chat_model.splice(prefix as u32, removed, &items);
        }
        self.select_current(ui);
        self.selecting.set(false);
        self.scroll_back(position);
    }

    fn scroll_position(&self) -> f64 {
        self.chat_list.vadjustment().map_or(0.0, |a| a.value())
    }

    /// After a change of the list: back to where it was.
    fn scroll_back(&self, position: f64) {
        if position < 1.0 {
            // The top stays the top. The list itself would keep the row that was
            // first in place, and a chat that moves up would be out of sight
            // above it; it does that when it is next laid out, which setting the
            // adjustment before (to the 0 it still has) does not prevent.
            if self.chat_model.n_items() > 0 {
                self.chat_list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
        } else if let Some(adj) = self.chat_list.vadjustment() {
            glib::idle_add_local_once(move || adj.set_value(position));
        }
    }

    /// Highlights the open chat (code, not a click: opens nothing).
    pub fn select_current(&self, ui: &Ui) {
        let current = ui.chat.current();
        // One of the messages found in it: that stays the selected one.
        if let Some(obj) = self.chat_selection.selected_item().and_downcast::<glib::BoxedAnyObject>()
            && matches!(&*obj.borrow::<SideEntry>(), SideEntry::Hit { chat, .. } if Some(chat) == current.as_ref())
        {
            return;
        }
        let pos = (0..self.chat_model.n_items()).find(|&i| {
            self.chat_model.item(i).and_downcast::<glib::BoxedAnyObject>().is_some_and(|o| {
                matches!(&*o.borrow::<SideEntry>(), SideEntry::Chat { chat, .. } if Some(&chat.jid) == current.as_ref())
            })
        });
        let was = self.selecting.replace(true);
        self.chat_selection.set_selected(pos.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.selecting.set(was);
    }

    /// No chats: none yet, or not read yet.
    pub fn is_empty(&self) -> bool {
        self.chats.borrow().is_empty()
    }

    fn open_first(&self, ui: &Rc<Ui>) -> bool {
        let first = self.chat_model.item(0).and_downcast::<glib::BoxedAnyObject>().map(|o| o.borrow::<SideEntry>().clone());
        let Some(entry) = first.filter(|e| *e != SideEntry::Nothing) else { return false };
        open_entry(ui, &entry);
        ui.chat.focus_composer();
        true
    }

    pub fn connect(&self, ui: &Rc<Ui>) {
        self.filter.connect_active_name_notify(glib::clone!(
            #[strong] ui,
            move |_| {
                ui.sidebar.to_top.set(true);
                ui.sidebar.render_chats(&ui);
            }
        ));
        self.search.connect_changed(glib::clone!(
            #[strong] ui,
            move |_| ui.sidebar.open_when_found.set(false)
        ));
        self.search.connect_search_changed(glib::clone!(
            #[strong] ui,
            move |_| {
                ui.sidebar.to_top.set(true);
                ui.sidebar.render_chats(&ui);
            }
        ));
        // Return opens the first of what was found; also if it is pressed before the list
        // has followed what was typed.
        self.search.connect_activate(glib::clone!(
            #[strong] ui,
            move |search| {
                if search.text().trim().is_empty() {
                    return;
                }
                ui.sidebar.render_chats(&ui);
                // Messages are still being looked for.
                let waits = ui.sidebar.one_chat_found() || !ui.sidebar.open_first(&ui);
                ui.sidebar.open_when_found.set(waits);
            }
        ));
        // Escape ends the search.
        self.search.connect_stop_search(glib::clone!(
            #[strong] ui,
            move |search| {
                search.set_text("");
                ui.sidebar.search_only(&ui, None);
                ui.chat.focus_composer();
            }
        ));
        // Backspace before the text removes the chat from the search bar.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[strong] ui,
            move |_, key, _, _| {
                let sidebar = &ui.sidebar;
                if key == gtk::gdk::Key::BackSpace && sidebar.search.text().is_empty() && sidebar.search_in.borrow().is_some() {
                    sidebar.search_only(&ui, None);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        self.search.add_controller(keys);
        self.connect_chat_list(ui);
        self.channel_list.connect_row_activated(glib::clone!(
            #[strong] ui,
            move |_, row| {
                ui.chat.open_channel(&ui, &row.widget_name(), &row.tooltip_text().unwrap_or_default());
            }
        ));
        self.community_list.connect_row_activated(glib::clone!(
            #[strong] ui,
            move |_, row| {
                let name = row.widget_name();
                if let Some(community) = name.strip_prefix("community:") {
                    ui.sidebar.toggle_community(&ui, community);
                } else if let Some((community, group)) = name.strip_prefix("group:").and_then(|g| g.split_once('|')) {
                    ui.sidebar.open_community_group(&ui, community, group);
                }
            }
        ));
        self.status_list.connect_row_activated(glib::clone!(
            #[strong] ui,
            move |_, row| crate::status_view::open(&ui, &row.widget_name())
        ));
        self.stack.connect_visible_child_name_notify(glib::clone!(
            #[strong] ui,
            move |s| match s.visible_child_name().as_deref() {
                Some("channels") => ui.sidebar.reload_channels(&ui),
                Some("status") => ui.sidebar.reload_status(&ui),
                _ => ui.sidebar.page_shown(&ui),
            }
        ));

        let post = gio::SimpleAction::new("post-status", None);
        post.connect_activate(glib::clone!(
            #[strong] ui,
            move |_, _| dialogs::post_status(&ui)
        ));
        ui.window.application().expect("app").add_action(&post);
    }

    /// Rebuilds the filter bar: fixed filters plus one toggle per custom list.
    pub fn reload_lists(&self, ui: &Rc<Ui>) {
        let active = self.filter.active_name().map(|s| s.to_string()).unwrap_or_else(|| "all".into());
        let lists = ui.backend.folders().map(|f| f.lists()).unwrap_or_default();
        self.filter.remove_all();
        for (name, label) in fixed_filters(&*ui.backend) {
            self.filter.add(adw::Toggle::builder().name(name).label(label).build());
        }
        for l in &lists {
            self.filter.add(adw::Toggle::builder().name(format!("list:{}", l.id)).label(&l.name).build());
        }
        let still_there = active == "all" || fixed_filters(&*ui.backend).iter().any(|(n, _)| *n == active) || lists.iter().any(|l| format!("list:{}", l.id) == active);
        self.filter.set_active_name(Some(if still_there { active.as_str() } else { "all" }));
        *self.lists.borrow_mut() = lists;
        self.rebuild_all.set(true);
        self.render_chats(ui);
    }

    /// Re-reads chats, lists and chat names on a worker thread, then redraws.
    pub fn reload(&self, ui: &Rc<Ui>) {
        let generation = self.reload_generation.get() + 1;
        self.reload_generation.set(generation);
        let store = ui.backend.shared_store();
        // Begun at once, not when the main loop gets to it.
        let store2 = store.clone();
        let job = gio::spawn_blocking(move || {
            let chats = store.chats().unwrap_or_default();
            let all = store.names().ok();
            // The chats without messages are named after the list is there:
            // there are many, and they only show in a search.
            let names = chats
                .iter()
                .filter(|c| !(c.empty && c.kind == ChatKind::Direct))
                .map(|c| (c.jid.clone(), chat_name(&store, all.as_ref(), c)))
                .collect();
            let senders = chats
                .iter()
                .filter_map(|c| c.preview_sender.clone())
                .map(|s| {
                    let name = short_name(&store, &s);
                    (s, name)
                })
                .collect();
            (chats, senders, store.lists().unwrap_or_default(), names, store.drafts().unwrap_or_default(), all)
        });
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                let Ok((chats, senders, lists, names, drafts, all)) = job.await else { return };
                let sidebar = &ui.sidebar;
                if sidebar.reload_generation.get() != generation {
                    return; // a newer reload is under way
                }
                let empty: Vec<ChatSummary> = chats.iter().filter(|c| c.empty && c.kind == ChatKind::Direct).cloned().collect();
                *sidebar.chats.borrow_mut() = chats;
                *sidebar.lists.borrow_mut() = lists;
                *sidebar.names.borrow_mut() = names;
                *sidebar.senders.borrow_mut() = senders;
                *sidebar.drafts.borrow_mut() = drafts;
                sidebar.sort(&mut sidebar.chats.borrow_mut());
                sidebar.render_chats(&ui);
                sidebar.render_calls(&ui);
                sidebar.community_failed.borrow_mut().clear();
                sidebar.render_communities(&ui);
                // For the search: the names left out above, and the address book.
                let job = gio::spawn_blocking(move || {
                    let names: Vec<_> =
                        empty.iter().map(|c| (c.jid.clone(), chat_name(&store2, all.as_ref(), c))).collect();
                    // Ourselves: that chat is called "Note to self".
                    let mut contacts = store2.saved_contacts().unwrap_or_default();
                    // After those saved, who is known by the name they chose only.
                    contacts.extend(store2.names().map(|n| n.strangers()).unwrap_or_default());
                    contacts.retain(|c| !store2.is_me(&c.jid));
                    (names, contacts)
                });
                let Ok((names, contacts)) = job.await else { return };
                let sidebar = &ui.sidebar;
                if sidebar.reload_generation.get() != generation {
                    return;
                }
                for (jid, name) in names {
                    sidebar.names.borrow_mut().entry(jid).or_insert(name);
                }
                *sidebar.contacts.borrow_mut() = contacts;
                if !sidebar.search.text().is_empty() {
                    sidebar.render_chats(&ui);
                }
            }
        ));
    }

    /// A chat's name from the cache (looked up and cached if new).
    fn name_of(&self, ui: &Ui, c: &ChatSummary) -> String {
        if let Some(n) = self.names.borrow().get(&c.jid) {
            return n.clone();
        }
        let n = display_name(ui, c);
        self.names.borrow_mut().insert(c.jid.clone(), n.clone());
        n
    }

    /// A sender's name for the list, from the cache (looked up if new).
    fn sender_of(&self, ui: &Ui, sender: &str) -> String {
        self.senders.borrow_mut().entry(sender.to_string()).or_insert_with(|| short_name(ui.backend.store(), sender)).clone()
    }

    pub fn update_chat(&self, ui: &Rc<Ui>, chat: &ChatSummary) {
        {
            let mut chats = self.chats.borrow_mut();
            match chats.iter_mut().find(|c| c.jid == chat.jid) {
                Some(c) => *c = chat.clone(),
                None => chats.push(chat.clone()),
            }
            // The name may have changed with the update.
            self.names.borrow_mut().remove(&chat.jid);
            self.sort(&mut chats);
        }
        // Nothing about another chat shows among the messages found in one.
        if self.one_chat_found() && self.search_in.borrow().as_deref() != Some(chat.jid.as_str()) {
            return;
        }
        // While searching, hits follow the chats: rebuild as usual.
        if !self.search.text().is_empty() {
            return self.render_chats(ui);
        }
        // Otherwise only this chat's row changes (or moves): rebuilding every
        // row for one unread badge stalled the window for a quarter second.
        let entries = self.chat_entries(ui);
        let jid_of = |e: &SideEntry| match e {
            SideEntry::Chat { chat, .. } => chat.jid.clone(),
            SideEntry::Contact(c) => format!("contact:{}", c.jid),
            SideEntry::Hit { chat, id, .. } => format!("hit:{chat}:{id}"),
            SideEntry::Nothing => "nothing".into(),
        };
        let old: Vec<String> = (0..self.chat_model.n_items())
            .filter_map(|i| self.chat_model.item(i).and_downcast::<glib::BoxedAnyObject>())
            .map(|o| jid_of(&o.borrow::<SideEntry>()))
            .collect();
        let new: Vec<String> = entries.iter().map(jid_of).collect();
        let old_pos = old.iter().position(|j| *j == chat.jid);
        let new_pos = new.iter().position(|j| *j == chat.jid);
        let without = |v: &[String]| v.iter().filter(|j| **j != chat.jid).cloned().collect::<Vec<_>>();
        if without(&old) != without(&new) {
            return self.set_chat_entries(ui, entries);
        }
        let Some(entry) = entries.into_iter().find(|e| jid_of(e) == chat.jid) else {
            // Filtered out now.
            if let Some(i) = old_pos {
                self.selecting.set(true);
                self.chat_model.remove(i as u32);
                self.selecting.set(false);
            }
            return;
        };
        let item = glib::BoxedAnyObject::new(entry);
        let position = self.scroll_position();
        self.selecting.set(true);
        match (old_pos, new_pos) {
            (Some(o), Some(n)) if o == n => self.chat_model.splice(o as u32, 1, &[item]),
            (Some(o), Some(n)) => {
                self.chat_model.remove(o as u32);
                self.chat_model.insert(n as u32, &item);
            }
            (None, Some(n)) => self.chat_model.insert(n as u32, &item),
            _ => {}
        }
        self.select_current(ui);
        self.selecting.set(false);
        self.scroll_back(position);
    }

    pub fn draft(&self, chat: &str) -> Option<String> {
        self.drafts.borrow().get(chat).cloned()
    }

    /// Notes a chat's unsent text and redraws its row. Returns whether it changed.
    pub fn set_draft(&self, ui: &Rc<Ui>, chat: &str, text: &str) -> bool {
        let changed = {
            let mut drafts = self.drafts.borrow_mut();
            if text.trim().is_empty() {
                drafts.remove(chat).is_some()
            } else {
                drafts.insert(chat.to_string(), text.to_string()).as_deref() != Some(text)
            }
        };
        if changed {
            let summary = self.chats.borrow().iter().find(|c| c.jid == chat).cloned();
            match summary.filter(|_| self.drafts_first.get()) {
                // It may move.
                Some(c) => self.update_chat(ui, &c),
                None => self.refresh_row(ui, chat),
            }
        }
        changed
    }

    pub fn drafts_first(&self) -> bool {
        self.drafts_first.get()
    }

    /// Whether chats with a draft come right after the pinned ones: at once, and saved.
    pub fn set_drafts_first(&self, ui: &Rc<Ui>, on: bool) {
        if self.drafts_first.replace(on) == on {
            return;
        }
        let mut config = serpents_core::Config::default_for_user();
        config.appearance.drafts_first = on;
        if let Err(e) = config.save_appearance() {
            ui.fail(fl!("could-not-save"), e);
        }
        self.sort(&mut self.chats.borrow_mut());
        self.render_chats(ui);
    }

    /// The pinned chats, then those with a draft if they are to be on top, and the rest.
    fn sort(&self, chats: &mut [ChatSummary]) {
        chats.sort_by(ChatSummary::list_order);
        if self.drafts_first.get() {
            let drafts = self.drafts.borrow();
            chats.sort_by_key(|c| (c.pinned == 0, c.pinned == 0 && !drafts.contains_key(&c.jid)));
        }
    }

    /// Rebuilds one chat's row in place (same data, e.g. a draft shown or hidden).
    pub fn refresh_row(&self, ui: &Ui, jid: &str) {
        let found = (0..self.chat_model.n_items()).find_map(|i| {
            let obj = self.chat_model.item(i).and_downcast::<glib::BoxedAnyObject>()?;
            let entry = obj.borrow::<SideEntry>();
            match &*entry {
                SideEntry::Chat { chat, name, sender } if chat.jid == jid => Some((i, chat.clone(), name.clone(), sender.clone())),
                _ => None,
            }
        });
        let Some((pos, chat, name, sender)) = found else { return };
        self.selecting.set(true);
        self.chat_model.splice(pos, 1, &[glib::BoxedAnyObject::new(SideEntry::Chat { chat, name, sender })]);
        self.select_current(ui);
        self.selecting.set(false);
    }

    /// Whether a chat is left out of the list: one person's, with no messages.
    /// Not the open one, nor what we began to write to or pinned.
    fn unwritten(&self, ui: &Ui, c: &ChatSummary) -> bool {
        c.empty && c.kind == ChatKind::Direct && c.pinned == 0 && ui.chat.current().as_ref() != Some(&c.jid) && self.draft(&c.jid).is_none()
    }

    /// The chat rows the current filter and search show, in order.
    fn chat_entries(&self, ui: &Rc<Ui>) -> Vec<SideEntry> {
        let filter = self.filter.active_name().map(|s| s.to_string()).unwrap_or_else(|| "all".into());
        self.matching(ui, &self.search.text(), &filter)
    }

    /// Chats and people with `query` in their names, among those `filter` lets through; all
    /// without a query.
    pub fn matching(&self, ui: &Rc<Ui>, query: &str, filter: &str) -> Vec<SideEntry> {
        let query = query.to_lowercase();
        let list_members: Option<Vec<String>> = filter
            .strip_prefix("list:")
            .and_then(|id| self.lists.borrow().iter().find(|l| l.id == id).map(|l| l.chats.clone()));
        // Who calls themselves like this, but is in the list by their number.
        let contacts = self.contacts.borrow();
        let called: std::collections::HashSet<&str> =
            contacts.iter().filter(|c| !query.trim().is_empty() && c.is_called(query.trim())).map(|c| c.jid.as_str()).collect();
        let mut entries = Vec::new();
        for c in self.chats.borrow().iter() {
            if matches!(c.kind, ChatKind::Community | ChatKind::Status | ChatKind::Newsletter) {
                continue;
            }
            let keep = match filter {
                "unread" => c.unread > 0 && !c.archived,
                "favourites" => c.favourite,
                "groups" => c.kind == ChatKind::Group && !c.archived,
                "archived" => c.archived,
                _ if list_members.is_some() => list_members.as_ref().is_some_and(|m| m.contains(&c.jid)),
                _ => !c.archived,
            };
            // Nothing written yet: only when searched for, or put in this list.
            if query.is_empty() && matches!(filter, "all" | "unread" | "archived") && self.unwritten(ui, c) {
                continue;
            }
            let name = self.name_of(ui, c);
            if !keep || (!query.is_empty() && !name.to_lowercase().contains(&query) && !called.contains(c.jid.as_str())) {
                continue;
            }
            let sender = c.preview_sender.as_deref().map(|s| self.sender_of(ui, s));
            entries.push(SideEntry::Chat { chat: Box::new(c.clone()), name, sender });
        }
        // Then the rest of the address book: never written to, or archived.
        if !query.trim().is_empty() && filter == "all" {
            let shown: std::collections::HashSet<String> = entries
                .iter()
                .filter_map(|e| match e {
                    SideEntry::Chat { chat, .. } => Some(chat.jid.clone()),
                    _ => None,
                })
                .collect();
            let (saved, strangers): (Vec<_>, Vec<_>) =
                contacts.iter().filter(|c| !shown.contains(&c.jid) && c.matches(query.trim())).cloned().partition(|c| c.chosen.is_empty());
            // Not so many that the messages found are far below.
            entries.extend(saved.into_iter().chain(strangers.into_iter().take(STRANGERS)).map(SideEntry::Contact));
        }
        entries
    }

    /// Builds every row of the chat list anew (the pictures got another size).
    pub fn rebuild_chats(&self, ui: &Rc<Ui>) {
        self.rebuild_all.set(true);
        self.render_chats(ui);
    }

    /// Whether the list shows what was found in one chat, not the chats.
    fn one_chat_found(&self) -> bool {
        self.search_in.borrow().is_some() && !self.search.text().trim().is_empty()
    }

    fn render_chats(&self, ui: &Rc<Ui>) {
        let query = self.search.text().trim().to_lowercase();
        let only = self.search_in.borrow().clone();
        let one_chat = self.one_chat_found();
        self.filter.set_visible(!one_chat);
        let generation = self.search_generation.get() + 1;
        self.search_generation.set(generation);
        let searches = one_chat || (only.is_none() && query.len() >= MESSAGES_FROM);
        let key: SearchKey = (only, query);
        // What the same search found before stays until the new answer.
        let known = searches && self.found.borrow().0 == key;
        if !one_chat || known {
            let mut entries = if one_chat { Vec::new() } else { self.chat_entries(ui) };
            if known {
                entries.extend(self.found.borrow().1.iter().cloned());
            }
            if entries.len() > self.rows.get() {
                entries.truncate(self.rows.get());
                // The next ones between frames.
                glib::timeout_add_local_once(std::time::Duration::from_millis(20), glib::clone!(
                    #[weak] ui,
                    move || {
                        ui.sidebar.rows.set(ui.sidebar.rows.get().saturating_add(FIRST_ROWS));
                        ui.sidebar.render_chats(&ui);
                    }
                ));
            }
            self.set_chat_entries(ui, entries);
        }
        if !searches {
            self.found.replace(Default::default());
            return;
        }
        // Messages below the matching chats: a scan of them all, so on a worker
        // thread; added once ready, if the search is still the same.
        let store = ui.backend.shared_store();
        glib::spawn_future_local(glib::clone!(
            #[strong] ui,
            async move {
                let job = gio::spawn_blocking(move || {
                    let (only, query) = &key;
                    let mut hits = find_messages(&store, only.as_deref(), query);
                    if one_chat && hits.is_empty() {
                        hits.push(SideEntry::Nothing);
                    }
                    (key, hits)
                });
                let Ok(found) = job.await else { return };
                let sidebar = &ui.sidebar;
                if sidebar.search_generation.get() != generation {
                    return; // the search or the list changed meanwhile
                }
                let mut entries = if one_chat { Vec::new() } else { sidebar.chat_entries(&ui) };
                entries.extend(found.1.iter().cloned());
                sidebar.found.replace(found);
                sidebar.set_chat_entries(&ui, entries);
                if sidebar.open_when_found.replace(false) {
                    sidebar.open_first(&ui);
                }
            }
        ));
    }

    /// Searches only `chat`, whose picture goes into the search bar, or
    /// (`None`) everything again.
    fn search_only(&self, ui: &Rc<Ui>, chat: Option<&str>) {
        if self.search_in.replace(chat.map(str::to_string)).as_deref() == chat {
            return;
        }
        let chip = chat.map(|jid| search_chip(ui, jid));
        self.search_chip.set_child(chip.as_ref());
        self.search_chip.set_visible(chip.is_some());
        self.search.set_placeholder_text(Some(&if chat.is_some() { fl!("search-chat-placeholder") } else { fl!("search-chats-placeholder") }));
        self.to_top.set(true);
        self.render_chats(ui);
    }

    /// Another chat was opened: the search in the one before is over.
    pub fn chat_opened(&self, ui: &Rc<Ui>, jid: &str, previous: Option<&str>) {
        // One without messages is in the list only while it is open.
        let empty = self.chats.borrow().iter().any(|c| c.empty && (c.jid == jid || Some(c.jid.as_str()) == previous));
        if empty {
            // Later: this may be the list's own selection changing.
            glib::idle_add_local_once(glib::clone!(
                #[strong] ui,
                move || ui.sidebar.render_chats(&ui)
            ));
        }
        let other = self.search_in.borrow().as_deref().is_some_and(|only| only != jid);
        if other {
            self.leave_search(ui);
        }
    }

    /// Ends a search in one chat (it was closed, or another one opened).
    pub fn leave_search(&self, ui: &Rc<Ui>) {
        if self.search_in.borrow().is_some() {
            self.search.set_text("");
            self.search_only(ui, None);
        }
    }

    /// The Calls page: favourite contacts and groups (one click to call), then
    /// recent calls, newest first.
    ///
    /// Only while it is shown; else once it is (see [`Self::page_shown`]).
    pub fn render_calls(&self, ui: &Rc<Ui>) {
        self.calls_old.set(true);
        self.page_shown(ui);
    }

    /// Builds the calls or communities page if that is the one shown and
    /// something changed since.
    fn page_shown(&self, ui: &Rc<Ui>) {
        match self.stack.visible_child_name().as_deref() {
            Some("calls") if self.calls_old.replace(false) => self.build_calls(ui),
            Some("communities") if self.communities_old.replace(false) => self.build_communities(ui),
            _ => {}
        }
    }

    fn build_calls(&self, ui: &Rc<Ui>) {
        while let Some(child) = self.calls_box.first_child() {
            self.calls_box.remove(&child);
        }
        let heading = |text: &str| {
            let l = gtk::Label::new(Some(text));
            l.add_css_class("heading");
            l.set_xalign(0.0);
            l.set_margin_start(18);
            l.set_margin_top(12);
            l
        };

        let favourites_title = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = heading(&fl!("favourites"));
        title.set_hexpand(true);
        favourites_title.append(&title);
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.set_tooltip_text(Some(&fl!("add-favourites")));
        util::tint(&add, "yellow");
        add.set_margin_end(12);
        add.set_margin_top(6);
        add.connect_clicked(glib::clone!(
            #[strong] ui,
            move |_| add_favourites(&ui)
        ));
        favourites_title.append(&add);
        self.calls_box.append(&favourites_title);
        let favourites = list();
        favourites.set_selection_mode(gtk::SelectionMode::None);
        let chats = self.chats.borrow().clone();
        let mut any = false;
        for c in chats.iter().filter(|c| c.favourite && matches!(c.kind, ChatKind::Direct | ChatKind::Group)) {
            any = true;
            let name = self.name_of(ui, c);
            let row = adw::ActionRow::builder().title(&name).activatable(true).build();
            row.set_widget_name(&c.jid);
            row.add_prefix(&crate::avatars::chat_picture(ui, &c.jid, &name, 32));
            row.add_suffix(&call_button(ui, &c.jid, false));
            row.add_suffix(&call_button(ui, &c.jid, true));
            favourites.append(&row);
        }
        if !any {
            let hint = gtk::Label::new(Some(&fl!("favourites-hint")));
            hint.set_wrap(true);
            hint.set_xalign(0.0);
            hint.add_css_class("dim-label");
            hint.set_margin_start(18);
            hint.set_margin_end(18);
            self.calls_box.append(&hint);
        } else {
            self.calls_box.append(&favourites);
        }
        favourites.connect_row_activated(glib::clone!(
            #[strong] ui,
            move |_, row| ui.chat.open(&ui, &row.widget_name())
        ));

        self.calls_box.append(&heading(&fl!("recent-calls")));
        let calls = ui.backend.store().recent_calls(300).unwrap_or_default();
        if calls.is_empty() {
            let hint = gtk::Label::new(Some(&fl!("no-calls")));
            hint.set_xalign(0.0);
            hint.add_css_class("dim-label");
            hint.set_margin_start(18);
            self.calls_box.append(&hint);
            return;
        }
        let recent = list();
        recent.set_selection_mode(gtk::SelectionMode::None);
        for group in group_calls(&calls) {
            recent.append(&call_row(ui, group));
        }
        recent.connect_row_activated(glib::clone!(
            #[strong] ui,
            move |_, row| ui.chat.open(&ui, &row.widget_name())
        ));
        self.calls_box.append(&recent);
    }

    /// The communities as a tree: each community, folded or not, with its
    /// announcements group first, then the groups we are in, then the ones we
    /// may join.
    ///
    /// Only while it is shown, like the calls.
    fn render_communities(&self, ui: &Rc<Ui>) {
        self.communities_old.set(true);
        self.page_shown(ui);
    }

    fn build_communities(&self, ui: &Rc<Ui>) {
        clear(&self.community_list);
        let communities: Vec<ChatSummary> = self.chats.borrow().iter().filter(|c| c.kind == ChatKind::Community).cloned().collect();
        if communities.is_empty() {
            nothing_in(&self.community_list, &fl!("no-communities"), None, "system-users-symbolic");
        }
        let member_of: std::collections::HashSet<String> =
            self.chats.borrow().iter().filter(|c| c.kind == ChatKind::Group).map(|c| c.jid.clone()).collect();
        for c in &communities {
            let expanded = !self.collapsed.borrow().contains(&c.jid);
            self.community_list.append(&community_row(ui, c, &self.name_of(ui, c), expanded));
            if !expanded {
                continue;
            }
            let fetched = self.community_groups.borrow().get(&c.jid).cloned();
            let groups = match &fetched {
                Some(g) => g.clone(),
                None => {
                    self.fetch_community_groups(ui, &c.jid);
                    ui.backend.communities().map(|b| b.cached_community_groups(&c.jid)).unwrap_or_default()
                }
            };
            let member = |g: &serpents_core::CommunityGroup| g.member || member_of.contains(&g.jid);
            let mut announcements = groups.iter().filter(|g| g.announcements);
            let joined: Vec<_> = groups.iter().filter(|g| !g.announcements && member(g)).collect();
            let joinable: Vec<_> = groups.iter().filter(|g| !g.announcements && !member(g)).collect();
            if let Some(a) = announcements.next() {
                self.community_list.append(&group_row(ui, &c.jid, a, true, member(a)));
            }
            if !joined.is_empty() {
                self.community_list.append(&section_row(&fl!("community-groups-joined")));
                for g in joined {
                    self.community_list.append(&group_row(ui, &c.jid, g, false, true));
                }
            }
            if !joinable.is_empty() {
                self.community_list.append(&section_row(&fl!("community-groups-joinable")));
                for g in joinable {
                    self.community_list.append(&group_row(ui, &c.jid, g, false, false));
                }
            }
            if fetched.is_none() && self.community_loading.borrow().contains(&c.jid) {
                self.community_list.append(&section_row(&fl!("loading-groups")));
            }
        }
    }

    /// Asks the server for a community's groups, once per session.
    fn fetch_community_groups(&self, ui: &Rc<Ui>, community: &str) {
        if self.community_failed.borrow().contains(community) || !self.community_loading.borrow_mut().insert(community.to_string()) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            #[to_owned] community,
            #[strong] ui,
            async move {
                let result = async { backend.communities().supported()?.community_groups(&community).await }.await;
                ui.sidebar.community_loading.borrow_mut().remove(&community);
                match result {
                    Ok(groups) => {
                        ui.sidebar.community_groups.borrow_mut().insert(community, groups);
                    }
                    // Offline: the cached groups stay; asked again on the next reload.
                    Err(e) => {
                        log::info!("groups of community {community}: {}", e.detail());
                        ui.sidebar.community_failed.borrow_mut().insert(community);
                    }
                }
                ui.sidebar.render_communities(&ui);
            }
        ));
    }

    /// Folds a community up, or out.
    fn toggle_community(&self, ui: &Rc<Ui>, community: &str) {
        {
            let mut collapsed = self.collapsed.borrow_mut();
            if !collapsed.remove(community) {
                collapsed.insert(community.to_string());
            }
        }
        self.render_communities(ui);
    }

    /// A group we are in opens; for another, the question whether to join.
    fn open_community_group(&self, ui: &Rc<Ui>, community: &str, group: &str) {
        let member = self.chats.borrow().iter().any(|c| c.jid == group && c.kind == ChatKind::Group)
            || self.community_groups.borrow().get(community).is_some_and(|gs| gs.iter().any(|g| g.jid == group && g.member));
        if member {
            ui.chat.open(ui, group);
        } else {
            dialogs::join_community_group(ui, community, group);
        }
    }

    /// A community's group's name, as fetched for the tree.
    pub fn community_group_name(&self, community: &str, group: &str) -> Option<String> {
        self.community_groups.borrow().get(community)?.iter().find(|g| g.jid == group).map(|g| g.name.clone())
    }

    /// After joining a group: its community's groups are asked for again.
    pub fn forget_community_groups(&self, community: &str) {
        self.community_groups.borrow_mut().remove(community);
    }

    /// Everyone with status updates, once each; a click shows theirs in turn.
    pub fn reload_status(&self, ui: &Rc<Ui>) {
        clear(&self.status_list);
        let mut people = ui.backend.store().statuses_by_person(util::now()).unwrap_or_default();
        let is_new = |p: &serpents_core::PersonStatuses| p.updates.iter().any(crate::status_view::is_new);
        people.sort_by_key(|p| (!p.from_me, !is_new(p)));
        if people.is_empty() {
            nothing_in(&self.status_list, &fl!("no-status-updates", stories = serpents_core::service::stories()), None, "radio-checked-symbolic");
        }
        for p in people {
            let new = is_new(&p);
            let state = p.updates.last().filter(|m| m.key.from_me).map(|m| m.status);
            let name = if p.from_me { fl!("my-status", stories = serpents_core::service::stories()) } else { ui.backend.store().display_name(&p.who) };
            let newest = p.updates.last().map(|m| util::format_time(m.timestamp)).unwrap_or_default();
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name).as_str())
                .subtitle(match state {
                    Some(serpents_core::MessageStatus::Pending) => fl!("status-sending"),
                    Some(serpents_core::MessageStatus::Failed) => fl!("status-not-sent"),
                    _ => fl!("status-updates", count = p.updates.len(), time = newest),
                })
                .activatable(true)
                .build();
            row.set_widget_name(&p.who);
            let ring = adw::Bin::builder().child(&crate::avatars::avatar(ui, &p.who, &name, 40)).valign(gtk::Align::Center).build();
            ring.add_css_class("status-ring");
            if new {
                ring.add_css_class("new");
                let mark = gtk::Label::new(Some(&fl!("status-new")));
                mark.add_css_class("caption-heading");
                mark.add_css_class("accent");
                row.add_suffix(&mark);
            }
            row.add_prefix(&ring);
            self.status_list.append(&row);
        }
    }

    pub fn reload_channels(&self, ui: &Rc<Ui>) {
        ui.spawn(glib::clone!(
            #[strong(rename_to = backend)] ui.backend,
            async move { backend.channels().supported()?.channels().await }
        ), glib::clone!(
            #[strong(rename_to = list)] self.channel_list,
            move |_, channels| {
                clear(&list);
                if channels.is_empty() {
                    nothing_in(&list, &fl!("no-channels"), Some(&fl!("no-channels-hint")), "network-wireless-symbolic");
                }
                for ch in channels {
                    let row = adw::ActionRow::builder()
                        .title(&ch.name)
                        .subtitle(if ch.verified { fl!("channel-followers-verified", count = ch.subscribers) } else { fl!("channel-followers", count = ch.subscribers) })
                        .activatable(true)
                        .build();
                    row.set_widget_name(&ch.jid);
                    row.set_tooltip_text(Some(&ch.name));
                    row.add_prefix(&adw::Avatar::new(32, Some(&ch.name), false));
                    list.append(&row);
                }
            }
        ));
    }

    pub fn switch_to_chats(&self) {
        self.stack.set_visible_child_name("chats");
    }
}

/// [`display_name`] without `Ui`, for worker threads.
/// `names`: everyone's at once, when naming many.
pub fn chat_name(store: &serpents_core::store::Store, names: Option<&serpents_core::store::Names>, c: &ChatSummary) -> String {
    if store.is_me(&c.jid) {
        return fl!("note-to-self");
    }
    if c.has_name() {
        return c.name.clone();
    }
    match names {
        Some(names) if c.kind == ChatKind::Direct => names.display_name(&c.jid),
        _ => store.display_name(&c.jid),
    }
}


/// Who wrote a group's last message, for the narrow chat list: as they are
/// saved, else as they call themselves ("~Anna"), else their number.
fn short_name(store: &serpents_core::store::Store, sender: &str) -> String {
    if sender == serpents_core::info::ME {
        return fl!("you");
    }
    if serpents_core::service::get().trusts_own_names() {
        return store.display_name(sender);
    }
    store.saved_name(sender).or_else(|| store.push_name(sender).map(|p| format!("~{p}"))).unwrap_or_else(|| store.display_name(sender))
}

pub fn display_name(ui: &Ui, c: &ChatSummary) -> String {
    chat_name(ui.backend.store(), None, c)
}

/// A chat's name by its address, also for one without a chat.
pub fn name_of_jid(ui: &Ui, jid: &str) -> String {
    match ui.backend.store().chat(jid).ok().flatten() {
        Some(chat) => display_name(ui, &chat),
        // A group that was left and deleted.
        None if ui.backend.store().kind_of(jid) == ChatKind::Group => fl!("unknown-group"),
        None if ui.backend.store().is_me(jid) => fl!("note-to-self"),
        None => ui.backend.store().display_name(jid),
    }
}

/// A community in the tree: a fold arrow, its picture and name, and a button
/// for its details.
fn community_row(ui: &Rc<Ui>, c: &ChatSummary, name: &str, expanded: bool) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.add_css_class("community-row");
    let arrow = gtk::Image::from_icon_name(if expanded { "pan-down-symbolic" } else { "pan-end-symbolic" });
    arrow.add_css_class("dim-label");
    line.append(&arrow);
    line.append(&crate::avatars::avatar(ui, &c.jid, name, 32));
    let title = gtk::Label::new(Some(name));
    title.add_css_class("heading");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&title);
    let info = gtk::Button::from_icon_name("view-more-symbolic");
    info.add_css_class("flat");
    info.set_valign(gtk::Align::Center);
    info.set_tooltip_text(Some(&fl!("community-info")));
    info.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = jid)] c.jid,
        move |_| dialogs::community_info(&ui, &jid)
    ));
    line.append(&info);
    let row = gtk::ListBoxRow::builder().child(&line).build();
    row.set_widget_name(&format!("community:{}", c.jid));
    row.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
    row.set_tooltip_text(Some(&if expanded { fl!("collapse-community") } else { fl!("expand-community") }));
    row
}

/// A group of a community, indented under it.
fn group_row(ui: &Rc<Ui>, community: &str, g: &serpents_core::CommunityGroup, announcements: bool, member: bool) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    line.set_margin_start(28);
    line.add_css_class("group-row");
    line.append(&if announcements { crate::avatars::megaphone(&g.name, 28) } else { crate::avatars::avatar(ui, &g.jid, &g.name, 28) });
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::new(Some(&g.name));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&title);
    let subtitle = match (announcements, g.participants) {
        (true, _) => Some(fl!("community-announcements")),
        (false, Some(n)) if !member => Some(fl!("group-member-count", count = n)),
        _ => None,
    };
    if let Some(s) = subtitle {
        let l = gtk::Label::new(Some(&s));
        l.add_css_class("caption");
        l.add_css_class("dim-label");
        l.set_xalign(0.0);
        text.append(&l);
    }
    line.append(&text);
    let row = gtk::ListBoxRow::builder().child(&line).build();
    row.set_widget_name(&format!("group:{community}|{}", g.jid));
    if !member {
        row.set_tooltip_text(Some(&fl!("join-group-tooltip")));
    }
    row
}

/// "Your groups" / "Groups you can join", over the groups of a community:
/// close to the groups below it, with the space above (see `style.css`).
fn section_row(text: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("caption-heading");
    label.add_css_class("dim-label");
    label.set_xalign(0.0);
    label.set_margin_start(28);
    let row = gtk::ListBoxRow::builder().child(&label).activatable(false).selectable(false).build();
    row.add_css_class("section-label");
    row
}

fn clear(list: &gtk::ListBox) {
    // Not `nothing_in`'s page, which is a child as well.
    list.remove_all();
}

fn chat_row(
    ui: &Rc<Ui>,
    c: &ChatSummary,
    name: &str,
    sender: Option<&str>,
    typing: Option<&str>,
    draft: Option<&str>,
) -> gtk::Widget {
    let now = util::now();
    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let row: gtk::Widget = hbox.clone().upcast();
    hbox.add_css_class("chat-row");
    // The picture opens the info, the rest of the row the chat.
    hbox.append(&crate::avatars::chat_picture_opening_info(ui, &c.jid, name, crate::density::avatar_size(ui.density.get())));

    let center = gtk::Box::new(gtk::Orientation::Vertical, 2);
    center.set_hexpand(true);
    center.set_valign(gtk::Align::Center);
    let title = gtk::Label::new(Some(name));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.add_css_class("heading");
    let locked = fl!("locked-chat");
    let message = match sender {
        Some(s) if !c.preview.trim().is_empty() => fl!("preview-from", sender = s, message = c.preview.trim()),
        _ => c.preview.trim().to_string(),
    };
    let full = match draft {
        _ if c.locked => locked.as_str(),
        Some(d) => d.trim(),
        None => message.as_str(),
    };
    let preview = gtk::Label::new(None);
    match draft.filter(|_| !c.locked) {
        // Someone typing beats everything, as on the phone.
        _ if typing.is_some() && !c.locked => {
            preview.set_label(typing.unwrap_or_default());
            preview.add_css_class("typing");
        }
        Some(_) => preview.set_markup(&format!(
            "<span weight=\"bold\" foreground=\"{}\">{}</span> {}",
            draft_color(),
            glib::markup_escape_text(&fl!("draft-label")),
            glib::markup_escape_text(&util::one_line(full))
        )),
        None => preview.set_label(&util::one_line(full)),
    }
    preview.set_xalign(0.0);
    preview.set_ellipsize(gtk::pango::EllipsizeMode::End);
    preview.set_single_line_mode(true);
    if !full.is_empty() {
        preview.set_tooltip_text(Some(&util::shortened(full, HINT)));
    }
    if !preview.has_css_class("typing") {
        preview.add_css_class("dim-label");
    }
    center.append(&title);
    center.append(&preview);
    hbox.append(&center);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 2);
    right.set_valign(gtk::Align::Center);
    let time = gtk::Label::new(Some(&if c.last_ts > 0 { util::format_time(c.last_ts) } else { String::new() }));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    right.append(&time);
    let icons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    icons.set_halign(gtk::Align::End);
    let marks = [
        (c.pinned > 0, "view-pin-symbolic", "mark-pinned"),
        (c.is_muted(now), "audio-volume-muted-symbolic", "mark-muted"),
        (c.ephemeral > 0, "preferences-system-time-symbolic", "mark-timer"),
    ];
    for (_, icon, class) in marks.into_iter().filter(|m| m.0) {
        let image = gtk::Image::from_icon_name(icon);
        // Coloured by the theme, if it has coloured icons.
        image.add_css_class(class);
        icons.append(&image);
    }
    if c.unread > 0 {
        let badge = gtk::Label::new(Some(&c.unread.to_string()));
        badge.add_css_class("unread-badge");
        badge.add_css_class("numeric");
        badge.set_valign(gtk::Align::Center);
        icons.append(&badge);
    }
    right.append(&icons);
    hbox.append(&right);

    // Made when it is opened: a row is made far more often.
    let ui = Rc::downgrade(ui);
    crate::icon_menu::on_right_click_with(&row, false, glib::clone!(
        #[strong] c,
        move |row| Rc::new(ui.upgrade().map(|ui| chat_menu(&ui, &c, row, &ui.sidebar.lists.borrow())).unwrap_or_default())
    ));
    row
}

/// The menu with a chat's actions, which `row` gets.
fn chat_menu(ui: &Rc<Ui>, c: &ChatSummary, row: &gtk::Widget, lists: &[serpents_core::ChatList]) -> Vec<Entry> {
    let now = util::now();
    let mut menu = vec![
        Entry::new(if c.pinned > 0 { fl!("unpin-chat") } else { fl!("pin-chat") }, "view-pin-symbolic", "orange", "chat.pin"),
        Entry::new(if c.archived { fl!("unarchive-chat") } else { fl!("archive-chat") }, "package-x-generic-symbolic", "teal", "chat.archive"),
        util::mute_entry("chat", c.is_muted(now)),
        Entry::new(fl!("mark-as-unread"), "mail-unread-symbolic", "blue", "chat.unread"),
    ];
    if ui.backend.has_favourites() {
        menu.push(favourite_entry(c.favourite, "chat.favourite"));
    }
    if ui.backend.folders().is_some() {
        let mut entries: Vec<Entry> = lists
            .iter()
            .enumerate()
            .map(|(i, l)| Entry::new(l.name.clone(), if l.chats.contains(&c.jid) { "object-select-symbolic" } else { "" }, "green", &format!("chat.list-{i}")))
            .collect();
        entries.push(Entry::new(fl!("new-list"), "list-add-symbolic", "green", "chat.new-list"));
        menu.push(Entry::submenu(fl!("add-to-list"), "view-list-symbolic", "green", entries));
    }
    menu.push(Entry::new(fl!("delete-chat"), "user-trash-symbolic", "red", "chat.delete"));
    let group = gio::SimpleActionGroup::new();
    for (i, l) in lists.iter().enumerate() {
        let a = gio::SimpleAction::new(&format!("list-{i}"), None);
        let member = l.chats.contains(&c.jid);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] c.jid,
            #[strong(rename_to = id)] l.id,
            move |_, _| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    #[strong] id,
                    async move { backend.folders().supported()?.set_in_list(&id, &jid, !member).await }
                ), |_, _| {});
            }
        ));
        group.add_action(&a);
    }
    let new_list = gio::SimpleAction::new("new-list", None);
    new_list.connect_activate(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = jid)] c.jid,
        move |_, _| dialogs::new_list(&ui, vec![jid.clone()])
    ));
    group.add_action(&new_list);
    let c2 = c.clone();
    let add = |name: &str, action: ChatAction| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(
            #[strong] ui,
            #[strong(rename_to = jid)] c2.jid,
            move |_, _| {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    #[strong] jid,
                    async move { backend.chat_action(&jid, action).await }
                ), |_, _| {});
            }
        ));
        group.add_action(&a);
    };
    add("pin", ChatAction::Pin(c.pinned == 0));
    add("archive", ChatAction::Archive(!c.archived));
    add("unmute", ChatAction::Mute(None));
    for (name, _, until) in util::mute_choices(now) {
        add(name, ChatAction::Mute(Some(until)));
    }
    add("unread", ChatAction::MarkUnread);
    add("favourite", ChatAction::Favourite(!c.favourite));
    let del = gio::SimpleAction::new("delete", None);
    del.connect_activate(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = jid)] c.jid,
        move |_, _| dialogs::confirm_delete_chat(&ui, &jid)
    ));
    group.add_action(&del);
    row.insert_action_group("chat", Some(&group));

    menu
}

/// "Add to favourites", or the opposite.
pub fn favourite_entry(is: bool, action: &str) -> Entry {
    let (label, icon) = if is { (fl!("remove-from-favourites"), "starred-symbolic") } else { (fl!("add-to-favourites"), "non-starred-symbolic") };
    Entry::new(label, icon, "yellow", action)
}

/// Builds the rows of a list of [`SideEntry`]s (in `glib::BoxedAnyObject`s).
pub fn factory(ui: &Rc<Ui>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&adw::Bin::new()));
        }
    });
    // The factory lives in the list, which `Ui` owns: hold `Ui` weakly.
    let weak = Rc::downgrade(ui);
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let (Some(ui), Some(bin), Some(obj)) = (
            weak.upgrade(),
            item.child().and_downcast::<adw::Bin>(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) else {
            return;
        };
        let widget = match &*obj.borrow::<SideEntry>() {
            SideEntry::Chat { chat, name, sender } => {
                // The open chat's text is in the composer, not a draft to point at.
                let draft = Some(&chat.jid)
                    .filter(|j| ui.chat.current().as_ref() != Some(*j))
                    .and_then(|j| ui.sidebar.draft(j));
                let typing = ui.chat.typing_text(&ui, &chat.jid);
                chat_row(&ui, chat, name, sender.as_deref(), typing.as_deref(), draft.as_deref())
            }
            SideEntry::Contact(c) => contact_row(&ui, c),
            SideEntry::Hit { ts, title, text, query, .. } => hit_row(*ts, title, text, query),
            SideEntry::Nothing => nothing_row(),
        };
        let only_text = matches!(&*obj.borrow::<SideEntry>(), SideEntry::Nothing);
        item.set_selectable(!only_text);
        item.set_activatable(!only_text);
        bin.set_child(Some(&widget));
    });
    factory.connect_unbind(|_, item| {
        if let Some(bin) = item.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_downcast::<adw::Bin>() {
            bin.set_child(None::<&gtk::Widget>);
        }
    });
    factory
}

/// From so many letters on, messages are looked for, too.
pub const MESSAGES_FROM: usize = 3;
/// Messages shown at most, from all chats and from one.
const FOUND: usize = 50;
const FOUND_IN_CHAT: usize = 200;

/// Looks for messages with `query` (lower case) in all chats, or in `only` one. Slow: for a
/// worker thread.
pub fn find_messages(store: &serpents_core::store::Store, only: Option<&str>, query: &str) -> Vec<SideEntry> {
    let one_chat = only.is_some();
    let mut titles = std::collections::HashMap::new();
    let found = store.search(query, only, if one_chat { FOUND_IN_CHAT } else { FOUND }).unwrap_or_default();
    found
        .into_iter()
        .map(|(m, text)| {
            let of = match (&m.key.sender, one_chat) {
                (_, true) if m.key.from_me => serpents_core::info::ME.to_string(),
                (Some(sender), true) => sender.clone(),
                _ => m.key.chat.clone(),
            };
            let title = titles
                .entry(of)
                .or_insert_with_key(|of| match store.chat(of).ok().flatten() {
                    // Named as in the chat list.
                    Some(c) if !one_chat => chat_name(store, None, &c),
                    _ => short_name(store, of),
                })
                .clone();
            SideEntry::Hit { chat: m.key.chat, id: m.key.id, ts: m.timestamp, title, text, query: query.to_string() }
        })
        .collect()
}

/// So many letters of a chat's last message are shown where the pointer rests on it.
const HINT: usize = 1_000;
/// So many people who are not saved are found at most.
const STRANGERS: usize = 30;

/// Someone found in the address book, or known by the name they chose: picture, name and
/// number.
fn contact_row(ui: &Rc<Ui>, c: &serpents_core::SavedContact) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("chat-row");
    row.append(&crate::avatars::avatar_opening_info(ui, &c.jid, &c.name, crate::density::avatar_size(ui.density.get())));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    let name = gtk::Label::builder().label(&c.name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    name.add_css_class("heading");
    text.append(&name);
    // Below a number, the name that was looked for.
    let below = if c.number.is_empty() && !c.name.contains(&c.chosen) { format!("~{}", c.chosen) } else { c.number.clone() };
    if !below.is_empty() {
        let number = gtk::Label::builder().label(&below).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        number.add_css_class("dim-label");
        text.append(&number);
    }
    row.append(&text);
    row.upcast()
}

/// Opens what a row of the chat list stands for.
pub fn open_entry(ui: &Rc<Ui>, entry: &SideEntry) {
    match entry {
        SideEntry::Chat { chat, .. } => ui.chat.open(ui, &chat.jid),
        SideEntry::Contact(c) => ui.chat.open(ui, &c.jid),
        SideEntry::Hit { chat, id, ts, .. } => ui.chat.open_at(ui, chat, id, *ts),
        SideEntry::Nothing => {}
    }
}

/// Ctrl+F, or "Search" in a chat's menu: to the search bar, for the open chat
/// if there is one.
pub fn search(ui: &Rc<Ui>) {
    let reachable = ui.root.visible_child_name().as_deref() == Some("main") && ui.window.visible_dialog().is_none();
    if !reachable {
        return;
    }
    let chat = ui.chat.current().filter(|jid| matches!(ui.backend.store().kind_of(jid), ChatKind::Direct | ChatKind::Group));
    let sidebar = &ui.sidebar;
    sidebar.stack.set_visible_child_name("chats");
    // In a narrow window, the search is on the other page.
    ui.panes.set_show_content(false);
    sidebar.search_only(ui, chat.as_deref());
    sidebar.search.grab_focus();
    sidebar.search.select_region(0, -1);
}

/// The chat searched, in the search bar: its picture, and a button to search
/// everything again.
fn search_chip(ui: &Rc<Ui>, jid: &str) -> gtk::Box {
    let name = name_of_jid(ui, jid);
    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    chip.add_css_class("search-chip");
    chip.set_tooltip_text(Some(&fl!("searching-in", name = name.as_str())));
    chip.append(&crate::avatars::chat_picture(ui, jid, &name, 24));
    let clear = gtk::Button::from_icon_name("window-close-symbolic");
    clear.add_css_class("flat");
    clear.add_css_class("circular");
    clear.set_valign(gtk::Align::Center);
    clear.set_tooltip_text(Some(&fl!("search-everywhere")));
    clear.connect_clicked(glib::clone!(
        #[weak] ui,
        move |_| {
            ui.sidebar.search.grab_focus();
            // Later: this removes the button itself.
            glib::idle_add_local_once(move || ui.sidebar.search_only(&ui, None));
        }
    ));
    chip.append(&clear);
    chip
}

/// A message search hit: the chat or who wrote it, when, and the text around
/// what was searched.
fn hit_row(ts: i64, title: &str, text: &str, query: &str) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.add_css_class("chat-row");
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let title = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    title.add_css_class("heading");
    let time = gtk::Label::new(Some(&util::format_time(ts)));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    line.append(&title);
    line.append(&time);
    let found = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).single_line_mode(true).build();
    found.set_markup(&util::found_in(text, query));
    found.set_tooltip_text(Some(text.trim()));
    row.append(&line);
    row.append(&found);
    row.upcast()
}

fn nothing_row() -> gtk::Widget {
    let l = gtk::Label::new(Some(&fl!("no-messages-found")));
    l.add_css_class("chat-row");
    l.add_css_class("dim-label");
    l.upcast()
}

/// Accent-ish green for "Draft:", readable on light and dark backgrounds.
fn draft_color() -> &'static str {
    if adw::StyleManager::default().is_dark() { "#26d367" } else { "#15803d" }
}

fn call_button(ui: &Rc<Ui>, jid: &str, video: bool) -> gtk::Button {
    let b = gtk::Button::from_icon_name(if video { "camera-video-symbolic" } else { "call-start-symbolic" });
    util::tint(&b, if video { "pink" } else { "green" });
    b.set_valign(gtk::Align::Center);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(&if video { fl!("video-call") } else { fl!("voice-call") }));
    b.connect_clicked(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        move |_| {
            if video {
                dialogs::start_video_call(&ui, &jid)
            } else {
                dialogs::start_call(&ui, &jid)
            }
        }
    ));
    b
}

/// Lets the user pick contacts to mark as favourites.
fn add_favourites(ui: &Rc<Ui>) {
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        async move {
            let Some(jids) = dialogs::pick_contacts(&ui, &fl!("add-favourites"), &fl!("add"), true).await else { return };
            for jid in jids {
                ui.spawn(glib::clone!(
                    #[strong(rename_to = backend)] ui.backend,
                    async move { backend.chat_action(&jid, ChatAction::Favourite(true)).await }
                ), |_, _| {});
            }
        }
    ));
}

/// Calls in a row with the same person, direction and outcome, on one day,
/// share one entry ("(3)"), as on the phone.
fn group_calls(calls: &[serpents_core::CallRecord]) -> Vec<&[serpents_core::CallRecord]> {
    let day = |ts: i64| glib::DateTime::from_unix_local(ts).ok().map(|d| d.ymd());
    let missed = |c: &serpents_core::CallRecord| c.result == serpents_core::CallResult::Missed;
    let mut groups = Vec::new();
    let mut start = 0;
    for i in 1..=calls.len() {
        let same = i < calls.len() && {
            let (a, b) = (&calls[start], &calls[i]);
            a.peer == b.peer && a.from_me == b.from_me && missed(a) == missed(b) && day(a.timestamp) == day(b.timestamp)
        };
        if !same {
            groups.push(&calls[start..i]);
            start = i;
        }
    }
    groups
}

fn call_row(ui: &Rc<Ui>, group: &[serpents_core::CallRecord]) -> adw::ActionRow {
    use serpents_core::CallResult;
    let c = &group[0];
    // A group that was left and deleted: nothing to open or to call.
    let gone = c.group && !matches!(ui.backend.store().chat(&c.peer), Ok(Some(_)));
    let name = name_of_jid(ui, &c.peer);
    let title = if group.len() > 1 { format!("{name} ({})", group.len()) } else { name.clone() };
    // "video" or "voice", for the messages' selectors.
    let kind = if c.video { "video" } else { "voice" };
    let what = match c.result {
        CallResult::Missed => fl!("call-missed", kind = kind),
        CallResult::Rejected if !c.from_me => fl!("call-declined", kind = kind),
        CallResult::AcceptedElsewhere => fl!("call-answered-elsewhere"),
        CallResult::Connected if c.duration > 0 && c.from_me => fl!("call-outgoing-duration", kind = kind, duration = call_duration(c.duration)),
        CallResult::Connected if c.duration > 0 => fl!("call-incoming-duration", kind = kind, duration = call_duration(c.duration)),
        CallResult::Ringing | CallResult::Connected if c.from_me => fl!("call-outgoing", kind = kind),
        CallResult::Ringing | CallResult::Connected => fl!("call-incoming", kind = kind),
        _ if c.from_me => fl!("call-outgoing-unanswered", kind = kind),
        _ => fl!("call-incoming", kind = kind),
    };
    let arrow = if c.from_me { "↗" } else { "↙" };
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&title).as_str())
        .subtitle(format!("{arrow} {what}"))
        .subtitle_lines(1)
        .activatable(!gone)
        .build();
    row.set_widget_name(&c.peer);
    if c.result == CallResult::Missed {
        row.add_css_class("missed-call");
    }
    row.add_prefix(&crate::avatars::avatar(ui, &c.peer, &name, 32));
    let time = gtk::Label::new(Some(&util::format_time(c.timestamp)));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    row.add_suffix(&time);
    if !gone {
        row.add_suffix(&call_button(ui, &c.peer, c.video));
    }
    row
}

fn call_duration(secs: i64) -> String {
    match secs {
        s if s < 60 => fl!("duration-seconds", seconds = s),
        s if s < 3600 => {
            let minutes = (s + 30) / 60;
            fl!("duration-minutes", minutes = minutes)
        }
        s => {
            let (hours, minutes) = (s / 3600, (s % 3600) / 60);
            fl!("duration-hours", hours = hours, minutes = minutes)
        }
    }
}
