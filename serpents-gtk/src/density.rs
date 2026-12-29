//! How much space there is between things: compact, standard or spacious. The
//! spacing itself is in `style.css`, by the class the window has; only the
//! size of the pictures in the chat list is set here.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serpents_core::Density;

use crate::Ui;
use crate::i18n::fl;

const ALL: [Density; 3] = [Density::Compact, Density::Standard, Density::Spacious];

fn css_class(density: Density) -> Option<&'static str> {
    match density {
        Density::Compact => Some("compact"),
        Density::Standard => None,
        Density::Spacious => Some("spacious"),
    }
}

/// The size of the pictures in the chat list.
pub fn avatar_size(density: Density) -> i32 {
    match density {
        Density::Compact => 32,
        Density::Standard => 42,
        Density::Spacious => 50,
    }
}

/// Gives the window its density.
pub fn apply(window: &impl IsA<gtk::Widget>, density: Density) {
    for class in ALL.into_iter().filter_map(css_class) {
        window.remove_css_class(class);
    }
    if let Some(class) = css_class(density) {
        window.add_css_class(class);
    }
}

/// Changes the density at once and saves it.
fn set(ui: &Rc<Ui>, density: Density) {
    if ui.density.replace(density) == density {
        return;
    }
    let mut config = serpents_core::Config::default_for_user();
    config.appearance.density = density;
    if let Err(e) = config.save_appearance() {
        ui.fail(fl!("could-not-save"), e);
    }
    apply(&ui.window, density);
    ui.sidebar.rebuild_chats(ui);
    ui.chat.stay_at_end();
}

/// The setting.
pub fn row(ui: &Rc<Ui>) -> adw::ComboRow {
    let names = [fl!("density-compact"), fl!("density-standard"), fl!("density-spacious")];
    let current = ALL.iter().position(|d| *d == ui.density.get()).unwrap_or(1);
    let row = adw::ComboRow::builder()
        .title(fl!("density"))
        .subtitle(fl!("density-subtitle"))
        .model(&gtk::StringList::new(&names.each_ref().map(String::as_str)))
        .selected(current as u32)
        .build();
    row.connect_selected_notify(glib::clone!(
        #[strong] ui,
        move |r| {
            if let Some(density) = ALL.get(r.selected() as usize) {
                set(&ui, *density);
            }
        }
    ));
    row
}
