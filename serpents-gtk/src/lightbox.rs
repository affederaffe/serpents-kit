//! A dark full-window layer above the whole UI that shows one photo or video
//! large (like the WhatsApp Web media viewer). Escape, the close button or a
//! click beside the media closes it.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::Ui;
use crate::i18n::fl;

type KeyHandler = Rc<dyn Fn(gdk::Key) -> bool>;

pub struct Lightbox {
    inner: Rc<Inner>,
}

struct Inner {
    overlay: gtk::Overlay,
    base: gtk::Widget,
    page: RefCell<Option<gtk::Widget>>,
    keys: RefCell<Option<KeyHandler>>,
    /// Over an open dialog the page goes into a window-sized dialog of its
    /// own instead: dialogs are drawn above the window content.
    dialog: RefCell<Option<adw::Dialog>>,
}

impl Inner {
    fn close(&self) {
        if let Some(d) = self.dialog.take() {
            self.keys.replace(None);
            d.close();
            return;
        }
        if let Some(page) = self.page.take() {
            self.overlay.remove_overlay(&page);
        }
        self.keys.replace(None);
        self.base.set_can_focus(true);
        self.base.set_can_target(true);
    }
}

impl Lightbox {
    /// Wraps `base` (the window content) so pages can cover it.
    pub fn new(base: &impl IsA<gtk::Widget>) -> Self {
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(base));
        let inner = Rc::new(Inner { overlay, base: base.clone().upcast(), page: RefCell::default(), keys: RefCell::default(), dialog: RefCell::default() });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak] inner,
            #[upgrade_or] glib::Propagation::Proceed,
            move |_, key, _, _| {
                // Cloned out so the handler may close the page itself.
                let Some(handler) = inner.keys.borrow().clone() else { return glib::Propagation::Proceed };
                if key == gdk::Key::Escape {
                    inner.close();
                    return glib::Propagation::Stop;
                }
                if handler(key) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            }
        ));
        inner.overlay.add_controller(keys);
        Self { inner }
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.inner.overlay
    }

    /// Covers the window with `page`. `keys` gets key presses other than
    /// Escape while it is shown and returns whether it used them.
    pub fn show(&self, page: &gtk::Widget, keys: impl Fn(gdk::Key) -> bool + 'static) {
        let inner = &self.inner;
        inner.close();
        let window = inner.base.root().and_downcast::<adw::ApplicationWindow>();
        if let Some(window) = window.filter(|w| w.visible_dialog().is_some()) {
            let dialog = adw::Dialog::builder()
                .content_width(window.width())
                .content_height(window.height())
                .child(page)
                .build();
            dialog.add_css_class("lightbox-dialog");
            let handler: KeyHandler = Rc::new(keys);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            // Escape is the dialog's own.
            keys.connect_key_pressed(glib::clone!(
                #[strong] handler,
                move |_, key, _, _| {
                    if key != gdk::Key::Escape && handler(key) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
                }
            ));
            dialog.add_controller(keys);
            let weak = Rc::downgrade(inner);
            dialog.connect_closed(move |d| {
                if let Some(inner) = weak.upgrade()
                    && inner.dialog.borrow().as_ref() == Some(d)
                {
                    inner.dialog.take();
                    inner.keys.replace(None);
                }
            });
            inner.keys.replace(Some(handler));
            inner.dialog.replace(Some(dialog.clone()));
            dialog.present(Some(&window));
            if let Some(close) = find(page, "lightbox-close") {
                close.grab_focus();
            }
            return;
        }
        inner.overlay.add_overlay(page);
        inner.page.replace(Some(page.clone()));
        inner.keys.replace(Some(Rc::new(keys)));
        // Nothing underneath can be focused or hovered meanwhile.
        inner.base.set_can_focus(false);
        inner.base.set_can_target(false);
        if let Some(close) = find(page, "lightbox-close") {
            close.grab_focus();
        }
    }

    pub fn close(&self) {
        self.inner.close();
    }
}

/// The page frame: a header with title, subtitle, `actions` and a close
/// button, the media `body`, and an optional caption below it.
pub fn frame(ui: &Rc<Ui>, title: &str, subtitle: &str, actions: &[gtk::Widget], body: &gtk::Widget, caption: Option<&gtk::Widget>) -> gtk::Widget {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("lightbox");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    header.add_css_class("lightbox-header");
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_hexpand(true);
    titles.set_valign(gtk::Align::Center);
    let t = gtk::Label::new(Some(title));
    t.add_css_class("heading");
    t.set_xalign(0.0);
    t.set_ellipsize(gtk::pango::EllipsizeMode::End);
    t.set_widget_name("lightbox-title");
    let s = gtk::Label::new(Some(subtitle));
    s.add_css_class("caption");
    s.add_css_class("dim-label");
    s.set_xalign(0.0);
    s.set_widget_name("lightbox-subtitle");
    titles.append(&t);
    titles.append(&s);
    header.append(&titles);
    for a in actions {
        header.append(a);
    }
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.add_css_class("flat");
    close.add_css_class("circular");
    close.set_tooltip_text(Some(&fl!("close")));
    close.set_widget_name("lightbox-close");
    close.connect_clicked(glib::clone!(
        #[weak] ui,
        move |_| {
            ui.lightbox.close();
        }
    ));
    header.append(&close);
    // The header still moves the window, as a title bar would.
    page.append(&gtk::WindowHandle::builder().child(&header).build());

    body.set_vexpand(true);
    page.append(body);
    if let Some(c) = caption {
        page.append(c);
    }

    page.upcast()
}

/// Updates the title and subtitle of a page made by [`frame`].
pub fn set_titles(page: &gtk::Widget, title: &str, subtitle: &str) {
    for (name, text) in [("lightbox-title", title), ("lightbox-subtitle", subtitle)] {
        if let Some(l) = find(page, name).and_then(|w| w.downcast::<gtk::Label>().ok()) {
            l.set_label(text);
        }
    }
}

/// Updates the subtitle of a page made by [`frame`].
pub fn set_subtitle(page: &gtk::Widget, subtitle: &str) {
    if let Some(l) = find(page, "lightbox-subtitle").and_downcast::<gtk::Label>() {
        l.set_label(subtitle);
    }
}

fn find(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if w.widget_name() == name {
        return Some(w.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(found) = find(&c, name) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// A flat round header button.
pub fn action(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.add_css_class("circular");
    b.set_tooltip_text(Some(tooltip));
    b
}
