//! Tests of placing symbols and labels, and of finding symbols in libraries.

mod common;

use {
    crate::common::*,
    axum::Router,
    cva_kicad_schematic::{Item, Schematic},
    cva_protocol::{
        ClientMessage, Command, Edit, LabelKind, Mirror, NewItem, ProjectInfo, ServerMessage,
        SymbolInfo, Turn,
    },
    cva_scene::Scene,
    cva_server::{Limits, RecoveryStore, ServerOptions, router},
    cva_storage::{MemoryStorage, Storage as _},
    std::{
        fs,
        path::{Path, PathBuf},
        sync::Arc,
        time::Duration,
    },
    tokio::time::{sleep, timeout},
    tokio_tungstenite::tungstenite::Message,
};

const TABLE: &str = "demo/sym-lib-table";
const OWN: &str = "demo/parts/own.kicad_sym";

/// A library of symbols with two pins, 5 mm to the left and right.
fn library(symbols: &[(&str, &str)]) -> String {
    let symbol = |(name, description): &(&str, &str)| {
        format!(
            r#"(symbol "{name}" (property "Reference" "R" (at 0 2 0))
                (property "Value" "{name}" (at 0 -2 0))
                (property "Description" "{description}" (at 0 0 0) (hide yes))
                (symbol "{name}_1_1"
                    (pin passive line (at -5 0 0) (length 1) (name "") (number "1"))
                    (pin passive line (at 5 0 180) (length 1) (name "") (number "2"))))"#
        )
    };
    let symbols: String = symbols.iter().map(symbol).collect();
    format!(r#"(kicad_symbol_lib (version 20251024) (generator "test") {symbols})"#)
}

fn row(name: &str, uri: &str) -> String {
    format!(r#"(lib (name "{name}") (type "KiCad") (uri "{uri}") (options "") (descr ""))"#)
}

fn table(rows: &[String]) -> String {
    format!("(sym_lib_table (version 7) {})", rows.concat())
}

/// A server whose own libraries are `Device` and `Other`, and the directory of these.
fn start(name: &str, storage: Arc<MemoryStorage>, limits: Limits) -> (Router, PathBuf) {
    start_with(name, storage, ServerOptions { limits, ..options() })
}

/// The same with other options.
fn start_with(
    name: &str,
    storage: Arc<MemoryStorage>,
    options: ServerOptions,
) -> (Router, PathBuf) {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("symbols-{name}"));
    let _ = fs::remove_dir_all(&directory);
    let shared = directory.join("shared");
    fs::create_dir_all(&shared).unwrap();
    let device = library(&[("R", "Resistor"), ("C", "Capacitor")]);
    fs::write(shared.join("Device.kicad_sym"), device).unwrap();
    fs::write(shared.join("Other.kicad_sym"), library(&[("X", "Crystal")])).unwrap();
    fs::write(shared.join("Broken.kicad_sym"), "(").unwrap();
    fs::write(shared.join("README"), "nothing").unwrap();
    let editing = Some(RecoveryStore::open(directory.join("edits"), "test").unwrap());
    let options = ServerOptions { editing, symbols: Some(shared.clone()), ..options };
    (router(storage, options), shared)
}

/// What somebody types, as part of a URL.
fn escaped(text: &str) -> String {
    text.bytes().map(|byte| format!("%{byte:02x}")).collect()
}

async fn search(server: &Router, text: &str) -> Vec<String> {
    let path = format!("/api/symbols?project={PROJECT}&search={}", escaped(text));
    let found: Vec<SymbolInfo> = get(server, &path).await;
    found.into_iter().map(|symbol| format!("{}:{}", symbol.library, symbol.name)).collect()
}

fn id(number: usize) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

fn symbol(number: usize, library: &str, name: &str, position: [i32; 2]) -> NewItem {
    let (library, name) = (library.to_owned(), name.to_owned());
    NewItem::Symbol { id: id(number), library, name, unit: 1, position, rotation: 0, mirror: None }
}

fn add(items: Vec<NewItem>) -> Command {
    Command::Edit { drawing: ROOT.to_owned(), edit: Edit::Add { items } }
}

async fn send_command(socket: &mut Socket, number: usize, command: Command) {
    let message = ClientMessage::Command { id: id(number), author: id(1), command };
    send(socket, &message).await;
}

/// Waits for the answer to a command, and gives why it was rejected, if it was.
async fn answer(socket: &mut Socket, number: usize) -> Result<(), String> {
    loop {
        let Message::Text(text) = receive(socket).await else { continue };
        match serde_json::from_str(&text).unwrap() {
            ServerMessage::Done { id: done, .. } => {
                assert_eq!(done, id(number));
                return Ok(());
            }
            ServerMessage::Rejected { id: rejected, error } => {
                assert_eq!(rejected, id(number));
                return Err(error);
            }
            _ => {}
        }
    }
}

