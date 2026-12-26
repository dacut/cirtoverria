//! Making convex polygons larger and smaller.

use {
    crate::painter::{add, resize, subtract},
    cva_kicad_scene_shape::{Ellipse, Vector},
    std::{collections::VecDeque, f64::consts::TAU},
};

fn cross(a: Vector, b: Vector) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// The direction in which a polygon's corners turn: 1 if clockwise, or -1.
fn direction(points: &[Vector]) -> f64 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(&a, &b)| cross(a, b)).sum::<f64>().signum()
}

/// Whether a polygon has no corners that point inward, and goes around once.
pub(crate) fn is_convex(points: &[Vector]) -> bool {
    let direction = direction(points);
    let count = points.len();
    let edge = |index: usize| subtract(points[(index + 1) % count], points[index % count]);
    let edges: Vec<Vector> = (0..count).map(edge).filter(|&edge| edge != [0.0; 2]).collect();

    let mut turned = 0.0;
    for (index, &edge) in edges.iter().enumerate() {
        let next = edges[(index + 1) % edges.len()];
        let turn = cross(edge, next) * direction;
        let along = edge[0] * next[0] + edge[1] * next[1];
        if turn < 0.0 || (turn == 0.0 && along < 0.0) {
            return false;
        }
        turned += turn.atan2(along);
    }
    edges.len() >= 3 && turned < 1.5 * TAU
}

/// The convex polygon with its sides moved out by `distance`, with round corners, or in if that is
/// negative. Nothing can be left then.
pub(crate) fn offset(points: &[Vector], distance: f64, tolerance: f64) -> Vec<Vector> {
    let mut corners = points.to_vec();
    corners.dedup();
    if corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    if distance == 0.0 || corners.len() < 3 {
        return corners;
    }
    if direction(&corners) < 0.0 {
        corners.reverse();
    }

    // The direction of each side, and the vector to where it is moved to.
    let count = corners.len();
    let along = |index: usize| subtract(corners[(index + 1) % count], corners[index % count]);
    let outward = |index: usize| {
        let [x, y] = along(index);
        resize([y, -x], distance)
    };

    if distance > 0.0 {
        let corner = |index: usize| {
            let (before, after) = (outward(index + count - 1), outward(index));
            let start = before[1].atan2(before[0]);
            let turn = cross(before, after).atan2(before[0] * after[0] + before[1] * after[1]);
            Ellipse::circle(corners[index], distance).flatten(start, turn, tolerance)
        };
        return (0..count).flat_map(corner).collect();
    }
    let side = |index: usize| Side {
        start: add(corners[index], outward(index)),
        along: resize(along(index), 1.0),
    };
    inside_of_all((0..count).map(side))
}

/// A line that a side of a polygon is on.
#[derive(Clone, Copy, Debug)]
struct Side {
    start: Vector,

    /// Its direction, with a length of 1. Clockwise from that is the inside.
    along: Vector,
}

impl Side {
    /// Whether another has the same direction. Those of a side with a corner in its middle do.
    fn is_along(self, other: Self) -> bool {
        let [[x1, y1], [x2, y2]] = [self.along, other.along];
        cross(self.along, other.along).abs() < 1e-12 && x1 * x2 + y1 * y2 > 0.0
    }

    fn is_outside(self, point: Vector) -> bool {
        cross(self.along, subtract(point, self.start)) < 0.0
    }

    /// Where the line crosses another that has a different direction.
    fn crossing(self, other: Self) -> Vector {
        let slope = cross(self.along, other.along);
        let t = cross(subtract(other.start, self.start), other.along) / slope;
        add(self.start, self.along.map(|v| v * t))
    }
}

/// The polygon that is on the inside of all sides, whose directions have to go around once in
/// order, as those of convex polygons do.
fn inside_of_all(sides: impl Iterator<Item = Side>) -> Vec<Vector> {
    // Those that are still part of the outline. A new one can cut off some at both ends.
    let mut left: VecDeque<Side> = VecDeque::new();
    let first = |left: &VecDeque<Side>| left[0].crossing(left[1]);
    let last = |left: &VecDeque<Side>| left[left.len() - 2].crossing(left[left.len() - 1]);

    for side in sides {
        while left.len() > 1 && side.is_outside(last(&left)) {
            left.pop_back();
        }
        while left.len() > 1 && side.is_outside(first(&left)) {
            left.pop_front();
        }
        if let Some(before) = left.back() {
            if before.is_along(side) {
                continue;
            } else if cross(before.along, side.along) <= 0.0 {
                // All between these two sides is cut off, and they have no area in common.
                return Vec::new();
            }
        }
        left.push_back(side);
    }
    // The first corner can be in the middle of a side too.
    if left.len() > 1 && left[left.len() - 1].is_along(left[0]) {
        left.pop_back();
    }
    while left.len() > 2 && left[0].is_outside(last(&left)) {
        left.pop_back();
    }
    while left.len() > 2 && left[left.len() - 1].is_outside(first(&left)) {
        left.pop_front();
    }
    if left.len() < 3 {
        return Vec::new();
    }
    let next = left.iter().cycle().skip(1);
    left.iter().zip(next).map(|(side, &next)| side.crossing(next)).collect()
}

