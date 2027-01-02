//! Following projects.

use {
    crate::{
        Server,
        api::{self, Parameters, ProjectQuery, host, parameters},
        commands::{action, read_id, wanted_symbols},
        error::ApiError,
        open::OpenProject,
        renewal::{Life, RENEW_EVERY},
        symbols::{Definitions, Symbols},
        task::{Answer, Work},
    },
    axum::{
        extract::{
            State, WebSocketUpgrade,
            ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
        },
        http::{Extensions, HeaderMap, StatusCode, header},
        response::Response,
    },
    cva_kicad_common::Uuid,
    cva_live::{DrawingChanges, LiveProject, Position},
    cva_protocol::{ClientMessage, SceneUpdate, ServerMessage, UpdateHeader, UserInfo},
    std::{
        collections::{BTreeMap, VecDeque},
        future::{pending, ready},
        ops::Bound,
        sync::Arc,
        time::Duration,
    },
    tokio::{
        select,
        sync::{
            Semaphore,
            mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        },
        time::{MissedTickBehavior, interval, timeout},
    },
};

/// The most bytes in a message from a viewer that can only look at projects.
const MAX_MESSAGE_BYTES: usize = 16 << 10;

/// The same for one that can edit them. That is enough to move about 25,000 items at once.
const MAX_COMMAND_BYTES: usize = 1 << 20;

/// How many answers to commands a viewer can wait for at the same time.
const MAX_WAITING: usize = 16;

/// The most drawings that a viewer can follow at the same time.
const MAX_WATCHED: usize = 64;

/// How often to check that a viewer is still there.
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// How many of these checks in a row a viewer can leave without any answer.
const MAX_UNANSWERED: u32 = 3;

/// How long a viewer can take to accept a message.
const TIMEOUT: Duration = Duration::from_secs(60);

/// How long a viewer can take to close a connection that the server ends with a reason.
const CLOSING: Duration = Duration::from_secs(5);

pub(crate) async fn live(
    State(server): State<Server>,
    query: Parameters<ProjectQuery>,
    headers: HeaderMap,
    extensions: Extensions,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    // Browsers let any page open a WebSocket to anywhere, and say which page it is.
    if !is_own_page(&headers, server.https) {
        let message = "only the server's own pages can use this";
        return Err(ApiError::new(StatusCode::FORBIDDEN, message));
    }
    let upgrade = upgrade.map_err(|error| ApiError::new(error.status(), error.body_text()))?;
    let Ok(place) = server.viewers.clone().try_acquire_owned() else {
        let message = "too many viewers are connected; try again later";
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, message));
    };
    let project = server.projects.open(&parameters(query)?.project).await?;
    let path = project.path().to_owned();
    // Where users sign in, the connection belongs to who opened it, and has to be renewed.
    let life = extensions.get::<UserInfo>().map(|user| server.renewals.open(user)).transpose()?;
    let max_bytes = if server.can_edit { MAX_COMMAND_BYTES } else { MAX_MESSAGE_BYTES };
    let upgrade = upgrade.max_message_size(max_bytes).max_frame_size(max_bytes);
    Ok(upgrade.on_upgrade(move |socket| async move {
        let _place = place;
        let (answers, answered) = unbounded_channel();
        let commands = Commands {
            room: server.can_edit.then_some(server.command_room),
            symbols: server.symbols,
            path,
            answers,
            answered,
            waiting: 0,
            unsent: VecDeque::new(),
        };
        // There is nobody left to tell of an error.
        let _ = Viewer { socket, project, view: View::default(), commands, life }.run().await;
    }))
}

/// Whether a request is from a page of this server, or not from a browser. With HTTPS, a page that
/// came with HTTP could be from anybody on the way.
pub(crate) fn is_own_page(headers: &HeaderMap, https: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let scheme = if https { "https://" } else { "http://" };
    let origin = origin.to_str().ok().and_then(|origin| origin.strip_prefix(scheme));
    match (origin, host(headers)) {
        (Some(origin), Some(host)) => origin.eq_ignore_ascii_case(host),
        _ => false,
    }
}

/// The connection to a viewer is no longer of use.
struct Closed;

/// Somebody who follows a project.
struct Viewer {
    socket: WebSocket,
    project: OpenProject,
    view: View,
    commands: Commands,

    /// How long the connection lasts, if not for as long as the viewer likes.
    life: Option<Life>,
}

/// Waits until a connection has to end, which one without a [`Life`] never has to.
async fn ended(life: &mut Option<Life>) -> ServerMessage {
    match life {
        Some(life) => life.ended().await,
        None => pending().await,
    }
}

