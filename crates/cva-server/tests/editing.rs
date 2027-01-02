//! Tests of editing projects with several viewers at once.

mod common;

use {
    crate::common::*,
    axum::Router,
    cva_kicad_common::{Budget, Uuid},
    cva_kicad_project::{FileError, FileErrorKind, LoadOptions, MemoryFiles, Project},
    cva_kicad_schematic::{Item, Schematic},
    cva_protocol::{
        ClientMessage, Command, Edit, ItemInfo, NewItem, Permission, Position, ProjectInfo,
        SceneUpdate, ServerMessage, SessionInfo,
    },
    cva_scene::{Scene, SceneChange},
    cva_server::{RecoveryStore, ServerOptions, router},
    cva_storage::{BoxFuture, MemoryStorage, Storage, StoredFile, Version, Written},
    std::{
        collections::VecDeque,
        fs,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    },
    tokio::{runtime::Runtime, time::sleep},
    tokio_tungstenite::tungstenite::Message,
};

const CHILD: &str = "demo/child.kicad_sch";

// The names that viewers have for the files, which are their paths from the project's directory.
const PROJECT_NAME: &str = "demo.kicad_pro";
const ROOT_NAME: &str = "demo.kicad_sch";
const CHILD_NAME: &str = "child.kicad_sch";

/// 1 mm in the units of sheets.
const MM: i32 = 10_000;

/// An empty directory for what is not saved.
fn directory(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("editing-{name}"));
    let _ = fs::remove_dir_all(&directory);
    directory
}

fn editable(directory: &Path) -> ServerOptions {
    let editing = Some(RecoveryStore::open(directory, "test").unwrap());
    ServerOptions { editing, ..options() }
}

/// A project with a sheet in another.
fn two_sheets() -> Arc<MemoryStorage> {
    let storage = storage();
    let root = schematic(&[10; WIRES]);
    let sheet = r#"(sheet (at 100 100) (size 20 20) (uuid "00000000-0000-0000-0000-000000000009")
        (property "Sheetname" "Child" (at 0 0 0))
        (property "Sheetfile" "child.kicad_sch" (at 0 0 0))) (sheet_instances"#;
    storage.insert(ROOT, root.replace("(sheet_instances", sheet));
    storage.insert(CHILD, schematic(&[10, 20]));
    storage
}

fn child_drawing() -> String {
    format!("{ROOT}/00000000-0000-0000-0000-000000000009")
}

/// The ID of a wire of [`schematic`].
fn wire(index: usize) -> String {
    format!("00000000-0000-0000-0000-0000000001{index:02}")
}

fn random_id(random: &mut u64) -> String {
    let mut next = || {
        *random =
            random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963);
        u128::from(*random >> 32)
    };
    let number = next() << 96 | next() << 64 | next() << 32 | next();
    let mut id = Uuid(number.to_be_bytes());
    id.0[6] = id.0[6] & 0x0f | 0x40;
    id.0[8] = id.0[8] & 0x3f | 0x80;
    id.to_string()
}

fn edit(drawing: &str, edit: Edit) -> Command {
    Command::Edit { drawing: drawing.to_owned(), edit }
}

/// Moves a wire down.
fn shift(drawing: &str, index: usize, mm: i32) -> Command {
    let items = vec![wire(index)];
    edit(drawing, Edit::Move { items, by: [0, mm * MM], keep_connected: false })
}

fn add_lines(client: &mut Client, count: i32) -> Command {
    let line = |index| {
        let (start, end) = ([index * MM, 0], [index * MM, 5 * MM]);
        NewItem::Line { id: random_id(&mut client.random), start, end }
    };
    edit(ROOT, Edit::Add { items: (0..count).map(line).collect() })
}

fn save() -> Command {
    Command::Save { overwrite: Vec::new() }
}

/// Somebody who edits the project and sees one of its sheets.
struct Client {
    server: Router,
    address: String,
    socket: Socket,
    author: String,
    drawing: String,
    scene: Scene,
    position: Position,
    random: u64,

    /// The commands without an answer, the oldest first.
    unanswered: VecDeque<(String, Command)>,
}

impl Client {
    async fn new(server: &Router, address: &str, drawing: &str, seed: u64) -> Self {
        let mut random = seed;
        let (scene, position) = get_scene_of(server, drawing).await;
        let mut client = Self {
            server: server.clone(),
            address: address.to_owned(),
            socket: connect(address, None).await.unwrap(),
            author: random_id(&mut random),
            drawing: drawing.to_owned(),
            scene,
            position,
            random,
            unanswered: VecDeque::new(),
        };
        watch_drawing(&mut client.socket, drawing, &client.position).await;
        client
    }

    async fn send(&mut self, command: Command) -> String {
        let id = random_id(&mut self.random);
        self.unanswered.push_back((id.clone(), command.clone()));
        self.send_as(&id, command).await;
        id
    }

    async fn send_as(&mut self, id: &str, command: Command) {
        let (id, author) = (id.to_owned(), self.author.clone());
        send(&mut self.socket, &ClientMessage::Command { id, author, command }).await;
    }

    /// Loses the connection, and sends again what was not answered.
    async fn reconnect(&mut self) {
        self.socket = connect(&self.address, None).await.unwrap();
        watch_drawing(&mut self.socket, &self.drawing, &self.position).await;
        for (id, command) in self.unanswered.clone() {
            self.send_as(&id, command).await;
        }
    }

    /// Takes the next message. Gives what came of a command if it is about that.
    async fn step(&mut self) -> Option<Result<u64, String>> {
        let text = match receive(&mut self.socket).await {
            Message::Text(text) => text,
            Message::Binary(message) => {
                let update = SceneUpdate::decode(&message).unwrap();
                assert_eq!(update.header.drawing, self.drawing);
                SceneChange::decode(update.change).unwrap().apply(&mut self.scene).unwrap();
                self.position.revision = update.header.revision;
                return None;
            }
            other => panic!("{other:?}"),
        };
        let (id, result) = match serde_json::from_str(&text).unwrap() {
            ServerMessage::Project(_) => return None,
            ServerMessage::Reload { drawing } => {
                assert_eq!(drawing, self.drawing);
                (self.scene, self.position) = get_scene_of(&self.server, &drawing).await;
                watch_drawing(&mut self.socket, &drawing, &self.position).await;
                return None;
            }
            ServerMessage::Gone { drawing } => panic!("{drawing} is gone"),
            ServerMessage::Done { id, revision } => (id, Ok(revision)),
            ServerMessage::Rejected { id, error } => (id, Err(error)),
            // Nobody signs in here.
            other => panic!("{other:?}"),
        };
        let place = self.unanswered.iter().position(|(sent, _)| *sent == id);
        self.unanswered.remove(place.expect("an answer to something"));
        Some(result)
    }

    /// Waits for the answers to all commands, and gives the last.
    async fn answers(&mut self) -> Result<u64, String> {
        let mut last = Ok(0);
        while !self.unanswered.is_empty() {
            if let Some(result) = self.step().await {
                last = result;
            }
        }
        last
    }

    async fn run(&mut self, command: Command) -> Result<u64, String> {
        self.send(command).await;
        let result = self.answers().await;
        if let Ok(revision) = result {
            // What it changed was there before the answer. Others may have changed more since.
            let (scene, position) = get_scene_of(&self.server, &self.drawing).await;
            assert!(self.scene == scene || position.revision > revision);
        }
        result
    }

    async fn info(&self) -> ProjectInfo {
        get(&self.server, &project_url(&self.server).await).await
    }

