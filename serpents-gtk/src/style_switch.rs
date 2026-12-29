//! Light, dark, or as the system: three round buttons, as in GNOME's own
//! applications (Text Editor, Console), above the themes in the settings.

use adw::prelude::*;
use serpents_core::Style;

use crate::i18n::fl;

/// Applies the style to all of the app.
pub fn apply(style: Style) {
    adw::StyleManager::default().set_color_scheme(match style {
        Style::System => adw::ColorScheme::Default,
        Style::Light => adw::ColorScheme::ForceLight,
        Style::Dark => adw::ColorScheme::ForceDark,
    });
}

fn choose(style: Style) {
    apply(style);
    let mut config = serpents_core::Config::default_for_user();
    config.appearance.style = style;
    if let Err(e) = config.save_appearance() {
        log::warn!("the style could not be saved: {e}");
    }
}

/// The setting.
pub fn row() -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(fl!("style")).build();
    row.add_suffix(&switch());
    row
}

fn switch() -> gtk::Box {
    let now = serpents_core::Config::default_for_user().appearance.style;
    let switch = gtk::Box::builder().homogeneous(true).spacing(12).build();
    switch.add_css_class("style-switch");
    let mut first: Option<gtk::CheckButton> = None;
    for (style, class, name) in [
        (Style::System, "system", fl!("style-system")),
        (Style::Light, "light", fl!("style-light")),
        (Style::Dark, "dark", fl!("style-dark")),
    ] {
        let button = gtk::CheckButton::builder().active(style == now).tooltip_text(&name).focus_on_click(false).build();
        button.add_css_class(class);
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        match &first {
            Some(f) => button.set_group(Some(f)),
            None => first = Some(button.clone()),
        }
        button.connect_toggled(move |b| {
            if b.is_active() {
                choose(style);
            }
        });
        let tick = gtk::Image::builder()
            .icon_name("object-select-symbolic")
            .pixel_size(12)
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .can_target(false)
            .build();
        button.bind_property("active", &tick, "visible").sync_create().build();
        let place = gtk::Overlay::builder().child(&button).halign(gtk::Align::Center).build();
        place.add_overlay(&tick);
        switch.append(&place);
    }
    switch
}
