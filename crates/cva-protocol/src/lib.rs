//! What a server and its viewers send each other.
//!
//! Everything is JSON, except scenes and the changes to them, which are in the transfer formats of
//! `cva-scene`. The server has these requests, whose parameters are in the query:
//!
//! | Request | Parameters | Response |
//! |---|---|---|
//! | `GET /api/session` | | [`SessionInfo`] |
//! | `GET /api/projects` | | A list of [`ProjectEntry`] |
//! | `GET /api/project` | `project` | [`ProjectInfo`] |
//! | `GET /api/scene` | `project`, `drawing` | A scene |
//! | `GET /api/item` | `project`, `drawing`, `item` | [`ItemInfo`] |
//! | `GET /api/symbols` | `project`, `search` | A list of [`SymbolInfo`] |
//! | `GET /api/preview` | `project`, `item` | A scene |
//! | `GET /api/live` | `project` | A WebSocket |
//! | `POST /api/renew` | `connection` | Nothing, with the status 204 |
//!
//! `project` is a [`ProjectEntry::id`], `drawing` a [`DrawingInfo::id`], and `item` the UUID of
//! something on a sheet. The [`Position`] of a scene is in the headers [`INSTANCE_HEADER`] and
//! [`REVISION_HEADER`]. `connection` is the ID of a [`ServerMessage::Connection`]. Errors have
//! another status than these, and an [`ErrorInfo`].
//!
//! A project is only known by its ID, which says nothing about where it is. If the server does not
//! know an ID, the status is 404. A server without a catalog only keeps IDs until it stops, so a
//! viewer can get this for a project that it had open, and then has to start from the list of
//! projects again. A server with a catalog keeps them for good, and a viewer that gets this there
//! must not take the project at the same path for its own. [`SessionInfo::project_ids_last`] says
//! which it is. Files of a project are named by their paths from its directory, with `/`
//! between the steps. One that the project shares with others, where a server allows that, can
//! start with `../`.
//!
//! Items, symbols, and previews can only be requested where projects can be edited. `search` is
//! what somebody typed to find a symbol in the libraries of the project and of the server: words
//! that all have to be in its name, keywords, or description. The best 100 come first in the list.
//! The `item` for a preview is a [`NewItem`] as JSON. The scene shows a sheet that only has this.
//!
//! # Following a project
//!
//! On the WebSocket, the server first sends since when all about the
//! [project](ServerMessage::Project) but its scenes is as it is now, and again each time that
//! changes. If what a viewer has is older, it requests the [`ProjectInfo`] again. To follow a
//! drawing, it:
//!
//! 1. Requests its scene.
//! 2. Sends [`Watch`](ClientMessage::Watch) with the position it got with that.
//! 3. Applies the changes that come as [binary messages](SceneUpdate), in the order they come. The
//!    server starts with those since that position, so none are missed.
//!
//! If the server answers [`Reload`](ServerMessage::Reload), it has forgotten that position or too
//! much has changed since, and the viewer starts over. The same steps work after the connection was
//! lost: with the last position it has, a viewer can skip the first.
//!
//! # Editing
//!
//! If the user is [allowed](Permission) to, a viewer can send [commands](ClientMessage::Command) on
//! the same WebSocket. The server carries out those of all viewers one after another, and answers
//! each with [`Done`](ServerMessage::Done) or [`Rejected`](ServerMessage::Rejected). It can reject
//! one at once while others before it still wait for their turn. Before it says
//! that a command is done, it sends what that changed in the drawings that the viewer follows, or
//! that these have to be loaded again. So a viewer can show what it expects of a command until it
//! gets the answer.
//!
//! What is done is not lost if the server stops, unless a [problem](ProjectInfo::problems) says
//! that it cannot be kept. But it is only in the project's files once it is
//! [saved](Command::Save).
//!
//! If the connection is lost, the viewer does not know what came of the commands that were not
//! answered. It connects again and sends them again, in the same order and with the same IDs. The
//! server does not carry out those again that were done, as long as they are among the last 1,000
//! of the project.
//!
//! A viewer can wait for the answers to 16 commands at a time. The server does not read further
//! messages before it has answered one of them.
//!
//! # Limits
//!
//! A server closes the connection if a message is not one of these, is larger than 16 KiB, or
//! 1 MiB if the user is allowed to edit, or asks to follow more than 64 drawings at the same time.
//! It also does if a viewer does not answer pings for about a minute; browsers answer them by
//! themselves.