/// The commands of a viewer.
struct Commands {
    /// How many more bytes the commands of all viewers can have, or `None` if nobody can edit
    /// anything.
    room: Option<Arc<Semaphore>>,

    /// The libraries that new symbols are from, and the path of the project.
    symbols: Symbols,
    path: String,

    answers: UnboundedSender<Answer>,
    answered: UnboundedReceiver<Answer>,

    /// How many are handed over but not answered yet.
    waiting: usize,

    /// The answers that the viewer does not have yet.
    unsent: VecDeque<Answer>,
}

impl Commands {
    /// Hands over a command, or answers why that cannot be. `bytes` is the length of the message.
    ///
    /// If it adds a symbol, this waits for its definition. The viewer's next command has to wait as
    /// well, as it can be for that symbol.
    async fn receive(&mut self, message: Command, bytes: usize, project: &mut OpenProject) {
        let Command { id, author, command } = message;
        let definitions = match &self.room {
            Some(_) => self.symbols.definitions(&self.path, wanted_symbols(&command)).await,
            None => Ok(Definitions::default()),
        };
        let work = || {
            let room = self.room.clone().ok_or("nothing can be edited here")?;
            let author = read_id(&author)?;
            let definitions = definitions.map_err(|error| error.message)?;
            let action = action(command, &project.latest().live, &definitions)?;
            let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
            let room = room.try_acquire_many_owned(bytes);
            let room = room.map_err(|_| "the server is busy; try again later")?;
            Ok(Work { id, author, action, answers: self.answers.clone(), _room: room })
        };
        match work() {
            Ok(work) => {
                self.waiting += 1;
                project.send(work);
            }
            Err(error) => self.unsent.push_back(Answer { id, result: Err(error) }),
        }
    }

    /// Whether the viewer has so many without an answer that it has to wait before it can send
    /// more.
    fn is_full(&self) -> bool {
        self.waiting + self.unsent.len() >= MAX_WAITING
    }

    /// The next answer, unless the viewer first has to get what that command changed.
    fn next_message(&mut self, view: &View, project: &LiveProject) -> Option<Message> {
        if let Ok(revision) = self.unsent.front()?.result
            && !view.is_up_to(revision, project)
        {
            return None;
        }
        let Answer { id, result } = self.unsent.pop_front()?;
        let id = id.to_string();
        Some(text(&match result {
            Ok(revision) => ServerMessage::Done { id, revision },
            Err(error) => ServerMessage::Rejected { id, error },
        }))
    }
}

/// A [`ClientMessage::Command`] whose ID could be read.
struct Command {
    id: Uuid,
    author: String,
    command: cva_protocol::Command,
}

/// What a viewer has of a project.
#[derive(Default)]
struct View {
    /// The [`info_revision`](LiveProject::info_revision) that the viewer was last told of.
    info_revision: Option<u64>,

    /// Whether that was the last message about the project. Then it is a drawing's turn.
    was_info: bool,

    /// The drawings that the viewer follows, by ID, with the last position it has of each.
    watched: BTreeMap<String, Position>,

    /// The drawing that the last message about one was for. The next is for one that comes after
    /// it, so that a drawing that changes all the time does not hold up the others.
    last_drawing: String,
}

