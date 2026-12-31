//! Ctrl+K: a dialog to get to a chat without the mouse. It finds what the search beside it
//! does: chats, people and messages.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::Ui;
use crate::i18n::fl;
use crate::sidebar::{self, SideEntry};

const NAME: &str = "go-to";
/// Chats shown at most: who does not see it goes on typing.
const MOST: usize = 60;

/// Opens it, with `query` in it already; or closes it.
pub fn show(ui: &Rc<Ui>, query: &str) {
    if let Some(open) = ui.window.visible_dialog() {
        if open.widget_name() == NAME {
            open.close();
        }
        return;
    }
    if ui.root.visible_child_name().as_deref() != Some("main") {
        return;
    }
    let field = gtk::SearchEntry::builder().placeholder_text(fl!("go-to-placeholder")).search_delay(0).hexpand(true).build();
    let model = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::SingleSelection::builder().model(&model).autoselect(true).build();
    let list = gtk::ListView::builder().model(&selection).factory(&sidebar::factory(ui)).build();
    list.add_css_class("navigation-sidebar");
    // The keys stay with the text.
    list.set_can_focus(false);
    let scroller = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let nothing = gtk::Label::builder().label(fl!("nothing-found")).vexpand(true).build();
    nothing.add_css_class("dim-label");
    let stack = gtk::Stack::new();
    stack.add_named(&scroller, Some("list"));
    stack.add_named(&nothing, Some("nothing"));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    field.set_margin_top(12);
    field.set_margin_start(12);
    field.set_margin_end(12);
    content.append(&field);
    content.append(&stack);
    let dialog = adw::Dialog::builder()
        .title(fl!("go-to"))
        .content_width(520)
        .content_height(460)
        .presentation_mode(adw::DialogPresentationMode::Floating)
        .child(&content)
        .build();
    dialog.set_widget_name(NAME);

    let generation = Rc::new(Cell::new(0u64));
    let show_all = glib::clone!(
        #[weak] model,
        #[weak] stack,
        #[weak] selection,
        #[weak] list,
        move |entries: Vec<SideEntry>, more: bool| {
            // What is selected stays so when messages come in below.
            let at = if more { selection.selected() } else { 0 };
            let items: Vec<_> = entries.into_iter().map(glib::BoxedAnyObject::new).collect();
            let from = if more { model.n_items() } else { 0 };
            model.splice(from, model.n_items() - from, &items);
            stack.set_visible_child_name(if model.n_items() > 0 { "list" } else { "nothing" });
            if model.n_items() > 0 {
                selection.set_selected(at.min(model.n_items() - 1));
                if !more {
                    list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
                }
            }
        }
    );
    let find = Rc::new(glib::clone!(
        #[weak] ui,
        #[weak] field,
        #[strong] generation,
        #[strong] show_all,
        move || {
            let query = field.text().trim().to_lowercase();
            generation.set(generation.get() + 1);
            let now = generation.get();
            let mut entries = ui.sidebar.matching(&ui, &query, "all");
            entries.truncate(MOST);
            show_all(entries, false);
            if query.len() < sidebar::MESSAGES_FROM {
                return;
            }
            let store = ui.backend.shared_store();
            glib::spawn_future_local(glib::clone!(
                #[strong] generation,
                #[strong] show_all,
                async move {
                    // Not with every letter of a word that is being typed.
                    glib::timeout_future(std::time::Duration::from_millis(150)).await;
                    if generation.get() != now {
                        return;
                    }
                    let job = gio::spawn_blocking(move || sidebar::find_messages(&store, None, &query));
                    if let Ok(found) = job.await
                        && generation.get() == now
                        && !found.is_empty()
                    {
                        show_all(found, true);
                    }
                }
            ));
        }
    ));
    field.connect_search_changed(glib::clone!(
        #[strong] find,
        move |_| find()
    ));
    let go = Rc::new(glib::clone!(
        #[weak] ui,
        #[weak] dialog,
        #[weak] selection,
        move || {
            let Some(entry) = selection.selected_item().and_downcast::<glib::BoxedAnyObject>().map(|o| o.borrow::<SideEntry>().clone()) else { return };
            // First: closing gives the focus back to what had it.
            dialog.force_close();
            sidebar::open_entry(&ui, &entry);
            ui.chat.focus_composer();
        }
    ));
    field.connect_activate(glib::clone!(
        #[strong] go,
        move |_| go()
    ));
    // One click goes there. (The list's own way to do that also selects what the pointer
    // only rests on, and Return would lead there.)
    let click = gtk::GestureClick::new();
    click.connect_released(move |click, _, x, y| {
        let row = click.widget().and_then(|list| list.pick(x, y, gtk::PickFlags::DEFAULT)).and_then(|w| w.ancestor(adw::Bin::static_type()));
        if row.is_some() {
            go();
        }
    });
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    list.add_controller(click);
    field.connect_stop_search(glib::clone!(
        #[weak] dialog,
        move |_| {
            dialog.close();
        }
    ));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak] list,
        #[weak] selection,
        #[weak] dialog,
        #[upgrade_or] glib::Propagation::Proceed,
        move |_, key, _, held| {
            // The app's shortcuts do not get here.
            if key == gdk::Key::k && held.contains(gdk::ModifierType::CONTROL_MASK) {
                dialog.close();
                return glib::Propagation::Stop;
            }
            let last = selection.n_items().saturating_sub(1);
            let at = selection.selected().min(last);
            let to = match key {
                gdk::Key::Down | gdk::Key::KP_Down => (at + 1).min(last),
                gdk::Key::Up | gdk::Key::KP_Up => at.saturating_sub(1),
                gdk::Key::Page_Down => (at + 6).min(last),
                gdk::Key::Page_Up => at.saturating_sub(6),
                _ => return glib::Propagation::Proceed,
            };
            if selection.n_items() > 0 {
                list.scroll_to(to, gtk::ListScrollFlags::SELECT, None);
            }
            glib::Propagation::Stop
        }
    ));
    field.add_controller(keys);
    field.set_text(query);
    find();
    // The app was started for it: the chats are still being read.
    if model.n_items() == 0 && ui.sidebar.is_empty() {
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || find());
    }
    dialog.set_focus(Some(&field));
    dialog.present(Some(&ui.window));
    field.set_position(-1);
}
