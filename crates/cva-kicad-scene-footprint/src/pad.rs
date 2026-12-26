//! Pads.

use {
    crate::{
        Area, BoardLayers, BoardOptions, HoleKind, ItemPainter,
        painter::{Frame, add, rotate, scaled, scaled_vector, vector},
        polygon::offset,
        shape::shrink,
    },
    cva_kicad_common::{Angle, Budget, FillType, PcbCoord, PcbPoint, Stroke as KicadStroke},
    cva_kicad_footprint::{Footprint, Placement},
    cva_kicad_layer::{Layer, LayerSet},
    cva_kicad_pad::{
        AnchorShape, Chamfers, DrillShape, Pad, PadKind, PadPrimitive, PadShape, PadstackLayer,
        PadstackLayerId, PadstackMode, UnusedLayers,
    },
    cva_kicad_scene_shape::{Canvas, Ellipse, Vector, point, polyline, tolerance},
    cva_scene::{Geometry, Paint, Stroke},
    std::f64::consts::{FRAC_PI_2, PI},
};

/// The layers that show the copper on the front of a pad.
const FRONT: LayerSet = LayerSet::of(&[
    Layer::F_CU,
    Layer::F_MASK,
    Layer::F_PASTE,
    Layer::F_SILKS,
    Layer::F_ADHES,
    Layer::F_CRTYD,
    Layer::F_FAB,
]);

/// Those that show the copper on its back.
const BACK: LayerSet = LayerSet::of(&[
    Layer::B_CU,
    Layer::B_MASK,
    Layer::B_PASTE,
    Layer::B_SILKS,
    Layer::B_ADHES,
    Layer::B_CRTYD,
    Layer::B_FAB,
]);

/// The copper of a pad on one layer.
#[derive(Clone, Copy, Debug)]
struct Copper<'a> {
    shape: PadShape,
    size: Vector,

    /// The scale of the footprint along its sides, which `size` has already.
    scale: Vector,

    /// How far its center is from the pad's.
    offset: PcbPoint,

    delta: Vector,
    roundrect_ratio: f64,
    chamfer_ratio: f64,
    chamfers: Chamfers,
    anchor: AnchorShape,
    primitives: &'a [PadPrimitive],
}

impl<'a> Copper<'a> {
    /// The copper that is shown on a layer, in the scale of the footprint.
    fn new(footprint: Option<&Footprint>, pad: &'a Pad, layer: Layer) -> Self {
        let copper = Self::unscaled(pad, layer);
        let frame = Frame(footprint.map(Footprint::placement));
        let scale = pad_scale(frame, pad);
        let [x, y] = copper.size.map(|v| PcbCoord(v as i32));
        let size = if copper.shape == PadShape::Circle { [frame.mean_scale(); 2] } else { scale };
        Self {
            size: scaled_vector(PcbPoint::new(x, y), size),
            offset: PcbPoint::new(
                scaled(copper.offset.x, scale[0]),
                scaled(copper.offset.y, scale[1]),
            ),
            scale,
            ..copper
        }
    }

    /// The copper that is shown on a layer (KiCad's `PADSTACK::EffectiveLayerFor`).
    fn unscaled(pad: &'a Pad, layer: Layer) -> Self {
        let other = pad.padstack.as_ref().and_then(|padstack| {
            let copper = |layer| padstack.layers.get(&PadstackLayerId::Copper(layer));
            if FRONT.contains(layer) {
                None
            } else if BACK.contains(layer) {
                copper(Layer::B_CU)
            } else {
                match padstack.mode {
                    PadstackMode::FrontInnerBack => padstack.layers.get(&PadstackLayerId::Inner),
                    PadstackMode::Custom => copper(layer),
                }
            }
        });

        let front = Self {
            shape: pad.shape,
            size: vector(pad.size),
            scale: [1.0; 2],
            offset: pad.offset,
            delta: vector(pad.delta),
            roundrect_ratio: pad.roundrect_ratio,
            chamfer_ratio: pad.chamfer_ratio,
            chamfers: pad.chamfers,
            anchor: pad.anchor,
            primitives: &pad.primitives,
        };
        other.map_or(front, |layer| front.with(layer))
    }

