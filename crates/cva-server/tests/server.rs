//! Tests of the server with designs in memory.

mod common;

use {
    crate::common::*,
    axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
    },
    cva_kicad_project::{DesignLimits, FileError, FileErrorKind},
    cva_protocol::{
        ClientMessage, DrawingKind, ErrorInfo, PROTOCOL_VERSION, Permission, Position,
        ProjectEntry, ProjectInfo, SceneUpdate, ServerMessage, SessionInfo,
    },
    cva_scene::{Scene, SceneChange},
    cva_server::{ServerOptions, router, serve},
    cva_storage::{BoxFuture, MemoryStorage, Storage, StoredFile, Version, Written},
    futures_util::{SinkExt as _, StreamExt as _},
    std::{
        collections::HashSet,
        fs,
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    },
    tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
        time::{Instant, sleep, timeout},
    },
    tokio_tungstenite::tungstenite::Message,
    tower::ServiceExt as _,
};

#[tokio::test]
async fn requests() {
    let server = router(storage(), options());
    let session: SessionInfo = get(&server, "/api/session").await;
    assert_eq!(
        (session.protocol_version, session.permissions),
        (PROTOCOL_VERSION, vec![Permission::View])
    );
    // It gives a project another ID each time that it is started.
    assert!(!session.project_ids_last);

    let projects: Vec<ProjectEntry> = get(&server, "/api/projects").await;
    let projects: Vec<_> = projects.iter().map(|p| (p.path.as_str(), p.name.as_str())).collect();
    let binary = ("binary/binary.kicad_pro", "binary");
    assert_eq!(projects, [("bad/bad.kicad_pro", "bad"), binary, (PROJECT, "demo")]);

    let project: ProjectInfo = get(&server, &project_url(&server).await).await;
    assert_eq!((project.name.as_str(), project.position.revision), ("demo", 1));
    assert_eq!((project.drawings.len(), project.drawings[0].id.as_str()), (1, ROOT));
    assert_eq!(project.drawings[0].size, Some([297.0, 210.0]));

    let (scene, position) = get_scene(&server).await;
    assert_eq!((scene.items.len(), position), (WIRES, project.position));
}

/// A storage should only list projects at paths that it allows. If it lists another, the server
/// does not ask for that, even where projects can use files outside of their directories.
#[tokio::test]
async fn projects_at_paths_that_are_not_allowed() {
    const PATH: &str = "a/../demo/other.kicad_pro";
    let storage = storage();
    storage.insert(PATH, "{}");
    let server = router(storage, ServerOptions { share_files: true, ..options() });
    assert_eq!(get_error(&server, &url_of(&server, PATH).await).await.0, 404);
    assert_eq!(get::<ProjectInfo>(&server, &project_url(&server).await).await.name, "demo");
}

/// A project is known by an ID that says nothing about where it is, and keeps it.
#[tokio::test]
async fn projects_keep_their_ids() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let list = async |server: &Router| -> Vec<ProjectEntry> { get(server, "/api/projects").await };
    let first = list(&server).await;
    let ids: HashSet<&str> = first.iter().map(|project| project.id.as_str()).collect();
    assert_eq!(ids.len(), first.len());
    // Nothing of the path is in it.
    assert!(ids.iter().all(|id| !id.contains(['/', '.'])), "{ids:?}");
    assert_eq!(list(&server).await, first);

    // One that is gone for a while is the same project when it is back.
    let id = project_id(&server).await;
    let url = project_url(&server).await;
    let project_file = storage.read(PROJECT, 100).await.unwrap().unwrap().contents;
    storage.remove(PROJECT);
    assert_eq!(list(&server).await.len(), first.len() - 1);
    assert_eq!(get_error(&server, &url).await.0, 404);
    storage.insert(PROJECT, project_file);
    assert_eq!(project_id(&server).await, id);
    assert_eq!(get::<ProjectInfo>(&server, &url).await.name, "demo");

    // A new one gets an ID when it is listed, which is no other's.
    storage.insert("demo/second.kicad_pro", "{}");
    let second = id_of(&server, "demo/second.kicad_pro").await;
    assert!(!ids.contains(second.as_str()));

    // Another server knows none of these.
    let other = router(storage, options());
    assert_eq!(get_error(&other, &url).await, (404, "there is no such project".to_owned()));
    assert_ne!(project_id(&other).await, id);
}

/// What many get is not compressed for each of them.
#[tokio::test]
async fn nothing_is_compressed() {
    let server = router(storage(), options());
    let project = format!("project={}", project_id(&server).await);
    for path in
        ["projects", &format!("project?{project}"), &format!("scene?{project}&drawing={ROOT}")]
    {
        let request = Request::get(format!("/api/{path}"))
            .header("host", "localhost")
            .header("accept-encoding", "gzip");
        let response = server.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key("content-encoding"), "{path}");
    }
}