impl Viewer {
    async fn run(mut self) -> Result<(), Closed> {
        let mut pings = interval(PING_INTERVAL);
        pings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Not how long the viewer was silent, since a slow one may still be busy with what it got.
        // That the server can still send says nothing: it only means that there is room for more on
        // the way.
        let mut unanswered = 0;
        if let Some(life) = &self.life {
            let (id, renew_every) = (life.id().to_owned(), RENEW_EVERY.as_secs());
            self.send(text(&ServerMessage::Connection { id, renew_every })).await?;
        }
        loop {
            // One at a time, so that the viewer is listened to in between, and so that a slow one
            // gets what is the latest by then.
            // The revision is not kept while the message is sent, which can take long.
            let latest = self.project.latest();
            let next = self.commands.next_message(&self.view, &latest.live);
            let next = next.or_else(|| self.view.next_message(&latest.live));
            drop(latest);
            let is_sending = next.is_some();
            if let Some(message) = next {
                self.send(message).await?;
            }
            select! {
                biased;
                // Before anything else of the viewer is listened to.
                message = ended(&mut self.life) => {
                    // Nothing can renew it from here on.
                    self.life = None;
                    return self.end(&message).await;
                }
                message = self.socket.recv(), if !self.commands.is_full() => {
                    unanswered = 0;
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            if let Some(command) = self.view.receive(&text)? {
                                let bytes = text.len();
                                self.commands.receive(command, bytes, &mut self.project).await;
                            }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Ok(Message::Binary(_) | Message::Close(_)) | Err(_)) | None => {
                            return Err(Closed);
                        }
                    }
                }
                Some(answer) = self.commands.answered.recv() => {
                    self.commands.waiting -= 1;
                    self.commands.unsent.push_back(answer);
                }
                // Nobody listens to a viewer that has to wait, so this would not hear the answer.
                _ = pings.tick(), if !self.commands.is_full() => {
                    if unanswered == MAX_UNANSWERED {
                        return Err(Closed);
                    }
                    unanswered += 1;
                    self.send(Message::Ping(Default::default())).await?;
                }
                () = ready(()), if is_sending => {}
                has_more = self.project.changed() => {
                    if !has_more {
                        return self.send(Message::Close(None)).await;
                    }
                }
            }
        }
    }

    /// Says why the connection ends, and closes it.
    async fn end(&mut self, reason: &ServerMessage) -> Result<(), Closed> {
        self.send(text(reason)).await?;
        self.send(Message::Close(None)).await?;
        // If the server went away while something of the viewer is unread, such as a sign of life,
        // the system would tell the viewer that the connection broke, and can drop the reason on
        // its way there. So this reads until the viewer has closed the connection too, as
        // RFC 6455 has it in section 7.1.1.
        let closed = async { while let Some(Ok(_)) = self.socket.recv().await {} };
        let _ = timeout(CLOSING, closed).await;
        Ok(())
    }

    async fn send(&mut self, message: Message) -> Result<(), Closed> {
        match timeout(TIMEOUT, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Closed),
        }
    }
}

impl View {
    /// Does what a message says, or gives the command that it is.
    fn receive(&mut self, text: &str) -> Result<Option<Command>, Closed> {
        match serde_json::from_str(text).map_err(|_| Closed)? {
            ClientMessage::Watch { drawing, position } => {
                // An instance that is not a UUID is none of this server's, so any other will do.
                let instance = position.instance.parse().unwrap_or_default();
                if self.watched.len() >= MAX_WATCHED && !self.watched.contains_key(&drawing) {
                    return Err(Closed);
                }
                self.watched.insert(drawing, Position { instance, revision: position.revision });
            }
            ClientMessage::Unwatch { drawing } => {
                self.watched.remove(&drawing);
            }
            ClientMessage::Command { id, author, command } => {
                // Without its ID, there is no way to answer.
                let id = read_id(&id).map_err(|_| Closed)?;
                return Ok(Some(Command { id, author, command }));
            }
        }
        Ok(None)
    }

    /// Whether the viewer has all that changed until `revision` in the drawings that it follows.
    fn is_up_to(&self, revision: u64, project: &LiveProject) -> bool {
        self.watched.iter().all(|(drawing, seen)| match project.changes_since(drawing, *seen) {
            Some(DrawingChanges::None) => true,
            Some(DrawingChanges::Steps(steps)) => {
                steps.first().is_none_or(|step| step.revision > revision)
            }
            Some(DrawingChanges::Reload) | None => false,
        })
    }

    /// The next thing that the viewer is missing of a project, if any. Afterwards, it counts as
    /// sent.
    fn next_message(&mut self, project: &LiveProject) -> Option<Message> {
        let drawing = self.next_drawing(project);
        let info_revision = project.info_revision();
        if self.info_revision != Some(info_revision) && !(self.was_info && drawing.is_some()) {
            (self.info_revision, self.was_info) = (Some(info_revision), true);
            let position = Position { revision: info_revision, ..project.position() };
            return Some(text(&ServerMessage::Project(api::position(position))));
        }

        let drawing = drawing?;
        self.was_info = false;
        self.last_drawing.clone_from(&drawing);
        let changes = project.changes_since(&drawing, self.watched[&drawing]);
        if let Some(DrawingChanges::Steps([step, ..])) = changes {
            let (from, revision) = (step.from, step.revision);
            let header = UpdateHeader { drawing: drawing.clone(), from, revision };
            let update = SceneUpdate { header, change: &step.change }.encode();
            self.watched.insert(drawing, Position { revision, ..project.position() });
            return Some(Message::Binary(update.into()));
        }

        // Until the viewer has the scene, there is nothing to follow.
        self.watched.remove(&drawing);
        let is_gone = changes.is_none();
        Some(text(&if is_gone {
            ServerMessage::Gone { drawing }
        } else {
            ServerMessage::Reload { drawing }
        }))
    }

