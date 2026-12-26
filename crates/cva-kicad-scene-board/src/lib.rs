//! Drawings of KiCad boards, as [`cva_scene`] scenes.
//!
//! [`board_scene`] draws a board the way KiCad shows it, following `PlotStandardLayer` and what it
//! calls:
//!
//! ```
//! use {
//!     cva_kicad_board::Board,
//!     cva_kicad_common::Budget,
//!     cva_kicad_scene_board::{BoardInfo, board_scene},
//! };
//!
//! let board = Board::parse(r#"(kicad_pcb (version 20261031) (generator "pcbnew")
//!     (layers (0 "F.Cu" signal "Top") (2 "B.Cu" signal))
//!     (segment (start 1 1) (end 2 1) (width 0.2) (layer "F.Cu") (net "GND")))"#).unwrap();
//! let scene = board_scene(&board, &BoardInfo::default(), &Budget::unlimited());
//! let shape = &scene.items[0].shapes[0];
//! assert_eq!(scene.layers[shape.layer as usize].name, "Top");
//! ```
//!
//! What is in footprints is drawn by [`cva_kicad_scene_footprint`], whose documentation says what
//! is different from KiCad or not handled yet for the items it has in common with boards.
//!
//! # Not yet handled
//!
//! - The frame around the page and its title block.
//! - Grids, points, and what KiCad makes from the board: drill maps, drill charts, and stackup
//!   tables, and the text variables with numbers of holes (`${DRILL_SITES}`).
//! - Back drills, counterbores, and countersinks.
//! - Vias whose hole has the size that their net class says.
//! - Crossing out what is not to be fitted.

mod boxes;
mod connection;
mod track;
mod vars;

use {
    crate::{
        connection::{Conductor, Connections},
        vars::Variables,
    },
    cva_kicad_board::{Board, BoardDrawing, Target, TrackItem},
    cva_kicad_common::{Budget, PcbCoord, Uuid},
    cva_kicad_layer::{Layer, LayerSet},
    cva_kicad_scene_footprint::{BoardLayers, BoardOptions, FootprintPainter, ItemPainter},
    cva_kicad_scene_shape::{Canvas, LineOptions, point, polyline},
    cva_kicad_text_vars::TextBudget,
    cva_scene::{Geometry, Item, ItemId, Paint, Scene},
    std::{borrow::Cow, collections::BTreeMap},
};

static NO_VARIABLES: BTreeMap<String, String> = BTreeMap::new();

/// What text on a board can show that is not in the board's file.
#[derive(Clone, Copy, Debug)]
pub struct BoardInfo<'a> {
    /// The path of the board's file, with `/` between its parts on every system.
    pub path: &'a str,

    /// The name of the project.
    pub project_name: &'a str,

    /// The project's text variables.
    pub text_variables: &'a BTreeMap<String, String>,
}

impl Default for BoardInfo<'_> {
    fn default() -> Self {
        Self { path: "", project_name: "", text_variables: &NO_VARIABLES }
    }
}

/// A part of a board for which the file has no UUID. The number is its index in the board's list of
/// them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BoardPart {
    /// A footprint.
    Footprint(u32),

    /// A graphic item.
    Drawing(u32),

    /// A track or via.
    Track(u32),

    /// A zone.
    Zone(u32),
}

impl BoardPart {
    /// The part's ID in scenes. It is always the same (see [`Uuid::derive`]).
    pub fn id(self) -> ItemId {
        ItemId(self.uuid().0)
    }

    fn uuid(self) -> Uuid {
        let (kind, index) = match self {
            Self::Footprint(index) => (b'f', index),
            Self::Drawing(index) => (b'd', index),
            Self::Track(index) => (b't', index),
            Self::Zone(index) => (b'z', index),
        };
        Uuid::NIL.derive([kind].into_iter().chain(index.to_be_bytes()))
    }
}

/// The layers of a board in its scene.
pub fn board_layers(board: &Board) -> BoardLayers {
    named_layers(board, &layer_names(board, &Budget::unlimited()))
}

type LayerNames<'a> = BTreeMap<Layer, Cow<'a, str>>;

fn named_layers(board: &Board, names: &LayerNames<'_>) -> BoardLayers {
    let layers = board.layers.iter().map(|layer| layer.layer).collect();
    BoardLayers::new(layers, |layer| layer_name(names, layer).into_owned())
}

/// The names that a board gives its layers, or none if `budget` is not enough for the scene to have
/// them.
fn layer_names<'a>(board: &'a Board, budget: &Budget) -> LayerNames<'a> {
    let names = board.layers.iter().map(|layer| (layer.layer, layer.display_name()));
    // They are in the scene and in the layers to find those of items, both with others for zones.
    let copies = names.clone().map(|(_, name)| 4 * name.len());
    if budget.spend_all(copies).is_ok() { names.collect() } else { LayerNames::new() }
}

fn layer_name<'a>(names: &LayerNames<'a>, layer: Layer) -> Cow<'a, str> {
    names.get(&layer).cloned().unwrap_or_else(|| layer.name().into())
}