#[tokio::test]
async fn errors() {
    let server = router(storage(), options());
    for (path, status) in [
        ("/", 404),
        ("/api/none", 404),
        ("/api/project", 400),
        // A project is only known by its ID, and not by where it is.
        ("/api/project?project=demo/demo.kicad_pro", 404),
        ("/api/project?project=", 404),
        ("/api/project?project=00000000-0000-4000-8000-000000000000", 404),
        ("/api/scene?project=00000000-0000-4000-8000-000000000000&drawing=none", 404),
        (&url_of(&server, "bad/bad.kicad_pro").await, 422),
        (&url_of(&server, "binary/binary.kicad_pro").await, 422),
        (&project_url(&server).await.replace("/project?", "/scene?"), 400),
        (
            &format!("{}&drawing=none", project_url(&server).await.replace("/project?", "/scene?")),
            404,
        ),
    ] {
        let (actual, message) = get_error(&server, path).await;
        assert_eq!(actual, status, "{path}: {message}");
        assert!(!message.is_empty());
    }

    // Those that never get to what they are for say why in the same way.
    let live = project_url(&server).await.replace("/project?", "/live?");
    assert!(!get_error(&server, &live).await.1.is_empty());
    let post = Request::post("/api/session").header("host", "localhost").body(Body::empty());
    let response = server.clone().oneshot(post.unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let error: ErrorInfo = serde_json::from_slice(&body(response).await).unwrap();
    assert!(!error.error.is_empty());
    // Nothing has to be renewed where nobody signs in, so there is no connection to name.
    let renew = Request::post("/api/renew?connection=x").header("host", "localhost");
    let response = server.clone().oneshot(renew.body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Other names could be those of a page that wants to read the projects.
    for (host, status) in [
        ("localhost:8017", 200),
        ("LOCALHOST", 200),
        ("127.0.0.1", 200),
        ("[::1]:80", 200),
        ("example.com", 421),
        ("localhost.example.com", 421),
        ("", 421),
    ] {
        assert_eq!(request(&server, "/api/session", host).await.status(), status, "{host}");
    }
}

/// The web viewer's files are served beside the data, and nothing outside of their directory is.
#[tokio::test]
async fn web_viewer() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("web-viewer");
    let web = directory.join("dist");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join("index.html"), "<!doctype html>").unwrap();
    fs::write(web.join("app.js"), "1").unwrap();
    fs::write(directory.join("secret.txt"), "2").unwrap();

    let server = router(storage(), ServerOptions { web: Some(web), ..options() });
    for (path, kind, contents) in [
        ("/", "text/html", "<!doctype html>"),
        ("/?project=x", "text/html", "<!doctype html>"),
        ("/app.js", "text/javascript", "1"),
    ] {
        let response = request(&server, path, "localhost").await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let headers = response.headers();
        assert_eq!(headers["content-type"], kind);
        assert!(
            headers["content-security-policy"].to_str().unwrap().contains("default-src 'none'")
        );
        assert_eq!(body(response).await, contents.as_bytes());
    }
    for path in ["/none.js", "/../secret.txt", "/%2e%2e/secret.txt", "/api/none", "/api/x/y"] {
        assert_eq!(get_error(&server, path).await.0, 404, "{path}");
    }
    assert_eq!(request(&server, "/app.js", "example.com").await.status().as_u16(), 421);
    assert_eq!(get::<Vec<ProjectEntry>>(&server, "/api/projects").await.len(), 3);
}

/// A project that failed to open can be opened once it is repaired.
#[tokio::test]
async fn repaired_projects() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let path = &url_of(&server, "bad/bad.kicad_pro").await;
    assert_eq!(get_error(&server, path).await.0, 422);
    storage.insert("bad/bad.kicad_pro", "{}");
    let project: ProjectInfo = get(&server, path).await;
    assert_eq!(project.problems.len(), 1, "{:?}", project.problems);
}

#[tokio::test]
async fn limits() {
    let limited = async |change: fn(&mut ServerOptions)| {
        let mut options = options();
        change(&mut options);
        let server = router(storage(), options);
        let path = project_url(&server).await;
        (server, path)
    };
    let (bytes, path) = limited(|options| options.limits.project_bytes = 1_000).await;
    assert_eq!(get_error(&bytes, &path).await.0, 413);
    let (files, path) = limited(|options| options.limits.project_files = 1).await;
    assert_eq!(get_error(&files, &path).await.0, 413);
    let (design, path) = limited(|options| {
        options.limits.design = DesignLimits { bytes: 1_000, ..options.limits.design }
    })
    .await;
    assert_eq!(get_error(&design, &path).await.0, 413);
    let (memory, path) = limited(|options| options.limits.design.memory = 10_000).await;
    assert_eq!(get_error(&memory, &path).await.0, 413);
    let (drawing, path) = limited(|options| options.limits.drawing_bytes = 1_000).await;
    let (status, message) = get_error(&drawing, &path).await;
    assert_eq!(status, 413);
    assert!(message.contains("1000 bytes of memory"), "{message}");

    // Even if the names are short enough as they are, they can be too long as JSON.
    let (info, path) = limited(|options| options.limits.info_bytes = 100).await;
    let (status, message) = get_error(&info, &path).await;
    assert_eq!(status, 413);
    assert!(message.contains("100 bytes"), "{message}");
    let (info, path) = limited(|options| options.limits.info_bytes = 1_000).await;
    assert_eq!(get::<ProjectInfo>(&info, &path).await.drawings.len(), 1);

    // Projects make room for others once nobody looks at them.
    let storage = storage();
    storage.insert("other.kicad_pro", "{}");
    let mut options = options();
    options.limits.open_projects = 1;
    options.idle_time = Duration::from_millis(50);
    let server = router(storage, options);
    let path = project_url(&server).await;
    let first: ProjectInfo = get(&server, &path).await;
    let other = &url_of(&server, "other.kicad_pro").await;
    assert_eq!(get_error(&server, other).await.0, 503);
    let wait = async {
        while request(&server, other, "localhost").await.status() != StatusCode::OK {
            sleep(Duration::from_millis(5)).await;
        }
        while request(&server, &path, "localhost").await.status() != StatusCode::OK {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
    // Its revisions are not those from before.
    let again: ProjectInfo = get(&server, &path).await;
    assert_ne!(again.position.instance, first.position.instance);
}

/// Everybody who asks for a project at the same time gets the same one.
#[tokio::test(flavor = "multi_thread")]
async fn opened_once() {
    let server = router(storage(), options());
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { get_scene(&server).await.1 })
        })
        .collect();
    let mut positions = Vec::new();
    for task in tasks {
        positions.push(task.await.unwrap());
    }
    positions.dedup();
    assert_eq!(positions.len(), 1);
}