async fn run(socket: &mut Socket, number: usize, command: Command) -> Result<(), String> {
    send_command(socket, number, command).await;
    answer(socket, number).await
}

async fn saved(storage: &MemoryStorage) -> Schematic {
    let file = storage.read(ROOT, usize::MAX).await.unwrap().unwrap();
    Schematic::parse(&String::from_utf8(file.contents).unwrap()).unwrap()
}

/// The references of the symbols, and the names of their definitions.
fn symbols(schematic: &Schematic) -> Vec<(String, String)> {
    let symbols = schematic.items.iter().filter_map(|item| match item {
        Item::Symbol(symbol) => Some(symbol),
        _ => None,
    });
    symbols.map(|s| (s.properties[0].value.clone(), s.lib_id.clone())).collect()
}

#[tokio::test]
async fn finding_symbols() {
    let storage = storage();
    // With files that are shared, a library can be anywhere in the storage.
    let sharing = ServerOptions { share_files: true, ..options() };
    let (server, shared) = start_with("finding", storage.clone(), sharing);
    assert_eq!(search(&server, "").await, ["Device:R", "Device:C", "Other:X"]);
    assert_eq!(search(&server, "resistor").await, ["Device:R"]);
    let path = format!("/api/symbols?project={PROJECT}&search=crystal");
    let found: Vec<SymbolInfo> = get(&server, &path).await;
    let expected = SymbolInfo {
        library: "Other".to_owned(),
        name: "X".to_owned(),
        description: "Crystal".to_owned(),
        units: 1,
    };
    assert_eq!(found, [expected]);

    // The project gets its own, one of which hides one of the server's.
    let rows = [
        row("Own", "${KIPRJMOD}/parts/own.kicad_sym"),
        row("Device", "${KIPRJMOD}/../device.kicad_sym"),
        row("Own", "${KIPRJMOD}/other.kicad_sym"),
        row("Gone", "${KIPRJMOD}/gone.kicad_sym"),
        row("Outside", "${KIPRJMOD}/../../outside.kicad_sym"),
        row("Elsewhere", "/etc/passwd"),
        row("Unknown", "${KICAD9_SYMBOL_DIR}/Device.kicad_sym"),
    ];
    storage.insert(TABLE, table(&rows));
    storage.insert(OWN, library(&[("Mine", "A resistor")]));
    storage.insert("device.kicad_sym", library(&[("R2", "")]));
    assert_eq!(search(&server, "").await, ["Own:Mine", "Device:R2", "Other:X"]);
    assert_eq!(search(&server, "resistor").await, ["Own:Mine"]);

    // Files change.
    storage.insert(OWN, library(&[("Mine", "A resistor"), ("New", "")]));
    fs::write(shared.join("Zero.kicad_sym"), library(&[("Z", "")])).unwrap();
    fs::remove_file(shared.join("Other.kicad_sym")).unwrap();
    assert_eq!(search(&server, "").await, ["Own:Mine", "Own:New", "Device:R2", "Zero:Z"]);
    storage.insert(TABLE, "(");
    assert_eq!(search(&server, "").await, ["Device:R", "Device:C", "Zero:Z"]);
}

/// Unless files are shared, a project only has the libraries in its own directory, and says so.
#[tokio::test]
async fn libraries_of_others() {
    let storage = storage();
    let hidden = library(&[("Hidden", "Secret")]);
    storage.insert("secret/parts.kicad_sym", hidden.clone());
    storage.insert("demo2/parts.kicad_sym", hidden);
    storage.insert(OWN, library(&[("Mine", "A resistor")]));
    let rows = [
        row("Parts", "${KIPRJMOD}/../secret/parts.kicad_sym"),
        row("Similar", "${KIPRJMOD}/../demo2/parts.kicad_sym"),
        row("Device", "${KIPRJMOD}/parts/../../secret/parts.kicad_sym"),
        row("None", "${KIPRJMOD}/../secret/none.kicad_sym"),
        row("Parts", "${KIPRJMOD}/../secret/none.kicad_sym"),
        // The one that can be used counts.
        row("Own", "${KIPRJMOD}/../secret/parts.kicad_sym"),
        row("Own", "${KIPRJMOD}/../demo/parts/own.kicad_sym"),
    ];
    storage.insert(TABLE, table(&rows));
    let (server, _) = start("others", storage.clone(), Limits::default());
    // The server's own are not hidden by one that cannot be used.
    assert_eq!(search(&server, "").await, ["Own:Mine", "Device:R", "Device:C", "Other:X"]);

    let info =
        async || -> ProjectInfo { get(&server, &format!("/api/project?project={PROJECT}")).await };
    let problems = info().await.problems;
    let [problem] = &problems[..] else { panic!("{problems:?}") };
    assert!(problem.contains("outside of the project's directory"), "{problem}");
    assert!(problem.ends_with(": Parts, Similar, Device, None"), "{problem}");

    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    // It is the same whether there is such a library or not.
    let mut errors = Vec::new();
    for (number, library) in [(10, "Parts"), (11, "None")] {
        let command = add(vec![symbol(100, library, "Hidden", [0, 0])]);
        let error = run(&mut socket, number, command).await.unwrap_err();
        assert!(error.contains("outside of the project's directory"), "{error}");
        errors.push(error.replace(library, ""));
    }
    assert_eq!(errors[0], errors[1]);

    // Once the table is repaired, nothing is said any longer, and what was done can be undone.
    let command = add(vec![symbol(100, "Own", "Mine", [0, 0])]);
    assert_eq!(run(&mut socket, 12, command).await, Ok(()));
    storage.insert(TABLE, table(&rows[6..]));
    let repaired = async {
        while !info().await.problems.is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LONG, repaired).await.unwrap();
    assert_eq!(run(&mut socket, 13, Command::Undo).await, Ok(()));
}

