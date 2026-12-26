//! Dimensions.

use {
    crate::{
        ItemPainter,
        painter::{add, resize, subtract, vector},
        polygon::contains,
        text::area_around,
    },
    cva_kicad_board_item::{Dimension, DimensionKind, Orientation, TextFrame},
    cva_kicad_common::PcbCoord,
    cva_kicad_scene_shape::{Canvas, Vector, point},
    cva_scene::{Geometry, Paint},
    std::f64::consts::PI,
};

/// The angle between an arrow and each of the lines of its head, in degrees.
const ARROW_ANGLE: f64 = 27.5;

/// How long the tails of arrows that point inward are, as a multiple of the length of their heads.
const TAIL_LENGTH: f64 = 2.0;

type Line = [Vector; 2];

/// The lines of a dimension, in the order they are drawn.
struct Lines {
    lines: Vec<Line>,
    arrow_length: f64,
}

impl Lines {
    /// Adds an arrow whose tip is at `tip`, and whose tail goes in the direction `angle` (clockwise
    /// from the right).
    fn arrow(&mut self, tip: Vector, angle: f64, tail: f64) {
        let mut line = |angle: f64, length: f64| {
            let (sin, cos) = angle.sin_cos();
            self.lines.push([tip, add(tip, [length * cos, length * sin])]);
        };
        if tail > 0.0 {
            line(angle, tail);
        }
        for side in [-ARROW_ANGLE, ARROW_ANGLE] {
            line(angle + side.to_radians(), self.arrow_length);
        }
    }

    /// Adds the parts of a line that are not in an area.
    fn outside(&mut self, area: &[Vector; 4], [start, end]: Line) {
        let first = first_crossing(area, [start, end]);
        let last = first_crossing(area, [end, start]);
        match (first, last) {
            (None, None) if contains(area, start) => {}
            (None, None) => self.lines.push([start, end]),
            _ => {
                self.lines.extend(first.map(|first| [start, first]));
                // A line that does not reach the area is there already.
                if first != Some(end) {
                    self.lines.extend(last.map(|last| [last, end]));
                }
            }
        }
    }
}

/// Where a line that starts outside of an area ends or enters it, or `None` if it starts inside.
fn first_crossing(area: &[Vector; 4], [start, end]: Line) -> Option<Vector> {
    if contains(area, start) {
        return None;
    }

    let cross = |a: Vector, b: Vector| a[0] * b[1] - a[1] * b[0];
    let along = subtract(end, start);
    let sides = area.iter().zip(area.iter().cycle().skip(1));
    let crossings = sides.filter_map(|(&a, &b)| {
        let side = subtract(b, a);
        let slope = cross(along, side);
        let (t, u) = (cross(subtract(a, start), side), cross(subtract(a, start), along));
        let (t, u) = (t / slope, u / slope);
        ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
    });
    let t = crossings.fold(1.0, f64::min);
    Some(if t == 1.0 { end } else { add(start, [along[0] * t, along[1] * t]) })
}

/// Where a line that starts outside of a circle ends or enters it, or `None` if it starts inside.
fn first_crossing_of_circle(center: Vector, radius: f64, [start, end]: Line) -> Option<Vector> {
    let dot = |a: Vector, b: Vector| a[0] * b[0] + a[1] * b[1];
    let (along, offset) = (subtract(end, start), subtract(start, center));
    let rest = dot(offset, offset) - radius * radius;
    if rest <= 0.0 {
        return None;
    }

    let (squared, half) = (dot(along, along), dot(offset, along));
    let root = half * half - squared * rest;
    let t = if root >= 0.0 { (-half - root.sqrt()) / squared } else { 1.0 };
    Some(if (0.0..1.0).contains(&t) { add(start, [along[0] * t, along[1] * t]) } else { end })
}

fn angle([x, y]: Vector) -> f64 {
    y.atan2(x)
}