/// A board with tracks that end at these places, and a text.
fn board(ends: &[u32], text: &str) -> String {
    let tracks = ends.iter().enumerate().map(|(index, end)| {
        format!(
            r#"(segment (start 0 {index}) (end {end} {index}) (width 0.2) (layer "F.Cu")
                (uuid "00000000-0000-0000-0000-0000000002{index:02}"))"#
        )
    });
    let tracks: String = tracks.collect();
    format!(
        r#"(kicad_pcb (version 20261031) (generator "pcbnew") (paper "A3")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user)) {tracks}
            (gr_text "{text}" (at 50 50) (layer "F.SilkS")
                (uuid "00000000-0000-0000-0000-000000000003")
                (effects (font (size 1 1) (thickness 0.1)))))"#
    )
}

/// The status and message of a request that fails.
async fn get_error(server: &Router, path: &str) -> (u16, String) {
    let response = request(server, path, "localhost").await;
    let status = response.status().as_u16();
    let error: ErrorInfo = serde_json::from_slice(&body(response).await).unwrap();
    (status, error.error)
}

async fn get_scene(server: &Router) -> (Scene, Position) {
    get_scene_of(server, ROOT).await
}

/// Waits to be told that the project changed, and requests it.
async fn receive_project(server: &Router, socket: &mut Socket) -> ProjectInfo {
    let position = match receive_message(socket).await {
        ServerMessage::Project(position) => position,
        other => panic!("{other:?}"),
    };
    let project: ProjectInfo = get(server, &project_url(server).await).await;
    assert_eq!(project.position.instance, position.instance);
    assert!(project.position.revision >= position.revision);
    project
}

/// Applies the next update, and gives the revision it leads to.
async fn receive_update(socket: &mut Socket, scene: &mut Scene) -> u64 {
    receive_update_of(socket, ROOT, scene).await
}

async fn receive_update_of(socket: &mut Socket, drawing: &str, scene: &mut Scene) -> u64 {
    let Message::Binary(message) = receive(socket).await else { panic!("not an update") };
    let update = SceneUpdate::decode(&message).unwrap();
    assert_eq!(update.header.drawing, drawing);
    SceneChange::decode(update.change).unwrap().apply(scene).unwrap();
    update.header.revision
}

async fn watch(socket: &mut Socket, position: &Position) {
    watch_drawing(socket, ROOT, position).await;
}

#[tokio::test]
async fn following_a_project() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let address = listen(server.clone()).await;
    let mut socket = connect(&address, Some(&format!("http://{address}"))).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    let (mut scene, position) = get_scene(&server).await;
    assert_eq!(position, project.position);
    watch(&mut socket, &position).await;

    let mut ends = [10; WIRES];
    for revision in 2..6 {
        ends[revision as usize] = 20;
        storage.insert(ROOT, schematic(&ends));
        assert_eq!(receive_update(&mut socket, &mut scene).await, revision);
        assert_eq!(scene, get_scene(&server).await.0);
    }

    // One who comes back gets all that changed in the meantime.
    let mut late = connect(&address, None).await.unwrap();
    receive_project(&server, &mut late).await;
    let mut old = {
        let first = router(self::storage(), options());
        get_scene(&first).await.0
    };
    watch(&mut late, &position).await;
    for revision in 2..6 {
        assert_eq!(receive_update(&mut late, &mut old).await, revision);
    }
    assert_eq!(old, scene);

    // A file that cannot be read says why, and leaves what there was.
    storage.insert(PROJECT, "{");
    let failed = receive_project(&server, &mut socket).await;
    assert!(failed.error.is_some());
    assert_eq!((failed.position.revision, failed.drawings), (6, project.drawings));
    storage.insert(PROJECT, "{}");
    let repaired = receive_project(&server, &mut socket).await;
    assert_eq!((repaired.position.revision, repaired.error), (7, None));

    // Neither does a schematic that no longer can be read.
    storage.insert(ROOT, "(");
    let failed = receive_project(&server, &mut socket).await;
    assert!(failed.error.unwrap().contains(ROOT));
    assert_eq!((failed.position.revision, failed.problems.len()), (8, 0));
    assert_eq!(get_scene(&server).await.0, scene);
    storage.insert(ROOT, schematic(&ends));
    let repaired = receive_project(&server, &mut socket).await;
    assert_eq!((repaired.position.revision, repaired.error), (9, None));

    // A change to all of the sheet.
    storage.insert(ROOT, schematic(&[33; WIRES]));
    let reload = ServerMessage::Reload { drawing: ROOT.to_owned() };
    assert_eq!(receive_message(&mut socket).await, reload);
    // The server waits for the viewer to have the new scene.
    let (mut scene, position) = get_scene(&server).await;
    watch(&mut socket, &position).await;
    let mut ends = [33; WIRES];
    ends[0] = 10;
    storage.insert(ROOT, schematic(&ends));
    receive_update(&mut socket, &mut scene).await;
    assert_eq!(scene, get_scene(&server).await.0);

    // The file is gone, but the project still has the sheet.
    storage.remove(ROOT);
    let without = receive_project(&server, &mut socket).await;
    assert_eq!(without.problems.len(), 1, "{:?}", without.problems);
}

