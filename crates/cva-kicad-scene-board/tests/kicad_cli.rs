//! Compares drawings with the ones KiCad 11's `kicad-cli pcb export svg` makes.
//!
//! The program is found through `KICAD_CLI`, or where KiCad's installer for macOS puts it. The
//! boards are those in a KiCad source checkout, which is found through `KICAD_SOURCE_DIR`, or in a
//! `kicad` directory next to this workspace. The tests skip themselves where these are not
//! available. The boards in `tests/boards` are ours, for what KiCad's do not have. To compare only
//! some boards, set `CIRTOVERRIA_BOARDS` to a part of their paths.

use {
    cva_kicad_board::{Board, BoardDrawing, BoardLayer},
    cva_kicad_board_item::{ShapeFill, ShapeGeometry, Text},
    cva_kicad_cli::{copy_boards, kicad_cli, kicad_source_dir},
    cva_kicad_common::{Budget, PcbCoord, PcbPoint},
    cva_kicad_footprint::Drawing as FootprintDrawing,
    cva_kicad_layer::Layer,
    cva_kicad_pad::{Pad, PadShape},
    cva_kicad_project::ProjectFile,
    cva_kicad_scene_board::{BoardInfo, board_layers, board_scene},
    cva_kicad_scene_compare::{LayerLook, Region, scene_drawing, svg_drawing},
    cva_kicad_scene_footprint::HoleKind,
    cva_scene::{Geometry, Item, ItemId, Scene},
    std::{
        collections::{BTreeMap, HashMap},
        env, fs, iter,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    },
};

const SEARCH_DIRS: [&str; 2] = ["demos", "qa/data"];

/// How many layers of each board are compared at the same time. Some boards are much larger than
/// all others.
const LAYERS_AT_ONCE: usize = 4;

/// The color in which KiCad plots points and local grids, which is also that of `Dwgs.User`.
const POINT_COLOR: &str = "#C2C2C2";

/// What came of comparing boards.
#[derive(Debug, Default)]
struct Results {
    compared: usize,
    skipped: BTreeMap<&'static str, usize>,
    differences: Vec<String>,
}

impl Results {
    fn skip(&mut self, why: &'static str) {
        *self.skipped.entry(why).or_default() += 1;
    }
}

/// Layers with something that is not drawn as KiCad plots it, and what that is.
fn unsupported_layers(board: &Board) -> Vec<(Layer, &'static str)> {
    let mut found = Vec::new();
    if board.setup.solder_mask_min_width != PcbCoord::ZERO {
        // KiCad does this when it plots, but not on its screen.
        found.extend([Layer::F_MASK, Layer::B_MASK].map(|mask| (mask, "joins mask openings")));
    }

    let is_smaller = board.footprints.iter().any(|footprint| {
        let margin = footprint.solder_mask_margin.unwrap_or(board.setup.pad_to_mask_clearance);
        let margin = |pad: &Pad| pad.solder_mask_margin.unwrap_or(margin);
        let mut pads = footprint.pads.iter().filter(|pad| pad.shape == PadShape::Custom);
        pads.any(|pad| margin(pad) < PcbCoord::ZERO)
    });
    if is_smaller {
        let why = "has mask openings smaller than custom pads";
        found.extend([Layer::F_MASK, Layer::B_MASK].map(|mask| (mask, why)));
    }

    let points = board.footprints.iter().flat_map(|part| &part.points).chain(&board.points);
    found.extend(points.map(|point| (point.layer, "has points")));

    let texts = board.footprints.iter().flat_map(|part| part.fields.iter().map(|f| &f.text));
    let mut texts: Vec<&Text> = texts.collect();
    let (mut boxes, mut shapes, mut dimensions) = (Vec::new(), Vec::new(), Vec::new());
    for drawing in board.footprints.iter().flat_map(|part| &part.drawings) {
        match drawing {
            FootprintDrawing::Text(text) => texts.push(text),
            FootprintDrawing::TextBox(text_box) => boxes.push(text_box),
            FootprintDrawing::Shape(shape) => shapes.push(shape),
            FootprintDrawing::Dimension(dimension) => dimensions.push(dimension),
            FootprintDrawing::Barcode(barcode) => found.push((barcode.layer, "has barcodes")),
            _ => {}
        }
    }
    for drawing in &board.drawings {
        match drawing {
            BoardDrawing::Text(text) => texts.push(text),
            BoardDrawing::TextBox(text_box) => boxes.push(text_box),
            BoardDrawing::Shape(shape) => shapes.push(shape),
            BoardDrawing::Dimension(dimension) => dimensions.push(dimension),
            BoardDrawing::Barcode(barcode) => found.push((barcode.layer, "has barcodes")),
            BoardDrawing::DrillMap(map) => found.push((map.layer, "has drill maps")),
            BoardDrawing::GeneratedTable(_) => {
                found.push((Layer::DWGS_USER, "has tables made from the board"));
            }
            _ => {}
        }
    }
    // KiCad writes the numbers of dimensions anew, in the language it runs in.
    let dimensions = dimensions.iter().filter(|dimension| dimension.text.text.contains(','));
    found.extend(dimensions.map(|dimension| (dimension.layer, "has numbers with a comma")));
    let texts = texts.iter().filter(|text| text.knockout).map(|text| text.layer);
    let boxes = boxes.iter().filter(|text_box| text_box.knockout).map(|text_box| text_box.layer);
    found.extend(texts.chain(boxes).map(|layer| (layer, "has knocked out text")));
    // KiCad's files have a circle with a wider pen than that of the arc there.
    let dots = shapes.iter().filter(|shape| {
        matches!(shape.geometry, ShapeGeometry::Arc { start, mid, end } if start == mid && mid == end)
    });
    found.extend(dots.map(|shape| (shape.layer, "has arcs that are only a point")));
    let hatched = shapes.iter().filter(|shape| {
        matches!(shape.fill, ShapeFill::Hatch | ShapeFill::ReverseHatch | ShapeFill::CrossHatch)
    });
    found.extend(hatched.map(|shape| (shape.layer, "has hatching")));
    found
}