use {
    serde::{Deserialize, Serialize},
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
    },
};

/// The version of the protocol. Viewers only work with servers of the same version.
pub const PROTOCOL_VERSION: u32 = 5;

/// The header with the [instance](Position::instance) of a scene.
pub const INSTANCE_HEADER: &str = "cirtoverria-instance";

/// The header with the [revision](Position::revision) of a scene.
pub const REVISION_HEADER: &str = "cirtoverria-revision";

/// What a server says about itself and what its user can do.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// The server's [`PROTOCOL_VERSION`].
    pub protocol_version: u32,

    /// Whether a project keeps its ID for good. If it does not, the server gives it another one
    /// when it is started again, and a viewer finds it by its [path](ProjectEntry::path) then.
    /// If it does, an ID that the server does not know is of a project that is gone, and what
    /// is at its path is another project.
    pub project_ids_last: bool,

    /// What the user can do.
    pub permissions: Vec<Permission>,

    /// Who the user is, on a server where users sign in. There, only somebody who is signed in
    /// gets this at all. `None` on a server where nobody signs in.
    pub user: Option<UserInfo>,
}

/// Somebody who is signed in.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    /// What tells them from the other users of the server, for good.
    pub id: String,

    /// What they are called, if the login server says so.
    pub name: Option<String>,

    /// Their address, if the login server says that it is theirs.
    pub address: Option<String>,

    /// When they have to sign in again at the latest, in seconds since 1970. That is when their
    /// session ends, or before, if the server does not believe their token for that long.
    pub session_ends: u64,

    /// Whether the server knows which groups they are in. If not, what is shared with a group is
    /// not for them, though they may be in it.
    pub groups_known: bool,
}

/// Something that a user can be allowed to do.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    /// See projects.
    View,

    /// Change projects, for all who have them open.
    Edit,

    /// Save the changes to the files of the project, or discard them.
    Save,
}

/// Why a request failed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    /// The reason, for people.
    pub error: String,
}

/// A project that can be opened.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEntry {
    /// What tells the project from all others. Viewers should not look into it.
    pub id: String,

    /// Where the project file is in the server's storage, for people. Nothing is asked for with
    /// it.
    pub path: String,

    /// The project's name.
    pub name: String,
}

/// A revision of a project.
#[derive(Clone, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    /// Tells revisions with the same number apart, as the numbers start over when a server opens
    /// the project again.
    pub instance: String,

    /// The number. It only rises.
    pub revision: u64,
}

/// What there is to know about an open project, besides its scenes.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    /// The revision that this is.
    #[serde(flatten)]
    pub position: Position,

    /// The project's name.
    pub name: String,

    /// Why the project, or a schematic that could be read before, could not be loaded when it last
    /// changed, or `null`. All else is then from before that.
    pub error: Option<String>,

    /// What went wrong while the project was loaded, for people. The rest of it did load.
    pub problems: Vec<String>,

    /// The files with changes that are not [saved](Command::Save), as paths from the directory of
    /// the project.
    pub unsaved: Vec<String>,

    /// Those of them that somebody else has changed there since, such as with KiCad. Saving has to
    /// overwrite that, or the changes here have to be [discarded](Command::Discard).
    pub conflicts: Vec<String>,

    /// The files with changes that the server has set aside, named like those of `unsaved`. They
    /// were not saved when the project was last open, and the files in the storage are others than
    /// those that they were made to. So they may be changes to another project, and are not in
    /// what is shown.
    ///
    /// As long as there are any, nothing can be edited. Somebody has to
    /// [restore](Command::Restore) or [discard](Command::Discard) them first.
    pub set_aside: Vec<String>,

    /// What there is to see: the sheets of the schematic, in the order of their pages, and then the
    /// board, if there is one.
    pub drawings: Vec<DrawingInfo>,
}

