//! The pictures of a call: one large, the others small below it, in the middle. A click
//! on a small one makes it the large one. And the frame of the floating call, which has
//! the size it is given (`floating.rs`), whatever is in it.

use std::cell::{Cell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// Between the pictures.
const GAP: i32 = 8;
/// Less than that, and there is nothing to see.
const LEAST: (i32, i32) = (200, 210);

type Moved = Box<dyn Fn(&gtk::Widget, bool)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CallStage {
        /// Each with the picture that says how wide it is for its height.
        pub tiles: RefCell<Vec<(gtk::Widget, gtk::Picture)>>,
        /// The chosen one; another one is large while it is not there.
        pub chosen: Cell<usize>,
        /// The large one now.
        pub large: Cell<Option<usize>>,
        /// Told of each tile whether it is the large one, when that changes.
        pub moved: RefCell<Option<Moved>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CallStage {
        const NAME: &'static str = "KitCallStage";
        type Type = super::CallStage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for CallStage {
        fn dispose(&self) {
            for (tile, _) in self.tiles.take() {
                tile.unparent();
            }
        }
    }

    impl WidgetImpl for CallStage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            // The pictures get what there is, and never ask for more.
            let least = if orientation == gtk::Orientation::Horizontal { LEAST.0 } else { LEAST.1 };
            (least, least, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let tiles = self.tiles.borrow();
            let large = self.large.get();
            let small: Vec<&(gtk::Widget, gtk::Picture)> = tiles.iter().enumerate().filter(|(i, t)| Some(*i) != large && t.0.is_visible()).map(|(_, t)| t).collect();
            let shapes: Vec<f64> = small.iter().map(|(_, picture)| shape(picture)).collect();
            let (first, rest) = arrange((width, height), &shapes);
            let place = |tile: &gtk::Widget, (x, y, w, h): Place| {
                // GTK wants to be asked before.
                let (least_w, least_h) = (tile.measure(gtk::Orientation::Horizontal, -1).0, tile.measure(gtk::Orientation::Vertical, -1).0);
                tile.size_allocate(&gtk::Allocation::new(x, y, w.max(least_w), h.max(least_h)), -1);
            };
            if let Some((tile, _)) = large.and_then(|i| tiles.get(i)) {
                place(tile, first);
            }
            for ((tile, _), at) in small.into_iter().zip(rest) {
                place(tile, at);
            }
        }
    }

    #[derive(Default)]
    pub struct CallFrame;

    #[glib::object_subclass]
    impl ObjectSubclass for CallFrame {
        const NAME: &'static str = "KitCallFrame";
        type Type = super::CallFrame;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for CallFrame {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for CallFrame {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.obj().first_child().map_or((0, 0, -1, -1), |c| c.measure(orientation, for_size))
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct CallStage(ObjectSubclass<imp::CallStage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

glib::wrapper! {
    pub struct CallFrame(ObjectSubclass<imp::CallFrame>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// x, y, width, height.
type Place = (i32, i32, i32, i32);

/// How wide a picture is for its height; none has come yet: as most are.
fn shape(picture: &gtk::Picture) -> f64 {
    let known = picture.paintable().map(|p| p.intrinsic_aspect_ratio()).filter(|r| *r > 0.0);
    known.unwrap_or(16.0 / 9.0).clamp(0.5, 2.0)
}

/// Where the large picture goes, and the small ones, of the shapes `small`.
fn arrange((width, height): (i32, i32), small: &[f64]) -> (Place, Vec<Place>) {
    if small.is_empty() {
        return ((0, 0, width, height), Vec::new());
    }
    let gaps = GAP * (small.len() as i32 - 1);
    // A quarter of the height, or less if they are too many for the width.
    let most = f64::from((width - gaps).max(1)) / small.iter().sum::<f64>();
    let row = (f64::from(height) / 4.0).clamp(48.0, 160.0).min(most).max(1.0);
    let widths: Vec<i32> = small.iter().map(|s| (row * s) as i32).collect();
    let row = row as i32;
    let mut x = (width - gaps - widths.iter().sum::<i32>()) / 2;
    let y = height - row;
    let places = widths.into_iter().map(|w| {
        let place = (x, y, w, row);
        x += w + GAP;
        place
    });
    let places = places.collect();
    ((0, 0, width, (y - GAP).max(1)), places)
}

impl CallStage {
    /// `tiles`, each with its picture; the first is the large one at first. `moved` is
    /// told of each when one becomes large or small.
    pub fn new(tiles: &[(gtk::Widget, gtk::Picture)], moved: impl Fn(&gtk::Widget, bool) + 'static) -> Self {
        let this: Self = glib::Object::new();
        this.set_overflow(gtk::Overflow::Hidden);
        this.imp().moved.replace(Some(Box::new(moved)));
        for (tile, picture) in tiles {
            tile.set_parent(&this);
            this.imp().tiles.borrow_mut().push((tile.clone(), picture.clone()));
            tile.connect_visible_notify(glib::clone!(
                #[weak] this,
                move |_| this.refresh()
            ));
            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(
                #[weak] this,
                #[weak] tile,
                move |_, _, _, _| this.enlarge(&tile)
            ));
            tile.add_controller(click);
        }
        this.refresh();
        this
    }

    /// Makes `tile` the large one.
    pub fn enlarge(&self, tile: &gtk::Widget) {
        let at = self.imp().tiles.borrow().iter().position(|(t, _)| t == tile);
        if let Some(at) = at {
            self.imp().chosen.set(at);
            self.refresh();
        }
    }

    /// After one came or went, or its picture has another shape.
    pub fn refresh(&self) {
        let imp = self.imp();
        let tiles: Vec<gtk::Widget> = imp.tiles.borrow().iter().map(|(t, _)| t.clone()).collect();
        let chosen = Some(imp.chosen.get()).filter(|i| tiles.get(*i).is_some_and(|t| t.is_visible()));
        let large = chosen.or_else(|| tiles.iter().position(|t| t.is_visible()));
        if imp.large.replace(large) != large {
            for (i, tile) in tiles.iter().enumerate() {
                let is_large = Some(i) == large;
                tile.set_cursor_from_name((!is_large).then_some("pointer"));
                if let Some(moved) = &*imp.moved.borrow() {
                    moved(tile, is_large);
                }
            }
        }
        self.queue_resize();
    }
}

impl CallFrame {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let this: Self = glib::Object::new();
        child.set_parent(&this);
        this
    }

    /// The size it gets if `wanted`, where there is `room`: what is in it may need more. A
    /// height that is not given is as much as is needed.
    pub fn fit(&self, wanted: (i32, Option<i32>), room: (i32, i32)) -> (i32, i32) {
        let least = self.measure(gtk::Orientation::Horizontal, -1).0;
        let width = wanted.0.min(room.0).max(least);
        let (least, natural, ..) = self.measure(gtk::Orientation::Vertical, width);
        (width, wanted.1.unwrap_or(natural).min(room.1).max(least))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_ones_are_below_in_the_middle() {
        assert_eq!(arrange((800, 600), &[]), ((0, 0, 800, 600), vec![]));
        let (large, small) = arrange((800, 600), &[4.0 / 3.0]);
        assert_eq!(small, [(300, 450, 200, 150)]);
        assert_eq!(large, (0, 0, 800, 442));
        // Two of different shapes: as much room left of them as right.
        let (_, small) = arrange((800, 600), &[2.0, 0.5]);
        let (first, last) = (small[0], small[1]);
        assert!(first.0 - (800 - last.0 - last.2) <= 1 && last.0 == first.0 + first.2 + GAP);
        assert!(first.3 == 150 && first.2 == 300 && last.2 == 75);
        // More than fit in a row of that height: all of them in it, smaller.
        let (large, small) = arrange((400, 600), &[2.0; 6]);
        assert!(small.iter().all(|s| s.0 >= 0 && s.0 + s.2 <= 400 && s.1 + s.3 == 600));
        assert!(large.3 > 500);
        // Tiny: nothing is negative.
        let (large, small) = arrange((200, 50), &[1.5]);
        assert!(large.3 >= 1 && small[0].1 >= 0);
    }
}
