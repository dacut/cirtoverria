//! Shapes.

use {
    crate::{
        ItemPainter,
        painter::{Frame, scaled, vector},
        polygon::{is_convex, offset},
    },
    cva_kicad_board_item::{OutlinePoint, Shape, ShapeFill, ShapeGeometry},
    cva_kicad_common::{Angle, Fill, FillType, LineEnding, PcbCoord, Stroke},
    cva_kicad_layer::Layer,
    cva_kicad_scene_shape::{
        Bezier, Body, Canvas, Ellipse, ShapeLayers, ShapeLook, Vector, arc_points, corners,
        draw_shape, rounded_rectangle, tolerance,
    },
    cva_scene::{Geometry, Point},
    std::f64::consts::TAU,
};

impl ItemPainter<'_, '_> {
    /// Draws a shape, and the opening in the solder mask over it if it has one.
    pub fn shape(&self, canvas: &mut Canvas, shape: &Shape) {
        let endings = matches!(
            shape.geometry,
            ShapeGeometry::Line { .. }
                | ShapeGeometry::Arc { .. }
                | ShapeGeometry::EllipseArc { .. }
                | ShapeGeometry::Bezier { .. }
                | ShapeGeometry::Poly { .. }
        );
        let endings = endings.then_some([&shape.start_ending, &shape.end_ending]);

        if let Some(layer) = self.layers.items(shape.layer) {
            let fill = match shape.fill {
                ShapeFill::None => FillType::None,
                ShapeFill::Solid => FillType::Outline,
                ShapeFill::Hatch => FillType::Hatch,
                ShapeFill::ReverseHatch => FillType::ReverseHatch,
                ShapeFill::CrossHatch => FillType::CrossHatch,
            };
            if let Some(body) = self.frame().body(canvas, &shape.geometry) {
                let look = (&self.pen(shape.stroke), fill);
                self.draw(canvas, layer, look, body, endings);
            }
        }

        let mask = match shape.layer {
            Layer::F_CU => Layer::F_MASK,
            Layer::B_CU => Layer::B_MASK,
            _ => return,
        };
        if shape.solder_mask
            && let Some(layer) = self.layers.items(mask)
            && let Some(mut body) = self.frame().body(canvas, &shape.geometry)
        {
            let margin = shape.solder_mask_margin.unwrap_or(self.options.mask_margin);
            let width = self.pen(shape.stroke).width.iu().max(0);
            let width = width.saturating_add(margin.iu().saturating_mul(2));
            let stroke = Stroke { width: PcbCoord(width), ..shape.stroke };
            let fill = match shape.fill {
                ShapeFill::None => FillType::None,
                _ => FillType::Outline,
            };
            // The opening is smaller than the shape if its line is not wide enough to take all of
            // the margin from.
            if width < 0 && fill != FillType::None {
                let distance = match body {
                    // KiCad moves the sides of these twice as far as those of others.
                    Body::Rectangle { .. } => f64::from(width),
                    // KiCad leaves these as they are.
                    Body::Ellipse(_) => 0.0,
                    _ => f64::from(width) / 2.0,
                };
                if !shrink(&mut body, distance) {
                    return;
                }
            }
            self.draw(canvas, layer, (&pen(stroke), fill), body, endings);
        }
    }

    /// The [pen](pen) for the outline of a shape, whose width follows the scale of the footprint.
    pub(crate) fn pen(&self, stroke: Stroke<PcbCoord>) -> Stroke<PcbCoord> {
        pen(Stroke { width: scaled(stroke.width, self.frame().mean_scale()), ..stroke })
    }

    pub(crate) fn draw(
        &self,
        canvas: &mut Canvas,
        layer: u32,
        (stroke, fill_type): (&Stroke<PcbCoord>, FillType),
        body: Body,
        endings: Option<[&LineEnding<PcbCoord>; 2]>,
    ) {
        // Boards have no colors other than those of layers.
        let stroke = &Stroke { color: None, ..*stroke };
        let look = ShapeLook { stroke, fill: &Fill { fill_type, ..Fill::default() } };
        let layers = ShapeLayers { fill: layer, outline_fill: layer, outline: layer };
        draw_shape(canvas, layers, look, body, endings, &self.options.lines);
    }
}

