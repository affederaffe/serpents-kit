//! Selected text is no longer selected after a click elsewhere, as in other apps: GTK
//! keeps it, even if it has nothing to do with what one does then. Nor does it keep the
//! keyboard's focus, with which it shows a caret.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gdk, glib};

/// From now on, in all of `window`.
pub fn let_go_on_clicks(window: &adw::ApplicationWindow) {
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).name("let-go").build();
    // The text clicked last: a selection begins with that.
    let last: RefCell<glib::WeakRef<gtk::Label>> = RefCell::default();
    click.connect_pressed(glib::clone!(
        #[weak] window,
        move |click, _, x, y| {
            // A menu is a surface of its own, and may be about what is selected.
            let surface = click.last_event(None).and_then(|e| e.surface());
            if surface.is_some() && surface != window.surface() {
                return;
            }
            let clicked = window.pick(x, y, gtk::PickFlags::DEFAULT);
            let text = clicked.as_ref().and_then(inside::<gtk::Label>).filter(|l| l.is_selectable());
            let focus = gtk::prelude::GtkWindowExt::focus(&window);
            let before = last.borrow().upgrade();
            for label in before.into_iter().chain(focus.as_ref().and_then(inside::<gtk::Label>)) {
                if Some(&label) != text.as_ref() && label.selection_bounds().is_some() {
                    label.select_region(0, 0);
                }
            }
            last.borrow().set(text.as_ref());
            // What was clicked gets the focus after this, if it takes it.
            if focus.as_ref().and_then(inside::<gtk::Label>).is_some_and(|l| l.is_selectable() && Some(&l) != text.as_ref()) {
                gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
            }
            // What one writes: a button may be about it (an emoji in its place).
            let on = |w: &gtk::Widget| clicked.as_ref().is_some_and(|c| c == w || c.is_ancestor(w));
            if clicked.as_ref().is_some_and(|c| inside::<gtk::Button>(c).is_some() || inside::<gtk::MenuButton>(c).is_some()) {
                return;
            }
            match focus {
                Some(f) if on(&f) => {}
                Some(f) => {
                    if let Some(view) = f.downcast_ref::<gtk::TextView>() {
                        let buffer = view.buffer();
                        if buffer.has_selection() {
                            buffer.place_cursor(&buffer.iter_at_mark(&buffer.get_insert()));
                        }
                    } else if let Some(field) = f.downcast_ref::<gtk::Text>().filter(|t| t.selection_bounds().is_some()) {
                        field.select_region(field.position(), field.position());
                    }
                }
                None => {}
            }
        }
    ));
    window.add_controller(click);
}

/// `widget`, or what it is in, of this kind.
fn inside<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
    widget.clone().downcast().ok().or_else(|| widget.ancestor(T::static_type()).and_downcast())
}