/// How a board says that it is drawn.
fn board_options(board: &Board) -> BoardOptions {
    let setup = &board.setup;
    let options = BoardOptions::default();
    let lines = LineOptions {
        dash_ratio: setup.plot_params.dashed_line_dash_ratio,
        gap_ratio: setup.plot_params.dashed_line_gap_ratio,
        ..options.lines
    };
    BoardOptions {
        lines,
        mask_margin: setup.pad_to_mask_clearance,
        paste_margin: setup.pad_to_paste_clearance,
        paste_margin_ratio: setup.pad_to_paste_clearance_ratio,
    }
}

/// Draws a board, with all of its layers. Items have their UUIDs as IDs, or those made by
/// [`BoardPart::id`]. The parts of footprints are items of their own (see [`FootprintPainter`]).
/// The scene is incomplete if `budget` is not enough.
pub fn board_scene(board: &Board, info: &BoardInfo<'_>, budget: &Budget) -> Scene {
    let options = board_options(board);
    let names = layer_names(board, budget);
    let layers = named_layers(board, &names);
    let copper: LayerSet = board.layers.iter().map(|layer| layer.layer).collect();
    let copper = copper & LayerSet::ALL_COPPER;

    let layer_name = |layer: Layer| layer_name(&names, layer);
    let variables = Variables::new(board, info, budget);
    let vars = |token: &str, depth: usize, budget: &TextBudget<'_>| {
        variables.get(token, depth, budget, &layer_name)
    };
    let connections = Connections::new(board, budget);

    let mut items = Vec::new();
    let mut add = |uuid: Option<Uuid>, part: BoardPart, draw: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new(budget);
        draw(&mut canvas);
        if !canvas.shapes.is_empty() {
            let id = uuid.map_or_else(|| part.id(), |uuid| ItemId(uuid.0));
            let item = Item { id, parent: None, faded: false, shapes: canvas.shapes };
            // If there is no room for this, the budget tells.
            let _ = budget.push(&mut items, item);
        }
    };
    let painter = ItemPainter {
        layers: &layers,
        options: &options,
        vars: &vars,
        layer_name: &layer_name,
        footprint: None,
    };

    for (index, zone) in (0..).zip(&board.zones) {
        add(zone.uuid, BoardPart::Zone(index), &|canvas| painter.zone(canvas, zone));
    }
    for (index, item) in (0..).zip(&board.tracks) {
        add(item.uuid(), BoardPart::Track(index), &|canvas| match item {
            TrackItem::Track(track) => track::track(canvas, &layers, &board.setup, track),
            TrackItem::Via(via) => {
                track::via(canvas, &layers, copper.iter(), &board.setup, via, &connections);
            }
        });
    }
    for (index, drawing) in (0..).zip(&board.drawings) {
        add(drawing.uuid(), BoardPart::Drawing(index), &|canvas| match drawing {
            BoardDrawing::Shape(shape) => painter.shape(canvas, shape),
            BoardDrawing::Text(text) if text.hidden => {}
            BoardDrawing::Text(text) => painter.text(canvas, text),
            BoardDrawing::TextBox(text_box) => painter.text_box(canvas, text_box),
            BoardDrawing::Table(table) => painter.table(canvas, table),
            BoardDrawing::Dimension(dimension) => painter.dimension(canvas, dimension),
            BoardDrawing::Target(target) => draw_target(canvas, &layers, target),
            BoardDrawing::Image(_)
            | BoardDrawing::Barcode(_)
            | BoardDrawing::GridItem(_)
            | BoardDrawing::DrillMap(_)
            | BoardDrawing::GeneratedTable(_) => {}
        });
    }

    let painter = FootprintPainter {
        layers: &layers,
        options: &options,
        vars: &vars,
        layer_name: &layer_name,
        is_connected: &|footprint, pad, layer| {
            connections.is_connected(Conductor::Pad(footprint, pad), layer)
        },
    };
    for (index, footprint) in (0..).zip(&board.footprints) {
        let id = footprint.uuid.unwrap_or_else(|| BoardPart::Footprint(index).uuid());
        painter.draw(footprint, id, budget, &mut items);
    }

    Scene {
        units_per_mm: PcbCoord::IU_PER_MM as u32,
        layers: layers.scene_layers().to_vec(),
        images: Vec::new(),
        items,
    }
}

/// Draws a target: a circle with two lines through it.
fn draw_target(canvas: &mut Canvas, layers: &BoardLayers, target: &Target) {
    let Some(layer) = layers.items(target.layer) else { return };
    let [x, y] = [target.position.x, target.position.y].map(|v| f64::from(v.iu()));
    let size = f64::from(target.size.iu().max(0));
    let width = target.width.iu().max(0) as u32;

    let radius = size / if target.cross { 2.0 } else { 3.0 };
    let circle = Geometry::Circle { center: point([x, y]), radius: radius as u32 };
    canvas.stroke(layer, width, Paint::Layer, circle);

    let reach = size / 2.0;
    let lines =
        if target.cross { [[reach, reach], [reach, -reach]] } else { [[reach, 0.0], [0.0, reach]] };
    for [dx, dy] in lines {
        let line = polyline(&[[x - dx, y - dy], [x + dx, y + dy]], false);
        canvas.stroke(layer, width, Paint::Layer, line);
    }
}
