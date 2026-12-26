//! The layers of a board's scene.

use {
    cva_kicad_layer::{Layer, LayerSet},
    cva_scene::{Color, Layer as SceneLayer},
};

/// What kind of hole something is drawn for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HoleKind {
    /// The hole of a via.
    Via,

    /// The hole of a plated pad.
    Plated,

    /// The hole of a pad that is not plated.
    NonPlated,
}

/// The layers of a board's scene: where each of the board's own is in
/// [`Scene::layers`](cva_scene::Scene::layers).
///
/// From back to front, these are the layers on the back of the board, copper from the back to the
/// front, the other layers on the front, holes, and those that belong to neither side. Each copper
/// layer has one for the fills of its zones, which is behind the one for everything else on it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardLayers {
    layers: Vec<SceneLayer>,

    /// For each of KiCad's layers, by its number.
    items: [Option<u32>; Layer::COUNT],

    /// The same for the fills of zones.
    zones: [Option<u32>; Layer::COUNT],

    /// For each [`HoleKind`].
    holes: [u32; 3],
}

/// The layers on the back that are not copper, from back to front.
const BACK: [Layer; 6] =
    [Layer::B_FAB, Layer::B_CRTYD, Layer::B_SILKS, Layer::B_PASTE, Layer::B_ADHES, Layer::B_MASK];

/// The layers on the front that are not copper, from back to front.
const FRONT: [Layer; 6] =
    [Layer::F_MASK, Layer::F_ADHES, Layer::F_PASTE, Layer::F_SILKS, Layer::F_CRTYD, Layer::F_FAB];

/// The layers that are on neither side, from back to front, after those that users add.
const OTHER: [Layer; 6] = [
    Layer::ECO2_USER,
    Layer::ECO1_USER,
    Layer::CMTS_USER,
    Layer::DWGS_USER,
    Layer::MARGIN,
    Layer::EDGE_CUTS,
];

impl BoardLayers {
    /// The scene layers for some of KiCad's layers, each of which has the name that `name` gives.
    pub fn new(layers: LayerSet, name: impl Fn(Layer) -> String) -> Self {
        let mut this =
            Self { layers: Vec::new(), items: [None; _], zones: [None; _], holes: [0; 3] };
        let inner = (1..=Layer::MAX_COPPER).rev().filter_map(Layer::inner_copper);
        let copper = [Layer::B_CU].into_iter().chain(inner).chain([Layer::F_CU]);
        let user = (1..=Layer::MAX_USER).rev().filter_map(Layer::user);

        let add = |this: &mut Self, layer: Layer| {
            if !layers.contains(layer) {
                return;
            }
            let (name, color) = (name(layer), color(layer));
            if layer.is_copper() {
                let color = Color { a: ZONE_OPACITY, ..color };
                this.zones[usize::from(layer.id())] =
                    Some(this.push(format!("{name} zones"), color));
            }
            this.items[usize::from(layer.id())] = Some(this.push(name, color));
        };

        for layer in BACK.into_iter().chain(copper).chain(FRONT) {
            add(&mut this, layer);
        }
        this.holes = [("Via holes", VIA_HOLE), ("Plated holes", HOLE), ("Holes", NON_PLATED_HOLE)]
            .map(|(name, color)| this.push(name.to_owned(), color));
        for layer in user.chain(OTHER) {
            add(&mut this, layer);
        }
        this
    }

    fn push(&mut self, name: String, color: Color) -> u32 {
        self.layers.push(SceneLayer { name, color });
        self.layers.len() as u32 - 1
    }

    /// The layers, from back to front.
    pub fn scene_layers(&self) -> &[SceneLayer] {
        &self.layers
    }

    /// The scene layer for what is on one of KiCad's layers, or `None` if that is not one of these.
    pub fn items(&self, layer: Layer) -> Option<u32> {
        self.items[usize::from(layer.id())]
    }

    /// The scene layer for zones on one of KiCad's layers, or `None` if that is not one of these.
    pub fn zones(&self, layer: Layer) -> Option<u32> {
        self.zones[usize::from(layer.id())].or(self.items(layer))
    }

    /// The scene layer for a kind of hole.
    pub fn holes(&self, kind: HoleKind) -> u32 {
        self.holes[kind as usize]
    }
}

/// The layers of a footprint on its own: those that footprints in libraries can use, with KiCad's
/// names. The inner copper layers are one, since footprints do not know how many a board has.
impl Default for BoardLayers {
    fn default() -> Self {
        let inner = (2..=Layer::MAX_COPPER).filter_map(Layer::inner_copper);
        let layers = LayerSet::from_bits(!0) - inner.collect::<LayerSet>();
        Self::new(layers, Layer::name)
    }
}

/// How opaque zones are, so that what is below shows through them.
const ZONE_OPACITY: u8 = 0x99;

const VIA_HOLE: Color = Color::rgb(0xd9, 0xb8, 0x4a);
const HOLE: Color = Color::rgb(0xc9, 0xc0, 0x5a);
const NON_PLATED_HOLE: Color = Color::rgb(0x3f, 0xb8, 0xc4);