/// What a user can see and change about an item on a sheet, besides where it is.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemInfo {
    /// The revision that this is from.
    #[serde(flatten)]
    pub position: Position,

    /// What it is, such as `symbol`, `sheet`, `label`, `text`, or `wire`. There can be more.
    pub kind: String,

    /// Its text, or the name in a label, as [`Edit::SetText`] changes it. `null` if it has none.
    pub text: Option<String>,

    /// Its fields, as [`Edit::SetField`] changes them. The reference is that in the use of the
    /// sheet that was asked for.
    pub fields: Vec<FieldInfo>,
}

/// A field of an item.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldInfo {
    /// The field's name.
    pub name: String,

    /// Its text, with variables as they are written.
    pub value: String,
}

/// Something in a project that is drawn: a sheet of its schematic, or its board.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingInfo {
    /// What tells the drawing from others of the project. Viewers should not look into it.
    pub id: String,

    /// The name to show.
    pub name: String,

    /// The path of the file from the directory of the project.
    pub file: String,

    /// The width and height of the page in millimeters, or `null` if the file could not be read.
    pub size: Option<[f64; 2]>,

    /// What kind of drawing it is, and what there is to know about those of that kind.
    #[serde(flatten)]
    pub kind: DrawingKind,
}

/// The kind of a [drawing](DrawingInfo).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DrawingKind {
    /// One use of a sheet. If a design uses a file several times, each use is a sheet of its own.
    Sheet {
        /// The page number, which can be any text.
        page: String,

        /// The ID of the sheet that this one is in, or `null` for a top-level sheet.
        parent: Option<String>,
    },

    /// The board.
    Board,
}

/// What a viewer sends on the WebSocket, as text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum ClientMessage {
    /// Follow a drawing, whose scene the viewer has. This replaces an earlier one for the same
    /// drawing.
    Watch {
        /// The [`DrawingInfo::id`].
        drawing: String,

        /// The position of the scene.
        #[serde(flatten)]
        position: Position,
    },

    /// Stop following a drawing.
    Unwatch {
        /// The [`DrawingInfo::id`].
        drawing: String,
    },

    /// Do something to the project.
    Command {
        /// A random UUID that tells this command from all others.
        id: String,

        /// A random UUID that the viewer keeps for as long as the user can undo what they did.
        /// Undo and redo are for the commands with the same one. It is not sent to others.
        author: String,

        /// What to do.
        command: Command,
    },
}

/// Something to do to a project.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum Command {
    /// Change a sheet. If the design uses its file several times, all of these change, except for
    /// what is different in each, such as references.
    Edit {
        /// The [`DrawingInfo::id`] of the use of the sheet that the user sees.
        drawing: String,

        /// The change.
        edit: Edit,
    },

    /// Give symbols references, such as `R1` instead of `R?`.
    Annotate {
        /// The [`DrawingInfo::id`] of a sheet whose symbols these are, or `null` for all sheets.
        drawing: Option<String>,

        /// Whether symbols that have references already get new ones.
        reset: bool,
    },

    /// Take back the last edit of the same author that was not taken back yet. If somebody has
    /// changed the same thing since, this is rejected, and the next one is for the edit before
    /// that. This cannot go back to before the project was loaded, which also happens when others
    /// change its files.
    Undo,

    /// Do again what the last [`Undo`](Self::Undo) took back, unless the author has edited
    /// something since.
    Redo,

    /// Write all changes to the files of the project. This is rejected if there are
    /// [conflicts](ProjectInfo::conflicts) other than those to overwrite.
    ///
    /// Schematics are saved in the format of the newest KiCad that the server knows. Once somebody
    /// edits a project from KiCad 7 or before, all of its files have changes to save.
    Save {
        /// The files with conflicts to write anyway, as [`ProjectInfo::conflicts`] names them.
        /// What others did there is lost.
        overwrite: Vec<String>,
    },

    /// Forget all changes that are not saved, whoever made them, and load the project again.
    /// Those that are [set aside](ProjectInfo::set_aside) are forgotten too.
    Discard,

    /// Take the changes that are [set aside](ProjectInfo::set_aside) for changes to this project.
    /// They are not saved then, with [conflicts](ProjectInfo::conflicts) for the files that
    /// somebody else has changed. This is rejected if nothing is set aside.
    Restore,
}