    fn with(self, layer: &'a PadstackLayer) -> Self {
        Self {
            shape: layer.shape.unwrap_or(self.shape),
            size: layer.size.map_or(self.size, vector),
            scale: self.scale,
            offset: layer.offset,
            delta: vector(layer.delta),
            roundrect_ratio: layer.roundrect_ratio.unwrap_or(self.roundrect_ratio),
            chamfer_ratio: layer.chamfer_ratio.unwrap_or(self.chamfer_ratio),
            chamfers: layer.chamfers.unwrap_or(self.chamfers),
            anchor: layer.anchor.unwrap_or(self.anchor),
            primitives: layer.primitives.as_deref().unwrap_or(self.primitives),
        }
    }

    /// The radius of the corners of a rectangle of some size. KiCad does not scale it.
    fn corner_radius(&self, size: Vector) -> f64 {
        self.roundrect_ratio * (size[0] / self.scale[0]).min(size[1] / self.scale[1])
    }

    /// The points around a rectangle of some size with rounded and chamfered corners.
    fn rectangle(&self, size: Vector, radius: f64, chamfer: f64) -> Vec<Vector> {
        let half = size.map(|size| size / 2.0);
        let radius = radius.min(half[0]).min(half[1]);
        let Chamfers { top_left, top_right, bottom_left, bottom_right } = self.chamfers;
        // Those with a size of 0 are corners that are not round.
        let has_chamfers = self.shape == PadShape::ChamferedRect;

        // Clockwise, each with the angle at which the side before it comes in.
        let corners = [
            ([-1.0, -1.0], PI, top_left),
            ([1.0, -1.0], -FRAC_PI_2, top_right),
            ([1.0, 1.0], 0.0, bottom_right),
            ([-1.0, 1.0], FRAC_PI_2, bottom_left),
        ];
        let corner = |([x, y], start, chamfered): (Vector, f64, bool)| {
            let inset = |dx: f64, dy: f64| [x * (half[0] - dx), y * (half[1] - dy)];
            if chamfered && has_chamfers {
                let ends = [inset(0.0, chamfer), inset(chamfer, 0.0)];
                if x == y { ends.into() } else { vec![ends[1], ends[0]] }
            } else if radius > 0.0 {
                let circle = Ellipse::circle(inset(radius, radius), radius);
                circle.flatten(start, FRAC_PI_2, tolerance::<PcbCoord>())
            } else {
                vec![inset(0.0, 0.0)]
            }
        };
        corners.into_iter().flat_map(corner).collect()
    }

    /// The points around the shape made larger by a margin on each side, if it has only straight
    /// sides and round corners. There are none if nothing is left of it.
    fn polygon(&self, margin: Vector) -> Vec<Vector> {
        let size = add(self.size, margin.map(|margin| 2.0 * margin));
        let is_even = margin[0] == margin[1];
        let chamfer = |size: Vector| self.chamfer_ratio * size[0].min(size[1]);
        let tolerance = tolerance::<PcbCoord>();

        match self.shape {
            PadShape::RoundRect if is_even => {
                let radius = (self.corner_radius(self.size) + margin[0]).max(0.0);
                self.rectangle(size, radius, 0.0)
            }
            PadShape::RoundRect => self.rectangle(size, self.corner_radius(size), 0.0),
            PadShape::ChamferedRect if is_even && margin[0] > 0.0 => {
                let radius = self.corner_radius(self.size);
                let points = self.rectangle(self.size, radius, chamfer(self.size));
                offset(&points, margin[0], tolerance)
            }
            PadShape::ChamferedRect => {
                self.rectangle(size, self.corner_radius(size), chamfer(size))
            }
            PadShape::Trapezoid => {
                // KiCad has no different margins for these.
                let [x, y] = self.size.map(|size| (size / 2.0).trunc());
                let [dx, dy] = self.delta.map(|delta| (delta / 2.0).trunc());
                let points =
                    [[-x - dy, y + dx], [x + dy, y - dx], [x - dy, -y + dx], [-x + dy, -y - dx]];
                offset(&points, margin[0], tolerance)
            }
            _ => self.rectangle(size, margin[0].max(0.0), 0.0),
        }
    }

