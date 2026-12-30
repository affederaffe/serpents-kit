//! The chat list beside the open chat or, in a narrow window (`collapsed`), only one
//! of the two, with the way back that phones have: a button, a swipe, Escape.
//!
//! libadwaita's `AdwNavigationSplitView` looks the same, but moves both sides into
//! another container when it collapses. GTK's lists then build all their rows anew:
//! the window stood still for 0.2 s whenever it was made narrower or wider than the
//! limit. Here both sides stay where they are, and one of them is hidden, or slides
//! out while the other one takes its room.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

/// The list's width beside the chat: a quarter of the window, within these (in sp).
const SIDEBAR: (f64, f64) = (320.0, 420.0);
/// No narrower by hand (in sp); the chat keeps at least as much.
const LEAST: f64 = 220.0;
/// Where the edge between both can be grabbed, on either side of it.
const GRIP: i32 = 4;
/// How far the list moves aside while the chat slides over it, of its width.
const ASIDE: f64 = 0.2;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::Panes)]
    pub struct Panes {
        /// Only one side is shown.
        #[property(get, set = Self::set_collapsed, explicit_notify)]
        collapsed: Cell<bool>,
        /// It is the chat.
        #[property(get, set = Self::set_show_content, explicit_notify)]
        show_content: Cell<bool>,
        pub(super) sidebar: adw::Bin,
        pub(super) content: adw::Bin,
        /// Behind the list: a side pane's colour, only beside the chat. (Were it the
        /// list's own, all its rows would get their styles anew with each change.)
        wall: gtk::Box,
        /// The list's width as the user set it; 0: by the window's.
        #[property(get, set = Self::set_sidebar_width, explicit_notify)]
        sidebar_width: Cell<i32>,
        /// Over the edge between both: invisible, but it shows the pointer for it.
        grip: gtk::Box,
        /// Over the list while the chat slides, and along the chat's edge.
        dimming: gtk::Box,
        shadow: gtk::Box,
        /// 0: the list, 1: the chat, between them on the way.
        position: Cell<f64>,
        slide: OnceCell<adw::SpringAnimation>,
        /// 1: both sides beside each other, 0: only one, between them on the way.
        beside: Cell<f64>,
        fold: OnceCell<adw::SpringAnimation>,
        /// It starts as soon as this is mapped again.
        fold_waits: Cell<bool>,
        swipe: OnceCell<adw::SwipeTracker>,
        /// Where the keyboard was in each side when it was hidden.
        focus: [RefCell<glib::WeakRef<gtk::Widget>>; 2],
        /// Where it was when both were hidden for a moment.
        last_focus: RefCell<glib::WeakRef<gtk::Widget>>,
    }

    impl Default for Panes {
        fn default() -> Self {
            // Drawn by the theme, as in an `AdwNavigationView`.
            let part = |name| gtk::Box::builder().css_name(name).can_target(false).build();
            Self {
                collapsed: Cell::default(),
                show_content: Cell::default(),
                sidebar: adw::Bin::new(),
                content: adw::Bin::new(),
                sidebar_width: Cell::default(),
                grip: gtk::Box::builder().css_name("widget").build(),
                wall: part("widget"),
                dimming: part("dimming"),
                shadow: part("shadow"),
                position: Cell::default(),
                slide: OnceCell::new(),
                beside: Cell::new(1.0),
                fold: OnceCell::new(),
                fold_waits: Cell::default(),
                swipe: OnceCell::new(),
                focus: Default::default(),
                last_focus: Default::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Panes {
        const NAME: &'static str = "KitPanes";
        type Type = super::Panes;
        type ParentType = gtk::Widget;
        type Interfaces = (adw::Swipeable,);

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("navigation-view");
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for Panes {
        fn constructed(&self) {
            self.parent_constructed();
            let this = self.obj();
            this.set_overflow(gtk::Overflow::Hidden);
            // The chat slides over the list, which must not shine through.
            self.content.add_css_class("background");
            // Drawn in this order.
            self.wall.add_css_class("sidebar-pane");
            for part in [self.wall.upcast_ref::<gtk::Widget>(), self.sidebar.upcast_ref(), self.dimming.upcast_ref(), self.shadow.upcast_ref(), self.content.upcast_ref(), self.grip.upcast_ref()] {
                part.set_parent(&*this);
            }
            let animation = |set: fn(&Self, f64), end: fn(&Self) -> f64| {
                let target = adw::CallbackAnimationTarget::new(glib::clone!(
                    #[weak(rename_to = this)] self,
                    move |value| set(&this, value)
                ));
                let animation = adw::SpringAnimation::new(&*this, 0.0, 1.0, adw::SpringParams::new(1.0, 0.5, 500.0), target);
                animation.set_clamp(true);
                animation.connect_done(glib::clone!(
                    #[weak(rename_to = this)] self,
                    move |_| set(&this, end(&this))
                ));
                animation
            };
            self.slide.set(animation(Self::set_position, |this| f64::from(u8::from(this.show_content.get())))).expect("new");
            self.fold.set(animation(Self::set_beside, |this| f64::from(u8::from(!this.collapsed.get())))).expect("new");

            let swipe = adw::SwipeTracker::new(&*this);
            swipe.connect_begin_swipe(glib::clone!(
                #[weak(rename_to = this)] self,
                move |_| {
                    this.slide().pause();
                    this.end_fold();
                }
            ));
            swipe.connect_update_swipe(glib::clone!(
                #[weak(rename_to = this)] self,
                move |_, position| {
                    if this.collapsed.get() {
                        this.set_position(position);
                    }
                }
            ));
            swipe.connect_end_swipe(glib::clone!(
                #[weak(rename_to = this)] self,
                move |_, speed, to| this.show(to > 0.5, speed)
            ));
            self.swipe.set(swipe).expect("new");

            self.connect_grip();
            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(glib::clone!(
                #[weak(rename_to = this)] self,
                #[upgrade_or] glib::Propagation::Proceed,
                move |_, key, _, pressed| {
                    use gtk::gdk::{Key, ModifierType};
                    let pressed = pressed & gtk::accelerator_get_default_mod_mask();
                    let towards_list = if this.rtl() { Key::Right } else { Key::Left };
                    let back = pressed.is_empty() && matches!(key, Key::Escape | Key::Back) || pressed == ModifierType::ALT_MASK && key == towards_list;
                    if back && this.go_back() { glib::Propagation::Stop } else { glib::Propagation::Proceed }
                }
            ));
            this.add_controller(keys);
            // The mouse's button for it.
            let click = gtk::GestureClick::builder().button(8).build();
            click.connect_pressed(glib::clone!(
                #[weak(rename_to = this)] self,
                move |click, _, _, _| {
                    if this.go_back() {
                        click.set_state(gtk::EventSequenceState::Claimed);
                    }
                }
            ));
            this.add_controller(click);
            self.arrange();
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl Panes {
        fn slide(&self) -> &adw::SpringAnimation {
            self.slide.get().expect("made at first")
        }

        fn fold(&self) -> &adw::SpringAnimation {
            self.fold.get().expect("made at first")
        }

        /// From `from` to `to`, starting with `speed`.
        fn play(animation: &adw::SpringAnimation, from: f64, to: f64, speed: f64) {
            animation.pause();
            animation.set_value_from(from);
            animation.set_value_to(to);
            animation.set_initial_velocity(speed);
            animation.play();
        }

        fn start_fold(&self) {
            Self::play(self.fold(), self.beside.get(), f64::from(u8::from(!self.collapsed.get())), 0.0);
        }

        /// One side or both, without the rest of the way there.
        fn end_fold(&self) {
            self.fold_waits.set(false);
            self.fold().pause();
            self.set_beside(f64::from(u8::from(!self.collapsed.get())));
        }

        fn rtl(&self) -> bool {
            self.obj().direction() == gtk::TextDirection::Rtl
        }

        fn set_collapsed(&self, collapsed: bool) {
            if self.collapsed.replace(collapsed) == collapsed {
                return;
            }
            self.slide().pause();
            self.position.set(f64::from(u8::from(self.show_content.get())));
            if self.obj().is_mapped() {
                self.keep_focus();
            }
            self.arrange();
            self.restore_focus();
            self.obj().queue_resize();
            // Not as the window opens. (The `AdwBreakpointBin` around this hides it for
            // a moment while it changes something, and what is hidden is not animated.)
            let seen = self.obj().width() > 0 && self.obj().parent().is_some_and(|p| p.is_mapped());
            if seen && self.obj().is_mapped() {
                self.start_fold();
            } else if seen {
                self.fold_waits.set(true);
            } else {
                self.end_fold();
            }
            self.obj().notify_collapsed();
        }

        fn set_show_content(&self, content: bool) {
            if self.show_content.get() != content {
                self.show(content, 0.0);
            }
        }

        /// Shows the chat or the list, sliding there from where it is now.
        fn show(&self, content: bool, speed: f64) {
            let changed = self.show_content.replace(content) != content;
            let to = f64::from(u8::from(content));
            self.keep_focus();
            self.slide().pause();
            if changed {
                self.end_fold();
            }
            if self.collapsed.get() && self.obj().is_mapped() {
                Self::play(self.slide(), self.position.get(), to, speed);
                // On the way: both are there.
                self.arrange();
            } else {
                self.set_position(to);
            }
            self.restore_focus();
            if changed {
                self.obj().notify_show_content();
            }
        }

        /// From the chat to the list, if the list is hidden.
        fn go_back(&self) -> bool {
            let hidden = self.collapsed.get() && self.show_content.get();
            if hidden {
                self.show(false, 0.0);
            }
            hidden
        }

        fn set_sidebar_width(&self, width: i32) {
            if self.sidebar_width.replace(width) != width {
                self.obj().queue_allocate();
                self.obj().notify_sidebar_width();
            }
        }

        /// The edge between both is dragged; two clicks, and the width is as at first.
        fn connect_grip(&self) {
            self.grip.set_cursor_from_name(Some("col-resize"));
            // On the whole: the grip itself moves along.
            let drag = gtk::GestureDrag::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
            let start = std::rc::Rc::new(Cell::new(0));
            drag.connect_drag_begin(glib::clone!(
                #[weak(rename_to = this)] self,
                #[strong] start,
                move |drag, x, y| {
                    let on_it = this.grip.is_child_visible() && this.grip.compute_bounds(&*this.obj()).is_some_and(|b| b.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
                    drag.set_state(if on_it { gtk::EventSequenceState::Claimed } else { gtk::EventSequenceState::Denied });
                    start.set(this.sidebar.width());
                }
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak(rename_to = this)] self,
                move |_, x, _| {
                    let x = if this.rtl() { -x } else { x } as i32;
                    if x != 0 {
                        // As far as it can go: beyond, it would not follow the way back.
                        this.set_sidebar_width(this.fitting(start.get() + x, this.obj().width()));
                    }
                }
            ));
            self.obj().add_controller(drag);
            let click = gtk::GestureClick::new();
            click.connect_pressed(glib::clone!(
                #[weak(rename_to = this)] self,
                move |_, times, _, _| {
                    if times == 2 {
                        this.set_sidebar_width(0);
                    }
                }
            ));
            self.grip.add_controller(click);
        }

        fn set_position(&self, position: f64) {
            self.position.set(position.clamp(0.0, 1.0));
            self.arrange();
            self.obj().queue_allocate();
        }

        fn set_beside(&self, beside: f64) {
            self.beside.set(beside.clamp(0.0, 1.0));
            self.arrange();
            self.obj().queue_allocate();
        }

        /// Whether something of both sides is there, next to each other.
        fn both(&self) -> bool {
            !self.collapsed.get() || self.beside.get() > 0.0
        }

        /// What is shown, by where the chat is.
        fn arrange(&self) {
            let (alone, position) = (!self.both(), self.position.get());
            let sliding = alone && (position > 0.0 && position < 1.0 || self.slide().state() == adw::AnimationState::Playing);
            let parts: [(&gtk::Widget, bool); 6] = [
                (self.grip.upcast_ref(), !self.collapsed.get() && self.beside.get() == 1.0),
                (self.wall.upcast_ref(), !alone),
                (self.sidebar.upcast_ref(), !alone || sliding || position == 0.0),
                (self.content.upcast_ref(), !alone || sliding || position == 1.0),
                (self.dimming.upcast_ref(), sliding),
                (self.shadow.upcast_ref(), sliding),
            ];
            for (part, shown) in parts {
                if part.is_child_visible() != shown {
                    part.set_child_visible(shown);
                    self.obj().queue_resize();
                }
            }
            if let Some(swipe) = self.swipe.get() {
                swipe.set_enabled(self.collapsed.get() && self.show_content.get());
                swipe.set_reversed(self.rtl());
            }
        }

        fn sides(&self) -> [&adw::Bin; 2] {
            [&self.sidebar, &self.content]
        }

        fn focused(&self) -> Option<gtk::Widget> {
            self.obj().root().and_then(|r| r.focus())
        }

        fn keep_focus(&self) {
            let Some(at) = self.focused() else { return };
            for (side, kept) in self.sides().into_iter().zip(&self.focus) {
                if at.is_ancestor(side) {
                    kept.replace(at.downgrade());
                }
            }
        }

        /// The keyboard does not stay in the side that goes away.
        fn restore_focus(&self) {
            if !self.collapsed.get() || !self.obj().is_mapped() {
                return;
            }
            let shown = usize::from(self.show_content.get());
            let (side, other) = (self.sides()[shown], self.sides()[1 - shown]);
            // Not if it is elsewhere, e.g. in a dialog.
            if self.focused().is_some_and(|f| !f.is_ancestor(other)) {
                return;
            }
            let before = self.focus[shown].borrow().upgrade().filter(|w| w.is_ancestor(side));
            if !before.is_some_and(|w| take_focus(&w)) {
                side.child_focus(gtk::DirectionType::TabForward);
            }
        }

        fn least(&self, side: &adw::Bin) -> i32 {
            side.measure(gtk::Orientation::Horizontal, -1).0
        }

        fn px(&self, sp: f64) -> f64 {
            adw::LengthUnit::Sp.to_px(sp, Some(&self.obj().settings()))
        }

        /// `side` as the list's width, or as close as `width` px for both allow.
        fn fitting(&self, side: i32, width: i32) -> i32 {
            let least = self.px(LEAST).round() as i32;
            let (list, chat) = (self.least(&self.sidebar).max(least), self.least(&self.content).max(least));
            side.min(width - chat).max(list)
        }

        /// The list's width beside the chat, in `width` px for both.
        fn width_beside(&self, width: i32) -> i32 {
            if self.sidebar_width.get() > 0 {
                return self.fitting(self.sidebar_width.get(), width);
            }
            let [min, max] = [SIDEBAR.0, SIDEBAR.1].map(|w| self.px(w));
            let wanted = (f64::from(width) * 0.25).clamp(min, max).round() as i32;
            wanted.min(width - self.least(&self.content)).max(min.round() as i32).max(self.least(&self.sidebar))
        }
    }

    /// Moves the keyboard to `widget`, if it is shown. What a text field has in it is
    /// not selected: the next key would replace it.
    fn take_focus(widget: &gtk::Widget) -> bool {
        widget.is_mapped() && widget.downcast_ref::<gtk::Text>().map_or_else(|| widget.grab_focus(), |t| t.grab_focus_without_selecting())
    }

    impl WidgetImpl for Panes {
        fn map(&self) {
            self.parent_map();
            if self.fold_waits.take() {
                self.start_fold();
                let before = self.last_focus.take().upgrade();
                if !before.is_some_and(|w| take_focus(&w)) {
                    self.restore_focus();
                }
                // Whoever is typing goes on typing: GTK noticed that the keyboard's place
                // was hidden, and moves it on once more with one of the next frames.
                let (Some(kept), left) = (self.focused().map(|w| w.downgrade()), Cell::new(3)) else { return };
                self.obj().add_tick_callback(move |this, _| {
                    let Some(kept) = kept.upgrade() else { return glib::ControlFlow::Break };
                    if this.root().and_then(|r| r.focus()).as_ref() != Some(&kept) {
                        take_focus(&kept);
                    }
                    left.set(left.get() - 1);
                    if left.get() > 0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
                });
            }
        }

        fn unmap(&self) {
            // Before GTK looks for another place for it.
            let at = self.focused().filter(|w| w.is_ancestor(&*self.obj()));
            self.last_focus.replace(at.map(|w| w.downgrade()).unwrap_or_default());
            self.keep_focus();
            self.parent_unmap();
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let [side, content] = self.sides().map(|s| s.measure(orientation, -1));
            if orientation == gtk::Orientation::Horizontal && !self.collapsed.get() {
                // What it needs at least: a width set by hand gives way.
                let side = if self.sidebar_width.get() > 0 { self.fitting(0, 0) } else { self.width_beside(0) };
                return (side + content.0, side + content.1, -1, -1);
            }
            (side.0.max(content.0), side.1.max(content.1), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let place = |part: &gtk::Widget, x: i32, w: i32| {
                if part.is_child_visible() {
                    let x = if self.rtl() { width - x - w } else { x };
                    // GTK wants to be asked before.
                    let _ = part.measure(gtk::Orientation::Horizontal, -1);
                    part.size_allocate(&gtk::Allocation::new(x, 0, w, height), -1);
                }
            };
            if self.both() {
                let (side, beside) = (self.width_beside(width), self.beside.get());
                let between = |alone: i32| (f64::from(alone) + f64::from(side - alone) * beside).round() as i32;
                // The one that stays gets the room of the one that leaves.
                let content = self.show_content.get();
                let edge = between(if content { 0 } else { width });
                let (list, chat) = if content { (side, width - edge) } else { (edge, width - side) };
                place(self.wall.upcast_ref(), edge - list, list);
                place(self.sidebar.upcast_ref(), edge - list, list);
                place(self.content.upcast_ref(), edge, chat.max(self.least(&self.content)));
                place(self.grip.upcast_ref(), edge - GRIP, 2 * GRIP);
                self.wall.set_opacity(if content { 1.0 } else { beside });
                return;
            }
            let position = self.position.get();
            let at = |part: f64| (f64::from(width) * part).round() as i32;
            let edge = at(1.0 - position);
            place(self.sidebar.upcast_ref(), -at(ASIDE * position), width.max(self.least(&self.sidebar)));
            place(self.content.upcast_ref(), edge, width.max(self.least(&self.content)));
            place(self.dimming.upcast_ref(), 0, edge.max(0));
            self.dimming.set_opacity(position);
            let (now, before) = if self.rtl() { ("left", "right") } else { ("right", "left") };
            if !self.shadow.has_css_class(now) {
                self.shadow.remove_css_class(before);
                self.shadow.add_css_class(now);
            }
            let wide = self.shadow.measure(gtk::Orientation::Horizontal, -1).1;
            place(self.shadow.upcast_ref(), edge - wide, wide);
        }
    }

    impl SwipeableImpl for Panes {
        fn distance(&self) -> f64 {
            f64::from(self.obj().width())
        }

        fn progress(&self) -> f64 {
            self.position.get()
        }

        fn cancel_progress(&self) -> f64 {
            f64::from(u8::from(self.show_content.get()))
        }

        fn snap_points(&self) -> Vec<f64> {
            vec![0.0, 1.0]
        }

        fn swipe_area(&self, _: adw::NavigationDirection, _: bool) -> gtk::gdk::Rectangle {
            gtk::gdk::Rectangle::new(0, 0, self.obj().width(), self.obj().height())
        }
    }
}

glib::wrapper! {
    pub struct Panes(ObjectSubclass<imp::Panes>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, adw::Swipeable;
}

impl Panes {
    pub fn new(sidebar: &impl IsA<gtk::Widget>, content: &impl IsA<gtk::Widget>) -> Self {
        let this: Self = glib::Object::new();
        this.imp().sidebar.set_child(Some(sidebar));
        this.imp().content.set_child(Some(content));
        this
    }
}
