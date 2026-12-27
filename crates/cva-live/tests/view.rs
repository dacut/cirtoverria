//! Tests of views that do not need KiCad.

use {
    cva_kicad_board::Board,
    cva_kicad_common::{PcbCoord, Uuid},
    cva_kicad_design::DesignOptions,
    cva_kicad_project::{LoadOptions, MemoryFiles, Project},
    cva_kicad_scene_board::BoardInfo,
    cva_live::{BoardView, DrawingChanges, DrawingInfo, DrawingKind, LiveProject, View},
    cva_scene::{Geometry, Scene, SceneChange},
    std::collections::BTreeMap,
};

/// The UUID in these files that ends in a number.
fn uuid(number: u8) -> String {
    format!("00000000-0000-0000-0000-0000000000{number:02}")
}

fn sheet_box(number: u8, name: &str, file: &str, page: &str) -> String {
    format!(
        r#"(sheet (at {number}0 100) (size 5 5) (exclude_from_sim no) (in_bom yes) (on_board yes)
            (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "{name}" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Sheetfile" "{file}" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (instances (project "test" (path "/{}" (page "{page}")))))"#,
        uuid(number),
        uuid(1),
    )
}

fn schematic(number: u8, paper: &str, items: &str) -> String {
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "{}") (paper {paper})
            (lib_symbols) {items} (sheet_instances (path "/" (page "1"))))"#,
        uuid(number)
    )
}

fn root() -> String {
    let boxes = [
        sheet_box(2, "Left ${SIDE}", "sub/child.kicad_sch", "3"),
        sheet_box(3, "Right", "sub/child.kicad_sch", "2"),
        sheet_box(4, "", "sub/none.kicad_sch", "4"),
    ];
    schematic(1, "\"A4\"", &boxes.concat())
}

/// A sheet with two wires, of which one ends at `end`. With only one, a change to it would not be
/// less than the whole sheet.
fn child(end: u32) -> String {
    let wire = |number, y, end| {
        format!(
            r#"(wire (pts (xy 10 {y}) (xy {end} {y})) (stroke (width 0) (type default))
                (uuid "{}"))"#,
            uuid(number)
        )
    };
    schematic(10, "\"A3\" portrait", &[wire(11, 10, end), wire(12, 20, 20)].concat())
}

fn view(root: &str, child: &str) -> View {
    let project = r#"{"text_variables": {"SIDE": "one"}}"#;
    let files: MemoryFiles =
        [("test.kicad_pro", project), ("test.kicad_sch", root), ("sub/child.kicad_sch", child)]
            .into_iter()
            .collect();
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    View::new(&project, &DesignOptions::default()).unwrap()
}

/// The page number of a sheet, and the ID of the sheet it is in.
fn place(info: &DrawingInfo) -> (&str, Option<&str>) {
    let DrawingKind::Sheet { page, parent, .. } = &info.kind else { panic!("{info:?}") };
    (page, parent.as_deref())
}

#[test]
fn sheets() {
    let project = LiveProject::new(Uuid([1; 16]), view(&root(), &child(20)));
    assert_eq!(project.name(), "test");
    assert_eq!(project.problems(), ["sub/none.kicad_sch (used by test.kicad_sch) does not exist"]);

    let sheets: Vec<_> = project.drawings().iter().map(|sheet| sheet.info()).collect();
    let shown: Vec<_> = sheets.iter().map(|i| (i.name.as_str(), place(i).0)).collect();
    // What has no name is called after its file.
    assert_eq!(shown, [("test", "1"), ("Right", "2"), ("Left one", "3"), ("none", "4")]);
    let files: Vec<_> = sheets.iter().map(|info| info.file.as_str()).collect();
    let child = "sub/child.kicad_sch";
    assert_eq!(files, ["test.kicad_sch", child, child, "sub/none.kicad_sch"]);
    let sizes: Vec<_> = sheets.iter().map(|info| info.size_mm).collect();
    assert_eq!(sizes, [Some([297.0, 210.0]), Some([297.0, 420.0]), Some([297.0, 420.0]), None]);

    let root_id = "test.kicad_sch".to_owned();
    let ids: Vec<_> = sheets.iter().map(|info| info.id.clone()).collect();
    let expected = [3, 2, 4].map(|number| format!("{root_id}/{}", uuid(number)));
    assert_eq!((&ids[0], &ids[1..]), (&root_id, &expected[..]));
    let parents: Vec<_> = sheets.iter().map(|info| place(info).1).collect();
    let root_id = Some(root_id.as_str());
    assert_eq!(parents, [None, root_id, root_id, root_id]);

    let items: Vec<_> = project
        .drawings()
        .iter()
        .map(|sheet| Scene::decode(sheet.scene()).unwrap().items.len())
        .collect();
    assert!(items[0] > 0);
    assert_eq!(items[1..], [2, 2, 0]);
}