    /// Draws the copper made larger by a margin on each side, on a layer of the scene. `frame` is
    /// that of the copper's center.
    fn draw(
        &self,
        painter: &ItemPainter,
        canvas: &mut Canvas,
        layer: u32,
        frame: Frame,
        margin: Vector,
    ) {
        let center = frame.at(PcbPoint::ORIGIN);
        let place = |point: Vector| add(center, rotate(point, frame.orientation()));
        let size = add(self.size, margin.map(|margin| 2.0 * margin));
        let circle = |canvas: &mut Canvas, diameter: f64| {
            if diameter > 0.0 {
                let radius = (diameter / 2.0).round() as u32;
                canvas.fill(
                    layer,
                    Paint::Layer,
                    Geometry::Circle { center: point(center), radius },
                );
            }
        };
        let polygon = |canvas: &mut Canvas, points: Vec<Vector>| {
            if points.len() >= 3 {
                let points: Vec<_> = points.into_iter().map(place).collect();
                canvas.fill(layer, Paint::Layer, polyline(&points, true));
            }
        };

        if self.shape != PadShape::Custom {
            if size[0] <= 0.0 || size[1] <= 0.0 {
                return;
            }
            return match self.shape {
                PadShape::Circle => circle(canvas, size[0]),
                PadShape::Oval => stadium(canvas, layer, center, size, frame.orientation()),
                _ => polygon(canvas, self.polygon(margin)),
            };
        }

        let margin = margin[0];
        match self.anchor {
            AnchorShape::Circle => circle(canvas, size[0]),
            AnchorShape::Rect if size[0] > 0.0 && size[1] > 0.0 => {
                polygon(canvas, self.rectangle(size, margin.max(0.0), 0.0));
            }
            AnchorShape::Rect => {}
        }

        for primitive in self.primitives.iter().filter(|primitive| !primitive.proxy) {
            let Some(mut body) = frame.body(canvas, &primitive.geometry) else { return };
            // KiCad does not scale the width, unlike that of the footprint's own shapes.
            let mut width = f64::from(primitive.width.iu().max(0)) + 2.0 * margin;
            let fill = if primitive.filled { FillType::Outline } else { FillType::None };

            if width < 0.0 && primitive.filled {
                // What is outside of the edge has no line of its own that could be thinner.
                if !shrink(&mut body, width / 2.0) {
                    continue;
                }
                width = 0.0;
            }
            if width > 0.0 || primitive.filled {
                let width = if width > 0.0 { PcbCoord(width as i32) } else { PcbCoord(-1) };
                let stroke = KicadStroke { width, ..KicadStroke::default() };
                painter.draw(canvas, layer, (&stroke, fill), body, None);
            }
        }
    }
}

impl Copper<'_> {
    /// Draws a rectangle with round corners as a smaller one with a thick line around it. Unlike a
    /// polygon, that has exactly the right corners.
    fn draw_with_round_line(&self, canvas: &mut Canvas, layer: u32, frame: Frame) {
        let half = self.size.map(|size| size / 2.0);
        let radius = self.corner_radius(self.size).min(half[0]).min(half[1]).max(0.0);
        let [x, y] = half.map(|half| half - radius);
        let center = frame.at(PcbPoint::ORIGIN);
        let corners = [[-x, -y], [x, -y], [x, y], [-x, y]]
            .map(|corner| add(center, rotate(corner, frame.orientation())));
        let width = (2.0 * radius).round() as u32;
        let stroke = Stroke { width, paint: Paint::Layer, dashes: Vec::new() };
        canvas.shape(layer, Some(stroke), Some(Paint::Layer), polyline(&corners, true));
    }
}