/// Somebody who has the scene of a revision can follow it, even if the connection has not told of
/// that revision yet.
#[tokio::test(flavor = "multi_thread")]
async fn following_the_newest_revision() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    receive_project(&server, &mut socket).await;
    let mut last = get_scene(&server).await.1;
    for end in 11..40 {
        storage.insert(ROOT, schematic(&[end; WIRES]));
        let next = async {
            loop {
                let position = get_scene(&server).await.1;
                if position != last {
                    return position;
                }
            }
        };
        last = timeout(LONG, next).await.unwrap();
        watch(&mut socket, &last).await;
        send(&mut socket, &ClientMessage::Unwatch { drawing: ROOT.to_owned() }).await;

        // The answer comes once the server is done with these. If the file changed before that, the
        // scene would rightly have to be loaded again. Nothing has to be here.
        socket.send(Message::Ping(Default::default())).await.unwrap();
        let answer = async {
            loop {
                match socket.next().await.unwrap().unwrap() {
                    Message::Ping(_) => {}
                    Message::Pong(_) => return,
                    other => panic!("{other:?}"),
                }
            }
        };
        timeout(LONG, answer).await.unwrap();
    }
    storage.insert(PROJECT, "{");
    assert!(receive_project(&server, &mut socket).await.error.is_some());
}

/// A storage that can be gone, with a file that cannot be read, one that takes long, and one that
/// somebody may be writing.
#[derive(Default)]
struct BadStorage {
    storage: Arc<MemoryStorage>,
    is_gone: AtomicBool,
    unreadable: &'static str,

    /// Reading this takes until it is no longer blocked.
    slow: &'static str,
    is_blocked: AtomicBool,

    /// This is different, and incomplete, each time somebody looks at it.
    written: Mutex<&'static str>,
    reads: AtomicUsize,
    board_reads: AtomicUsize,
    searches: AtomicUsize,
}

impl BadStorage {
    fn check(&self) -> Result<(), FileError> {
        if self.is_gone.load(Ordering::Relaxed) {
            return Err(FileError::new("", FileErrorKind::Unavailable, "gone"));
        }
        Ok(())
    }
}

impl Storage for BadStorage {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        Box::pin(async move {
            self.searches.fetch_add(1, Ordering::Relaxed);
            sleep(Duration::from_millis(50)).await;
            self.storage.projects().await
        })
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.board_reads.fetch_add((path == BOARD).into(), Ordering::Relaxed);
            self.check()?;
            while path == self.slow && self.is_blocked.load(Ordering::Relaxed) {
                sleep(Duration::from_millis(1)).await;
            }
            if path == self.unreadable {
                return Err(FileError::new(path, FileErrorKind::PermissionDenied, "not yours"));
            }
            self.storage.read(path, max_bytes).await
        })
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        Box::pin(async move {
            self.check()?;
            if path == *self.written.lock().unwrap() {
                self.storage.insert(path, "(");
            }
            self.storage.version(path).await
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        contents: Vec<u8>,
        was: Option<&'a Version>,
    ) -> BoxFuture<'a, Result<Written, FileError>> {
        self.storage.write(path, contents, was)
    }
}