/// A change to a sheet.
///
/// Items are named by their UUIDs, which are the IDs of those in scenes. Positions and distances
/// are `[x, y]` in the units of the sheet's scene.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum Edit {
    /// Move items. Groups stand for what is in them.
    Move {
        /// The items.
        items: Vec<String>,

        /// How far.
        by: [i32; 2],

        /// Whether what is connected to the items stays so: wires get longer or shorter, and labels
        /// at their ends come along.
        keep_connected: bool,
    },

    /// Delete items. Groups stand for themselves and what is in them.
    Delete {
        /// The items.
        items: Vec<String>,
    },

    /// Add items.
    Add {
        /// The items.
        items: Vec<NewItem>,
    },

    /// Turn items around the middle of all of them, or a single one around its own position. Wires
    /// at them stay where they are.
    Turn {
        /// The items.
        items: Vec<String>,

        /// How to turn them.
        turn: Turn,
    },

    /// Change a field of a symbol, sheet, or label.
    SetField {
        /// The item.
        item: String,

        /// The name of the field.
        name: String,

        /// Its new value. A field that the item does not have is added. With `null`, it is removed.
        value: Option<String>,
    },

    /// Change a text, the text in a box or in a cell of a table, or the name in a label.
    SetText {
        /// The item, or the cell.
        item: String,

        /// The new text.
        text: String,
    },
}

/// A way to turn something.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Turn {
    /// By 90 degrees, counterclockwise.
    Left,

    /// By 90 degrees, clockwise.
    Right,

    /// Mirrored, so that left and right change places.
    Sideways,

    /// Mirrored, so that top and bottom change places.
    UpsideDown,
}

/// What a label is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LabelKind {
    /// One for its sheet only.
    Local,

    /// One that is the same on all sheets.
    Global,

    /// One that is a pin of its sheet, where that is used.
    Hierarchical,
}

/// How a symbol is mirrored.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mirror {
    /// Top and bottom have changed places.
    X,

    /// Left and right have changed places.
    Y,
}

/// A symbol in a library.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolInfo {
    /// The name of the library.
    pub library: String,

    /// The name of the symbol in the library.
    pub name: String,

    /// What it is, in one line.
    pub description: String,

    /// How many units it has. Each is placed on its own.
    pub units: u32,
}

/// Something to add to a sheet, with a random UUID as its ID.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum NewItem {
    /// A wire.
    Wire {
        /// Its ID.
        id: String,

        /// Where it starts.
        start: [i32; 2],

        /// Where it ends.
        end: [i32; 2],
    },

    /// A bus.
    Bus {
        /// Its ID.
        id: String,

        /// Where it starts.
        start: [i32; 2],

        /// Where it ends.
        end: [i32; 2],
    },

    /// A line that connects nothing.
    Line {
        /// Its ID.
        id: String,

        /// Where it starts.
        start: [i32; 2],

        /// Where it ends.
        end: [i32; 2],
    },

    /// A dot that joins wires which cross. Where wires end on others, dots are added without this.
    Junction {
        /// Its ID.
        id: String,

        /// Where it is.
        position: [i32; 2],
    },

    /// A marker for a pin that is left open on purpose.
    NoConnect {
        /// Its ID.
        id: String,

        /// Where it is.
        position: [i32; 2],
    },

    /// A label for a wire or bus, or a hierarchical one for a pin of the sheet.
    Label {
        /// Its ID.
        id: String,

        /// What it is.
        kind: LabelKind,

        /// The name.
        text: String,

        /// What it is attached to.
        position: [i32; 2],

        /// In which direction from there its text is: 0 is to the right, 90 up, 180 to the left,
        /// and 270 down.
        rotation: i32,
    },

    /// A symbol, without a number in its reference.
    Symbol {
        /// Its ID.
        id: String,

        /// The [library](SymbolInfo::library) that it is from.
        library: String,

        /// Its [name](SymbolInfo::name) there.
        name: String,

        /// Which of its units, from 1.
        unit: u32,

        /// Where it is.
        position: [i32; 2],

        /// By how many degrees it is turned counterclockwise: 0, 90, 180, or 270.
        rotation: i32,

        /// How it is mirrored after that, if it is.
        mirror: Option<Mirror>,
    },
}