impl ItemPainter<'_, '_> {
    /// Draws a dimension: its text, which is as the file has it, and its lines.
    pub fn dimension(&self, canvas: &mut Canvas, dimension: &Dimension) {
        let Some(layer) = self.layers.items(dimension.layer) else { return };
        let text = &dimension.text;
        // Those in footprints are not relative to them.
        let [start, end, position] = [dimension.start, dimension.end, text.position].map(vector);
        if dimension.kind != DimensionKind::Center {
            self.text_at(canvas, text, dimension.layer, position);
        }

        let size = |length: PcbCoord| f64::from(length.iu());
        let measured = subtract(end, start);
        let arrow_length = size(dimension.style.arrow_length);
        let offset = size(dimension.style.extension_offset);
        let mut lines = Lines { lines: Vec::new(), arrow_length };

        // The area around the text, which lines do not cross.
        let style = self.style(text);
        let text_width = f64::from(self.effects(&text.effects).font.size.width.iu());
        let pen = f64::from(style.stroke_width);
        let area = |height: f64| {
            let shown = self.shown(&text.text, dimension.layer, canvas.budget());
            let inflate = [(text_width / 2.0).trunc(), height];
            area_around(&shown, &style, position, inflate, canvas.budget())
        };
        let mut circle = None;

        match dimension.kind {
            DimensionKind::Aligned { height, extension_height } => {
                let height = size(height);
                let side = if height > 0.0 {
                    [-measured[1], measured[0]]
                } else {
                    [measured[1], -measured[0]]
                };
                let length = height.abs() - offset + size(extension_height);
                for end in [start, end] {
                    let from = add(end, resize(side, offset));
                    lines.lines.push([from, add(from, resize(side, length))]);
                }

                let bar = [start, end].map(|end| add(end, resize(side, height.abs())));
                self.bar(&mut lines, dimension, &area(-pen), bar, angle(measured));
            }
            DimensionKind::Orthogonal { height, extension_height, orientation } => {
                let height = size(height);
                let extension_height = size(extension_height);
                let is_horizontal = orientation == Orientation::Horizontal;
                let side = if is_horizontal { [0.0, height] } else { [height, 0.0] };
                let from = add(start, resize(side, offset));
                let length = height.abs() - offset + extension_height;
                lines.lines.push([from, add(from, resize(side, length))]);

                let bar_start = add(start, side);
                let bar_end =
                    if is_horizontal { [end[0], bar_start[1]] } else { [bar_start[0], end[1]] };
                let side = subtract(end, bar_end);
                let from = subtract(bar_end, resize(side, extension_height));
                let length = side[0].hypot(side[1]) - offset + extension_height;
                lines.lines.push([from, add(from, resize(side, length))]);

                let bar = [bar_start, bar_end];
                self.bar(
                    &mut lines,
                    dimension,
                    &area(pen),
                    bar,
                    angle(subtract(bar_end, bar_start)),
                );
            }
            DimensionKind::Leader { text_frame } => {
                let area = area(2.0 * pen);
                let start = add(start, resize(measured, offset));
                let to_text = [end, position];
                let (arrow_end, text_end);
                if text_frame == TextFrame::Circle {
                    let center = [0, 1].map(|axis| (area[0][axis] + area[2][axis]) / 2.0);
                    let width = subtract(area[3], area[0]);
                    let radius = (width[0].hypot(width[1]) / 2.0 - pen / 2.0).trunc();
                    circle = Some((center, radius));
                    let from = vector(dimension.start);
                    arrow_end = first_crossing_of_circle(center, radius, [from, end]);
                    text_end = first_crossing_of_circle(center, radius, to_text);
                } else {
                    arrow_end = first_crossing(&area, [vector(dimension.start), end]);
                    text_end = first_crossing(&area, to_text);
                }

                let arrow_end = arrow_end.unwrap_or(end);
                lines.lines.push([start, arrow_end]);
                lines.arrow(start, angle(measured), 0.0);
                if text.text.is_empty() {
                    circle = None;
                } else if text_frame == TextFrame::Rectangle {
                    let next = area.iter().cycle().skip(1);
                    lines.lines.extend(area.iter().zip(next).map(|(&a, &b)| [a, b]));
                }
                if arrow_end == end {
                    lines.lines.extend(text_end.map(|text_end| [end, text_end]));
                }
            }
            DimensionKind::Center => {
                for arm in [measured, [-measured[1], measured[0]]] {
                    lines.lines.push([subtract(start, arm), add(start, arm)]);
                }
            }
            DimensionKind::Radial { leader_length } => {
                for arm in [[0.0, arrow_length], [arrow_length, 0.0]] {
                    lines.lines.push([subtract(start, arm), add(start, arm)]);
                }
                let area = area(pen);
                let knee = add(end, resize(measured, size(leader_length)));
                lines.outside(&area, [end, knee]);
                lines.outside(&area, [knee, position]);
                lines.arrow(end, angle(measured), 0.0);
            }
        }

        let width = u32::try_from(dimension.style.thickness.iu()).unwrap_or(0);
        let lines = lines.lines.into_iter().map(|line| line.map(point).to_vec()).collect();
        canvas.stroke(layer, width, Paint::Layer, Geometry::Lines(lines));
        if let Some((center, radius)) = circle {
            let geometry = Geometry::Circle { center: point(center), radius: radius as u32 };
            canvas.stroke(layer, width, Paint::Layer, geometry);
        }
    }

    /// Adds the line between the extension lines and its arrows.
    fn bar(
        &self,
        lines: &mut Lines,
        dimension: &Dimension,
        area: &[Vector; 4],
        bar: Line,
        direction: f64,
    ) {
        lines.outside(area, bar);
        if dimension.style.arrows_outward {
            lines.arrow(bar[0], direction, 0.0);
            lines.arrow(bar[1], direction + PI, 0.0);
        } else {
            let tail = lines.arrow_length * TAIL_LENGTH;
            lines.arrow(bar[0], direction + PI, tail);
            lines.arrow(bar[1], direction, tail);
        }
    }
}