#[tokio::test]
async fn storage_that_is_gone_for_a_while() {
    let storage = Arc::new(BadStorage { storage: storage(), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let first = receive_project(&server, &mut socket).await;
    assert_eq!(first.error, None);

    storage.is_gone.store(true, Ordering::Relaxed);
    let gone = receive_project(&server, &mut socket).await;
    assert!(gone.error.is_some());
    assert_eq!(gone.drawings, first.drawings);
    // Nothing changed when it is back, but there is no longer an error.
    storage.is_gone.store(false, Ordering::Relaxed);
    let back = receive_project(&server, &mut socket).await;
    assert_eq!((back.error, back.position.revision), (None, 3));
}

/// Files that somebody starts to write while the project waits for its turn are left alone until
/// that is done.
#[tokio::test]
async fn files_that_change_while_waiting() {
    let storage = storage();
    storage.insert("slow.kicad_pro", "{}");
    let storage = Arc::new(BadStorage {
        storage,
        slow: "slow.kicad_pro",
        is_blocked: true.into(),
        ..BadStorage::default()
    });
    let mut options = options();
    options.limits.loading_projects = 1;
    let interval = options.poll_interval;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    receive_project(&server, &mut socket).await;
    let (mut scene, position) = get_scene(&server).await;
    watch(&mut socket, &position).await;

    let slow = tokio::spawn({
        let (server, slow) = (server.clone(), url_of(&server, "slow.kicad_pro").await);
        async move { get::<ProjectInfo>(&server, &slow).await }
    });
    sleep(interval * 5).await;
    let mut ends = [10; WIRES];
    ends[0] = 20;
    storage.storage.insert(ROOT, schematic(&ends));
    sleep(interval * 20).await;
    *storage.written.lock().unwrap() = ROOT;
    storage.is_blocked.store(false, Ordering::Relaxed);
    slow.await.unwrap();
    sleep(interval * 20).await;

    ends[0] = 30;
    *storage.written.lock().unwrap() = "";
    storage.storage.insert(ROOT, schematic(&ends));
    // There was no error, which would come first.
    assert_eq!(receive_update(&mut socket, &mut scene).await, 2);
    assert_eq!(scene, get_scene(&server).await.0);
}

/// A new file of the project is left alone as well until it is written.
#[tokio::test]
async fn new_files() {
    const CHILD: &str = "demo/child.kicad_sch";

    let storage = storage();
    storage.insert(CHILD, "(");
    let storage =
        Arc::new(BadStorage { storage, written: Mutex::new(CHILD), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    assert_eq!(receive_project(&server, &mut socket).await.drawings.len(), 1);

    let reads = || storage.reads.load(Ordering::Relaxed);
    let before = reads();
    let sheet = r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
        (property "Sheetname" "Child") (property "Sheetfile" "child.kicad_sch"))"#;
    let pages = "(sheet_instances";
    let root = schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"));
    storage.storage.insert(ROOT, root);
    let wait = async {
        while reads() < before + 3 {
            sleep(options().poll_interval).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
    sleep(options().poll_interval * 20).await;
    *storage.written.lock().unwrap() = "";
    let child = schematic(&[10]).replace("000000000001", "000000000003");
    storage.storage.insert(CHILD, child);

    // Nobody saw what was there before.
    let project = receive_project(&server, &mut socket).await;
    assert_eq!((project.drawings.len(), project.position.revision), (2, 2));
    assert!(project.error.is_none() && project.problems.is_empty(), "{project:?}");
}

/// Viewers are told if there is too much to say about a project after a change.
#[tokio::test]
async fn long_names() {
    let storage = storage();
    let mut options = options();
    options.limits.info_bytes = 2_000;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    assert_eq!(receive_project(&server, &mut socket).await.drawings.len(), 1);

    let sheet = |name: &str| {
        let sheet = format!(
            r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
                (property "Sheetname" "{name}") (property "Sheetfile" "none.kicad_sch"))"#
        );
        let pages = "(sheet_instances";
        schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"))
    };
    // As they are, and as JSON, in which each of these takes six bytes.
    for name in ["x".repeat(3_000), "\u{1}".repeat(1_000)] {
        storage.insert(ROOT, sheet(&name));
        let project = receive_project(&server, &mut socket).await;
        assert_eq!(project.drawings.len(), 1);
        assert!(project.error.unwrap().contains("2000 bytes"));
        storage.insert(ROOT, sheet("x"));
        let project = receive_project(&server, &mut socket).await;
        assert_eq!((project.drawings.len(), project.error), (2, None));
        storage.insert(ROOT, schematic(&[10; WIRES]));
        assert_eq!(receive_project(&server, &mut socket).await.drawings.len(), 1);
    }
}

/// Files that viewers still see are not forgotten if a change is refused, so that they are not
/// replaced by empty sheets if they come back broken.
#[tokio::test]
async fn refused_changes_forget_nothing() {
    let storage = storage();
    let sheet = |name: &str| {
        let sheet = format!(
            r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
                (property "Sheetname" "{name}") (property "Sheetfile" "{name}.kicad_sch"))"#
        );
        let pages = "(sheet_instances";
        schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"))
    };
    storage.insert(ROOT, sheet("child"));
    storage.insert("demo/child.kicad_sch", schematic(&[20; WIRES]));
    let mut options = options();
    options.limits.info_bytes = 2_000;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    assert_eq!((project.drawings.len(), project.problems.len()), (2, 0), "{project:?}");

    // This is refused, and does not use the child.
    storage.insert(ROOT, sheet(&"x".repeat(3_000)));
    let project = receive_project(&server, &mut socket).await;
    assert!(project.error.unwrap().contains("2000 bytes"));

    storage.insert("demo/child.kicad_sch", "(");
    storage.insert(ROOT, sheet("child"));
    let project = receive_project(&server, &mut socket).await;
    assert!(project.error.unwrap().contains("child.kicad_sch"));
    assert_eq!((project.drawings.len(), project.problems.len()), (2, 0));
}

/// A file that cannot be read is not tried again until it changes.
#[tokio::test]
async fn unreadable_file() {
    let storage =
        Arc::new(BadStorage { storage: storage(), unreadable: ROOT, ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    assert_eq!(project.problems.len(), 1, "{:?}", project.problems);

    let reads = || storage.reads.load(Ordering::Relaxed);
    let before = reads();
    sleep(options().poll_interval * 20).await;
    assert_eq!(reads(), before);
    storage.storage.insert(ROOT, "");
    let wait = async {
        while reads() == before {
            sleep(options().poll_interval).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
}

/// A sheet or board outside of the project's directory is refused in the same way whether it is
/// there or not, and not tried again and again.
#[tokio::test]
async fn files_of_others() {
    const SECRET: &str = "demo2/secret.kicad_sch";
    let project = |file: &str| {
        let id = "00000000-0000-0000-0000-000000000001";
        format!(
            r#"{{"schematic": {{"top_level_sheets":
                [{{"uuid": "{id}", "name": "a", "filename": "{file}"}}]}}}}"#
        )
    };
    let mut problems = Vec::new();
    for name in ["secret", "none"] {
        let storage = Arc::new(BadStorage { storage: storage(), ..BadStorage::default() });
        storage.storage.insert(SECRET, schematic(&[10]));
        storage.storage.insert(PROJECT, project(&format!("../demo2/{name}.kicad_sch")));
        let server = router(storage.clone(), options());
        let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
        let info = receive_project(&server, &mut socket).await;
        let of_file = info.problems.iter().find(|problem| problem.contains("demo2/"));
        let problem = of_file.unwrap_or_else(|| panic!("{:?}", info.problems));
        assert!(problem.contains("outside of the project's directory"), "{problem}");
        problems.push(problem.replace(name, ""));
        for drawing in &info.drawings {
            assert!(get_scene_of(&server, &drawing.id).await.0.items.is_empty());
        }

        let reads = || storage.reads.load(Ordering::Relaxed);
        let before = reads();
        storage.storage.insert(SECRET, schematic(&[20]));
        sleep(options().poll_interval * 20).await;
        assert_eq!(reads(), before);
    }
    assert_eq!(problems[0], problems[1]);
}

/// Many who ask for the projects at the same time are answered together.
#[tokio::test]
async fn projects_are_looked_for_once() {
    let storage = Arc::new(BadStorage { storage: storage(), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { get::<Vec<ProjectEntry>>(&server, "/api/projects").await })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap().len(), 3);
    }
    // The first may have started before the others asked.
    assert!(storage.searches.load(Ordering::Relaxed) <= 2);

    // Whoever asks later sees what is new, even if somebody gave up in the meantime.
    let given_up = request(&server, "/api/projects", "localhost");
    assert!(timeout(Duration::from_millis(10), given_up).await.is_err());
    storage.storage.insert("new.kicad_pro", "{}");
    assert_eq!(get::<Vec<ProjectEntry>>(&server, "/api/projects").await.len(), 4);
    assert!(storage.searches.load(Ordering::Relaxed) <= 4);
}

#[tokio::test]
async fn viewer_limit() {
    let mut options = options();
    options.limits.viewers = 1;
    let address = listen(router(storage(), options)).await;
    let first = connect(&address, None).await.unwrap();
    assert_eq!(connect(&address, None).await.unwrap_err(), 503);
    drop(first);
    let wait = async {
        while connect(&address, None).await.is_err() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
}

/// More connections than allowed wait for another to be closed.
#[tokio::test]
async fn connection_limit() {
    let mut options = options();
    options.limits.connections = 1;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, storage(), options));

    let request = b"GET /api/session HTTP/1.1\r\nhost: localhost\r\n\r\n";
    let mut buffer = [0; 1_000];
    let mut first = TcpStream::connect(address).await.unwrap();
    first.write_all(request).await.unwrap();
    assert!(timeout(LONG, first.read(&mut buffer)).await.unwrap().unwrap() > 0);

    let mut second = TcpStream::connect(address).await.unwrap();
    second.write_all(request).await.unwrap();
    let read = timeout(Duration::from_millis(100), second.read(&mut buffer));
    assert!(read.await.is_err());
    drop(first);
    assert!(timeout(LONG, second.read(&mut buffer)).await.unwrap().unwrap() > 0);
}

/// Sending a request very slowly does not keep a connection open, and neither does sending none
/// after the first. Time only passes here when there is nothing else to do.
#[tokio::test(start_paused = true)]
async fn slow_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, storage(), options()));

    let request = "GET /api/session HTTP/1.1\r\nhost: localhost\r\n\r\n";
    for (start, rest) in [("GET / HTTP/1.1\r\n", "a: b\r\n"), (request, "")] {
        let (mut reader, mut writer) = TcpStream::connect(address).await.unwrap().into_split();
        writer.write_all(start.as_bytes()).await.unwrap();
        let start = Instant::now();
        let slow = tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(5)).await;
                if writer.write_all(rest.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let mut buffer = Vec::new();
        // This can also fail, depending on what the server did not read.
        let _ = timeout(LONG * 10, reader.read_to_end(&mut buffer)).await.unwrap();
        let time = start.elapsed().as_secs();
        assert!((30..45).contains(&time), "{time}");
        slow.abort();
    }
}

