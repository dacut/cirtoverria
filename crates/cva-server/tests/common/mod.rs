//! What the tests of the server share.

#![allow(dead_code, reason = "not every test uses all of this")]

use {
    axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, Response, StatusCode},
    },
    cva_protocol::{
        ClientMessage, INSTANCE_HEADER, Position, ProjectEntry, REVISION_HEADER, ServerMessage,
    },
    cva_scene::Scene,
    cva_server::ServerOptions,
    cva_storage::MemoryStorage,
    futures_util::{SinkExt as _, StreamExt as _},
    serde::de::DeserializeOwned,
    std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    },
    tokio::{
        net::{TcpListener, TcpStream},
        time::timeout,
    },
    tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, connect_async,
        tungstenite::{Message, client::IntoClientRequest as _},
    },
    tower::ServiceExt as _,
};

pub const PROJECT: &str = "demo/demo.kicad_pro";
pub const ROOT: &str = "demo/demo.kicad_sch";
pub const BOARD: &str = "demo/demo.kicad_pcb";

/// How many wires there are. A viewer has to load a sheet with few again after a change or two, as
/// that is less than the changes.
pub const WIRES: usize = 90;

/// Longer than anything here takes.
pub const LONG: Duration = Duration::from_secs(20);

/// A schematic with wires that end at these places.
pub fn schematic(ends: &[u32]) -> String {
    let wires = ends.iter().enumerate().map(|(index, end)| {
        format!(
            r#"(wire (pts (xy 0 {index}) (xy {end} {index})) (stroke (width 0) (type default))
                (uuid "00000000-0000-0000-0000-0000000001{index:02}"))"#
        )
    });
    let wires: String = wires.collect();
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols) {wires}
            (sheet_instances (path "/" (page "1"))))"#
    )
}

pub fn storage() -> Arc<MemoryStorage> {
    let schematic = schematic(&[10; WIRES]);
    let files = [(PROJECT, "{}"), (ROOT, schematic.as_str()), ("bad/bad.kicad_pro", "{")];
    let storage: MemoryStorage = files.into_iter().collect();
    storage.insert("binary/binary.kicad_pro", vec![0xff]);
    Arc::new(storage)
}

/// Options for a server that is quick to notice things.
pub fn options() -> ServerOptions {
    ServerOptions { poll_interval: Duration::from_millis(5), ..ServerOptions::default() }
}

pub async fn request(server: &Router, path: &str, host: &str) -> Response<Body> {
    let request = Request::get(path).header("host", host).body(Body::empty()).unwrap();
    server.clone().oneshot(request).await.unwrap()
}

pub async fn body(response: Response<Body>) -> Vec<u8> {
    to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec()
}

pub async fn get<T: DeserializeOwned>(server: &Router, path: &str) -> T {
    let response = request(server, path, "localhost").await;
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    serde_json::from_slice(&body(response).await).unwrap()
}

/// The ID that the server gives the project at `path` in its storage.
pub async fn id_of(server: &Router, path: &str) -> String {
    let projects: Vec<ProjectEntry> = get(server, "/api/projects").await;
    let project = projects.into_iter().find(|project| project.path == path);
    project.unwrap_or_else(|| panic!("no project at {path}")).id
}

/// The ID of the project at [`PROJECT`].
pub async fn project_id(server: &Router) -> String {
    id_of(server, PROJECT).await
}

/// Where the server has what there is to know about the project at `path` in its storage.
pub async fn url_of(server: &Router, path: &str) -> String {
    format!("/api/project?project={}", id_of(server, path).await)
}

/// The same for the project at [`PROJECT`].
pub async fn project_url(server: &Router) -> String {
    url_of(server, PROJECT).await
}

pub async fn get_scene_of(server: &Router, drawing: &str) -> (Scene, Position) {
    let path = format!("/api/scene?project={}&drawing={drawing}", project_id(server).await);
    let response = request(server, &path, "localhost").await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    let header = |name| headers[name].to_str().unwrap().to_owned();
    let position = Position {
        instance: header(INSTANCE_HEADER),
        revision: header(REVISION_HEADER).parse().unwrap(),
    };
    (Scene::decode(&body(response).await).unwrap(), position)
}

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The IDs of the project at [`PROJECT`], by the addresses of the servers that gave them.
static LISTENING: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Starts a server that can be connected to, and gives its address.
pub async fn listen(server: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    // Whoever connects needs the ID, and only has the address.
    let listed = request(&server, "/api/projects", "localhost").await;
    let projects: Vec<ProjectEntry> =
        serde_json::from_slice(&body(listed).await).unwrap_or_default();
    if let Some(project) = projects.into_iter().find(|project| project.path == PROJECT) {
        let mut listening = LISTENING.lock().unwrap();
        listening.get_or_insert_default().insert(address.clone(), project.id);
    }
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    address
}

/// Connects as a page with this origin would, for the project at [`PROJECT`].
pub async fn connect(address: &str, origin: Option<&str>) -> Result<Socket, u16> {
    let id = LISTENING.lock().unwrap().as_ref().and_then(|ids| ids.get(address).cloned());
    let url = format!("ws://{address}/api/live?project={}", id.unwrap_or_default());
    let mut request = url.into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("origin", origin.parse().unwrap());
    }
    match connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => Err(response.status().into()),
        Err(error) => panic!("{error}"),
    }
}

/// The next message that is not a ping.
pub async fn receive(socket: &mut Socket) -> Message {
    let next = async {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Ping(_) | Message::Pong(_) => {}
                message => return message,
            }
        }
    };
    timeout(LONG, next).await.expect("a message in time")
}

pub async fn receive_message(socket: &mut Socket) -> ServerMessage {
    match receive(socket).await {
        Message::Text(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("{other:?}"),
    }
}

pub async fn send(socket: &mut Socket, message: &ClientMessage) {
    let text = serde_json::to_string(message).unwrap();
    socket.send(Message::Text(text.into())).await.unwrap();
}

pub async fn watch_drawing(socket: &mut Socket, drawing: &str, position: &Position) {
    let (drawing, position) = (drawing.to_owned(), position.clone());
    send(socket, &ClientMessage::Watch { drawing, position }).await;
}
