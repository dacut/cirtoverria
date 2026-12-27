//! Finding the points on segments, among many others.
//!
//! ```
//! use cva_point_tree::PointTree;
//!
//! let points = [(0, 0), (500, 500), (1_000, 1_000), (500, 0)];
//! let tree = PointTree::new(points.into_iter());
//! let mut found = Vec::new();
//! tree.near((0, 0), (1_000, 1_000), &mut |point, _| {
//!     // There can be some that are only near.
//!     if point.0 == point.1 {
//!         found.push(point);
//!     }
//! });
//! found.sort_unstable();
//! assert_eq!(found, [(0, 0), (500, 500), (1_000, 1_000)]);
//! ```

/// The coordinates of a point. They can be up to a [quarter](MAX_COORDINATE) of what an `i64` can
/// be, on both sides of zero, which leaves enough room for distances and what is multiplied. With
/// others, functions can panic or give wrong results.
pub type Position = (i64, i64);

/// The largest coordinate of a [`Position`]. The smallest is its negative.
pub const MAX_COORDINATE: i64 = i64::MAX / 4;

/// How far a point near a segment can be outside of the box around the segment, along each axis.
/// With 2, the squared distance would be 4, which is too far (see [`PointTree::near`]).
const OUTSIDE: i64 = 1;

/// How far a point near a segment can be from it, or a bit more. For segments that are not along an
/// axis, this can be more than 1.
const REACH: i64 = 2;

/// The most points that are looked at one by one.
const FEW: usize = 8;

/// Points in a tree of boxes, which finds those near a segment without looking at all others.
///
/// With `n` points, a segment that goes along an axis meets on the order of `sqrt(n)`
/// boxes at the most, besides those with points on it, and a short one only a few.
#[derive(Clone, Debug, Default)]
pub struct PointTree {
    /// The points with their indices. Those of each box are together.
    points: Vec<(Position, usize)>,

    /// The boxes, each before the two halves of it.
    boxes: Vec<PointBox>,
}

#[derive(Clone, Debug)]
struct PointBox {
    low: Position,
    high: Position,

    /// Where the second half is among the boxes, if this has halves.
    second: Option<usize>,
}

impl PointTree {
    /// A tree with these points.
    pub fn new(points: impl ExactSizeIterator<Item = Position>) -> Self {
        let mut points: Vec<_> = points.enumerate().map(|(index, point)| (point, index)).collect();
        let mut boxes = Vec::new();
        divide(&mut points, false, &mut boxes);
        Self { points, boxes }
    }

    /// The most bytes that a tree of `count` points has.
    pub fn max_size(count: usize) -> usize {
        // Boxes have at least half of the points they could, and there is one for each two of them.
        // The list can have room for twice as many.
        let bytes = size_of::<(Position, usize)>() + 4 * size_of::<PointBox>().div_ceil(FEW / 2);
        count.saturating_mul(bytes).saturating_add(1_000)
    }

    /// Gives all points on the segment `a`–`b`, with their indices, and some that are not. All with
    /// a [`squared_distance`] of up to 3 are there, as KiCad takes these for points on the segment.
    pub fn near(&self, a: Position, b: Position, found: &mut impl FnMut(Position, usize)) {
        if !self.points.is_empty() {
            self.near_in(0, &self.points, (a, b), found);
        }
    }

    /// The same for the box at `index`, which has `points`.
    fn near_in(
        &self,
        index: usize,
        points: &[(Position, usize)],
        segment: (Position, Position),
        found: &mut impl FnMut(Position, usize),
    ) {
        let area = &self.boxes[index];
        if !area.is_near(segment) {
            return;
        }
        let Some(second) = area.second else {
            return points.iter().for_each(|&(point, index)| found(point, index));
        };
        let (first_points, second_points) = points.split_at(points.len() / 2);
        self.near_in(index + 1, first_points, segment, found);
        self.near_in(second, second_points, segment, found);
    }
}

/// Which way the path from `a` over `b` to `c` turns, by the sign: zero if it is straight.
pub fn turn(a: Position, b: Position, c: Position) -> i128 {
    let (ab_x, ab_y) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ac_x, ac_y) = (i128::from(c.0 - a.0), i128::from(c.1 - a.1));
    ab_x * ac_y - ab_y * ac_x
}

/// The square of the distance from `point` to the segment `a`–`b`, rounded to a whole number, as
/// KiCad's `SEG::SquaredDistance` does.
pub fn squared_distance(a: Position, b: Position, point: Position) -> i128 {
    let (ab_x, ab_y) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ap_x, ap_y) = (i128::from(point.0 - a.0), i128::from(point.1 - a.1));
    let e = ap_x * ab_x + ap_y * ab_y;
    if e <= 0 {
        return ap_x * ap_x + ap_y * ap_y;
    }

    let f = ab_x * ab_x + ab_y * ab_y;
    if e >= f {
        let (bp_x, bp_y) = (i128::from(point.0 - b.0), i128::from(point.1 - b.1));
        return bp_x * bp_x + bp_y * bp_y;
    }
    let cross = turn(a, b, point) as f64;
    (cross * cross / f as f64).round() as i128
}