/// A viewer that does not answer is given up, even if there is something to send to it all the
/// time. Time only passes here when there is nothing else to do.
#[tokio::test(start_paused = true)]
async fn silent_viewers() {
    let storage = storage();
    let options = ServerOptions { poll_interval: Duration::from_secs(1), ..options() };
    let mut socket = connect(&listen(router(storage.clone(), options)).await, None).await.unwrap();
    for turn in 0..50 {
        storage.insert(PROJECT, if turn % 2 == 0 { "{" } else { "{}" });
        sleep(Duration::from_secs(4)).await;
    }
    // Nothing was answered before this.
    let mut messages = Vec::new();
    let end = timeout(LONG, socket.get_mut().read_to_end(&mut messages)).await;
    end.expect("the server closed the connection").unwrap();
    assert!(messages.len() > 500, "{}", messages.len());
}

#[tokio::test]
async fn odd_messages() {
    let server = router(storage(), options());
    let address = listen(server.clone()).await;

    // Pages of others are not let in, nor those that somebody on the way could have changed.
    let https = listen(router(storage(), ServerOptions { https: true, ..options() })).await;
    assert_eq!(connect(&https, Some(&format!("http://{https}"))).await.unwrap_err(), 403);
    assert!(connect(&https, Some(&format!("https://{https}"))).await.is_ok());
    assert_eq!(connect(&address, Some(&format!("https://{address}"))).await.unwrap_err(), 403);
    let port = address.rsplit(':').next().unwrap();
    let other_port = format!("http://127.0.0.1:{}", port.parse::<u16>().unwrap() ^ 1);
    for origin in ["http://example.com", "null", other_port.as_str()] {
        assert_eq!(connect(&address, Some(origin)).await.unwrap_err(), 403, "{origin}");
    }

    let mut socket = connect(&address, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    let drawing = "none".to_owned();
    let position = project.position.clone();
    send(&mut socket, &ClientMessage::Watch { drawing: drawing.clone(), position }).await;
    assert_eq!(receive_message(&mut socket).await, ServerMessage::Gone { drawing });
    let mut other = project.position;
    other.instance = "something else".to_owned();
    watch(&mut socket, &other).await;
    let reload = ServerMessage::Reload { drawing: ROOT.to_owned() };
    assert_eq!(receive_message(&mut socket).await, reload);
    send(&mut socket, &ClientMessage::Unwatch { drawing: ROOT.to_owned() }).await;

    // What is not a message ends the connection.
    for bad in [Message::Text("what".into()), Message::Binary(vec![1].into())] {
        let mut socket = connect(&address, None).await.unwrap();
        receive_project(&server, &mut socket).await;
        socket.send(bad).await.unwrap();
        let end = timeout(LONG, async {
            while let Some(Ok(message)) = socket.next().await {
                assert!(message.is_ping() || message.is_close(), "{message:?}");
            }
        });
        end.await.unwrap();
    }
}

#[tokio::test]
async fn following_a_board() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    assert_eq!(receive_project(&server, &mut socket).await.drawings.len(), 1);

    // A project can get a board at any time.
    storage.insert(BOARD, board(&[10; WIRES], ""));
    let project = receive_project(&server, &mut socket).await;
    let [sheet, info] = &project.drawings[..] else { panic!("{project:?}") };
    assert_eq!((sheet.id.as_str(), &info.kind), (ROOT, &DrawingKind::Board));
    let (id, name, file) = (info.id.as_str(), info.name.as_str(), info.file.as_str());
    // The file is named from the directory of the project.
    let expected = (BOARD, "demo", "demo.kicad_pcb", Some([420.0, 297.0]));
    assert_eq!((id, name, file, info.size), expected);
    assert_eq!((project.problems.len(), project.error), (0, None));

    let (mut scene, position) = get_scene_of(&server, BOARD).await;
    assert_eq!(scene.items.len(), WIRES);
    watch_drawing(&mut socket, BOARD, &position).await;
    let mut ends = [10; WIRES];
    ends[0] = 20;
    storage.insert(BOARD, board(&ends, ""));
    assert_eq!(receive_update_of(&mut socket, BOARD, &mut scene).await, 3);
    assert_eq!(scene, get_scene_of(&server, BOARD).await.0);

    // Like schematics, it stays if it can no longer be read.
    storage.insert(BOARD, "(kicad_pcb");
    let failed = receive_project(&server, &mut socket).await;
    assert!(failed.error.unwrap().contains(BOARD));
    assert_eq!((failed.drawings, failed.problems.len()), (project.drawings, 0));
    assert_eq!(scene, get_scene_of(&server, BOARD).await.0);
    storage.insert(BOARD, board(&ends, ""));
    assert_eq!(receive_project(&server, &mut socket).await.error, None);

    // It is not needed.
    storage.remove(BOARD);
    let gone = ServerMessage::Gone { drawing: BOARD.to_owned() };
    assert_eq!(receive_message(&mut socket).await, gone);
    let without = receive_project(&server, &mut socket).await;
    assert_eq!((without.drawings.len(), without.problems.len(), without.error), (1, 0, None));
}