/// Tables can come from strangers, so what is said about them stays short.
#[tokio::test]
async fn many_libraries_of_others() {
    let storage = storage();
    let rows: Vec<_> = (0..100)
        .map(|n| row(&format!("{n}{}", "é".repeat(1_000)), "${KIPRJMOD}/../x.kicad_sym"))
        .collect();
    storage.insert(TABLE, table(&rows));
    let (server, _) = start("many-others", storage, Limits::default());
    let info: ProjectInfo = get(&server, &format!("/api/project?project={PROJECT}")).await;
    let [problem] = &info.problems[..] else { panic!("{:?}", info.problems) };
    assert!(problem.len() < 1_000 && problem.ends_with("more"), "{problem}");
}

/// Links in the server's directory of libraries are as if they were not there.
#[cfg(unix)]
#[tokio::test]
async fn linked_libraries() {
    let (server, shared) = start("linked", storage(), Limits::default());
    let outside = shared.with_file_name("outside.kicad_sym");
    fs::write(&outside, library(&[("Linked", "")])).unwrap();
    std::os::unix::fs::symlink(&outside, shared.join("Linked.kicad_sym")).unwrap();
    assert_eq!(search(&server, "").await, ["Device:R", "Device:C", "Other:X"]);
    let mut socket = connect(&listen(server).await, None).await.unwrap();
    let command = add(vec![symbol(100, "Linked", "Linked", [0, 0])]);
    let error = run(&mut socket, 10, command).await.unwrap_err();
    assert!(error.contains("there is no library Linked"), "{error}");
}