/// Adds the box around `points` and those in it, which are divided by turns along each axis.
fn divide(points: &mut [(Position, usize)], by_y: bool, boxes: &mut Vec<PointBox>) {
    let Some(&(first, _)) = points.first() else { return };
    let index = boxes.len();
    let (mut low, mut high) = (first, first);
    for ((x, y), _) in points.iter() {
        low = (low.0.min(*x), low.1.min(*y));
        high = (high.0.max(*x), high.1.max(*y));
    }
    boxes.push(PointBox { low, high, second: None });

    if points.len() > FEW {
        let middle = points.len() / 2;
        points
            .select_nth_unstable_by_key(middle, |&((x, y), _)| if by_y { (y, x) } else { (x, y) });
        let (first, second) = points.split_at_mut(middle);
        divide(first, !by_y, boxes);
        boxes[index].second = Some(boxes.len());
        divide(second, !by_y, boxes);
    }
}

impl PointBox {
    /// Whether a point in the box can be on a segment.
    fn is_near(&self, (a, b): (Position, Position)) -> bool {
        if a.0.max(b.0) < self.low.0 - OUTSIDE
            || a.0.min(b.0) > self.high.0 + OUTSIDE
            || a.1.max(b.1) < self.low.1 - OUTSIDE
            || a.1.min(b.1) > self.high.1 + OUTSIDE
        {
            return false;
        }
        // It is not if all corners, with some room, are on one side of the line.
        let low = (self.low.0 - REACH, self.low.1 - REACH);
        let high = (self.high.0 + REACH, self.high.1 + REACH);
        let corners = [low, (low.0, high.1), (high.0, low.1), high];
        let sides = corners.map(|corner| turn(a, b, corner).signum());
        sides != [1; 4] && sides != [-1; 4]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_if_all_were_looked_at() {
        let mut state = 1_u64;
        let mut random = |max: u64| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (state >> 33) as i64 % max as i64
        };
        for (count, size) in [(0, 10), (1, 10), (8, 10), (9, 10), (200, 30), (1_000, 1_000)] {
            let points: Vec<Position> =
                (0..count).map(|_| (random(size), random(size) - size as i64 / 2)).collect();
            let tree = PointTree::new(points.iter().copied());
            for turn in 0..300 {
                let a = (random(size), random(size) - size as i64 / 2);
                let b = match turn % 4 {
                    0 => (a.0, random(size)),
                    1 => (random(size), a.1),
                    2 => a,
                    _ => (random(size), random(size)),
                };
                let is_on = |point| squared_distance(a, b, point) <= 3;
                let mut found = Vec::new();
                tree.near(a, b, &mut |point, index| {
                    assert_eq!(points[index], point);
                    if is_on(point) {
                        found.push(index);
                    }
                });
                found.sort_unstable();
                let all: Vec<_> = (0..count).filter(|&index| is_on(points[index])).collect();
                assert_eq!(found, all, "{a:?} {b:?}");
            }
        }
    }

    /// Boxes with a single point leave no room for mistakes in how far away points can be.
    #[test]
    fn close_points() {
        let near = || (-4..=12).flat_map(|x| (-4..=12).map(move |y| (x, y)));
        for point in near() {
            let tree = PointTree::new([point].into_iter());
            for b in near() {
                let mut is_found = false;
                tree.near((0, 0), b, &mut |_, _| is_found = true);
                assert!(is_found || squared_distance((0, 0), b, point) > 3, "{point:?} {b:?}");
            }
        }
    }

    /// Coordinates can be as large as the documentation says.
    #[test]
    fn far_points() {
        const FAR: i64 = MAX_COORDINATE;
        let corners = [(-FAR, -FAR), (-FAR, FAR), (FAR, -FAR), (FAR, FAR)];
        for point in corners {
            let tree = PointTree::new([point].into_iter());
            for (a, b) in corners.into_iter().flat_map(|a| corners.map(|b| (a, b))) {
                let is_on = squared_distance(a, b, point) == 0;
                assert_eq!(is_on, a == point || b == point);
                let mut is_found = false;
                tree.near(a, b, &mut |_, _| is_found = true);
                assert_eq!(is_found, is_on, "{a:?} {b:?} {point:?}");
            }
        }
        assert!(turn(corners[0], corners[1], corners[3]) < 0);
    }

    /// Points that are close to a segment along an axis, but not on it, are not looked at.
    #[test]
    fn points_beside_segments() {
        const COUNT: i64 = 10_000;
        for is_vertical in [false, true] {
            let at = |x: i64, y: i64| if is_vertical { (y, x) } else { (x, y) };
            let points =
                (0..COUNT as usize).map(|index| at(index as i64, 2 - index as i64 % 2 * 4));
            let tree = PointTree::new(points);
            let mut looked_at = 0;
            tree.near(at(0, 0), at(COUNT, 0), &mut |_, _| looked_at += 1);
            assert!(looked_at < 100, "{looked_at}");
        }
    }

    /// Few points are looked at that are not on the segment, whichever way all of them go.
    #[test]
    fn many_segments() {
        const COUNT: i64 = 10_000;
        for step in [(0, 10), (10, 0), (10, 10)] {
            let at = |index: i64| (index * step.0, index * step.1);
            let tree = PointTree::new((0..COUNT as usize).map(|i| at(i as i64)));
            let mut looked_at = 0;
            for index in 0..COUNT {
                tree.near(at(index), at(index + 1), &mut |_, _| looked_at += 1);
            }
            assert!(looked_at < 30 * COUNT, "{looked_at}");
        }
    }
}
