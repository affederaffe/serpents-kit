//! Where the floating call is: somewhere between the bars at the top and at the bottom of
//! the window. Its place is kept as a share of the room there, so that it stays at the
//! right, say, whatever the window's size; and it is found out whenever the window is laid
//! out, not after that.

/// How far it stays away from the window's edges and the bars.
pub const MARGIN: i32 = 8;

/// The room it has, in the window's coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Room {
    /// In a window of `size`, below `top` and above `bottom`.
    pub fn new(size: (i32, i32), top: i32, bottom: i32) -> Self {
        let (top, bottom) = (top.clamp(0, size.1), bottom.clamp(0, size.1));
        Self { x: MARGIN, y: top + MARGIN, width: (size.0 - 2 * MARGIN).max(1), height: (bottom - top - 2 * MARGIN).max(1) }
    }

    /// The upper left corner of something of `size`, at `share` of what is left beside
    /// it. If it does not fit, it begins where the room does.
    pub fn place(&self, size: (i32, i32), share: (f64, f64)) -> (i32, i32) {
        let along = |start: i32, room: i32, size: i32, share: f64| start + (f64::from((room - size).max(0)) * share.clamp(0.0, 1.0)).round() as i32;
        (along(self.x, self.width, size.0, share.0), along(self.y, self.height, size.1, share.1))
    }

    /// The reverse: the share for the corner at `at`, or the nearest there is. Where
    /// nothing is left beside it, it is still `before`.
    pub fn share(&self, size: (i32, i32), at: (i32, i32), before: (f64, f64)) -> (f64, f64) {
        let along = |start: i32, room: i32, size: i32, at: i32, before: f64| {
            let free = room - size;
            if free <= 0 { before } else { (f64::from(at - start) / f64::from(free)).clamp(0.0, 1.0) }
        };
        (along(self.x, self.width, size.0, at.0, before.0), along(self.y, self.height, size.1, at.1, before.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_where_it_was_in_any_window() {
        let (small, large) = (Room::new((900, 700), 47, 650), Room::new((2560, 1400), 47, 1350));
        let size = (320, 300);
        // At the right, at the top: there in both.
        assert_eq!(small.place(size, (1.0, 0.0)), (900 - 320 - MARGIN, 47 + MARGIN));
        assert_eq!(large.place(size, (1.0, 0.0)), (2560 - 320 - MARGIN, 47 + MARGIN));
        // Anywhere: back in the same place after the window was large.
        let share = small.share(size, (431, 222), (0.0, 0.0));
        assert_eq!(small.place(size, share), (431, 222));
        let there = large.place(size, share);
        assert_eq!(small.place(size, large.share(size, there, share)), (431, 222));
        // In the middle, it is in the middle.
        let middle = small.share(size, (290, 0), (0.0, 0.0));
        assert_eq!(large.place(size, middle).0, 1120);
    }

    #[test]
    fn it_covers_no_bar() {
        let room = Room::new((900, 700), 47, 650);
        for at in [(-500, -500), (5000, 5000), (300, 20), (300, 640)] {
            let (x, y) = room.place((320, 300), room.share((320, 300), at, (0.5, 0.5)));
            assert!(x >= 0 && x + 320 <= 900 && y >= 47 && y + 300 <= 650, "{at:?}: {x}, {y}");
        }
        // Too large for it: from the bar at the top on, and once there is room again, as before.
        let narrow = Room::new((300, 200), 47, 150);
        assert_eq!(narrow.place((320, 300), (1.0, 1.0)), (MARGIN, 47 + MARGIN));
        assert_eq!(narrow.share((320, 300), (0, 0), (1.0, 0.7)), (1.0, 0.7));
    }
}
