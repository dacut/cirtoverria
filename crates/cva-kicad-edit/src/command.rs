//! What people can do to a project.

use {
    cva_kicad_common::{Point, Uuid},
    cva_kicad_schematic::{InstancePath, LineKind},
    std::{error::Error, fmt},
};

/// A command, and who gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// Tells this command from all others. It should be random, as the IDs of items that the
    /// command makes besides those it names, such as junctions, come from it.
    ///
    /// Giving a command again does nothing, as long as it is one of the last 4,096. After that, it
    /// is a new command, so whoever sends one again after a long time has to find out in another
    /// way whether it arrived.
    pub id: Uuid,

    /// Whose command this is. Undo and redo are for each author on their own.
    pub author: Uuid,

    /// What to do.
    pub command: Command,
}

/// Something to do to a project.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Changes a sheet.
    Edit {
        /// The use of the sheet that the author sees. If its file is used by several sheets, all of
        /// them change, except for what is different in each, such as references.
        sheet: InstancePath,

        /// The change.
        edit: Edit,
    },

    /// Takes back the author's last edit that was not taken back yet. If this is rejected, the next
    /// one is for the edit before that. The same goes for [`Redo`](Self::Redo).
    Undo,

    /// Does again what the author's last [`Undo`](Self::Undo) took back, unless they have changed
    /// something else since.
    Redo,

    /// Forgets what the author could undo and do again, such as when they are gone for good. This
    /// is a command so that what comes after it does the same whenever the commands are repeated.
    Forget,
}

/// A change to a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Moves items. Groups stand for what is in them.
    Move {
        /// The items.
        items: Vec<Uuid>,

        /// How far.
        by: Point,

        /// Whether what is connected to the items stays so: wires get longer or shorter, and labels
        /// at their ends come along.
        keep_connected: bool,
    },

    /// Deletes items. Groups stand for themselves and what is in them.
    Delete {
        /// The items.
        items: Vec<Uuid>,
    },

    /// Adds items. Lines without a length are left out.
    Add {
        /// The items.
        items: Vec<NewItem>,
    },

    /// Changes a field of a symbol, sheet, or label. As in KiCad, this is possible if it is locked,
    /// since that only keeps it from being moved or deleted.
    SetField {
        /// The item.
        item: Uuid,

        /// The name of the field. If the item has several with this name, none is changed, since
        /// it is not clear which is meant.
        name: String,

        /// Its new value. A field that the item does not have is added. With `None`, it is removed.
        value: Option<String>,
    },

    /// Changes a text, the text in a box or in a cell of a table, or the name in a label. In names,
    /// a slash is written as `{slash}`, as in KiCad.
    SetText {
        /// The item, or the cell.
        item: Uuid,

        /// The new text.
        text: String,
    },
}

/// Something to add to a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum NewItem {
    /// A wire, a bus, or a graphic line.
    Line {
        /// Its ID, which has to be a new one.
        id: Uuid,

        /// What it is.
        kind: LineKind,

        /// Where it starts.
        start: Point,

        /// Where it ends.
        end: Point,
    },

    /// A dot that joins wires which cross. Where wires end on others, dots are added without this,
    /// and one that joins nothing is removed again.
    Junction {
        /// Its ID, which has to be a new one.
        id: Uuid,

        /// Where it is.
        position: Point,
    },

    /// A marker for a pin that is left open on purpose.
    NoConnect {
        /// Its ID, which has to be a new one.
        id: Uuid,

        /// Where it is.
        position: Point,
    },
}

/// Why a command was not carried out. Nothing has changed then.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Rejection {
    /// The project has no such sheet, or not any longer.
    NoSuchSheet,

    /// The sheet has no such item. Mostly, somebody else has just deleted it.
    NoSuchItem(Uuid),

    /// An item to add has no ID, or one that something has or had. What is gone can come back.
    ///
    /// Those of version 8 are never free. Pins that a file gives no ID have such, and so has what
    /// commands make besides what they add. Random ones are of version 4.
    IdTaken(Uuid),

    /// The item is locked.
    Locked(Uuid),

    /// Something would be farther away than coordinates can say.
    TooFar,

    /// This would take too much:
    ///
    /// - The list of all uses of sheets would take more memory than is
    ///   [allowed](crate::Document::with_max_hierarchy_bytes).
    /// - The wires around what changes would become more than 100,000 new parts.
    /// - The symbols on the sheet have more than 200,000 pins.
    TooLarge,

    /// The item has no such field or text, or it cannot have this value. This says why.
    NotAllowed(&'static str),

    /// There is nothing of the author's to undo or redo.
    NothingLeft,

    /// It cannot be undone or redone, since somebody has changed this item since. The next one
    /// goes on with what came before.
    ChangedSince(Uuid),
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchSheet => f.write_str("the sheet is no longer there"),
            Self::NoSuchItem(_) => f.write_str("the item is no longer there"),
            Self::IdTaken(id) => write!(f, "something else has or had the ID {id}"),
            Self::Locked(_) => f.write_str("the item is locked"),
            Self::TooFar => f.write_str("that is too far away"),
            Self::TooLarge => f.write_str("the project would become too large"),
            Self::NotAllowed(reason) => f.write_str(reason),
            Self::NothingLeft => f.write_str("there is nothing left to undo or redo"),
            Self::ChangedSince(_) => f.write_str("somebody has changed the same item since"),
        }
    }
}

impl Error for Rejection {}