/// A board is only read again if it or what its text can show has changed.
#[tokio::test]
async fn boards_are_kept() {
    let storage = storage();
    storage.insert(BOARD, board(&[10; WIRES], "${NAME}"));
    let storage = Arc::new(BadStorage { storage, ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    receive_project(&server, &mut socket).await;
    let (mut scene, position) = get_scene(&server).await;
    watch(&mut socket, &position).await;
    let (mut board_scene, position) = get_scene_of(&server, BOARD).await;
    watch_drawing(&mut socket, BOARD, &position).await;
    let board_reads = || storage.board_reads.load(Ordering::Relaxed);
    assert_eq!(board_reads(), 1);

    let mut ends = [10; WIRES];
    for revision in 2..5 {
        ends[0] += 1;
        storage.storage.insert(ROOT, schematic(&ends));
        assert_eq!(receive_update(&mut socket, &mut scene).await, revision);
    }
    assert_eq!((board_reads(), &board_scene), (1, &get_scene_of(&server, BOARD).await.0));

    storage.storage.insert(PROJECT, r#"{"text_variables": {"NAME": "x"}}"#);
    assert_eq!(receive_update_of(&mut socket, BOARD, &mut board_scene).await, 5);
    assert_eq!((board_reads(), &board_scene), (2, &get_scene_of(&server, BOARD).await.0));
    // The board that is kept is the new one.
    ends[0] = 10;
    storage.storage.insert(ROOT, schematic(&ends));
    assert_eq!(receive_update(&mut socket, &mut scene).await, 6);
    assert_eq!((board_reads(), board_scene), (2, get_scene_of(&server, BOARD).await.0));
}

/// Whatever is wrong with a board, the schematic can be seen.
#[tokio::test]
async fn broken_boards() {
    let good = board(&[10; WIRES], "");
    // It takes more to draw this than the schematic.
    let long = board(&[10; WIRES], &"text".repeat(2_000));
    let mut few_bytes = options();
    few_bytes.limits.project_bytes = schematic(&[10; WIRES]).len() + good.len();
    let mut little_memory = options();
    little_memory.limits.drawing_bytes = 500_000;
    for (contents, options, expected) in [
        (good.as_bytes(), options(), None),
        (b"(kicad_pcb".as_slice(), options(), Some("unclosed")),
        (&[0xff], options(), Some("not UTF-8 text")),
        (good.as_bytes(), few_bytes, Some("bytes with this")),
        (long.as_bytes(), little_memory, Some("cannot be drawn")),
    ] {
        let storage = storage();
        storage.insert(BOARD, contents);
        let server = router(storage, options);
        let project: ProjectInfo = get(&server, &project_url(&server).await).await;
        assert_eq!((project.drawings.len(), &project.error), (2, &None));
        assert_eq!(project.drawings[1].size.is_none(), expected.is_some(), "{project:?}");
        assert_eq!(project.problems.len(), usize::from(expected.is_some()), "{project:?}");
        if let Some(expected) = expected {
            let problem = &project.problems[0];
            assert!(problem.starts_with(BOARD) && problem.contains(expected), "{problem}");
        }
        let items = if expected.is_some() { 0 } else { WIRES };
        assert_eq!(get_scene_of(&server, BOARD).await.0.items.len(), items);
        assert_eq!(get_scene(&server).await.0.items.len(), WIRES);
    }

    // The board is not one of the files that are limited.
    let mut few_files = options();
    few_files.limits.project_files = 2;
    let storage_with_both = storage();
    storage_with_both.insert(BOARD, good.as_str());
    for storage in [storage(), storage_with_both] {
        let drawings = 1 + usize::from(storage.version(BOARD).await.unwrap().is_some());
        let server = router(storage, few_files.clone());
        let project: ProjectInfo = get(&server, &project_url(&server).await).await;
        assert_eq!((project.drawings.len(), project.problems.len()), (drawings, 0));
    }

    let storage = storage();
    storage.insert(BOARD, good);
    let unreadable = BadStorage { storage, unreadable: BOARD, ..BadStorage::default() };
    let server = router(Arc::new(unreadable), options());
    let project: ProjectInfo = get(&server, &project_url(&server).await).await;
    assert_eq!((project.drawings.len(), project.problems.len()), (2, 1), "{project:?}");
}

/// A project needs no schematic if it has a board, unless its project file says that it has one.
#[tokio::test]
async fn only_a_board() {
    let sheet = r#"{"uuid": "00000000-0000-0000-0000-000000000001", "name": "a",
        "filename": "demo.kicad_sch"}"#;
    let listed = format!(r#"{{"schematic": {{"top_level_sheets": [{sheet}]}}}}"#);
    for (project, board, problems) in [
        ("{}", Some(board(&[10; WIRES], "")), 0),
        ("{}", Some("(kicad_pcb".to_owned()), 1),
        ("{}", None, 1),
        (&listed, Some(board(&[10; WIRES], "")), 1),
    ] {
        let storage = storage();
        storage.insert(PROJECT, project);
        storage.remove(ROOT);
        let drawings = usize::from(board.is_some());
        if let Some(board) = board {
            storage.insert(BOARD, board);
        }
        let server = router(storage, options());
        let project: ProjectInfo = get(&server, &project_url(&server).await).await;
        assert_eq!(project.drawings.len(), drawings, "{project:?}");
        assert_eq!(project.problems.len(), problems, "{project:?}");
    }
}

/// A file with the name of the board is not one if it is a schematic of the project.
#[tokio::test]
async fn schematic_with_the_name_of_the_board() {
    let storage = storage();
    let sheet = r#"{"uuid": "00000000-0000-0000-0000-000000000001", "name": "a",
        "filename": "demo.kicad_pcb"}"#;
    let project = format!(r#"{{"schematic": {{"top_level_sheets": [{sheet}]}}}}"#);
    storage.insert(PROJECT, project);
    storage.insert(BOARD, schematic(&[10; WIRES]));
    let server = router(storage, options());
    let project: ProjectInfo = get(&server, &project_url(&server).await).await;
    let [drawing] = &project.drawings[..] else { panic!("{project:?}") };
    assert!(drawing.id == BOARD && matches!(drawing.kind, DrawingKind::Sheet { .. }));
    assert_eq!(project.problems, [""; 0]);
}
