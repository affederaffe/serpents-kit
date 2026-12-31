//! What a row of the message list holds, and which message it shows.
//!
//! That is no widget name: names are for style sheets, and GTK reuses the styles it has
//! worked out only for widgets that are called the same. With a name of its own for every
//! row, all parts of every message went through all style rules again: 20 ms each, which
//! made scrolling stutter where older messages came in.

use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Row)]
    pub struct Row {
        /// The message's id; empty for a day, say.
        #[property(get, set)]
        pub message: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "KitRow";
        type Type = super::Row;
        type ParentType = adw::Bin;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Row {}
    impl WidgetImpl for Row {}
    impl BinImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Row {
    fn default() -> Self {
        glib::Object::new()
    }
}