/// Draws a rectangle with half circles at its shorter sides, as a thick line.
fn stadium(canvas: &mut Canvas, layer: u32, center: Vector, [x, y]: Vector, angle: Angle) {
    let width = x.min(y);
    let half = [(x - width) / 2.0, (y - width) / 2.0];
    let ends = [half, half.map(|v| -v)].map(|end| add(center, rotate(end, angle)));
    canvas.stroke(layer, width.round() as u32, Paint::Layer, polyline(&ends, false));
}

/// The scale of a footprint along the sides of one of its pads.
fn pad_scale(footprint: Frame, pad: &Pad) -> Vector {
    // The angles of pads are those on the board.
    let angle = pad.orientation.degrees() - footprint.orientation().degrees();
    footprint.scale_at(Angle(angle))
}

/// The size of the hole of a pad, in the scale of the footprint.
fn drill_size(footprint: Option<&Footprint>, pad: &Pad) -> Vector {
    let frame = Frame(footprint.map(Footprint::placement));
    let scale = match pad.drill.shape {
        DrillShape::Circle => [frame.mean_scale(); 2],
        DrillShape::Oblong => pad_scale(frame, pad),
    };
    scaled_vector(pad.drill.size, scale)
}

/// What the center of a pad's copper is at.
fn copper_frame(footprint: Option<&Footprint>, pad: &Pad, copper: &Copper) -> Frame {
    let frame = Frame(footprint.map(Footprint::placement));
    let center = frame.at(pad.position);
    let position = add(center, rotate(vector(copper.offset), pad.orientation));
    let [x, y] = position.map(|v| PcbCoord(v.round() as i32));
    Frame(Some(Placement {
        position: PcbPoint::new(x, y),
        orientation: pad.orientation,
        scale: copper.scale,
    }))
}

/// Whether a pad has copper on one of its copper layers (KiCad's `PAD::FlashLayer`). That can
/// depend on whether something other than a zone is connected to it there, which `is_connected`
/// tells.
pub fn has_copper(pad: &Pad, layer: Layer, is_connected: impl FnOnce() -> bool) -> bool {
    match pad.kind {
        PadKind::NonPlatedHole => {
            // Holes that are as large as the pad leave nothing of it. As in KiCad, larger ones
            // only count if they have the same form as the pad, and the footprint's scale does not
            // matter.
            let copper = Copper::unscaled(pad, layer);
            let hole = vector(pad.drill.size);
            let covers = |axis: usize| hole[axis] >= copper.size[axis];
            let is_covered = match (copper.shape, pad.drill.shape) {
                (PadShape::Circle, DrillShape::Circle) => covers(0),
                (PadShape::Oval, DrillShape::Oblong) => covers(0) && covers(1),
                (PadShape::Circle | PadShape::Oval, _) => hole == copper.size,
                _ => false,
            };
            !is_covered || copper.offset != PcbPoint::ORIGIN
        }
        PadKind::ThroughHole => {
            let is_on_zone = || pad.zone_layer_connections.is_some_and(|set| set.contains(layer));
            !is_removable(pad, layer) || is_on_zone() || is_connected()
        }
        _ => true,
    }
}

/// Whether the copper of a pad on a layer may be removed (KiCad's `PAD::ConditionallyFlashed`).
fn is_removable(pad: &Pad, layer: Layer) -> bool {
    let is_outer = LayerSet::FRONT_AND_BACK_COPPER.contains(layer);
    pad.kind == PadKind::ThroughHole
        && match pad.unused_layers {
            UnusedLayers::KeepAll => false,
            UnusedLayers::RemoveExceptEnds => !is_outer,
            _ => true,
        }
}