/// The colors of inner copper layers, which repeat.
const INNER: [Color; 8] = [
    Color::rgb(0x6f, 0xbf, 0x73),
    Color::rgb(0xd9, 0x8a, 0x3d),
    Color::rgb(0x4f, 0xb9, 0xb5),
    Color::rgb(0xcf, 0x6a, 0x9a),
    Color::rgb(0x9d, 0x8f, 0xd6),
    Color::rgb(0xb5, 0xb8, 0x4c),
    Color::rgb(0x5a, 0xa6, 0xe0),
    Color::rgb(0xd8, 0x9a, 0x86),
];

/// The colors of layers that users add, which repeat.
const USER: [Color; 4] = [
    Color::rgb(0xb8, 0xb8, 0xb8),
    Color::rgb(0x6c, 0x9b, 0xd2),
    Color::rgb(0xa9, 0xd0, 0xc4),
    Color::rgb(0xd1, 0xc1, 0x5c),
];

/// The color of a layer, for a dark background.
fn color(layer: Layer) -> Color {
    match layer {
        Layer::F_CU => Color::rgb(0xd0, 0x45, 0x3e),
        Layer::B_CU => Color::rgb(0x47, 0x7c, 0xcc),
        Layer::F_MASK => Color { r: 0xc8, g: 0x5c, b: 0xd8, a: 0x66 },
        Layer::B_MASK => Color { r: 0x2c, g: 0xc8, b: 0xb8, a: 0x66 },
        Layer::F_PASTE => Color { r: 0xb0, g: 0xa0, b: 0x98, a: 0xe6 },
        Layer::B_PASTE => Color { r: 0x3a, g: 0xa8, b: 0xa8, a: 0xe6 },
        Layer::F_SILKS => Color::rgb(0xee, 0xe8, 0xb0),
        Layer::B_SILKS => Color::rgb(0xdd, 0xac, 0xa2),
        Layer::F_ADHES => Color::rgb(0x96, 0x3c, 0x96),
        Layer::B_ADHES => Color::rgb(0x3c, 0x3c, 0xa0),
        Layer::F_CRTYD => Color::rgb(0xec, 0x4c, 0xd4),
        Layer::B_CRTYD => Color::rgb(0x44, 0xd8, 0xec),
        Layer::F_FAB => Color::rgb(0xa8, 0xa8, 0xa8),
        Layer::B_FAB => Color::rgb(0x66, 0x6c, 0x98),
        Layer::EDGE_CUTS => Color::rgb(0xe0, 0xe0, 0xd8),
        Layer::MARGIN => Color::rgb(0xe8, 0x50, 0xc0),
        Layer::DWGS_USER => USER[0],
        Layer::CMTS_USER => USER[1],
        Layer::ECO1_USER => USER[2],
        Layer::ECO2_USER => USER[3],
        _ => {
            // Inner copper has even numbers and other layers have odd ones, both in order.
            let index = usize::from(layer.id() / 2);
            if layer.is_copper() { INNER[index % INNER.len()] } else { USER[index % USER.len()] }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order() {
        let copper = LayerSet::copper(4);
        let others = LayerSet::of(&[Layer::F_MASK, Layer::B_MASK, Layer::EDGE_CUTS]);
        let layers = BoardLayers::new(copper | others, |layer| layer.name().to_lowercase());
        let names: Vec<_> = layers.scene_layers().iter().map(|layer| &*layer.name).collect();
        assert_eq!(
            names,
            [
                "b.mask",
                "b.cu zones",
                "b.cu",
                "in2.cu zones",
                "in2.cu",
                "in1.cu zones",
                "in1.cu",
                "f.cu zones",
                "f.cu",
                "f.mask",
                "Via holes",
                "Plated holes",
                "Holes",
                "edge.cuts",
            ]
        );
        assert_eq!((layers.items(Layer::F_CU), layers.zones(Layer::F_CU)), (Some(8), Some(7)));
        assert_eq!((layers.items(Layer::F_MASK), layers.zones(Layer::F_MASK)), (Some(9), Some(9)));
        assert_eq!((layers.items(Layer::F_FAB), layers.zones(Layer::F_FAB)), (None, None));
        assert_eq!(layers.holes(HoleKind::NonPlated), 12);
    }

    #[test]
    fn all_layers_have_a_place() {
        let layers = BoardLayers::new(LayerSet::from_bits(!0), Layer::name);
        for id in 0..Layer::COUNT as u8 {
            // Boards have at most 32 copper layers, though there are more numbers for them.
            let is_used = |layer: &Layer| {
                *layer != Layer::RESCUE
                    && (!layer.is_copper() || LayerSet::copper(32).contains(*layer))
            };
            let layer = Layer::from_id(id).filter(is_used);
            assert!(layer.is_none_or(|layer| layers.items(layer).is_some()), "{layer:?}");
        }
    }
}