/// Compares the layers of the board at `path`.
fn compare(cli: &Path, path: &Path, out: &Path) -> Results {
    let mut results = Results::default();
    let source = fs::read_to_string(path).unwrap_or_default();
    let Ok(board) = Board::parse(&source) else {
        results.skip("does not load");
        return results;
    };
    let is_ideograph = |c| ('\u{4e00}'..='\u{9fef}').contains(&c);
    let unsupported = [
        (source.contains("(face "), "uses outline fonts"),
        (source.contains("@{"), "uses expressions"),
        (source.contains(is_ideograph), "has Chinese characters, which our font lacks"),
    ];
    if let Some((_, why)) = unsupported.iter().find(|(is_found, _)| *is_found) {
        results.skip(why);
        return results;
    }

    // Holes are drawn on every layer, so they are only compared on one.
    let _ = fs::remove_dir_all(out);
    let export = |out: PathBuf, layers: &[String], holes: &str| {
        fs::create_dir_all(&out).unwrap();
        Command::new(cli)
            .args(["pcb", "export", "svg", "--mode-multi", "--exclude-drawing-sheet"])
            .args(["--drill-shape-opt", holes, "-l", &layers.join(","), "-o"])
            .args([&out as &Path, path])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let names: Vec<String> = board.layers.iter().map(|layer| layer.layer.name()).collect();
    let (plain, with_holes) = (out.join("plain"), out.join("holes"));
    let exports = [
        export(plain.clone(), &names, "0"),
        export(with_holes.clone(), &[Layer::EDGE_CUTS.name()], "2"),
    ];
    if !exports.map(|mut export| export.wait().unwrap().success()).iter().all(|&success| success) {
        results.skip("KiCad cannot export it");
        return results;
    }

    let project = fs::read_to_string(path.with_extension("kicad_pro")).ok();
    let project = project.and_then(|source| ProjectFile::parse(&source).ok());
    let text_variables = project.map(|project| project.text_variables()).unwrap_or_default();
    let stem = path.file_stem().unwrap().to_str().unwrap();
    let info = BoardInfo {
        path: path.to_str().unwrap(),
        project_name: stem,
        text_variables: &text_variables,
    };
    let mut scene = board_scene(&board, &info, &Budget::unlimited());
    for item in &mut scene.items {
        // The outlines of zones, which KiCad does not plot.
        item.shapes.retain(|shape| shape.stroke.as_ref().is_none_or(|stroke| stroke.width > 0));

        // KiCad's files, though not its screen, have circles that are drawn with a pen wider than
        // them larger by half the width of the pen.
        for shape in &mut item.shapes {
            if let (Geometry::Circle { radius, .. }, Some(stroke)) =
                (&mut shape.geometry, &shape.stroke)
                && 2 * *radius < stroke.width
            {
                *radius += stroke.width / 2;
            }
        }
    }

    // KiCad draws holes that are as large as the pad or larger a little smaller than it.
    let mut drilled = board.clone();
    for pad in drilled.footprints.iter_mut().flat_map(|part| &mut part.pads) {
        let limit = |hole: PcbCoord, pad: PcbCoord| hole.min(PcbCoord(pad.iu() - 1));
        let size = &mut pad.drill.size;
        *size = PcbPoint::new(limit(size.x, pad.size.x), limit(size.y, pad.size.y));
    }
    let drilled = board_scene(&drilled, &info, &Budget::unlimited());

    let layers = board_layers(&board);
    let mut unsupported = unsupported_layers(&board);
    // On some file systems, KiCad's files for layers with similar names replace each other.
    let mut files = HashMap::new();
    for layer in &board.layers {
        let name = layer.display_name().replace(['.', '/', ' '], "_").to_lowercase();
        if let Some(other) = files.insert(name, layer.layer) {
            unsupported.extend([layer.layer, other].map(|layer| (layer, "has a similar name")));
        }
    }
    let has_points = !board.points.is_empty()
        || board.footprints.iter().any(|footprint| !footprint.points.is_empty())
        || board.drawings.iter().any(|drawing| matches!(drawing, BoardDrawing::GridItem(_)));

    let plain = board.layers.iter().map(|layer| (layer, &plain, false));
    let edges = board.layers.iter().filter(|layer| layer.layer == Layer::EDGE_CUTS);
    let pages: Vec<_> = plain.chain(edges.map(|layer| (layer, &with_holes, true))).collect();
    let compare = |&(layer, dir, has_holes): &(&BoardLayer, &PathBuf, bool)| {
        let file = format!("{stem}-{}.svg", layer.display_name().replace(['.', '/', ' '], "_"));
        let svg = fs::read_to_string(dir.join(&file)).map_err(|_| "layer not exported")?;

        // KiCad draws the holes of vias on copper layers only, where they cannot be seen.
        let layer = layer.layer;
        if let Some((_, why)) = unsupported.iter().find(|&&(other, _)| other == layer) {
            return Err(*why);
        }
        let scene = if has_holes { &drilled } else { &scene };
        let holes = [HoleKind::Plated, HoleKind::NonPlated].map(|kind| layers.holes(kind));
        let is_shown = |scene_layer: u32| {
            [layers.items(layer), layers.zones(layer)].contains(&Some(scene_layer))
                || (has_holes && holes.contains(&scene_layer))
        };
        let shapes = scene.items.iter().flat_map(|item| &item.shapes);
        let shapes = shapes.filter(|shape| is_shown(shape.layer)).cloned().collect();
        let id = ItemId([0; 16]);
        let items = vec![Item { id, parent: None, faded: false, shapes }];
        let ours = Scene { items, layers: scene.layers.clone(), images: Vec::new(), ..*scene };
        let look = |_| LayerLook { color: "#000000", is_hatching: false, min_width: 0.0 };
        let ours = Region::new(&scene_drawing(&ours, look), |_| true);
        // Points and local grids, which are not drawn yet, are on every layer.
        let is_point = |color: &str| has_points && color.starts_with(POINT_COLOR);
        let theirs = Region::new(&svg_drawing(&svg), |color| !is_point(color));

        let what = if has_holes { " with holes" } else { "" };
        let difference = theirs.difference(&ours);
        Ok(difference.map(|text| format!("{} {}{what}: {text}", path.display(), layer.name())))
    };

    let next = AtomicUsize::new(0);
    let work = || {
        let next = || pages.get(next.fetch_add(1, Ordering::Relaxed));
        iter::from_fn(next).map(compare).collect::<Vec<Result<_, &str>>>()
    };
    let compared = thread::scope(|scope| {
        let threads: Vec<_> = (0..LAYERS_AT_ONCE).map(|_| scope.spawn(work)).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect::<Vec<_>>()
    });
    for result in compared {
        match result {
            Ok(difference) => {
                results.compared += 1;
                results.differences.extend(difference);
            }
            Err(why) => results.skip(why),
        }
    }
    results
}

#[test]
fn kicad_boards_match() {
    let (Some(cli), Some(kicad)) = (kicad_cli(env!("CARGO_TARGET_TMPDIR")), kicad_source_dir())
    else {
        return;
    };
    let temp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("boards");
    let _ = fs::remove_dir_all(&temp);
    let mut paths = Vec::new();
    for dir in SEARCH_DIRS {
        paths.extend(copy_boards(&kicad.join(dir), &temp.join(dir)).unwrap());
    }
    // Ours has nothing that KiCad draws in another way in its files than on its screen: it scales
    // the shapes of custom pads twice there, and does not shorten parts of ellipses for the arrows
    // at their ends.
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/boards");
    paths.extend(copy_boards(&ours, &temp.join("ours")).unwrap());
    if let Ok(part) = env::var("CIRTOVERRIA_BOARDS") {
        paths.retain(|path| path.to_str().unwrap().contains(&part));
    }

    let (next, all) = (AtomicUsize::new(0), Mutex::new(Results::default()));
    thread::scope(|scope| {
        for worker in 0..thread::available_parallelism().map_or(1, usize::from) {
            let (cli, paths, next, all) = (&cli, &paths, &next, &all);
            let out = temp.join(format!("out-{worker}"));
            scope.spawn(move || {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let results = compare(cli, path, &out);
                    let mut all = all.lock().unwrap();
                    all.compared += results.compared;
                    all.differences.extend(results.differences);
                    for (why, count) in results.skipped {
                        *all.skipped.entry(why).or_default() += count;
                    }
                }
            });
        }
    });

    let results = all.into_inner().unwrap();
    fs::remove_dir_all(&temp).unwrap();
    eprintln!(
        "compared {} layers of {} boards; skipped {:?}",
        results.compared,
        paths.len(),
        results.skipped
    );
    let prefix = format!("{}/", temp.display());
    let mut differences: Vec<String> =
        results.differences.iter().map(|text| text.replace(&prefix, "")).collect();
    differences.sort();
    let shown = differences.join("\n");
    assert!(differences.is_empty(), "{} layers differ:\n{shown}", differences.len());
}