/// Where a pad of a footprint connects to what touches it on a layer. Where its copper may be
/// removed, that is only its hole.
pub fn pad_area(footprint: &Footprint, pad: &Pad, layer: Layer, budget: &Budget) -> Area {
    let layers = BoardLayers::default();
    let painter = ItemPainter {
        layers: &layers,
        options: &BoardOptions::default(),
        vars: &|_, _, _| None,
        layer_name: &|layer| layer.name().into(),
        footprint: Some(footprint),
    };
    let mut canvas = Canvas::new(budget);
    if is_removable(pad, layer) {
        painter.hole(&mut canvas, 0, pad);
    } else {
        let copper = Copper::new(Some(footprint), pad, layer);
        let frame = copper_frame(Some(footprint), pad, &copper);
        if copper.shape == PadShape::RoundRect {
            copper.draw_with_round_line(&mut canvas, 0, frame);
        } else {
            copper.draw(&painter, &mut canvas, 0, frame, [0.0; 2]);
        }
    }
    Area::new(&canvas.shapes)
}

impl ItemPainter<'_, '_> {
    /// Draws a pad on all of its layers, and its hole. For copper that is removed where nothing
    /// connects to it, `is_connected` tells whether something other than a zone does.
    pub fn pad(&self, canvas: &mut Canvas, pad: &Pad, is_connected: &dyn Fn(Layer) -> bool) {
        for layer in pad.layers.iter() {
            let Some(scene_layer) = self.layers.items(layer) else { continue };
            if layer.is_copper() && !has_copper(pad, layer, || is_connected(layer)) {
                continue;
            }

            let copper = Copper::new(self.footprint, pad, layer);
            let margin = self.margin(pad, layer, &copper);
            let frame = copper_frame(self.footprint, pad, &copper);
            copper.draw(self, canvas, scene_layer, frame, margin);
        }

        if pad.kind.has_hole() {
            let is_plated = pad.kind != PadKind::NonPlatedHole;
            let kind = if is_plated { HoleKind::Plated } else { HoleKind::NonPlated };
            self.hole(canvas, self.layers.holes(kind), pad);
        }
    }

    /// Draws the hole of a pad on a layer of the scene.
    fn hole(&self, canvas: &mut Canvas, layer: u32, pad: &Pad) {
        let hole = drill_size(self.footprint, pad);
        // Plated holes that have no drill in the file are 1 nm wide.
        if hole[0].min(hole[1]) <= 1.0 {
            return;
        }

        let center = self.at(pad.position);
        match pad.drill.shape {
            DrillShape::Circle => {
                let radius = (hole[0] / 2.0).round() as u32;
                let circle = Geometry::Circle { center: point(center), radius };
                canvas.fill(layer, Paint::Layer, circle);
            }
            DrillShape::Oblong => stadium(canvas, layer, center, hole, pad.orientation),
        }
    }

    /// How much larger a pad is on a layer than its copper, on each side.
    fn margin(&self, pad: &Pad, layer: Layer, copper: &Copper) -> Vector {
        // Pads without copper have the size they say on all layers.
        if (pad.layers & LayerSet::ALL_COPPER).is_empty() {
            return [0.0; 2];
        }

        let size = |length: PcbCoord| f64::from(length.iu());
        let half = copper.size.map(|size| -(size / 2.0).trunc());
        let least = if copper.shape == PadShape::Custom { [f64::MIN; 2] } else { half };

        if layer == Layer::F_MASK || layer == Layer::B_MASK {
            let margin = pad.solder_mask_margin;
            let margin = margin.or(self.footprint.and_then(|parent| parent.solder_mask_margin));
            let margin = size(margin.unwrap_or(self.options.mask_margin));
            [margin.max(half[0].max(half[1])); 2]
        } else if layer == Layer::F_PASTE || layer == Layer::B_PASTE {
            let margin = pad.solder_paste_margin;
            let margin = margin.or(self.footprint.and_then(|parent| parent.solder_paste_margin));
            let margin = size(margin.unwrap_or(self.options.paste_margin));
            let ratio = pad.solder_paste_margin_ratio;
            let ratio =
                ratio.or(self.footprint.and_then(|parent| parent.solder_paste_margin_ratio));
            let ratio = ratio.unwrap_or(self.options.paste_margin_ratio);
            [0, 1].map(|axis| (margin + (copper.size[axis] * ratio).round()).max(least[axis]))
        } else {
            [0.0; 2]
        }
    }
}