    /// The first drawing after the last that is not as the viewer has it.
    fn next_drawing(&self, project: &LiveProject) -> Option<String> {
        let last = self.last_drawing.as_str();
        let later = self.watched.range::<str, _>((Bound::Excluded(last), Bound::Unbounded));
        let others = self.watched.range::<str, _>((Bound::Unbounded, Bound::Included(last)));
        let is_missing = |(drawing, seen): &(&String, &Position)| {
            project.changes_since(drawing, **seen) != Some(DrawingChanges::None)
        };
        later.chain(others).find(is_missing).map(|(drawing, _)| drawing.clone())
    }
}

fn text(message: &ServerMessage) -> Message {
    let text = serde_json::to_string(message).expect("what the protocol has is valid JSON");
    Message::Text(text.into())
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        cva_kicad_common::Uuid,
        cva_kicad_design::DesignOptions,
        cva_kicad_project::{LoadOptions, MemoryFiles, Project},
    };

    /// A project with drawings `a`, `b`, and `c`, all of which have this name and a wire of this
    /// length. They are so small that viewers load them again instead of getting a change.
    fn project(name: u64) -> cva_live::View {
        let (drawings, mut files) = (["a", "b", "c"], MemoryFiles::new());
        for drawing in drawings {
            let text = format!(
                r#"(kicad_sch (version 20261123) (generator "eeschema")
                    (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols)
                    (wire (pts (xy 0 0) (xy {name} 0))
                        (uuid "00000000-0000-0000-0000-000000000002")))"#
            );
            files.insert(drawing, text);
        }
        let roots = drawings.map(|drawing| {
            format!(r#"{{"uuid": "{}", "name": "{name}", "filename": "{drawing}"}}"#, Uuid::NIL)
        });
        let roots = roots.join(", ");
        files.insert(
            "p.kicad_pro",
            format!(r#"{{"schematic": {{"top_level_sheets": [{roots}]}}}}"#),
        );
        let project = Project::load(&files, "p.kicad_pro", &LoadOptions::default()).unwrap();
        cva_live::View::new(&project, &DesignOptions::default()).unwrap()
    }

    fn watch(view: &mut View, drawing: &str, position: Position) {
        let position = api::position(position);
        let message = ClientMessage::Watch { drawing: drawing.to_owned(), position };
        assert!(view.receive(&serde_json::to_string(&message).unwrap()).is_ok());
    }

    /// What the next message is about.
    fn next(view: &mut View, project: &LiveProject) -> String {
        let Some(Message::Text(text)) = view.next_message(project) else {
            return "nothing".to_owned();
        };
        match serde_json::from_str(&text).unwrap() {
            ServerMessage::Project(position) => format!("project {}", position.revision),
            ServerMessage::Reload { drawing } => drawing,
            ServerMessage::Gone { drawing } => format!("no {drawing}"),
            other => panic!("{other:?}"),
        }
    }

    /// All drawings get their turn, even if all of them and the project change before each message.
    #[test]
    fn taking_turns() {
        let first = LiveProject::new(Uuid([1; 16]), project(1));
        let mut view = View::default();
        assert_eq!(next(&mut view, &first), "project 1");
        assert_eq!(next(&mut view, &first), "nothing");
        for drawing in ["a", "b", "c", "d"] {
            watch(&mut view, drawing, first.position());
        }
        assert_eq!(next(&mut view, &first), "no d");
        assert_eq!(next(&mut view, &first), "nothing");

        let mut latest = first;
        let mut order = Vec::new();
        for name in 2..10 {
            latest = latest.updated(project(name)).unwrap();
            let message = next(&mut view, &latest);
            if !message.starts_with("project") {
                watch(&mut view, &message, latest.position());
            }
            order.push(message);
        }
        let project = |revision| format!("project {revision}");
        let expected = [
            project(2),
            "a".to_owned(),
            project(4),
            "b".to_owned(),
            project(6),
            "c".to_owned(),
            project(8),
            "a".to_owned(),
        ];
        assert_eq!(order, expected);

        // Then it catches up, and is told of the project once.
        let rest: Vec<_> = (0..4).map(|_| next(&mut view, &latest)).collect();
        assert_eq!(rest, [project(9).as_str(), "b", "c", "nothing"]);
    }
}
