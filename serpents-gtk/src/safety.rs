//! The safety number two people share: digits to read out and a code to scan.
//! It is the same on both sides only if nobody is in between.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serpents_core::SafetyNumber;
use serpents_core::backend::Supported;

use crate::Ui;
use crate::i18n::fl;
use crate::qr_code::QrCode;

/// The row in a person's info that leads to it; hidden while there is none.
pub fn group(ui: &Rc<Ui>, page: &adw::PreferencesPage, jid: &str) {
    if ui.backend.safety_numbers().is_none() || ui.backend.store().is_me(jid) {
        return;
    }
    let group = adw::PreferencesGroup::builder().visible(false).build();
    let row = adw::ActionRow::builder().title(fl!("safety-number")).activatable(true).build();
    row.add_prefix(&gtk::Image::from_icon_name("channel-secure-symbolic"));
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    group.add(&row);
    page.add(&group);
    let (weak_row, weak_group) = (row.downgrade(), group.downgrade());
    glib::spawn_future_local(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        async move {
            let number = async { ui.backend.safety_numbers().supported()?.safety_number(&jid).await }.await;
            let (Some(row), Some(group)) = (weak_row.upgrade(), weak_group.upgrade()) else { return };
            match number {
                Ok(Some(number)) => {
                    row.set_subtitle(&state(number.verified));
                    group.set_visible(true);
                    row.connect_activated(glib::clone!(
                        #[strong] ui,
                        #[strong] jid,
                        move |row| show(&ui, &jid, row)
                    ));
                }
                Ok(None) => {}
                Err(e) => log::warn!("no safety number: {}", e.detail()),
            }
        }
    ));
}

fn state(verified: bool) -> String {
    if verified { fl!("safety-number-verified") } else { fl!("safety-number-not-verified") }
}

fn show(ui: &Rc<Ui>, jid: &str, row: &adw::ActionRow) {
    ui.spawn(glib::clone!(
        #[strong(rename_to = backend)] ui.backend,
        #[to_owned] jid,
        async move { backend.safety_numbers().supported()?.safety_number(&jid).await }
    ), glib::clone!(
        #[to_owned] jid,
        #[weak] row,
        move |ui, number| {
            if let Some(number) = number {
                window(ui, &jid, &number, &row).present(Some(&ui.window));
            }
        }
    ));
}

/// Five digits each, four to a line, as people read them out.
fn grouped(digits: &str) -> String {
    let groups: Vec<&str> = (0..digits.len()).step_by(5).filter_map(|i| digits.get(i..(i + 5).min(digits.len()))).collect();
    groups.chunks(4).map(|line| line.join("  ")).collect::<Vec<_>>().join("\n")
}

fn window(ui: &Rc<Ui>, jid: &str, number: &SafetyNumber, row: &adw::ActionRow) -> adw::Dialog {
    let name = ui.backend.store().display_name(jid);
    let code = QrCode::new();
    code.set_bytes(&number.code);
    code.set_size_request(240, 240);
    let code = adw::Clamp::builder().maximum_size(280).child(&code).build();
    let digits = gtk::Label::new(Some(&grouped(&number.digits)));
    digits.add_css_class("title-3");
    digits.add_css_class("monospace");
    digits.set_selectable(true);
    digits.set_can_focus(false);
    let body = gtk::Label::new(Some(&fl!("safety-number-body", name = name, service = crate::service_name())));
    body.set_wrap(true);
    body.set_justify(gtk::Justification::Center);
    body.set_max_width_chars(44);
    let list = adw::PreferencesGroup::new();
    let verified = adw::SwitchRow::builder().title(fl!("safety-number-verified")).subtitle(fl!("safety-number-switch")).active(number.verified).build();
    list.add(&verified);
    verified.connect_active_notify(glib::clone!(
        #[strong] ui,
        #[to_owned] jid,
        #[weak] row,
        move |s| {
            let on = s.is_active();
            ui.spawn(glib::clone!(
                #[strong(rename_to = backend)] ui.backend,
                #[strong] jid,
                async move { backend.safety_numbers().supported()?.set_verified(&jid, on).await }
            ), move |_, _| row.set_subtitle(&state(on)));
        }
    ));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(6);
    content.set_margin_bottom(24);
    content.set_margin_start(18);
    content.set_margin_end(18);
    for w in [code.upcast_ref::<gtk::Widget>(), digits.upcast_ref(), body.upcast_ref(), list.upcast_ref()] {
        content.append(w);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&gtk::ScrolledWindow::builder().child(&content).hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).build()));
    adw::Dialog::builder().title(fl!("safety-number")).content_width(420).child(&view).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_in_groups_of_five() {
        assert_eq!(grouped("1234567890123456789012345"), "12345  67890  12345  67890\n12345");
        assert_eq!(grouped(""), "");
    }
}