/// Whether a point is inside of a polygon.
pub(crate) fn contains(polygon: &[Vector], [x, y]: Vector) -> bool {
    let next = polygon.iter().cycle().skip(1);
    let crossings = polygon.iter().zip(next).filter(|&(&[x1, y1], &[x2, y2])| {
        (y1 > y) != (y2 > y) && x < x1 + (y - y1) / (y2 - y1) * (x2 - x1)
    });
    crossings.count() % 2 == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [Vector; 4] = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];

    #[test]
    fn convexity() {
        assert!(is_convex(&SQUARE));
        assert!(is_convex(&[[0.0, 0.0], [0.0, 10.0], [10.0, 10.0]]));
        assert!(is_convex(&[SQUARE[0], [5.0, 0.0], SQUARE[1], SQUARE[2], SQUARE[2]]));
        assert!(!is_convex(&[SQUARE[0], SQUARE[1], [2.0, 2.0], SQUARE[3]]));
        assert!(!is_convex(&SQUARE[..2]));

        // A star, whose corners all turn the same way.
        let star = [0.0f64, 2.0, 4.0, 1.0, 3.0].map(|n| {
            let (sin, cos) = (n * TAU / 5.0).sin_cos();
            [cos, sin]
        });
        assert!(!is_convex(&star));
    }

    #[test]
    fn offsets() {
        let reversed: Vec<_> = SQUARE.into_iter().rev().collect();
        for square in [&SQUARE[..], &reversed] {
            let larger = offset(square, 2.0, 0.01);
            for [x, y] in larger {
                // How far each point is from the square.
                let outside = |v: f64| (v - v.clamp(0.0, 10.0)).abs();
                assert!((outside(x).hypot(outside(y)) - 2.0).abs() < 1e-9);
            }

            let mut smaller = offset(square, -2.0, 0.01);
            smaller.sort_by(|a, b| a.partial_cmp(b).unwrap());
            assert_eq!(smaller, [[2.0, 2.0], [2.0, 8.0], [8.0, 2.0], [8.0, 8.0]]);
            assert_eq!(offset(square, -5.5, 0.01), [[0.0; 2]; 0]);
        }
    }

    /// Cuts off what is outside of each side, one after the other.
    fn cut(corners: &[Vector], distance: f64) -> Vec<Vector> {
        let mut left = corners.to_vec();
        for (index, &corner) in corners.iter().enumerate() {
            let along = subtract(corners[(index + 1) % corners.len()], corner);
            let start = add(corner, resize([-along[1], along[0]], distance));
            let next = left.iter().cycle().skip(1);
            let cut = left.iter().zip(next).flat_map(|(&a, &b)| {
                let [from, to] = [a, b].map(|point| cross(along, subtract(point, start)));
                let t = from / (from - to);
                let crossing = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let is_crossed = (from < 0.0) != (to < 0.0);
                [(from >= 0.0).then_some(a), is_crossed.then_some(crossing)]
            });
            left = cut.flatten().collect();
        }
        left
    }

    #[test]
    fn smaller_polygons() {
        let area = |points: &[Vector]| {
            let next = points.iter().cycle().skip(1);
            points.iter().zip(next).map(|(&a, &b)| cross(a, b)).sum::<f64>().abs() / 2.0
        };
        let mut state = 1u64;
        let mut random = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let mut empty = 0;
        for case in 0..3000 {
            // Points on an ellipse, in order.
            let count = 3 + case % 40;
            let mut angles: Vec<f64> = (0..count).map(|_| random() * TAU).collect();
            angles.sort_by(f64::total_cmp);
            let radii = [1.0 + 20.0 * random(), 20.0];
            let mut corners: Vec<Vector> =
                angles.iter().map(|a| [radii[0] * a.cos(), radii[1] * a.sin()]).collect();
            if case % 3 == 0 {
                // Also with corners in the middle of sides, one of which can be the first. They are
                // exactly there if the others have few enough digits.
                let digits = f64::from(1 << 30);
                for corner in &mut corners {
                    *corner = corner.map(|v| (v * digits).round() / digits);
                }
                let next = corners.iter().cycle().skip(1);
                let middles = corners.iter().zip(next).map(|(&a, &b)| add(a, b).map(|v| v / 2.0));
                corners =
                    corners.iter().copied().zip(middles).flat_map(<[Vector; 2]>::from).collect();
                corners.rotate_left(case % 5);
                assert!(is_convex(&corners));
            }
            let distance = random() * 1.3 * radii[0].min(radii[1]);

            let expected = area(&cut(&corners, distance));
            if case % 2 == 0 {
                corners.reverse();
            }
            let found = offset(&corners, -distance, 0.01);
            assert!((area(&found) - expected).abs() < 1e-6, "{corners:?} by {distance}");
            empty += usize::from(found.is_empty());
        }
        assert!((500..2500).contains(&empty), "{empty}");

        // One with very many sides, and one with corners in the middle of its sides.
        let circle = Ellipse::circle([0.0; 2], 1000.0).flatten(0.0, TAU, 1e-6);
        let radius = |points: &[Vector]| (area(points) / TAU * 2.0).sqrt();
        assert!((radius(&offset(&circle, -400.0, 0.01)) - 600.0).abs() < 0.1);
        let square = [SQUARE[0], [5.0, 0.0], SQUARE[1], SQUARE[2], [6.0, 10.0], SQUARE[3]];
        for first in 0..square.len() {
            let mut square = square;
            square.rotate_left(first);
            let smaller = offset(&square, -2.0, 0.01);
            assert_eq!((smaller.len(), area(&smaller)), (4, 36.0), "{first}: {smaller:?}");
        }
    }

    #[test]
    fn insides() {
        assert!(contains(&SQUARE, [5.0, 5.0]));
        assert!(!contains(&SQUARE, [11.0, 5.0]) && !contains(&SQUARE, [5.0, -1.0]));
    }
}