#[tokio::test]
async fn placing_symbols() {
    let storage = storage();
    let (server, _) = start("placing", storage.clone(), Limits::default());
    let address = listen(server).await;
    let mut socket = connect(&address, None).await.unwrap();
    let far = 200 * 10_000;
    // The second is for what the first adds, so they have to stay in order.
    send_command(&mut socket, 10, add(vec![symbol(100, "Device", "R", [0, far])])).await;
    let turn = Edit::Turn { items: vec![id(100)], turn: Turn::Left };
    let turn = Command::Edit { drawing: ROOT.to_owned(), edit: turn };
    send_command(&mut socket, 11, turn).await;
    assert_eq!(answer(&mut socket, 10).await, Ok(()));
    assert_eq!(answer(&mut socket, 11).await, Ok(()));

    let label = NewItem::Label {
        id: id(101),
        kind: LabelKind::Global,
        text: "VBUS".to_owned(),
        position: [far, far],
        rotation: 90,
    };
    let mirrored = NewItem::Symbol {
        id: id(102),
        library: "Device".to_owned(),
        name: "C".to_owned(),
        unit: 1,
        position: [far, far],
        rotation: 90,
        mirror: Some(Mirror::X),
    };
    assert_eq!(run(&mut socket, 12, add(vec![label, mirrored])).await, Ok(()));
    let annotate = |drawing: Option<&str>| Command::Annotate {
        drawing: drawing.map(str::to_owned),
        reset: false,
    };
    assert_eq!(run(&mut socket, 13, annotate(Some(ROOT))).await, Ok(()));
    assert_eq!(run(&mut socket, 14, annotate(None)).await, Ok(()));

    for (number, item, reason) in [
        (20, symbol(200, "None", "R", [0, 0]), "there is no library None"),
        (21, symbol(200, "Device", "X", [0, 0]), "there is no symbol X in the library Device"),
        (22, symbol(100, "Device", "R", [0, 0]), "something else has or had the ID"),
    ] {
        let error = run(&mut socket, number, add(vec![item])).await.unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    let error = run(&mut socket, 23, add(vec![symbol(200, "Broken", "R", [0, 0])])).await;
    assert!(error.unwrap_err().starts_with("the library Broken cannot be read"));
    let many = (0..17).map(|n| symbol(200 + n, "Device", &n.to_string(), [0, 0])).collect();
    assert!(run(&mut socket, 24, add(many)).await.unwrap_err().contains("more than 16"));
    let error = run(&mut socket, 25, annotate(Some("none"))).await.unwrap_err();
    assert_eq!(error, "the sheet is no longer there");

    let save = Command::Save { overwrite: Vec::new() };
    assert_eq!(run(&mut socket, 30, save).await, Ok(()));
    let schematic = saved(&storage).await;
    let found = symbols(&schematic);
    let expected = [("R1", "Device:R"), ("R2", "Device:C")];
    assert_eq!(found, expected.map(|(reference, name)| (reference.to_owned(), name.to_owned())));
    let names: Vec<_> = schematic.lib_symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(names, ["Device:C", "Device:R"]);
    let labels = schematic.items.iter().filter(|item| matches!(item, Item::Label(_)));
    assert_eq!(labels.count(), 1);
}

#[tokio::test]
async fn previews() {
    let (server, _) = start("previews", storage(), Limits::default());
    let preview = async |item: &str| {
        let path = format!("/api/preview?project={PROJECT}&item={}", escaped(item));
        let response = request(&server, &path, "localhost").await;
        (response.status().as_u16(), body(response).await)
    };
    let resistor = serde_json::to_string(&symbol(1, "Device", "R", [0, 0])).unwrap();
    let (status, scene) = preview(&resistor).await;
    assert_eq!(status, 200);
    // The same as on a sheet: the symbol with its pins and fields, around where it is.
    let scene = Scene::decode(&scene).unwrap();
    assert_eq!(scene.units_per_mm, 10_000);
    let bounds = scene.bounds().unwrap();
    assert!(bounds.left <= -50_000 && bounds.right >= 50_000, "{bounds:?}");
    assert!(bounds.left > -100_000 && bounds.right < 100_000, "{bounds:?}");
    let label = r#"{"type": "label", "id": "00000000-0000-4000-8000-000000000001",
        "kind": "local", "text": "A", "position": [0, 0], "rotation": 0}"#;
    assert_eq!(preview(label).await.0, 200);

    for (item, status) in [
        ("x".to_owned(), 400),
        (resistor.replace("Device", "None"), 404),
        (resistor.replace(r#""R""#, r#""X""#), 404),
        (resistor.replace(r#""unit":1"#, r#""unit":2"#), 422),
        (label.replace(r#""A""#, r#""""#), 422),
    ] {
        let (found, message) = preview(&item).await;
        assert_eq!(found, status, "{item}: {}", String::from_utf8_lossy(&message));
    }
}

#[tokio::test]
async fn libraries_that_are_too_large() {
    let storage = storage();
    let own = library(&[("Mine", "A resistor")]);
    storage.insert(
        TABLE,
        table(&["a", "b", "c"].map(|n| row(n, &format!("${{KIPRJMOD}}/{n}.kicad_sym")))),
    );
    for name in ["a", "b", "c"] {
        storage.insert(format!("demo/{name}.kicad_sym"), own.clone());
    }
    // Room for two, and for each of the server's own.
    let limits = Limits { symbol_bytes: own.len() * 5 / 2, ..Limits::default() };
    let (server, _) = start("large", storage.clone(), limits);
    assert_eq!(search(&server, "mine").await, ["a:Mine", "b:Mine"]);
    assert_eq!(search(&server, "crystal").await, ["Other:X"]);
    storage.insert("demo/a.kicad_sym", library(&[]));
    assert_eq!(search(&server, "mine").await, ["b:Mine", "c:Mine"]);
}

#[tokio::test]
async fn only_for_those_who_can_edit() {
    let server = router(storage(), options());
    for path in ["symbols", "preview"] {
        let item = escaped(&serde_json::to_string(&symbol(1, "Device", "R", [0, 0])).unwrap());
        let path = format!("/api/{path}?project={PROJECT}&search=r&item={item}");
        assert_eq!(request(&server, &path, "localhost").await.status(), 404);
    }
    let address = listen(server).await;
    let mut socket = connect(&address, None).await.unwrap();
    let outcome = run(&mut socket, 10, add(vec![symbol(100, "Device", "R", [0, 0])])).await;
    assert_eq!(outcome, Err("nothing can be edited here".to_owned()));
}
