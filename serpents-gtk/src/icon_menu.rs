//! A menu with an icon beside each entry. (GTK's own menus show either the icon or the
//! text.) Its entries are actions of the widget it belongs to, as in other menus.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::fl;
use crate::util;

#[derive(Debug, Clone)]
pub struct Entry {
    pub label: String,
    pub icon: String,
    /// Of the icon, with a colourful theme (see [`util::tint`]).
    pub tint: &'static str,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Action(String),
    /// The same, but not shown while the action is not to be had.
    IfEnabled(String),
    Submenu(Vec<Entry>),
    /// A line between groups of entries.
    Line,
}

impl Entry {
    pub fn new(label: String, icon: &str, tint: &'static str, action: &str) -> Self {
        Self { label, icon: icon.into(), tint, kind: Kind::Action(action.into()) }
    }

    pub fn if_enabled(label: String, icon: &str, tint: &'static str, action: &str) -> Self {
        Self { kind: Kind::IfEnabled(action.into()), ..Self::new(label, icon, tint, "") }
    }

    pub fn line() -> Self {
        Self { label: String::new(), icon: String::new(), tint: "", kind: Kind::Line }
    }

    pub fn submenu(label: String, icon: &str, tint: &'static str, entries: Vec<Entry>) -> Self {
        Self { kind: Kind::Submenu(entries), ..Self::new(label, icon, tint, "") }
    }
}

/// The menu in a popover, which has to be given to the widget with the actions, or one in
/// it.
pub fn popover(entries: &[Entry]) -> gtk::Popover {
    let popover = gtk::Popover::builder().accessible_role(gtk::AccessibleRole::Menu).build();
    popover.add_css_class("icon-menu");
    let pages = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeftRight).vhomogeneous(false).interpolate_size(true).build();
    pages.add_named(&scrolled(&page(entries, &pages, &popover)), Some("main"));
    // The pages of its submenus were there before it.
    pages.set_visible_child_name("main");
    popover.set_child(Some(&pages));
    // It opens with the first page.
    popover.connect_closed(glib::clone!(
        #[weak] pages,
        move |_| pages.set_visible_child_name("main")
    ));
    popover
}

/// A long menu in a low window scrolls.
fn scrolled(page: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_height(560)
        .build()
}

fn page(entries: &[Entry], pages: &gtk::Stack, popover: &gtk::Popover) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for (i, entry) in entries.iter().enumerate() {
        if matches!(entry.kind, Kind::Line) {
            page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            continue;
        }
        let row = row(&entry.label, &entry.icon, entry.tint);
        match &entry.kind {
            Kind::Line => {}
            Kind::Action(action) | Kind::IfEnabled(action) => {
                row.set_action_name(Some(action));
                if let (Some(line), Some(keys)) = (row.child().and_downcast::<gtk::Box>(), keys(action)) {
                    line.append(&keys);
                }
                if matches!(entry.kind, Kind::IfEnabled(_)) {
                    row.bind_property("sensitive", &row, "visible").sync_create().build();
                }
                row.connect_clicked(glib::clone!(
                    #[weak] popover,
                    move |_| popover.popdown()
                ));
            }
            Kind::Submenu(entries) => {
                let name = i.to_string();
                let inner = self::page(entries, pages, popover);
                let back = self::row(&entry.label, "go-previous-symbolic", "");
                back.add_css_class("heading");
                back.set_tooltip_text(Some(&fl!("back")));
                back.connect_clicked(glib::clone!(
                    #[weak] pages,
                    move |_| pages.set_visible_child_name("main")
                ));
                inner.prepend(&back);
                pages.add_named(&scrolled(&inner), Some(&name));
                if let Some(line) = row.child().and_downcast::<gtk::Box>() {
                    line.append(&gtk::Image::from_icon_name("go-next-symbolic"));
                }
                row.connect_clicked(glib::clone!(
                    #[weak] pages,
                    move |_| pages.set_visible_child_name(&name)
                ));
            }
        }
        page.append(&row);
    }
    page
}

/// The keys for an action of the app, as menus show them.
fn keys(action: &str) -> Option<gtk::Label> {
    let app = gio::Application::default().and_downcast::<gtk::Application>()?;
    let (key, held) = gtk::accelerator_parse(app.accels_for_action(action).first()?.as_str())?;
    let label = gtk::Label::new(Some(&gtk::accelerator_get_label(key, held)));
    label.add_css_class("dim-label");
    Some(label)
}

fn row(label: &str, icon: &str, tint: &str) -> gtk::Button {
    let image = gtk::Image::from_icon_name(icon);
    if !tint.is_empty() {
        util::tint(&image, tint);
    }
    let text = gtk::Label::builder().label(label).xalign(0.0).hexpand(true).build();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    line.append(&image);
    line.append(&text);
    let button = gtk::Button::builder().child(&line).accessible_role(gtk::AccessibleRole::MenuItem).build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button.add_css_class("flat");
    button
}

/// Opens the menu where `anchor` is clicked with the right button, or pressed for long.
pub fn on_right_click(anchor: &impl IsA<gtk::Widget>, entries: Rc<Vec<Entry>>) {
    on_right_click_with(anchor, true, move |_| entries.clone());
}

/// The same with a menu that is made only when it is opened, by `build`, which also gives
/// the widget the menu's actions: for the many rows of a list.
pub fn on_right_click_with(anchor: &impl IsA<gtk::Widget>, long_press: bool, build: impl Fn(&gtk::Widget) -> Rc<Vec<Entry>> + 'static) {
    let build = Rc::new(build);
    let open = glib::clone!(
        #[weak(rename_to = anchor)] anchor.as_ref(),
        move |x: f64, y: f64| {
            let popover = popover(&build(&anchor));
            popover.set_has_arrow(false);
            popover.set_parent(&anchor);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            // Later: the action of what was clicked is found by way of the anchor.
            popover.connect_closed(|p| {
                glib::idle_add_local_once(glib::clone!(
                    #[strong] p,
                    move || p.unparent()
                ));
            });
            popover.popup();
        }
    );
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(glib::clone!(
        #[strong] open,
        move |_, _, x, y| open(x, y)
    ));
    anchor.add_controller(click);
    if long_press {
        let long = gtk::GestureLongPress::new();
        long.connect_pressed(move |_, x, y| open(x, y));
        anchor.add_controller(long);
    }
}