impl Frame {
    /// The form of a shape on the board, or `None` if there is no memory for it.
    pub(crate) fn body(&self, canvas: &Canvas, geometry: &ShapeGeometry) -> Option<Body> {
        let distance = |[x1, y1]: Vector, [x2, y2]: Vector| (x2 - x1).hypot(y2 - y1);
        let size = |length: PcbCoord| f64::from(length.iu());
        let is_even = self.is_even();
        let [scale_x, scale_y] = self.scale();
        let ellipse = |center: Vector, [x, y]: Vector, rotation: Angle| Ellipse {
            center: self.at_exactly(center),
            radii: [x.round(), y.round()],
            rotation: self.ellipse_rotation(rotation),
        };

        Some(match *geometry {
            ShapeGeometry::Line { start, end } => {
                Body::Polyline(vec![self.at(start), self.at(end)])
            }
            ShapeGeometry::Rect { start, end, corner_radius } => {
                let radius = size(corner_radius);
                if is_right(self.orientation()) && (is_even || radius <= 0.0) {
                    let corners = corners(self.at(start), self.at(end));
                    Body::Rectangle { corners, radius: (radius * scale_x).round() }
                } else {
                    let corners = corners(vector(start), vector(end));
                    self.polygon(rounded_rectangle(corners, radius, self.tolerance()))
                }
            }
            ShapeGeometry::Circle { center, end } if is_even => {
                let (center, end) = (self.at(center), self.at(end));
                Body::Circle { center, radius: distance(center, end).round() }
            }
            ShapeGeometry::Circle { center, end } => {
                let radius = distance(vector(center), vector(end));
                let radii = [radius * scale_x, radius * scale_y];
                Body::Ellipse(ellipse(vector(center), radii, Angle::ZERO))
            }
            ShapeGeometry::Arc { start, mid, end } => {
                let whole = [start, mid, end].map(|p| Point { x: p.x.iu(), y: p.y.iu() });
                let whole = Geometry::Arc { start: whole[0], mid: whole[1], end: whole[2] };
                match whole.arc_circle().filter(|_| !is_even) {
                    Some(arc) => {
                        let radii = [arc.radius * scale_x, arc.radius * scale_y];
                        let ellipse = ellipse(arc.center, radii, Angle::ZERO);
                        Body::EllipseArc { ellipse, start: arc.start, sweep: arc.sweep }
                    }
                    None => Body::Arc([start, mid, end].map(|point| self.at(point))),
                }
            }
            ShapeGeometry::Poly { ref points } => {
                let mut points = self.outline(canvas, points)?;
                points.extend(points.first().copied());
                Body::Polyline(points)
            }
            ShapeGeometry::Bezier { start, control1, control2, end } => {
                let points = [start, control1, control2, end];
                Body::Bezier(Bezier(points.map(|point| self.at(point))))
            }
            ShapeGeometry::Ellipse { center, major_radius, minor_radius, rotation } => {
                let radii = [major_radius, minor_radius].map(size);
                match self.ellipse_scale(rotation) {
                    Some([x, y]) => Body::Ellipse(ellipse(
                        vector(center),
                        [radii[0] * x, radii[1] * y],
                        rotation,
                    )),
                    None => {
                        let rotation = rotation.degrees().to_radians();
                        let ellipse = Ellipse { center: vector(center), radii, rotation };
                        self.polygon(ellipse.outline(self.tolerance()))
                    }
                }
            }
            ShapeGeometry::EllipseArc {
                center,
                major_radius,
                minor_radius,
                rotation,
                start_angle,
                end_angle,
            } => {
                let radii = [major_radius, minor_radius].map(size);
                let start = start_angle.degrees().to_radians();
                let sweep = (end_angle.degrees() - start_angle.degrees()).rem_euclid(360.0);
                let sweep = if sweep == 0.0 { TAU } else { sweep.to_radians() };
                match self.ellipse_scale(rotation) {
                    Some([x, y]) => Body::EllipseArc {
                        ellipse: ellipse(vector(center), [radii[0] * x, radii[1] * y], rotation),
                        start,
                        sweep,
                    },
                    None => {
                        let rotation = rotation.degrees().to_radians();
                        let ellipse = Ellipse { center: vector(center), radii, rotation };
                        self.lines(ellipse.flatten(start, sweep, self.tolerance()))
                    }
                }
            }
        })
    }