/// A change to a file changes every use of it, and no other sheets.
#[test]
fn changes() {
    let first = LiveProject::new(Uuid([1; 16]), view(&root(), &child(20)));
    assert!(first.updated(view(&root(), &child(20))).is_none());

    let second = first.updated(view(&root(), &child(30))).unwrap();
    assert_eq!(second.info_revision(), 1);
    let revisions: Vec<_> = second.drawings().iter().map(|sheet| sheet.revision()).collect();
    assert_eq!(revisions, [1, 2, 2, 1]);
    for (old, new) in first.drawings().iter().zip(second.drawings()) {
        let mut shown = Scene::decode(old.scene()).unwrap();
        match second.changes_since(&old.info().id, first.position()).unwrap() {
            DrawingChanges::None => {}
            DrawingChanges::Steps(steps) => {
                for step in steps {
                    SceneChange::decode(&step.change).unwrap().apply(&mut shown).unwrap();
                }
            }
            DrawingChanges::Reload => panic!("{} is loaded again", new.info().name),
        }
        assert_eq!(shown.encode(), new.scene()[..]);
    }

    // Another name is seen in the list and on the sheet it is on.
    let third = second.updated(view(&root().replace("Right", "Middle"), &child(30))).unwrap();
    assert_eq!((third.info_revision(), third.drawings()[1].info().name.as_str()), (3, "Middle"));
    let revisions: Vec<_> = third.drawings().iter().map(|sheet| sheet.revision()).collect();
    assert_eq!(revisions, [3, 2, 2, 1]);
}

