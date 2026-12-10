//! Float placement and the exclusion space ([CSS 2 §9.5]).
//!
//! Every block formatting context (BFC) owns an [`ExclusionSpace`]: the
//! margin boxes of the floats placed in it so far, in absolute coordinates.
//! It answers two questions, as LayoutNG's `NGExclusionSpace` does:
//!
//! * where the next float goes ([`ExclusionSpace::place_float`], the nine
//!   placement rules of CSS 2 §9.5.1), and
//! * how much horizontal room a line box or a new BFC has at a given vertical
//!   position ([`ExclusionSpace::opportunity`]).
//!
//! [CSS 2 §9.5]: https://www.w3.org/TR/CSS2/visuren.html#floats

use crate::fragment::Rect;
use chrominos_css::properties::{Clear, Float};

const EPSILON: f32 = 0.01;

/// Which side a float hugs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FloatSide {
    /// `float: left`
    Left,
    /// `float: right`
    Right,
}

impl FloatSide {
    /// The side for a computed `float` value (`None` for `float: none`).
    pub(crate) fn of(f: Float) -> Option<Self> {
        match f {
            Float::Left => Some(Self::Left),
            Float::Right => Some(Self::Right),
            Float::None => None,
        }
    }
}

/// The floats of one block formatting context.
#[derive(Clone, Debug, Default)]
pub(crate) struct ExclusionSpace {
    /// Margin boxes of placed floats.
    floats: Vec<(Rect, FloatSide)>,
    /// A float's top may not be above the top of any earlier float
    /// (CSS 2 §9.5.1 rule 5).
    min_top: f32,
}

impl ExclusionSpace {
    /// Whether any float has been placed.
    pub(crate) fn is_empty(&self) -> bool {
        self.floats.is_empty()
    }

    /// How many floats have been placed.
    pub(crate) fn len(&self) -> usize {
        self.floats.len()
    }

    /// Whether every float ends at or above `y`: nothing from there down
    /// is next to one.
    pub(crate) fn all_above(&self, y: f32) -> bool {
        self.floats.iter().all(|(r, _)| r.bottom() <= y + EPSILON)
    }

    /// Floats intersecting the band `[y, y + height)`. A zero-height band
    /// is treated as a line at `y`.
    fn overlapping(&self, y: f32, height: f32) -> impl Iterator<Item = &(Rect, FloatSide)> {
        let bottom = y + height.max(EPSILON);
        self.floats.iter().filter(move |(r, _)| r.height > 0.0 && r.y < bottom && r.bottom() > y)
    }

    /// The horizontal space left by floats within `[x0, x0 + width]` for the
    /// band `[y, y + height)`: `(left edge, available width)`.
    pub(crate) fn opportunity(&self, x0: f32, width: f32, y: f32, height: f32) -> (f32, f32) {
        let (mut left, mut right) = (x0, x0 + width);
        for (r, side) in self.overlapping(y, height) {
            match side {
                FloatSide::Left => left = left.max(r.right()),
                FloatSide::Right => right = right.min(r.x),
            }
        }
        (left, (right - left).max(0.0))
    }

    /// Places a float whose margin box is `w` × `h` in a containing block
    /// spanning `[x0, x0 + cb_width]`, no higher than `min_y`. Returns the
    /// margin box.
    pub(crate) fn place_float(&mut self, side: FloatSide, w: f32, h: f32, x0: f32, cb_width: f32, min_y: f32) -> Rect {
        let mut y = min_y.max(self.min_top);
        let x = loop {
            let (left, avail) = self.opportunity(x0, cb_width, y, h);
            let blocked = self.overlapping(y, h).next().is_some();
            if w <= avail + EPSILON || !blocked {
                break match side {
                    FloatSide::Left => left,
                    FloatSide::Right => left + avail - w,
                };
            }
            // Move below the highest float bottom that is in the way.
            let next = self.overlapping(y, h).map(|(r, _)| r.bottom()).filter(|&b| b > y).fold(f32::INFINITY, f32::min);
            if !next.is_finite() {
                break match side {
                    FloatSide::Left => left,
                    FloatSide::Right => left + avail - w,
                };
            }
            y = next;
        };
        let rect = Rect::new(x, y, w, h);
        self.min_top = y;
        self.floats.push((rect, side));
        rect
    }

    /// The y a box with `clear` must start at, if any floats are cleared.
    pub(crate) fn clearance_y(&self, clear: Clear) -> Option<f32> {
        let wanted = |side: FloatSide| match clear {
            Clear::None => false,
            Clear::Left => side == FloatSide::Left,
            Clear::Right => side == FloatSide::Right,
            Clear::Both => true,
        };
        self.floats.iter().filter(|(_, s)| wanted(*s)).map(|(r, _)| r.bottom()).reduce(f32::max)
    }

    /// The lowest float bottom (for BFC roots, which contain their floats).
    pub(crate) fn max_bottom(&self) -> Option<f32> {
        self.floats.iter().map(|(r, _)| r.bottom()).reduce(f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_stack_horizontally_then_wrap_down() {
        let mut s = ExclusionSpace::default();
        let a = s.place_float(FloatSide::Left, 100.0, 50.0, 0.0, 250.0, 0.0);
        let b = s.place_float(FloatSide::Left, 100.0, 30.0, 0.0, 250.0, 0.0);
        assert_eq!((a.x, a.y, b.x, b.y), (0.0, 0.0, 100.0, 0.0));
        // No room for a third beside the first two: goes below the shorter one.
        let c = s.place_float(FloatSide::Left, 100.0, 10.0, 0.0, 250.0, 0.0);
        assert_eq!((c.x, c.y), (100.0, 30.0));
    }

    #[test]
    fn right_floats_and_opportunities() {
        let mut s = ExclusionSpace::default();
        s.place_float(FloatSide::Left, 100.0, 50.0, 10.0, 400.0, 0.0);
        let r = s.place_float(FloatSide::Right, 50.0, 20.0, 10.0, 400.0, 0.0);
        assert_eq!((r.x, r.y), (360.0, 0.0));
        assert_eq!(s.opportunity(10.0, 400.0, 0.0, 10.0), (110.0, 250.0));
        assert_eq!(s.opportunity(10.0, 400.0, 30.0, 10.0), (110.0, 300.0));
        assert_eq!(s.opportunity(10.0, 400.0, 60.0, 10.0), (10.0, 400.0));
    }

    #[test]
    fn later_floats_are_never_higher_and_clearance() {
        let mut s = ExclusionSpace::default();
        s.place_float(FloatSide::Left, 10.0, 40.0, 0.0, 300.0, 20.0);
        let b = s.place_float(FloatSide::Right, 10.0, 10.0, 0.0, 300.0, 0.0);
        assert_eq!(b.y, 20.0);
        assert_eq!(s.clearance_y(Clear::Left), Some(60.0));
        assert_eq!(s.clearance_y(Clear::Right), Some(30.0));
        assert_eq!(s.clearance_y(Clear::None), None);
    }
}