    /// How far lines may be from the curve they stand for, before they are scaled.
    fn tolerance(&self) -> f64 {
        let [x, y] = self.scale();
        tolerance::<PcbCoord>() / x.max(y)
    }

    /// Where points of this frame are on the board.
    fn scaled_points(&self, mut points: Vec<Vector>) -> Vec<Vector> {
        for point in &mut points {
            *point = self.at_exactly(*point);
        }
        points
    }

    /// Lines between points of this frame.
    fn lines(&self, points: Vec<Vector>) -> Body {
        Body::Polyline(self.scaled_points(points))
    }

    /// The polygon with some points of this frame as its corners.
    fn polygon(&self, mut points: Vec<Vector>) -> Body {
        points.extend(points.first().copied());
        self.lines(points)
    }

    /// The scale along each of the radii of an ellipse, unless it becomes one whose radii have
    /// other directions.
    fn ellipse_scale(&self, rotation: Angle) -> Option<Vector> {
        (self.is_even() || is_right(rotation)).then(|| self.scale_at(rotation))
    }

    /// The angles of ellipses are clockwise, unlike those of footprints.
    fn ellipse_rotation(&self, rotation: Angle) -> f64 {
        (rotation.degrees() - self.orientation().degrees()).to_radians()
    }

    /// The corners of an outline on the board, or `None` if there is no memory for them.
    pub(crate) fn outline(&self, canvas: &Canvas, points: &[OutlinePoint]) -> Option<Vec<Vector>> {
        let bytes = 2 * (size_of::<Vector>() + size_of::<Point>());
        if !canvas.has_room_for(points.len(), bytes) {
            return None;
        }

        let mut outline = Vec::with_capacity(points.len());
        for point in points {
            match *point {
                OutlinePoint::Point(point) => outline.push(self.at(point)),
                OutlinePoint::Arc { start, mid, end } => {
                    let arc = [start, mid, end];
                    let points = if self.is_even() {
                        arc_points(arc.map(|point| self.at(point)), tolerance::<PcbCoord>())
                    } else {
                        // It becomes part of an ellipse, not another arc through these points.
                        self.scaled_points(arc_points(arc.map(vector), self.tolerance()))
                    };
                    if !canvas.has_room_for(points.len(), bytes) {
                        return None;
                    }
                    outline.extend(points);
                }
            }
        }
        Some(outline)
    }
}

/// Whether an angle is a multiple of 90°.
fn is_right(angle: Angle) -> bool {
    angle.degrees() % 90.0 == 0.0
}

/// Moves the outline of what is filled in by a `distance`, which is negative. Tells whether there
/// is anything left. Polygons with corners that point inward stay as they are, and so do lines.
pub(crate) fn shrink(body: &mut Body, distance: f64) -> bool {
    match body {
        _ if distance >= 0.0 => {}
        Body::Circle { radius, .. } => {
            *radius += distance;
            return *radius > 0.0;
        }
        Body::Rectangle { corners: [low, high], radius } => {
            *radius = (*radius + distance).max(0.0);
            (*low, *high) = (low.map(|v| v - distance), high.map(|v| v + distance));
            return low[0] < high[0] && low[1] < high[1];
        }
        Body::Ellipse(ellipse) => {
            let mut points = ellipse.outline(tolerance::<PcbCoord>());
            points.extend(points.first().copied());
            *body = Body::Polyline(points);
            return shrink(body, distance);
        }
        Body::Polyline(points) if is_convex(points) => {
            *points = offset(points, distance, tolerance::<PcbCoord>());
            points.extend(points.first().copied());
            return !points.is_empty();
        }
        _ => {}
    }
    true
}

/// A line of a width that is not positive is none, unlike in schematics, where it has the usual
/// width if that is zero.
pub(crate) fn pen(stroke: Stroke<PcbCoord>) -> Stroke<PcbCoord> {
    let width = if stroke.width.iu() > 0 { stroke.width } else { PcbCoord(-1) };
    Stroke { width, ..stroke }
}
