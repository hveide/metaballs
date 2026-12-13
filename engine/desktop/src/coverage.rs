//! Track the uncovered parts of a monitor's work area. Subtracting rectangles
//! handles snapped windows, overlaps and monitors left of the primary display.
#[derive(Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub struct Coverage(Vec<Rect>);

impl Coverage {
    pub fn new(work: Rect) -> Self {
        Self(vec![work])
    }

    pub fn covered(&self) -> bool {
        self.0.is_empty()
    }

    pub fn subtract(&mut self, window: Rect) {
        // Allow a pixel of slack at a snapped edge for DPI rounding.
        let w = Rect {
            left: window.left.saturating_sub(1),
            top: window.top.saturating_sub(1),
            right: window.right.saturating_add(1),
            bottom: window.bottom.saturating_add(1),
        };
        // Work backwards so newly produced fragments aren't visited again.
        for i in (0..self.0.len()).rev() {
            let r = self.0[i];
            let top = r.top.max(w.top);
            let bottom = r.bottom.min(w.bottom);
            if top >= bottom || r.left >= w.right || r.right <= w.left {
                continue;
            }
            self.0.swap_remove(i);
            if top > r.top {
                self.0.push(Rect { bottom: top, ..r });
            }
            if bottom < r.bottom {
                self.0.push(Rect { top: bottom, ..r });
            }
            if w.left > r.left {
                self.0.push(Rect { top, bottom, right: w.left, ..r });
            }
            if w.right < r.right {
                self.0.push(Rect { top, bottom, left: w.right, ..r });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { left: -1920, top: 0, right: 0, bottom: 1032 };

    #[test]
    fn snaps_require_the_whole_work_area() {
        let mut screen = Coverage::new(WORK);
        screen.subtract(Rect { right: -960, ..WORK });
        screen.subtract(Rect { left: -960, bottom: 516, ..WORK });
        screen.subtract(Rect { left: -960, top: 516, bottom: 990, ..WORK });
        assert!(!screen.covered()); // visible strip below the bottom right window
        screen.subtract(Rect { left: -970, top: 950, ..WORK });
        assert!(screen.covered());
    }

    #[test]
    fn gaps_and_overlaps_do_not_count_twice() {
        let mut screen = Coverage::new(WORK);
        let half = Rect { right: -960, ..WORK };
        screen.subtract(half);
        screen.subtract(half);
        screen.subtract(Rect { left: -900, ..WORK });
        assert!(!screen.covered());
        screen.subtract(Rect { left: -959, ..WORK });
        assert!(screen.covered());
    }

    #[test]
    fn monitor_coordinates_and_maximized_borders() {
        let mut screen = Coverage::new(WORK);
        screen.subtract(Rect { left: 0, right: 1920, ..WORK });
        assert!(!screen.covered());
        screen.subtract(Rect { left: -1928, top: -8, right: 8, bottom: 1040 });
        assert!(screen.covered());
    }
}
