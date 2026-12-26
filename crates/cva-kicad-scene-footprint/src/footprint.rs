//! Whole footprints.

use {
    crate::{BoardLayers, BoardOptions, ItemPainter, vars::BoardVars},
    cva_kicad_common::{Budget, PcbCoord, Uuid},
    cva_kicad_footprint::{Drawing, Footprint},
    cva_kicad_layer::Layer,
    cva_kicad_pad::Pad,
    cva_kicad_scene_shape::Canvas,
    cva_scene::{Item, ItemId, Scene},
    std::borrow::Cow,
};

/// A part of a footprint for which the file has no UUID. The number is its index in the footprint's
/// list of them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FootprintPart {
    /// A field.
    Field(u32),

    /// A graphic item.
    Drawing(u32),

    /// A pad.
    Pad(u32),

    /// A zone.
    Zone(u32),
}

impl FootprintPart {
    /// The part's ID in scenes, given the UUID of the footprint. It is always the same (see
    /// [`Uuid::derive`]).
    pub fn id(self, footprint: Uuid) -> ItemId {
        let (kind, index) = match self {
            Self::Field(index) => (1, index),
            Self::Drawing(index) => (2, index),
            Self::Pad(index) => (3, index),
            Self::Zone(index) => (4, index),
        };
        ItemId(footprint.derive([kind].into_iter().chain(index.to_be_bytes())).0)
    }
}

/// Draws the footprints of a board.
#[derive(Clone, Copy)]
pub struct FootprintPainter<'a, 'v> {
    /// Where the board's layers are in the scene.
    pub layers: &'a BoardLayers,

    /// How items are drawn.
    pub options: &'a BoardOptions,

    /// The board's variables, for text.
    pub vars: &'a BoardVars<'a, 'v>,

    /// The names of the board's layers.
    pub layer_name: &'a dyn Fn(Layer) -> Cow<'v, str>,

    /// Whether something other than a zone is connected to a pad on a copper layer. This is only
    /// asked for pads that have no copper there otherwise.
    pub is_connected: &'a dyn Fn(&Footprint, &Pad, Layer) -> bool,
}

impl FootprintPainter<'_, '_> {
    /// Draws a footprint. Each of its fields, graphic items, pads, and zones is an item of its own,
    /// with the footprint, which has the UUID `id`, as its parent. Hidden text is left out, as are
    /// graphic items and text on layers that are private to the footprint. KiCad plots pads, their
    /// openings in the solder mask, and zones on private layers too, so they are drawn.
    pub fn draw(&self, footprint: &Footprint, id: Uuid, budget: &Budget, items: &mut Vec<Item>) {
        let painter = ItemPainter {
            layers: self.layers,
            options: self.options,
            vars: self.vars,
            layer_name: self.layer_name,
            footprint: Some(footprint),
        };
        let mut add = |uuid: Option<Uuid>, part: FootprintPart, draw: &dyn Fn(&mut Canvas)| {
            let mut canvas = Canvas::new(budget);
            draw(&mut canvas);
            if !canvas.shapes.is_empty() {
                let part = uuid.map_or_else(|| part.id(id), |uuid| ItemId(uuid.0));
                let parent = Some(ItemId(id.0));
                let item = Item { id: part, parent, faded: false, shapes: canvas.shapes };
                // If there is no room for this, the budget tells.
                let _ = budget.push(items, item);
            }
        };
        let is_private = |layer: Layer| footprint.private_layers.contains(layer);

        for (index, drawing) in (0..).zip(&footprint.drawings) {
            let layer = match drawing {
                Drawing::Shape(shape) => shape.layer,
                Drawing::Text(text) if text.hidden => continue,
                Drawing::Text(text) => text.layer,
                Drawing::TextBox(text_box) => text_box.layer,
                Drawing::Table(table) => table.layer,
                Drawing::Dimension(dimension) => dimension.layer,
                Drawing::Image(_) | Drawing::Barcode(_) => continue,
            };
            if !is_private(layer) {
                add(drawing.uuid(), FootprintPart::Drawing(index), &|canvas| match drawing {
                    Drawing::Shape(shape) => painter.shape(canvas, shape),
                    Drawing::Text(text) => painter.text(canvas, text),
                    Drawing::TextBox(text_box) => painter.text_box(canvas, text_box),
                    Drawing::Table(table) => painter.table(canvas, table),
                    Drawing::Dimension(dimension) => painter.dimension(canvas, dimension),
                    Drawing::Image(_) | Drawing::Barcode(_) => {}
                });
            }
        }

        for (index, field) in (0..).zip(&footprint.fields) {
            let text = &field.text;
            if !text.hidden && !is_private(text.layer) {
                let part = FootprintPart::Field(index);
                add(text.uuid, part, &|canvas| painter.text(canvas, text));
            }
        }

        for (index, pad) in (0..).zip(&footprint.pads) {
            let is_connected = |layer: Layer| (self.is_connected)(footprint, pad, layer);
            let part = FootprintPart::Pad(index);
            add(pad.uuid, part, &|canvas| painter.pad(canvas, pad, &is_connected));
        }

        for (index, zone) in (0..).zip(&footprint.zones) {
            let part = FootprintPart::Zone(index);
            add(zone.uuid, part, &|canvas| painter.zone(canvas, zone));
        }
    }
}

/// Draws a footprint on its own, on the [usual layers](BoardLayers::default). The scene is
/// incomplete if `budget` is not enough.
pub fn footprint_scene(footprint: &Footprint, options: &BoardOptions, budget: &Budget) -> Scene {
    let layers = BoardLayers::default();
    let painter = FootprintPainter {
        layers: &layers,
        options,
        vars: &|_, _, _| None,
        layer_name: &|layer| layer.name().into(),
        is_connected: &|_, _, _| true,
    };
    let mut items = Vec::new();
    painter.draw(footprint, footprint.uuid.unwrap_or(Uuid::NIL), budget, &mut items);

    Scene {
        units_per_mm: PcbCoord::IU_PER_MM as u32,
        layers: layers.scene_layers().to_vec(),
        images: Vec::new(),
        items,
    }
}