/// A project with these top-level sheets, which all have the same UUID and a sheet in them.
fn same_uuids(names: &[&str]) -> View {
    let entry = |name: &&str| {
        let id = uuid(1);
        format!(r#"{{"uuid": "{id}", "name": "{name}", "filename": "{name}.kicad_sch"}}"#)
    };
    let entries: Vec<_> = names.iter().map(entry).collect();
    let mut files = MemoryFiles::new();
    files.insert(
        "test.kicad_pro",
        format!(r#"{{"schematic": {{"top_level_sheets": [{}]}}}}"#, entries.join(", ")),
    );
    for name in names {
        let below = sheet_box(2, &format!("in {name}"), "child.kicad_sch", "2");
        files.insert(format!("{name}.kicad_sch"), schematic(1, "\"A4\"", &below));
    }
    files.insert("child.kicad_sch", child(20));
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    View::new(&project, &DesignOptions::default()).unwrap()
}

/// Top-level sheets that have the same UUID are told apart, also when others come and go.
#[test]
fn top_level_sheets_with_the_same_uuid() {
    /// The IDs, names, and parents, in the order of the IDs.
    fn sheets(project: &LiveProject) -> Vec<(&str, &str, Option<&str>)> {
        let infos = project.drawings().iter().map(|sheet| sheet.info());
        let mut sheets: Vec<_> =
            infos.map(|i| (i.id.as_str(), i.name.as_str(), place(i).1)).collect();
        sheets.sort_unstable();
        sheets
    }

    let (a, b) = ("a.kicad_sch", "b.kicad_sch");
    let [in_a, in_b] = [a, b].map(|file| format!("{file}/{}", uuid(2)));
    let first = LiveProject::new(Uuid([1; 16]), same_uuids(&["a", "b"]));
    let expected =
        [(a, "a", None), (&in_a, "in a", Some(a)), (b, "b", None), (&in_b, "in b", Some(b))];
    assert_eq!(sheets(&first), expected);

    // Only the order changes.
    let second = first.updated(same_uuids(&["b", "a"])).unwrap();
    assert_eq!((sheets(&second), second.info_revision()), (expected.to_vec(), 2));
    assert!(second.drawings().iter().all(|sheet| sheet.revision() == 1));

    // The one that is left is the same as before.
    let third = second.updated(same_uuids(&["b"])).unwrap();
    assert_eq!(sheets(&third), expected[2..]);
    let changes = third.changes_since(&in_b, first.position());
    assert_eq!(changes, Some(DrawingChanges::None));

    // The same file twice.
    let twice = LiveProject::new(Uuid([1; 16]), same_uuids(&["a", "a"]));
    let ids: Vec<_> = sheets(&twice).iter().map(|(id, ..)| id.to_string()).collect();
    let second_a = format!("{a}#2");
    let in_second_a = format!("{second_a}/{}", uuid(2));
    assert_eq!(ids, [a.to_owned(), second_a, in_second_a, in_a]);
}

/// What a lenient reader leaves out is a problem that viewers are told about.
#[test]
fn unreadable_items() {
    let view = |bad: &str| {
        let source = schematic(1, "\"A4\"", bad)
            .replace("(lib_symbols)", "(lib_symbols\n(symbol \"Bad\" (nothing)))");
        let files = [("test.kicad_pro", "{}"), ("test.kicad_sch", source.as_str())];
        let files: MemoryFiles = files.into_iter().collect();
        let options = LoadOptions::default().lenient(true);
        let project = Project::load(&files, "test.kicad_pro", &options).unwrap();
        View::new(&project, &DesignOptions::default()).unwrap()
    };

    let first = LiveProject::new(Uuid([1; 16]), view("\n(what 1)"));
    let [symbol, item] = first.problems() else { panic!("{:?}", first.problems()) };
    assert!(symbol.starts_with("test.kicad_sch:3:"), "{symbol}");
    assert!(symbol.contains("the library symbol Bad could not be read"), "{symbol}");
    assert!(item.starts_with("test.kicad_sch:4:"), "{item}");

    // The scene does not change, but this does.
    let second = first.updated(view("\n(what 1)\n(what 2)")).unwrap();
    assert_eq!((second.info_revision(), second.problems().len()), (2, 3));
    let many = second.updated(view(&"(what 1)\n".repeat(200))).unwrap();
    assert_eq!(many.problems().len(), 101);
    assert_eq!(many.problems()[100], "and 101 more");
}

/// A board with a track that ends at `end`, and with these items.
fn board(end: u32, items: &str) -> Board {
    let track = |number, y, end| {
        format!(
            r#"(segment (start 10 {y}) (end {end} {y}) (width 0.2) (layer "F.Cu") (uuid "{}"))"#,
            uuid(number)
        )
    };
    let tracks = [track(20, 10, end), track(21, 20, 20), track(22, 30, 20)].concat();
    let source = format!(
        r#"(kicad_pcb (version 20261031) (generator "pcbnew") (paper "A3")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user)) {tracks} {items})"#
    );
    Board::parse_lenient(&source).unwrap()
}

fn board_view(path: &str, board: &Board) -> BoardView {
    let text_variables = BTreeMap::from([("SIDE".to_owned(), "one".to_owned())]);
    let info = BoardInfo { path, project_name: "test", text_variables: &text_variables };
    BoardView::new(board, &info, u64::MAX).unwrap()
}

/// The board comes after the sheets, and only what changed gets a new revision.
#[test]
fn boards() {
    let with_board = |end| {
        let board = board_view("test.kicad_pcb", &board(end, ""));
        view(&root(), &child(20)).with_board(board)
    };
    let first = LiveProject::new(Uuid([1; 16]), with_board(20));
    let expected = DrawingInfo {
        id: "test.kicad_pcb".to_owned(),
        name: "test".to_owned(),
        file: "test.kicad_pcb".to_owned(),
        size_mm: Some([420.0, 297.0]),
        kind: DrawingKind::Board,
    };
    assert_eq!((first.drawings().len(), first.drawings()[4].info()), (5, &expected));
    let mut shown = Scene::decode(first.drawings()[4].scene()).unwrap();
    assert_eq!((shown.items.len(), shown.units_per_mm), (3, PcbCoord::IU_PER_MM as u32));
    assert!(first.updated(with_board(20)).is_none());

    let second = first.updated(with_board(30)).unwrap();
    assert_eq!(second.info_revision(), 1);
    let revisions: Vec<_> = second.drawings().iter().map(|drawing| drawing.revision()).collect();
    assert_eq!(revisions, [1, 1, 1, 1, 2]);
    let changes = second.changes_since("test.kicad_pcb", first.position());
    let Some(DrawingChanges::Steps([step])) = changes else { panic!("{changes:?}") };
    SceneChange::decode(&step.change).unwrap().apply(&mut shown).unwrap();
    assert_eq!(shown.encode(), second.drawings()[4].scene()[..]);

    let third = second.updated(view(&root(), &child(20))).unwrap();
    assert_eq!(
        (third.info_revision(), third.changes_since("test.kicad_pcb", second.position())),
        (3, None)
    );
}

/// Text on a board can show what is known of the project.
#[test]
fn text_of_boards() {
    let widths = |text: &str| {
        let text = format!(
            r#"(gr_text "{text}" (at 50 50) (layer "F.SilkS") (uuid "{}")
                (effects (font (size 1 1) (thickness 0.1))))"#,
            uuid(30)
        );
        let view = View::new(
            &Project::load(&MemoryFiles::new(), "test.kicad_pro", &LoadOptions::default()).unwrap(),
            &DesignOptions::default(),
        );
        let view = view.unwrap().with_board(board_view("a/test.kicad_pcb", &board(20, &text)));
        let project = LiveProject::new(Uuid([1; 16]), view);
        let scene = Scene::decode(project.drawing("a/test.kicad_pcb").unwrap().scene()).unwrap();
        let item = scene.items.iter().find(|item| item.id.0 == uuid(30).parse::<Uuid>().unwrap().0);
        item.unwrap().shapes.iter().map(|shape| shape.geometry.clone()).collect::<Vec<Geometry>>()
    };
    assert_eq!(widths("${SIDE} ${PROJECTNAME} ${FILENAME}"), widths("one test test.kicad_pcb"));
}

/// Boards that cannot be read are empty drawings, and what cannot be read in others is told.
#[test]
fn problems_of_boards() {
    let empty = BoardView::unreadable("test.kicad_pcb", "test.kicad_pcb: no");
    let first = LiveProject::new(Uuid([1; 16]), view(&root(), &child(20)).with_board(empty));
    let drawing = first.drawing("test.kicad_pcb").unwrap();
    assert_eq!((drawing.info().size_mm, &drawing.info().kind), (None, &DrawingKind::Board));
    assert_eq!(Scene::decode(drawing.scene()).unwrap().items, []);
    assert_eq!((first.problems().len(), first.problems()[1].as_str()), (2, "test.kicad_pcb: no"));

    let bad = "(gr_line (start 1))\n".repeat(102);
    let bad = board_view("test.kicad_pcb", &board(20, &bad));
    let second = first.updated(view(&root(), &child(20)).with_board(bad)).unwrap();
    // One is that of the schematic.
    assert_eq!(second.problems().len(), 102);
    let problem = &second.problems()[1];
    assert!(problem.starts_with("test.kicad_pcb:2:"), "{problem}");
    assert_eq!(second.problems()[101], "and 2 more in test.kicad_pcb");
}

/// A schematic can have the name that the board has.
#[test]
fn boards_named_like_schematics() {
    let view = view(&root(), &child(20)).with_board(board_view("test.kicad_sch", &board(20, "")));
    let project = LiveProject::new(Uuid([1; 16]), view);
    let is_board = |id| project.drawing(id).unwrap().info().kind == DrawingKind::Board;
    assert!(!is_board("test.kicad_sch") && is_board("test.kicad_sch#2"));
}