    /// Waits until something about the project is so.
    async fn wait(&self, is_so: impl Fn(&ProjectInfo) -> bool) -> ProjectInfo {
        let waiting = async {
            loop {
                let info = self.info().await;
                if is_so(&info) {
                    return info;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(LONG, waiting).await.expect("this in time")
    }
}

async fn read_text(storage: &dyn Storage, path: &str) -> String {
    let file = storage.read(path, usize::MAX).await.unwrap().unwrap();
    String::from_utf8(file.contents).unwrap()
}

async fn read(storage: &dyn Storage, path: &str) -> Schematic {
    Schematic::parse(&read_text(storage, path).await).unwrap()
}

/// Where a wire is, in millimeters from the top.
fn height(schematic: &Schematic, index: usize) -> Option<i32> {
    let id: Uuid = wire(index).parse().unwrap();
    schematic.items.iter().find_map(|item| match item {
        Item::Line(line) if line.uuid == id => Some(line.start.y.iu() / MM),
        _ => None,
    })
}

async fn stored_height(storage: &dyn Storage, path: &str, index: usize) -> Option<i32> {
    height(&read(storage, path).await, index)
}

#[tokio::test]
async fn edit_undo_and_save() {
    let storage = storage();
    let server = router(storage.clone(), editable(&directory("save")));
    let session: SessionInfo = get(&server, "/api/session").await;
    assert_eq!(session.permissions, [Permission::View, Permission::Edit, Permission::Save]);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let mut other = Client::new(&server, &address, ROOT, 2).await;

    let revision = client.run(shift(ROOT, 3, 100)).await.unwrap();
    let info = client.info().await;
    assert_eq!(
        (info.position.revision, info.unsaved.as_slice()),
        (revision, &[ROOT_NAME.into()][..])
    );
    assert!(info.conflicts.is_empty() && info.problems.is_empty() && info.error.is_none());
    assert_eq!(stored_height(&*storage, ROOT, 3).await, Some(3));
    // The other one sees it as well, but cannot undo it.
    while other.scene != client.scene {
        other.step().await;
    }
    assert!(other.run(Command::Undo).await.unwrap_err().contains("nothing left"));

    client.run(save()).await.unwrap();
    assert_eq!(client.info().await.unsaved, [""; 0]);
    assert_eq!(stored_height(&*storage, ROOT, 3).await, Some(103));

    // Undo goes back to before it was saved, and redo to what was saved.
    client.run(Command::Undo).await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
    client.run(Command::Redo).await.unwrap();
    assert_eq!(client.info().await.unsaved, [""; 0]);
    let version = storage.version(ROOT).await.unwrap();
    client.run(save()).await.unwrap();
    assert_eq!(storage.version(ROOT).await.unwrap(), version);

    // The project is not loaded again because of that, or else there would be nothing to undo.
    sleep(Duration::from_millis(50)).await;
    client.run(Command::Undo).await.unwrap();
    client.run(save()).await.unwrap();
    assert_eq!(stored_height(&*storage, ROOT, 3).await, Some(3));
}

#[tokio::test]
async fn rejected_commands() {
    let server = router(storage(), editable(&directory("rejected")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    for (command, reason) in [
        (shift("none", 0, 1), "the sheet is no longer there"),
        (edit(ROOT, Edit::Delete { items: vec![client.author.clone()] }), "item is no longer"),
        (edit(ROOT, Edit::Delete { items: vec!["x".to_owned()] }), "not a UUID"),
        (Command::Redo, "nothing left"),
    ] {
        let error = client.run(command).await.unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    // More than can be waited for at once, some of which are rejected.
    let count = 100;
    for index in 0..count {
        client.send(shift(ROOT, index % WIRES, 1)).await;
        client.send(shift("none", 0, 1)).await;
    }
    assert!(client.answers().await.is_err());
    assert_eq!(client.scene, get_scene(&server).await.0);

    // Without a place for what is not saved, nothing can be edited.
    let server = router(storage(), options());
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    for command in [shift(ROOT, 0, 1), save(), Command::Discard] {
        let error = client.run(command).await.unwrap_err();
        assert!(error.contains("nothing can be edited here"), "{error}");
    }
}

async fn get_scene(server: &Router) -> (Scene, Position) {
    get_scene_of(server, ROOT).await
}

/// Several people edit two sheets at once, undo, save, and lose their connections. Each command is
/// carried out once, and in the end, all see the same.
#[tokio::test(flavor = "multi_thread")]
async fn many_clients() {
    let storage = two_sheets();
    let directory = directory("many");
    let server = router(storage.clone(), editable(&directory));
    let address = listen(server.clone()).await;
    let child = child_drawing();
    let people = (0..6_u64).map(|person| {
        let (server, address, child) = (server.clone(), address.clone(), child.clone());
        tokio::spawn(async move {
            let drawing = if person % 3 == 2 { child.as_str() } else { ROOT };
            let mut client = Client::new(&server, &address, drawing, person + 1).await;
            // Each has a wire of their own that nobody else moves, and one that all do.
            let own = random_id(&mut client.random);
            let x = 1_000 + person as i32 * 10;
            let (start, end) = ([x * MM, 0], [(x + 5) * MM, 0]);
            let items = vec![NewItem::Wire { id: own.clone(), start, end }];
            client.run(edit(drawing, Edit::Add { items })).await.unwrap();

            let mut moved = 0;
            // What can be undone: how far it moved the own wire.
            let mut undo = Vec::new();
            for step in 0..60 {
                let by = [0, MM];
                let own_move = Edit::Move { items: vec![own.clone()], by, keep_connected: true };
                match (step * 7 + person as i32) % 10 {
                    0 if !undo.is_empty() => {
                        client.send(Command::Undo).await;
                        moved -= undo.pop().unwrap();
                    }
                    1 => {
                        client.send(save()).await;
                    }
                    2 => {
                        client.send(shift(drawing, 0, 1)).await;
                        // Whether this can be undone depends on the others.
                        undo.clear();
                    }
                    3 => client.reconnect().await,
                    4 => {
                        // Not to be answered before the connection is lost.
                        client.send(edit(drawing, own_move)).await;
                        client.reconnect().await;
                        moved += 1;
                        undo.push(1);
                    }
                    _ => {
                        client.send(edit(drawing, own_move)).await;
                        moved += 1;
                        undo.push(1);
                    }
                }
                if step % 5 == 0 {
                    client.answers().await.ok();
                }
            }
            client.answers().await.ok();
            (client, own, moved)
        })
    });
    let people: Vec<_> = people.collect();
    let mut clients = Vec::new();
    for person in people {
        clients.push(person.await.unwrap());
    }

    clients[0].0.run(save()).await.unwrap();
    assert!(clients[0].0.info().await.unsaved.is_empty());
    for (client, own, moved) in &mut clients {
        let (scene, _) = get_scene_of(&server, &client.drawing).await;
        while client.scene != scene {
            client.step().await;
        }
        let file = if client.drawing == ROOT { ROOT } else { CHILD };
        let id: Uuid = own.parse().unwrap();
        let line = read(&*storage, file).await.items.into_iter().find_map(|item| match item {
            Item::Line(line) if line.uuid == id => Some(line),
            _ => None,
        });
        assert_eq!(line.unwrap().start.y.iu(), *moved * MM);
    }
}

/// What is not saved is there again after a server stopped at once, and commands that are sent
/// again are not carried out twice.
#[test]
fn a_server_that_stops() {
    let (storage, directory) = (two_sheets(), directory("stops"));
    let run = |test: &dyn Fn(Router, String) -> Runtime| {
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(async { router(storage.clone(), editable(&directory)) });
        let address = runtime.block_on(listen(server.clone()));
        let own = test(server, address);
        // Nothing is told to finish what it does.
        runtime.shutdown_timeout(Duration::from_secs(5));
        drop(own);
    };
    let (first, second) = (random_id(&mut 77), random_id(&mut 78));
    let shifted = || shift(ROOT, 1, 100);
    run(&|server, address| {
        let own = Runtime::new().unwrap();
        own.block_on(async {
            let mut client = Client::new(&server, &address, ROOT, 1).await;
            client.unanswered.push_back((first.clone(), shifted()));
            client.send_as(&first, shifted()).await;
            client.answers().await.unwrap();
        });
        own
    });
    run(&|server, address| {
        let own = Runtime::new().unwrap();
        own.block_on(async {
            let mut client = Client::new(&server, &address, ROOT, 2).await;
            assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
            // The one from before, whose answer could have been lost, and another.
            for id in [&first, &second] {
                client.unanswered.push_back((id.clone(), shifted()));
                client.send_as(id, shifted()).await;
            }
            client.answers().await.unwrap();
            // Who could undo what is forgotten.
            client.run(Command::Undo).await.unwrap();
            assert!(client.run(Command::Undo).await.is_err());
            client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
            assert_eq!(client.info().await.unsaved, [CHILD_NAME, ROOT_NAME]);
        });
        own
    });
    run(&|server, address| {
        let own = Runtime::new().unwrap();
        own.block_on(async {
            assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(1));
            let mut client = Client::new(&server, &address, ROOT, 3).await;
            client.run(save()).await.unwrap();
            assert!(client.info().await.unsaved.is_empty());
            assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
            assert_eq!(stored_height(&*storage, CHILD, 1).await, Some(51));
            // Still, after all is saved.
            client.unanswered.push_back((first.clone(), shifted()));
            client.send_as(&first, shifted()).await;
            client.answers().await.unwrap();
        });
        own
    });
    run(&|server, address| {
        let own = Runtime::new().unwrap();
        own.block_on(async {
            let mut client = Client::new(&server, &address, ROOT, 4).await;
            assert!(client.info().await.unsaved.is_empty());
            client.unanswered.push_back((first.clone(), shifted()));
            client.send_as(&first, shifted()).await;
            client.answers().await.unwrap();
            assert!(client.info().await.unsaved.is_empty());
        });
        own
    });
}

/// A sheet of another project, which [`with_secret`] uses.
const SECRET: &str = "secret/secret.kicad_sch";

/// What a project in another directory calls it, if it can use it.
const SECRET_NAME: &str = "../secret/secret.kicad_sch";

/// The same as [`two_sheets`], but the sheet in the other is that of another project.
async fn with_secret() -> Arc<MemoryStorage> {
    let storage = two_sheets();
    let root = read_text(&*storage, ROOT).await;
    storage.insert(ROOT, root.replace("child.kicad_sch", "../secret/secret.kicad_sch"));
    storage.insert("secret/secret.kicad_pro", "{}");
    storage.insert(SECRET, schematic(&[10, 20]));
    storage
}

/// If files are not shared, a sheet that is outside of the project's directory is not read, even
/// if it was edited when they were. It is not written either, and neither are the others, since
/// files can belong together.
#[test]
fn sheets_of_others() {
    let directory = directory("sheets-of-others");
    let child = child_drawing();
    let runtime = Runtime::new().unwrap();
    let storage = runtime.block_on(with_secret());
    let start = async |share_files| {
        let options = ServerOptions { share_files, ..editable(&directory) };
        let server = router(storage.clone(), options);
        (server.clone(), listen(server).await)
    };
    runtime.block_on(async {
        let (server, address) = start(true).await;
        let mut client = Client::new(&server, &address, &child, 1).await;
        assert!(!client.scene.items.is_empty() && client.info().await.problems.is_empty());
        client.run(shift(&child, 1, 50)).await.unwrap();
        client.run(save()).await.unwrap();
        assert_eq!(stored_height(&*storage, SECRET, 1).await, Some(51));
        client.run(shift(&child, 1, 50)).await.unwrap();
        client.run(shift(ROOT, 1, 100)).await.unwrap();
    });
    // The next server uses the same changes, so this one has to be gone.
    runtime.shutdown_timeout(Duration::from_secs(5));

    Runtime::new().unwrap().block_on(async {
        let before = storage.version(SECRET).await.unwrap();
        let (server, address) = start(false).await;
        let mut client = Client::new(&server, &address, &child, 2).await;
        assert!(client.scene.items.is_empty());
        let info = client.info().await;
        assert_eq!(info.unsaved, [ROOT_NAME, SECRET_NAME]);
        assert!(info.conflicts.is_empty(), "{:?}", info.conflicts);
        let [problem] = &info.problems[..] else { panic!("{:?}", info.problems) };
        assert!(problem.contains(SECRET) && problem.contains("outside of the project's directory"));

        let overwrite = vec![SECRET_NAME.to_owned()];
        let error = client.run(Command::Save { overwrite }).await.unwrap_err();
        assert!(error.contains("nothing was saved") && error.contains(SECRET), "{error}");
        assert!(error.contains("outside of the project's directory"), "{error}");
        assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(1));
        assert_eq!(client.info().await.unsaved, [ROOT_NAME, SECRET_NAME]);
        assert_eq!(storage.version(SECRET).await.unwrap(), before);
        client.run(Command::Discard).await.unwrap();
        assert!(client.info().await.unsaved.is_empty());
    });
}

/// A project with changes can be closed while nobody looks at it.
#[tokio::test]
async fn closed_with_changes() {
    let mut options = editable(&directory("closed"));
    options.idle_time = Duration::from_millis(20);
    let server = router(storage(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let (scene, instance) = (client.scene.clone(), client.position.instance.clone());
    drop(client);
    sleep(Duration::from_millis(300)).await;
    let client = Client::new(&server, &address, ROOT, 1).await;
    assert_ne!(client.position.instance, instance);
    assert_eq!(
        (client.scene.clone(), client.info().await.unsaved),
        (scene, vec![ROOT_NAME.to_owned()])
    );
}

#[tokio::test]
async fn changes_by_others() {
    let storage = two_sheets();
    storage.insert(BOARD, r#"(kicad_pcb (version 20261031) (generator "a"))"#);
    let server = router(storage.clone(), editable(&directory("others")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();

    // Another board does not matter to the sheets, so everything can still be undone.
    let board = |paper: &str| {
        format!(r#"(kicad_pcb (version 20261031) (generator "a") (paper "{paper}"))"#)
    };
    storage.insert(BOARD, board("A2"));
    let has_size = |size: f64| {
        move |info: &ProjectInfo| info.drawings.last().unwrap().size.unwrap()[0] == size
    };
    client.wait(has_size(594.0)).await;
    client.run(Command::Undo).await.unwrap();
    assert!(client.info().await.unsaved.is_empty());
    client.run(Command::Redo).await.unwrap();

    // Changes to different files go together.
    let before = client.info().await.position.revision;
    storage.insert(CHILD, schematic(&[30, 40, 50]));
    let info = client.wait(|info| info.position.revision > before).await;
    assert_eq!((info.unsaved, info.conflicts), (vec![ROOT_NAME.to_owned()], Vec::new()));
    assert_eq!(get_scene_of(&server, &child_drawing()).await.0.items.len(), 3);
    assert_eq!(
        client.run(Command::Undo).await.unwrap_err(),
        "there is nothing left to undo or redo"
    );
    client.run(save()).await.unwrap();
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
    assert_eq!(read(&*storage, CHILD).await.items.len(), 3);

    // Changes to the same file do not. Nothing is lost until somebody says so.
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    let theirs = schematic(&[10, 20, 30]);
    storage.insert(CHILD, theirs.clone());
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    let error = client.run(save()).await.unwrap_err();
    assert!(error.contains(CHILD_NAME) && !error.contains(ROOT_NAME), "{error}");
    let other = Command::Save { overwrite: vec![ROOT_NAME.to_owned()] };
    assert!(client.run(other).await.is_err());
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
    // It can still be edited.
    client.run(shift(&child_drawing(), 1, 1)).await.unwrap();
    assert_eq!(client.info().await.conflicts, [CHILD_NAME]);

    let overwrite = || Command::Save { overwrite: vec![CHILD_NAME.to_owned()] };
    client.run(overwrite()).await.unwrap();
    let info = client.info().await;
    assert!(info.unsaved.is_empty() && info.conflicts.is_empty());
    assert_eq!(stored_height(&*storage, CHILD, 1).await, Some(52));
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(201));

    // Or else what is here is discarded, once.
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    storage.insert(CHILD, theirs.clone());
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    let discard = client.send(Command::Discard).await;
    client.answers().await.unwrap();
    let info = client.info().await;
    assert!(info.unsaved.is_empty() && info.conflicts.is_empty());
    assert_eq!(get_scene_of(&server, &child_drawing()).await.0.items.len(), 3);
    assert!(client.run(Command::Undo).await.is_err());
    client.run(shift(ROOT, 1, 1)).await.unwrap();
    client.unanswered.push_back((discard.clone(), Command::Discard));
    client.send_as(&discard, Command::Discard).await;
    client.answers().await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
    client.run(save()).await.unwrap();
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(202));

    // What is undone is not a change any longer, so what others did is there.
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    storage.insert(CHILD, schematic(&[10, 20]));
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    client.run(Command::Undo).await.unwrap();
    assert!(client.info().await.unsaved.is_empty());
    let has_theirs = async {
        while get_scene_of(&server, &child_drawing()).await.0.items.len() != 2 {
            sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(LONG, has_theirs).await.unwrap();
}

/// While a file is broken, nothing is edited that nobody sees, but what there is can be saved.
#[tokio::test]
async fn broken_files() {
    let storage = two_sheets();
    let server = router(storage.clone(), editable(&directory("broken")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    storage.insert(CHILD, "(");
    client.wait(|info| info.error.is_some()).await;
    let error = client.run(shift(ROOT, 1, 100)).await.unwrap_err();
    assert!(error.contains(CHILD), "{error}");
    assert!(client.run(Command::Discard).await.is_err());
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
    client.run(save()).await.unwrap();
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
    storage.insert(CHILD, schematic(&[10]));
    client.wait(|info| info.error.is_none()).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
}

/// A storage that can fail to write one of its files, or write it and then say that it failed. It
/// can also be gone for some time.
struct Failing {
    files: Arc<MemoryStorage>,
    path: &'static str,
    is_failing: AtomicBool,
    is_written: bool,
    is_gone: AtomicBool,
}

impl Failing {
    fn new(files: Arc<MemoryStorage>, path: &'static str, is_written: bool) -> Arc<Self> {
        let (is_failing, is_gone) = (AtomicBool::new(true), AtomicBool::new(false));
        Arc::new(Self { files, path, is_failing, is_written, is_gone })
    }

    fn check(&self) -> Result<(), FileError> {
        if self.is_gone.load(Ordering::Relaxed) {
            return Err(FileError::new("", FileErrorKind::Unavailable, "gone"));
        }
        Ok(())
    }
}

impl Storage for Failing {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        self.files.projects()
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        Box::pin(async move {
            self.check()?;
            self.files.read(path, max_bytes).await
        })
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        Box::pin(async move {
            self.check()?;
            self.files.version(path).await
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        contents: Vec<u8>,
        was: Option<&'a Version>,
    ) -> BoxFuture<'a, Result<Written, FileError>> {
        Box::pin(async move {
            self.check()?;
            if path == self.path && self.is_failing.load(Ordering::Relaxed) {
                if self.is_written {
                    self.files.write(path, contents, was).await?;
                }
                return Err(FileError::new(path, FileErrorKind::Other, "no room"));
            }
            self.files.write(path, contents, was).await
        })
    }
}

#[tokio::test]
async fn saves_that_fail_halfway() {
    for is_written in [false, true] {
        let files = two_sheets();
        // It is saved after the sheet in it, so this is the second.
        let storage = Failing::new(files, ROOT, is_written);
        let server = router(storage.clone(), editable(&directory("halfway")));
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        client.run(shift(ROOT, 1, 100)).await.unwrap();
        client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
        let error = client.run(save()).await.unwrap_err();
        assert!(
            error.contains("1 of 2 files were saved. ") && error.contains("no room"),
            "{error}"
        );
        assert_eq!(stored_height(&*storage, CHILD, 1).await, Some(51));
        if is_written {
            // It turns out that all is well.
            client.wait(|info| info.unsaved.is_empty()).await;
        } else {
            assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
            assert!(client.run(save()).await.is_err());
            storage.is_failing.store(false, Ordering::Relaxed);
            client.run(save()).await.unwrap();
        }
        assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
        assert!(client.info().await.conflicts.is_empty());
        // Nobody has lost what they can undo.
        client.run(Command::Undo).await.unwrap();
        client.run(Command::Undo).await.unwrap();
        assert_eq!(client.info().await.unsaved, [CHILD_NAME, ROOT_NAME]);
    }
}

/// The project file gets the aliases of the schematics. If it cannot be written, they stay there,
/// even if what is stored no longer looks like an old project since somebody else has changed it.
#[tokio::test]
async fn old_projects_that_others_changed() {
    let files = two_sheets();
    let alias = r#"(lib_symbols) (bus_alias "ZDATA" (members "D0" "D1"))"#;
    for path in [ROOT, CHILD] {
        let text = read_text(&*files, path).await.replace("20261123", "20220914");
        files.insert(path, text.replace("(lib_symbols)", alias));
    }
    let storage = Failing::new(files.clone(), PROJECT, false);
    let server = router(storage.clone(), editable(&directory("old-changed")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    files.insert(ROOT, "(kicad_sch");
    client.wait(|info| info.conflicts == [ROOT_NAME]).await;
    let overwrite = vec![ROOT_NAME.to_owned()];
    client.run(Command::Save { overwrite }).await.unwrap_err();
    assert!(!read(&*storage, CHILD).await.bus_aliases.is_empty());
}

/// In new projects, a file that cannot be written does not keep the others from being saved.
#[tokio::test]
async fn sheets_that_cannot_be_written() {
    let storage = Failing::new(two_sheets(), CHILD, false);
    let server = router(storage.clone(), editable(&directory("sheets-not-written")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    client.run(save()).await.unwrap_err();
    assert_eq!(client.info().await.unsaved, [CHILD_NAME]);
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
}

/// Edits that would make the project too large to be opened again are not possible, and leave
/// everything else as it was.
#[tokio::test]
async fn edits_that_are_too_large() {
    let storage = storage();
    let bytes = schematic(&[10; WIRES]).len();
    for limit in 0..2 {
        let mut options = editable(&directory("large"));
        match limit {
            0 => options.limits.project_bytes = bytes * 2 + 10_000,
            _ => options.limits.drawing_bytes = 1_000_000,
        }
        let server = router(storage.clone(), options);
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        client.run(shift(ROOT, 1, 100)).await.unwrap();
        let scene = client.scene.clone();
        let too_much = add_lines(&mut client, 5_000);
        let error = client.run(too_much).await.unwrap_err();
        assert!(error.contains("bytes"), "{error}");
        assert_eq!(get_scene(&server).await.0, scene);
        let info = client.info().await;
        assert_eq!((info.unsaved, info.error), (vec![ROOT_NAME.to_owned()], None));
        client.run(shift(ROOT, 2, 100)).await.unwrap();
    }
}

/// In old projects, what is in the root can matter for all sheets, so all files have to be saved
/// together.
#[tokio::test]
async fn old_projects() {
    let storage = two_sheets();
    for path in [ROOT, CHILD] {
        let text = read_text(&*storage, path).await;
        storage.insert(path, text.replace("20261123", "20220914"));
    }
    let server = router(storage.clone(), editable(&directory("old")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    assert!(client.info().await.unsaved.is_empty());
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    assert_eq!(client.info().await.unsaved, [CHILD_NAME, PROJECT_NAME, ROOT_NAME]);
    // This is only another edit, and does not make them old again.
    client.run(Command::Undo).await.unwrap();
    assert_eq!(client.info().await.unsaved, [CHILD_NAME, PROJECT_NAME, ROOT_NAME]);
    client.run(save()).await.unwrap();
    assert!(client.info().await.unsaved.is_empty());
    for path in [ROOT, CHILD] {
        assert!(read(&*storage, path).await.version > 20261000);
    }
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    assert_eq!(client.info().await.unsaved, [CHILD_NAME]);
}

/// A file that is saved after [`ROOT`] if they are in the order of their names.
const LATER: &str = "demo/later.kicad_sch";

/// A sheet that a newer version of KiCad saved, with an embedded font and file.
const NEWER: &str = "demo/newer.kicad_sch";

/// Saving an old project moves things between its files. Whichever of them cannot be written, all
/// of that is still there after the changes are discarded.
#[tokio::test]
async fn old_projects_that_are_saved_halfway() {
    let symbol = |id: &str| {
        format!(
            r#"(symbol (lib_id "Device:R") (at 50 50 0) (unit 1) (uuid "{id}")
                (property "Reference" "R?" (at 50 50 0))) (sheet_instances"#
        )
    };
    let of_child = "00000000-0000-0000-0000-0000000000aa";
    let of_later = "00000000-0000-0000-0000-0000000000bb";
    let in_root = format!(
        r#"(sheet (at 200 100) (size 20 20) (uuid "00000000-0000-0000-0000-000000000008")
            (property "Sheetname" "Later" (at 0 0 0))
            (property "Sheetfile" "later.kicad_sch" (at 0 0 0)))
        (sheet (at 300 100) (size 20 20) (uuid "00000000-0000-0000-0000-000000000007")
            (property "Sheetname" "Newer" (at 0 0 0))
            (property "Sheetfile" "newer.kicad_sch" (at 0 0 0)))
        (symbol_instances
            (path "/00000000-0000-0000-0000-000000000009/{of_child}"
                (reference "R42") (unit 1) (value "10k") (footprint ""))
            (path "/00000000-0000-0000-0000-000000000008/{of_later}"
                (reference "R43") (unit 1) (value "10k") (footprint "")))
        (sheet_instances"#
    );
    let alias = |name: &str| format!(r#"(lib_symbols) (bus_alias "{name}" (members "D0" "D1"))"#);
    let embedded = r#"(embedded_fonts yes)
        (embedded_files (file (name "note.txt") (type other) (data |KLUv/SAFKQAAaGVsbG8=|)
            (checksum "5d41402abc4b2a76b9719d911017c592")))
        (sheet_instances"#;

    for failing in [PROJECT, CHILD, ROOT, LATER, NEWER] {
        let files = two_sheets();
        let root = read_text(&*files, ROOT).await.replace("(sheet_instances", &in_root);
        files.insert(ROOT, root.replace("(lib_symbols)", &alias("ZDATA")));
        for (path, id) in [(CHILD, of_child), (LATER, of_later)] {
            let sheet = schematic(&[10, 20]).replace("(sheet_instances", &symbol(id));
            files.insert(path, sheet.replace("(lib_symbols)", &alias(path)));
        }
        for path in [ROOT, CHILD, LATER] {
            files.insert(path, read_text(&*files, path).await.replace("20261123", "20220914"));
        }
        files.insert(NEWER, schematic(&[10, 20]).replace("(sheet_instances", embedded));
        let storage = Failing::new(files, failing, false);
        let server = router(storage.clone(), editable(&directory("old-halfway")));
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        client.run(shift(ROOT, 1, 100)).await.unwrap();
        // The second time, some of the files can already be new.
        for _ in 0..2 {
            let error = client.run(save()).await.unwrap_err();
            assert!(error.contains("no room"), "{error}");
            // The root is the last, so there is nothing after it.
            assert_eq!(error.contains("The rest was not tried"), failing != ROOT, "{error}");
            let unsaved = client.info().await.unsaved;
            assert!(unsaved.iter().any(|name| format!("demo/{name}") == failing), "{unsaved:?}");
        }
        client.run(Command::Discard).await.unwrap();
        assert!(client.info().await.unsaved.is_empty());

        let check = async || {
            let mut stored = MemoryFiles::new();
            for path in [PROJECT, ROOT, CHILD, LATER, NEWER] {
                stored.insert(path, read_text(&*storage, path).await);
            }
            let project = Project::load(&stored, PROJECT, &LoadOptions::default()).unwrap();
            let aliases = project.bus_aliases(&Budget::unlimited()).unwrap();
            assert!(aliases.keys().eq(["ZDATA", CHILD, LATER]), "{failing}: {aliases:?}");
            let schematics = || project.schematics.values();
            assert!(schematics().any(|s| s.embedded_fonts == Some(true)), "{failing}");
            let has_file = |s: &Schematic| s.embedded_files.files.contains_key("note.txt");
            assert!(schematics().any(has_file), "{failing}");
            for (path, reference) in [(CHILD, "R42"), (LATER, "R43")] {
                let symbol = project.schematics[path].symbols().next().unwrap();
                let mut instances = symbol.instances.iter().flat_map(|project| &project.paths);
                assert!(instances.all(|i| i.reference == reference), "{failing}: {symbol:?}");
                assert_eq!(symbol.reference(), Some(reference), "{failing}");
            }
        };
        check().await;

        storage.is_failing.store(false, Ordering::Relaxed);
        client.run(shift(ROOT, 1, 100)).await.unwrap();
        client.run(save()).await.unwrap();
        assert!(client.info().await.unsaved.is_empty());
        check().await;
    }
}

/// An old project with a bus alias in each of its schematics, as [`two_sheets`].
async fn old_with_aliases() -> Arc<MemoryStorage> {
    let files = two_sheets();
    let alias = r#"(lib_symbols) (bus_alias "ZDATA" (members "D0" "D1"))"#;
    for path in [ROOT, CHILD] {
        let text = read_text(&*files, path).await.replace("20261123", "20220914");
        files.insert(path, text.replace("(lib_symbols)", alias));
    }
    files
}

/// Whether the project of [`old_with_aliases`] still has its aliases, as it is stored.
async fn has_aliases(storage: &dyn Storage) -> bool {
    let mut stored = MemoryFiles::new();
    for path in [PROJECT, ROOT, CHILD] {
        stored.insert(path, read_text(storage, path).await);
    }
    let project = Project::load(&stored, PROJECT, &LoadOptions::default()).unwrap();
    project.bus_aliases(&Budget::unlimited()).unwrap().contains_key("ZDATA")
}

/// The files of an old project that were saved when another could not be still count as not
/// saved. What has moved to them, such as the aliases to the project file, is only in them by
/// then. So if somebody else puts back the old project file, that is a conflict, and the aliases
/// are not lost with the next save. The same if the project was closed in between.
#[tokio::test]
async fn old_projects_that_others_change_between_saves() {
    for is_closed in [false, true] {
        let files = old_with_aliases().await;
        let before = read_text(&*files, PROJECT).await;
        let storage = Failing::new(files.clone(), CHILD, false);
        let mut options = editable(&directory("old-between"));
        options.idle_time = Duration::from_millis(20);
        let server = router(storage.clone(), options);
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        client.run(shift(ROOT, 1, 100)).await.unwrap();
        let error = client.run(save()).await.unwrap_err();
        assert!(error.contains("1 of 3 files were saved"), "{error}");
        assert!(error.contains("only count as saved once all of them are"), "{error}");
        // The aliases are in the project file now, and it is not what was there before.
        assert_ne!(read_text(&*storage, PROJECT).await, before);
        assert_eq!(client.info().await.unsaved, [CHILD_NAME, PROJECT_NAME, ROOT_NAME]);

        let project = [PROJECT_NAME.to_owned()];
        storage.is_failing.store(false, Ordering::Relaxed);
        if is_closed {
            drop(client);
            sleep(Duration::from_millis(300)).await;
            files.insert(PROJECT, before.clone());
            client = Client::new(&server, &address, ROOT, 2).await;
            let info = client.info().await;
            assert_eq!(info.set_aside, [CHILD_NAME, PROJECT_NAME, ROOT_NAME], "{info:?}");
            client.run(Command::Restore).await.unwrap();
            assert_eq!(client.info().await.conflicts, project);
        } else {
            files.insert(PROJECT, before.clone());
            client.wait(|info| info.conflicts == project).await;
        }
        let error = client.run(save()).await.unwrap_err();
        assert!(error.contains("somebody else has changed") && error.contains(PROJECT_NAME));
        // Nothing was written, so the schematics still have the aliases.
        assert_eq!(read_text(&*storage, PROJECT).await, before);
        assert!(!read(&*storage, CHILD).await.bus_aliases.is_empty());
        assert!(has_aliases(&*storage).await);

        client.run(Command::Save { overwrite: project.to_vec() }).await.unwrap();
        assert!(client.info().await.unsaved.is_empty());
        assert!(read(&*storage, CHILD).await.bus_aliases.is_empty());
        assert!(has_aliases(&*storage).await);
    }
}

/// The files of a new project do not belong together, also if what is stored looks like an old
/// project since somebody else has replaced the root. So one that was saved when another could
/// not be is saved, and is a file with changes again once somebody undoes what was saved.
#[tokio::test]
async fn new_projects_that_are_stored_as_old_ones() {
    let files = two_sheets();
    let later = r#"(sheet (at 200 100) (size 20 20) (uuid "00000000-0000-0000-0000-000000000008")
        (property "Sheetname" "Later" (at 0 0 0))
        (property "Sheetfile" "later.kicad_sch" (at 0 0 0))) (sheet_instances"#;
    files.insert(ROOT, read_text(&*files, ROOT).await.replace("(sheet_instances", later));
    files.insert(LATER, schematic(&[10, 20]));
    let storage = Failing::new(files.clone(), LATER, false);
    let server = router(storage.clone(), editable(&directory("new-as-old")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let later_drawing = format!("{ROOT}/00000000-0000-0000-0000-000000000008");
    client.run(shift(&later_drawing, 1, 50)).await.unwrap();
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();

    files.insert(ROOT, read_text(&*files, ROOT).await.replace("20261123", "20220914"));
    let root = [ROOT_NAME.to_owned()];
    client.wait(|info| info.conflicts == root).await;
    let error = client.run(Command::Save { overwrite: root.to_vec() }).await.unwrap_err();
    assert!(error.contains("The rest was not tried"), "{error}");
    assert!(!error.contains("only count as saved"), "{error}");
    assert_eq!(stored_height(&*storage, CHILD, 1).await, Some(51));
    let unsaved = client.info().await.unsaved;
    assert!(!unsaved.iter().any(|name| name == CHILD_NAME), "{unsaved:?}");

    client.run(Command::Undo).await.unwrap();
    let unsaved = client.info().await.unsaved;
    assert!(unsaved.iter().any(|name| name == CHILD_NAME), "{unsaved:?}");
}

/// A file of an old project can be stored as it would be saved without the server knowing: the
/// storage said that it failed, or the server stopped before it could take note. It still counts
/// as not saved while others are not saved, as in [`old_projects_that_others_change_between_saves`].
/// Once the last of them is stored so, all of them are saved.
#[tokio::test]
async fn old_projects_with_files_that_were_written_after_all() {
    // The project file is the first. The others are not tried after it.
    let files = old_with_aliases().await;
    let before = read_text(&*files, PROJECT).await;
    let storage = Failing::new(files.clone(), PROJECT, true);
    let mut options = editable(&directory("old-written"));
    options.idle_time = Duration::from_millis(20);
    let server = router(storage.clone(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let error = client.run(save()).await.unwrap_err();
    assert!(error.contains("0 of 3 files were saved"), "{error}");
    assert_ne!(read_text(&*storage, PROJECT).await, before);
    // When the project is opened again, the server finds the file as it would save it.
    drop(client);
    sleep(Duration::from_millis(300)).await;
    let mut client = Client::new(&server, &address, ROOT, 2).await;
    let info = client.info().await;
    assert_eq!(info.unsaved, [CHILD_NAME, PROJECT_NAME, ROOT_NAME], "{info:?}");
    assert!(info.conflicts.is_empty() && info.set_aside.is_empty(), "{info:?}");
    let project = [PROJECT_NAME.to_owned()];
    files.insert(PROJECT, before);
    client.wait(|info| info.conflicts == project).await;
    let error = client.run(save()).await.unwrap_err();
    assert!(error.contains("somebody else has changed"), "{error}");
    assert!(has_aliases(&*storage).await);

    // The root is the last.
    let storage = Failing::new(old_with_aliases().await, ROOT, true);
    let server = router(storage.clone(), editable(&directory("old-written-last")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let error = client.run(save()).await.unwrap_err();
    assert!(error.contains("2 of 3 files were saved"), "{error}");
    client.wait(|info| info.unsaved.is_empty()).await;
    assert!(client.info().await.conflicts.is_empty());
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
    assert!(has_aliases(&*storage).await);
    // The project is a new one now.
    client.run(shift(ROOT, 1, 1)).await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
}

/// If there is no room for what is not saved, everybody is told, and the project stays open.
#[tokio::test]
async fn changes_that_cannot_be_kept() {
    let directory = directory("kept");
    let mut options = editable(&directory);
    options.idle_time = Duration::from_millis(10);
    let server = router(storage(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let store = fs::read_dir(&directory).unwrap().next().unwrap().unwrap().path();
    let away = directory.join("away");
    fs::rename(&store, &away).unwrap();
    fs::write(&store, "").unwrap();
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let info = client.info().await;
    assert!(info.problems[0].contains("are lost if it stops"), "{:?}", info.problems);
    let instance = info.position.instance;
    drop(client);
    sleep(Duration::from_millis(100)).await;
    let client = Client::new(&server, &address, ROOT, 1).await;
    assert_eq!(client.position.instance, instance);

    // It is tried again until it works.
    fs::remove_file(&store).unwrap();
    fs::rename(&away, &store).unwrap();
    client.wait(|info| info.problems.is_empty()).await;
}

/// So their files cannot be edited while one of them is missing, as what the root has for it would
/// be lost.
#[tokio::test]
async fn old_projects_with_broken_files() {
    let storage = two_sheets();
    let references = r#"(symbol_instances
        (path "/00000000-0000-0000-0000-000000000009/00000000-0000-0000-0000-0000000000aa"
            (reference "R42") (unit 1) (value "10k") (footprint ""))) (sheet_instances"#;
    let root = read_text(&*storage, ROOT).await.replace("20261123", "20220914");
    storage.insert(ROOT, root.replace("(sheet_instances", references));
    storage.insert(CHILD, "(");
    let server = router(storage.clone(), editable(&directory("old-broken")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let error = client.run(shift(ROOT, 1, 1)).await.unwrap_err();
    assert!(error.contains(CHILD), "{error}");
    client.run(save()).await.unwrap();
    assert!(read_text(&*storage, ROOT).await.contains("R42"));
}

/// What was undone during a conflict is one again if it is done again.
#[tokio::test]
async fn undo_and_redo_during_a_conflict() {
    let storage = two_sheets();
    // Slow enough that the project is not loaded again in between.
    let poll_interval = Duration::from_millis(300);
    let options = ServerOptions { poll_interval, ..editable(&directory("undo-conflict")) };
    let server = router(storage.clone(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    storage.insert(CHILD, schematic(&[10, 20, 30]));
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    client.run(Command::Undo).await.unwrap();
    client.run(Command::Redo).await.unwrap();
    assert_eq!(client.info().await.conflicts, [CHILD_NAME]);
    assert!(client.run(save()).await.is_err());
    assert_eq!(read(&*storage, CHILD).await.items.len(), 3);
}

/// Edits at any time while somebody else's changes are being loaded do not replace those.
#[tokio::test]
async fn edits_while_loading_again() {
    let storage = two_sheets();
    let poll_interval = Duration::from_millis(50);
    let options = ServerOptions { poll_interval, ..editable(&directory("loading")) };
    let server = router(storage.clone(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    for round in 0..8 {
        // A file that is new to the project makes it wait for one more look at all of them.
        let name = format!("new{round}.kicad_sch");
        storage.insert(format!("demo/{name}"), schematic(&[10]));
        let sheet = format!(
            r#"(sheet (at 150 150) (size 20 20) (uuid "00000000-0000-0000-0000-00000000080{round}")
            (property "Sheetname" "New" (at 0 0 0))
            (property "Sheetfile" "{name}" (at 0 0 0))) (sheet_instances"#
        );
        storage.insert(ROOT, schematic(&[10; WIRES]).replace("(sheet_instances", &sheet));
        sleep(Duration::from_millis(80 + round * 15)).await;
        client.run(shift(ROOT, 3, 1)).await.unwrap();
        sleep(Duration::from_millis(250)).await;
        // This fails if there is a conflict.
        let _ = client.run(save()).await;
        assert!(read_text(&*storage, ROOT).await.contains(&name), "round {round}");
        client.run(Command::Discard).await.unwrap();
    }
}

/// If the answer to a save was lost, sending it again does not overwrite what others did since.
#[tokio::test]
async fn saves_are_done_once() {
    let storage = two_sheets();
    let server = router(storage.clone(), editable(&directory("save-once")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let overwrite = || Command::Save { overwrite: vec![CHILD_NAME.to_owned()] };
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    storage.insert(CHILD, schematic(&[10, 20, 30]));
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    let id = client.send(overwrite()).await;
    client.answers().await.unwrap();
    client.run(shift(&child_drawing(), 1, 1)).await.unwrap();
    storage.insert(CHILD, schematic(&[1, 2, 3, 4]));
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    client.unanswered.push_back((id.clone(), overwrite()));
    client.send_as(&id, overwrite()).await;
    client.answers().await.unwrap();
    assert_eq!(read(&*storage, CHILD).await.items.len(), 4);
    assert_eq!(client.info().await.conflicts, [CHILD_NAME]);
}

/// Commands that changed nothing are also done once, even if the project was closed in between.
#[tokio::test]
async fn commands_that_changed_nothing_are_remembered() {
    let mut options = editable(&directory("nothing"));
    options.idle_time = Duration::from_millis(20);
    let server = router(two_sheets(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let id = client.send(Command::Discard).await;
    client.answers().await.unwrap();
    let instance = client.position.instance.clone();
    drop(client);
    sleep(Duration::from_millis(300)).await;
    let mut client = Client::new(&server, &address, ROOT, 2).await;
    assert_ne!(client.position.instance, instance);
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    client.unanswered.push_back((id.clone(), Command::Discard));
    client.send_as(&id, Command::Discard).await;
    client.answers().await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
}

/// An edit that is not possible does not matter to those that are carried out together with it.
#[tokio::test]
async fn impossible_edits_of_others() {
    let bytes = schematic(&[10; WIRES]).len();
    let mut options = editable(&directory("impossible"));
    options.limits.project_bytes = bytes * 2 + 10_000;
    let server = router(storage(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let mut other = Client::new(&server, &address, ROOT, 2).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    for _ in 0..10 {
        let too_much = add_lines(&mut other, 5_000);
        other.send(too_much).await;
        for _ in 0..8 {
            client.send(shift(ROOT, 1, 1)).await;
        }
        while !client.unanswered.is_empty() {
            if let Some(result) = client.step().await {
                result.unwrap();
            }
        }
        other.answers().await.unwrap_err();
    }
    // Nor to what can be undone.
    for _ in 0..81 {
        client.run(Command::Undo).await.unwrap();
    }
    assert!(client.info().await.unsaved.is_empty());
}

/// A project that cannot be loaded with what is not saved is shown without that, so that somebody
/// can save or discard it.
#[tokio::test]
async fn changes_that_cannot_be_loaded() {
    for is_saved in [false, true] {
        let storage = two_sheets();
        let mut options = editable(&directory("not-loaded"));
        options.idle_time = Duration::from_millis(20);
        options.limits.project_bytes = 1_000_000;
        let server = router(storage.clone(), options);
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        let before = client.scene.clone();
        let lines = add_lines(&mut client, 4_000);
        client.run(lines).await.unwrap();
        drop(client);
        sleep(Duration::from_millis(300)).await;
        // There is room for this, or for the lines, but not for both.
        storage.insert(CHILD, schematic(&[10]) + &" ".repeat(700_000));
        let mut client = Client::new(&server, &address, ROOT, 2).await;
        assert_eq!(client.scene, before);
        let info = client.info().await;
        let error = info.error.unwrap();
        assert!(error.contains("changes that are not saved"), "{error}");
        assert_eq!((info.unsaved, info.conflicts.len()), (vec![ROOT_NAME.to_owned()], 0));
        assert!(client.run(shift(ROOT, 1, 1)).await.unwrap_err().contains(&error));

        if is_saved {
            client.run(save()).await.unwrap();
            assert!(client.info().await.unsaved.is_empty());
            assert!(read(&*storage, ROOT).await.items.len() > 4_000);
            // It is still too large, until somebody makes it smaller.
            sleep(Duration::from_millis(100)).await;
            assert!(client.info().await.error.is_some());
            storage.insert(CHILD, schematic(&[10]));
            client.wait(|info| info.error.is_none()).await;
            assert!(get_scene(&server).await.0.items.len() > 4_000);
        } else {
            // With a smaller file, the lines are there again.
            storage.insert(CHILD, schematic(&[10]));
            let info = client.wait(|info| info.error.is_none()).await;
            assert_eq!(info.unsaved, [ROOT_NAME]);
            assert!(get_scene(&server).await.0.items.len() > 4_000);
            client.run(Command::Discard).await.unwrap();
            assert_eq!(client.scene, before);
        }
        client.run(shift(ROOT, 1, 1)).await.unwrap();
    }
}

/// One file that cannot be written does not keep the others from being saved.
#[tokio::test]
async fn files_that_cannot_be_written() {
    let files = two_sheets();
    // The first that is saved.
    let storage = Failing::new(files, CHILD, false);
    let server = router(storage.clone(), editable(&directory("not-written")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    let error = client.run(save()).await.unwrap_err();
    assert!(error.contains("1 of 2 files were saved. ") && error.contains(CHILD), "{error}");
    assert_eq!(client.info().await.unsaved, [CHILD_NAME]);
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
}

/// What is written in vain to keep what is not saved does not fill the disk.
#[tokio::test]
async fn failed_attempts_leave_nothing() {
    let directory = directory("in-vain");
    let server = router(storage(), editable(&directory));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    let paths = |directory: &Path| {
        fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>()
    };
    let store = paths(&directory).remove(0);
    let project = paths(&store).into_iter().find(|path| path.is_dir()).unwrap();
    let before = paths(&project).len();
    fs::create_dir(project.join("manifest.new")).unwrap();
    for _ in 0..5 {
        client.run(shift(ROOT, 1, 100)).await.unwrap();
    }
    assert!(!client.info().await.problems.is_empty());
    assert_eq!(paths(&project).len(), before + 1);
}

/// If a file that has changes is gone, that is a conflict as well.
#[tokio::test]
async fn files_that_vanish() {
    let storage = two_sheets();
    let server = router(storage.clone(), editable(&directory("vanish")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    storage.remove(CHILD);
    client.wait(|info| info.conflicts == [CHILD_NAME]).await;
    assert!(client.run(save()).await.unwrap_err().contains(CHILD_NAME));
    assert_eq!(storage.version(CHILD).await.unwrap(), None);
    client.run(Command::Save { overwrite: vec![CHILD_NAME.to_owned()] }).await.unwrap();
    assert_eq!(stored_height(&*storage, CHILD, 1).await, Some(51));
    let info = client.wait(|info| info.error.is_none()).await;
    assert!(info.unsaved.is_empty() && info.conflicts.is_empty());
}

/// Changes that others make while the project is closed set aside what is not saved. It could be
/// another project by now. Nothing of it is shown or lost until somebody restores it, with
/// conflicts, or discards it.
#[tokio::test]
async fn changes_by_others_while_closed() {
    for is_restored in [true, false] {
        let storage = two_sheets();
        let mut options = editable(&directory("while-closed"));
        options.idle_time = Duration::from_millis(20);
        let server = router(storage.clone(), options);
        let address = listen(server.clone()).await;
        let mut client = Client::new(&server, &address, ROOT, 1).await;
        client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
        let instance = client.position.instance.clone();
        drop(client);
        sleep(Duration::from_millis(300)).await;
        storage.insert(CHILD, schematic(&[10, 20, 30]));

        let child = [CHILD_NAME.to_owned()];
        let mut client = Client::new(&server, &address, ROOT, 2).await;
        assert_ne!(client.position.instance, instance);
        // Also after the server has written what it keeps once more, and has read that again.
        for seed in 3..5 {
            let info = client.info().await;
            assert_eq!((info.unsaved.len(), info.conflicts.len()), (0, 0), "{info:?}");
            assert_eq!(info.set_aside, child);
            assert_eq!(get_scene_of(&server, &child_drawing()).await.0.items.len(), 3);
            let error = client.run(shift(ROOT, 1, 1)).await.unwrap_err();
            assert!(error.contains("set aside"), "{error}");
            client.run(save()).await.unwrap();
            assert_eq!(read(&*storage, CHILD).await.items.len(), 3);
            drop(client);
            sleep(Duration::from_millis(300)).await;
            client = Client::new(&server, &address, ROOT, seed).await;
        }

        if is_restored {
            client.run(Command::Restore).await.unwrap();
            let info = client.info().await;
            assert_eq!((&info.unsaved[..], &info.conflicts[..]), (&child[..], &child[..]));
            assert!(info.set_aside.is_empty());
            assert_eq!(get_scene_of(&server, &child_drawing()).await.0.items.len(), 2);
            assert!(client.run(save()).await.is_err());
            client.run(Command::Save { overwrite: child.to_vec() }).await.unwrap();
            assert_eq!(read(&*storage, CHILD).await.items.len(), 2);
        } else {
            client.run(Command::Discard).await.unwrap();
            let info = client.info().await;
            assert!(info.unsaved.is_empty() && info.set_aside.is_empty(), "{info:?}");
            assert_eq!(get_scene_of(&server, &child_drawing()).await.0.items.len(), 3);
        }
        // There is nothing to restore any longer, and the project can be edited again.
        assert!(client.run(Command::Restore).await.is_err());
        client.run(shift(ROOT, 1, 1)).await.unwrap();
    }
}

/// Changes that were set aside can be restored even if the project cannot be loaded with them. It
/// is then shown without them, so that somebody can save or discard them.
#[tokio::test]
async fn restored_changes_that_cannot_be_loaded() {
    let storage = two_sheets();
    let mut options = editable(&directory("restored-not-loaded"));
    options.idle_time = Duration::from_millis(20);
    options.limits.project_bytes = 1_000_000;
    let server = router(storage.clone(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    let lines = add_lines(&mut client, 4_000);
    client.run(lines).await.unwrap();
    drop(client);
    sleep(Duration::from_millis(300)).await;
    // Somebody else has changed the file. And there is room for the other one as it is now, or
    // for the lines, but not for both.
    let root = read_text(&*storage, ROOT).await;
    storage.insert(ROOT, root.replace("(sheet_instances", " (sheet_instances"));
    storage.insert(CHILD, schematic(&[10]) + &" ".repeat(700_000));

    let root = [ROOT_NAME.to_owned()];
    let mut client = Client::new(&server, &address, ROOT, 2).await;
    let before = client.scene.clone();
    let info = client.info().await;
    assert_eq!((info.error, &info.set_aside[..]), (None, &root[..]));
    client.run(Command::Restore).await.unwrap();
    let info = client.info().await;
    let error = info.error.unwrap();
    assert!(error.contains("changes that are not saved"), "{error}");
    assert_eq!((&info.unsaved[..], &info.conflicts[..]), (&root[..], &root[..]));
    assert!(info.set_aside.is_empty());
    assert_eq!(client.scene, before);
    assert!(client.run(shift(ROOT, 1, 1)).await.unwrap_err().contains(&error));

    client.run(Command::Discard).await.unwrap();
    let info = client.info().await;
    assert!(info.error.is_none() && info.unsaved.is_empty(), "{info:?}");
    client.run(shift(ROOT, 1, 1)).await.unwrap();
}

fn copy_directory(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

/// If the server stops after it has saved a file and before it has taken note of that, the file
/// is stored as it would be saved. Nobody else has changed it, so nothing is set aside.
#[tokio::test]
async fn saves_that_the_server_took_no_note_of() {
    let (storage, kept) = (two_sheets(), directory("no-note"));
    let mut options = editable(&kept);
    options.idle_time = Duration::from_millis(20);
    let server = router(storage.clone(), options);
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    client.run(shift(ROOT, 1, 50)).await.unwrap();
    drop(client);
    sleep(Duration::from_millis(300)).await;

    // What the server keeps of the project, in a directory for those that use this storage.
    let is_directory = |path: &PathBuf| path.is_dir();
    let inside = |path: &Path| fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path());
    let of_storage: Vec<_> = inside(&kept).collect();
    let of_project: Vec<_> = of_storage.iter().flat_map(|path| inside(path)).collect();
    let [of_project] = &of_project.into_iter().filter(is_directory).collect::<Vec<_>>()[..] else {
        panic!("one directory for the project")
    };
    let before = directory("no-note-before");
    copy_directory(of_project, &before);

    let mut client = Client::new(&server, &address, ROOT, 2).await;
    client.run(save()).await.unwrap();
    drop(client);
    sleep(Duration::from_millis(300)).await;
    fs::remove_dir_all(of_project).unwrap();
    copy_directory(&before, of_project);

    let mut client = Client::new(&server, &address, ROOT, 3).await;
    let info = client.info().await;
    assert!(info.set_aside.is_empty() && info.unsaved.is_empty(), "{info:?}");
    client.run(shift(ROOT, 1, 1)).await.unwrap();
}

/// While the storage is gone, the project can still be edited. Nothing is taken for a change by
/// somebody else once it is back.
#[tokio::test]
async fn a_storage_that_is_gone_for_some_time() {
    let storage = Failing::new(two_sheets(), "", false);
    let server = router(storage.clone(), editable(&directory("gone")));
    let address = listen(server.clone()).await;
    let mut client = Client::new(&server, &address, ROOT, 1).await;
    client.run(shift(ROOT, 1, 100)).await.unwrap();
    storage.is_gone.store(true, Ordering::Relaxed);
    let info = client.wait(|info| info.error.is_some()).await;
    assert!(info.conflicts.is_empty());
    client.run(shift(&child_drawing(), 1, 50)).await.unwrap();
    assert!(client.run(save()).await.unwrap_err().contains("gone"));
    let info = client.info().await;
    assert_eq!(
        (info.unsaved, info.conflicts.len()),
        (vec![CHILD_NAME.into(), ROOT_NAME.into()], 0)
    );

    storage.is_gone.store(false, Ordering::Relaxed);
    let info = client.wait(|info| info.error.is_none()).await;
    assert!(info.conflicts.is_empty());
    // Everything can still be undone.
    client.run(Command::Undo).await.unwrap();
    assert_eq!(client.info().await.unsaved, [ROOT_NAME]);
    client.run(save()).await.unwrap();
    assert_eq!(stored_height(&*storage, ROOT, 1).await, Some(101));
}

/// What a viewer shows of an item is as the last edit left it.
#[tokio::test]
async fn details_of_items() {
    let storage = two_sheets();
    let label = r#"(global_label "A" (shape input) (at 0 0 0) (effects (font (size 1.27 1.27)))
        (uuid "00000000-0000-0000-0000-0000000004aa")) (sheet_instances"#;
    storage.insert(CHILD, schematic(&[10]).replace("(sheet_instances", label));
    let server = router(storage.clone(), editable(&directory("details")));
    let address = listen(server.clone()).await;
    let child = child_drawing();
    let mut client = Client::new(&server, &address, &child, 1).await;
    let (label, sheet) = (id(0x4aa), id(9));
    let project = project_id(&server).await;
    let path = |drawing: &str, item: &str| {
        format!("/api/item?project={project}&drawing={drawing}&item={item}")
    };
    let info: ItemInfo = get(&server, &path(&child, &label)).await;
    assert_eq!((info.kind.as_str(), info.text.as_deref()), ("label", Some("A")));
    let set_text = Edit::SetText { item: label.clone(), text: "B/C".to_owned() };
    client.run(edit(&child, set_text)).await.unwrap();
    let value = Some("x".to_owned());
    let set_field = Edit::SetField { item: label.clone(), name: "Note".to_owned(), value };
    let revision = client.run(edit(&child, set_field)).await.unwrap();
    let info: ItemInfo = get(&server, &path(&child, &label)).await;
    assert_eq!((info.position.revision, info.text.as_deref()), (revision, Some("B/C")));
    let has_note = info.fields.iter().any(|f| (&*f.name, &*f.value) == ("Note", "x"));
    assert!(has_note, "{:?}", info.fields);

    let info: ItemInfo = get(&server, &path(ROOT, &sheet)).await;
    let names: Vec<_> = info.fields.iter().map(|field| field.name.as_str()).collect();
    assert_eq!((info.kind.as_str(), names), ("sheet", vec!["Sheetname", "Sheetfile"]));
    for (item, status) in [(label.as_str(), 404), ("x", 400)] {
        assert_eq!(request(&server, &path(ROOT, item), "localhost").await.status(), status);
    }
    // Without a place for what is not saved, only the drawings are there.
    let server = router(storage, options());
    let response = request(&server, &path(ROOT, &sheet), "localhost").await;
    assert_eq!(response.status(), 404);
}

fn id(number: u16) -> String {
    format!("00000000-0000-0000-0000-00000000{number:04x}")
}