/// What a server sends on the WebSocket, as text.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum ServerMessage {
    /// The last revision in which something about the project changed, other than its scenes. A
    /// [`ProjectInfo`] from before it, or of another [instance](Position::instance), is out of
    /// date.
    Project(Position),

    /// The viewer has to request the scene of a drawing again. The server no longer follows it for
    /// the viewer.
    Reload {
        /// The [`DrawingInfo::id`].
        drawing: String,
    },

    /// A drawing that the viewer follows is no longer in the project.
    Gone {
        /// The [`DrawingInfo::id`].
        drawing: String,
    },

    /// A command was carried out, or had been before.
    Done {
        /// The ID of the command.
        id: String,

        /// A revision with what the command did. The viewer already got what changed until then in
        /// the drawings that it follows.
        revision: u64,
    },

    /// A command was not carried out, and nothing has changed. Only a [`Save`](Command::Save) can
    /// have written some of the files, and others not.
    Rejected {
        /// The ID of the command.
        id: String,

        /// The reason, for people.
        error: String,
    },

    /// The first message on a server where users sign in. The connection only lasts if the
    /// viewer renews it, with a request for `/api/renew` that names it. That request shows that
    /// the user still has a session, which the connection alone does not.
    Connection {
        /// What the connection is renewed by. Whoever knows it can keep it open.
        id: String,

        /// How many seconds to let pass between two such requests, and before the first. The
        /// server waits some time longer before it ends the connection.
        renew_every: u64,
    },

    /// The session of the user has ended, or the connection was not renewed in time. The server
    /// closes the connection after this. Whether the user has to sign in shows when the viewer
    /// next asks for something: the status is 401 then.
    SignInAgain,

    /// The user may no longer use this. The server closes the connection after this, and the
    /// viewer must not connect again by itself.
    NoLongerAllowed {
        /// The reason, for people.
        error: String,
    },
}

/// A change to the scene of a drawing, which a server sends as a binary message: the length of
/// [`UpdateHeader`] as JSON, in four bytes with the lowest first, the header, and the change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SceneUpdate<'a> {
    /// What the change is for.
    pub header: UpdateHeader,

    /// The change, as `SceneChange::encode` in `cva-scene` makes it.
    pub change: &'a [u8],
}

/// What a [`SceneUpdate`] is for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateHeader {
    /// The [`DrawingInfo::id`].
    pub drawing: String,

    /// The change is for the scene as it was from this revision on, until
    /// [`revision`](Self::revision).
    pub from: u64,

    /// The revision that the change leads to.
    pub revision: u64,
}

/// A message that is not a [`SceneUpdate`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidUpdate;

impl Display for InvalidUpdate {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("not an update of a scene")
    }
}

impl Error for InvalidUpdate {}

impl<'a> SceneUpdate<'a> {
    /// Turns the update into a message.
    pub fn encode(&self) -> Vec<u8> {
        let header = serde_json::to_vec(&self.header).expect("text and numbers are valid JSON");
        let length = u32::try_from(header.len()).expect("IDs of drawings are less than 4 GB");
        [&length.to_le_bytes(), header.as_slice(), self.change].concat()
    }

    /// Reads what [`encode`](Self::encode) wrote.
    pub fn decode(message: &'a [u8]) -> Result<Self, InvalidUpdate> {
        let (length, rest) = message.split_first_chunk().ok_or(InvalidUpdate)?;
        let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| InvalidUpdate)?;
        let (header, change) = rest.split_at_checked(length).ok_or(InvalidUpdate)?;
        let header = serde_json::from_slice(header).map_err(|_| InvalidUpdate)?;
        Ok(Self { header, change })
    }
}
