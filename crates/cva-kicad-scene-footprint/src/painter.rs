//! What all items have in common.

use {
    crate::{BoardLayers, vars::BoardVars},
    cva_kicad_common::{Angle, PcbCoord, PcbPoint},
    cva_kicad_footprint::{Footprint, Placement},
    cva_kicad_layer::Layer,
    cva_kicad_scene_shape::{LineOptions, Vector},
    std::borrow::Cow,
};

/// How boards are drawn where their items do not say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardOptions {
    /// How lines are drawn.
    pub lines: LineOptions<PcbCoord>,

    /// How much larger openings in the solder mask are than the copper, on each side.
    pub mask_margin: PcbCoord,

    /// The same for the solder paste.
    pub paste_margin: PcbCoord,

    /// What is added to that, as a multiple of the pad's width and height.
    pub paste_margin_ratio: f64,
}

impl Default for BoardOptions {
    /// KiCad's defaults.
    fn default() -> Self {
        // Unlike in schematics, lines have the width they say, however thin.
        let lines = LineOptions {
            min_width: PcbCoord::ZERO,
            dashed_sides: true,
            hatch_ratio: 1.0,
            hatch_spacing: 10.0,
            ..LineOptions::default()
        };
        Self {
            lines,
            mask_margin: PcbCoord::ZERO,
            paste_margin: PcbCoord::ZERO,
            paste_margin_ratio: 0.0,
        }
    }
}

/// Draws the items of a board, or of a footprint on it.
#[derive(Clone, Copy)]
pub struct ItemPainter<'a, 'v> {
    /// Where the board's layers are in the scene.
    pub layers: &'a BoardLayers,

    /// How items are drawn.
    pub options: &'a BoardOptions,

    /// The variables in text.
    pub vars: &'a BoardVars<'a, 'v>,

    /// The names of layers, which text can show.
    pub layer_name: &'a dyn Fn(Layer) -> Cow<'v, str>,

    /// The footprint the items are part of, if they are.
    pub footprint: Option<&'a Footprint>,
}

impl ItemPainter<'_, '_> {
    /// What the positions of items are relative to.
    pub(crate) fn frame(&self) -> Frame {
        Frame(self.footprint.map(Footprint::placement))
    }

    /// Where a point of an item is on the board.
    pub(crate) fn at(&self, point: PcbPoint) -> Vector {
        self.frame().at(point)
    }

    /// The angle on the board of an item.
    pub(crate) fn turned(&self, angle: Angle) -> Angle {
        Angle(angle.degrees() + self.frame().orientation().degrees())
    }
}

/// What positions are relative to: a footprint or pad, or, if there is none, the board.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame(pub(crate) Option<Placement>);

impl Frame {
    /// Where a point is on the board.
    pub(crate) fn at(&self, point: PcbPoint) -> Vector {
        vector(self.0.map_or(point, |placement| placement.to_board(point)))
    }

    /// The same without rounding, for points that may be beyond what coordinates can be.
    pub(crate) fn at_exactly(&self, point: Vector) -> Vector {
        self.0.map_or(point, |placement| placement.to_board_exactly(point))
    }

    pub(crate) fn orientation(&self) -> Angle {
        self.0.map_or(Angle::ZERO, |placement| placement.orientation)
    }

    /// The scale along each of the axes, before they are turned.
    pub(crate) fn scale(&self) -> Vector {
        self.0.map_or([1.0; 2], |placement| placement.scale)
    }

    /// Whether the scale is the same along both axes.
    pub(crate) fn is_even(&self) -> bool {
        let [x, y] = self.scale();
        (x - y).abs() <= 1e-9 * x.max(y)
    }

    /// The scale of what has no direction, such as the width of lines: the mean of both.
    pub(crate) fn mean_scale(&self) -> f64 {
        let [x, y] = self.scale();
        (x + y) / 2.0
    }

    /// The scale along the axes of something that is turned by an angle in this frame. If that is
    /// not a right angle, it is only what KiCad takes for it.
    pub(crate) fn scale_at(&self, angle: Angle) -> Vector {
        let [x, y] = self.scale();
        if x == y {
            return [x, y];
        }
        let [cos, sin] = rotate([1.0, 0.0], angle).map(|v| v * v);
        [x * cos + y * sin, x * sin + y * cos]
    }
}

/// A length in some scale, rounded.
pub(crate) fn scaled(length: PcbCoord, scale: f64) -> PcbCoord {
    PcbCoord((f64::from(length.iu()) * scale).round() as i32)
}

/// A size with another scale along each axis, rounded.
pub(crate) fn scaled_vector(size: PcbPoint, [x, y]: Vector) -> Vector {
    vector(PcbPoint::new(scaled(size.x, x), scaled(size.y, y)))
}

/// A point on the board.
pub(crate) fn vector(point: PcbPoint) -> Vector {
    [point.x, point.y].map(|v| f64::from(v.iu()))
}

/// Turns a position around the origin counterclockwise.
pub(crate) fn rotate([x, y]: Vector, angle: Angle) -> Vector {
    // Exact for the most common angles.
    let (sin, cos) = match angle.degrees().rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        degrees => degrees.to_radians().sin_cos(),
    };
    [x * cos + y * sin, y * cos - x * sin]
}

pub(crate) fn add(a: Vector, b: Vector) -> Vector {
    [a[0] + b[0], a[1] + b[1]]
}

pub(crate) fn subtract(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1]]
}

/// The vector in the same direction with another length, unless it is zero.
pub(crate) fn resize([x, y]: Vector, length: f64) -> Vector {
    match x.hypot(y) {
        0.0 => [0.0; 2],
        old => [x / old * length, y / old * length],
    }
}
