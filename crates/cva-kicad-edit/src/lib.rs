//! Editing KiCad schematics, by several people at once.
//!
//! A [`Document`] is a project with one [`Command`] after another applied to it. Commands say what
//! somebody wants, such as to move some items by some distance, and not what the sheet looks like
//! afterwards. So what two people do at the same time mostly goes together: if they change
//! different things, both changes stay, and if they change the same thing, the later one does. To
//! change what somebody has just deleted is [rejected](Rejection).
//!
//! ```
//! use {
//!     cva_kicad_common::{Point, Uuid},
//!     cva_kicad_edit::{Command, Document, Edit, NewItem, Request},
//!     cva_kicad_project::{LoadOptions, MemoryFiles, Project},
//!     cva_kicad_schematic::{Item, LineKind},
//! };
//!
//! let schematic = r#"(kicad_sch (version 20261123) (generator "eeschema")
//!     (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!     (wire (pts (xy 10 10) (xy 30 10)) (uuid "00000000-0000-0000-0000-000000000001"))
//!     (sheet_instances (path "/" (page "1"))))"#;
//! let files: MemoryFiles =
//!     [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic)].into_iter().collect();
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! let sheet = project.hierarchy[0].path.clone();
//! let mut document = Document::new(project);
//!
//! // Someone draws a wire that ends on the other one. These IDs should be random.
//! let author = Uuid([1; 16]);
//! let wire = NewItem::Line {
//!     id: Uuid([2; 16]),
//!     kind: LineKind::Wire,
//!     start: Point::from_mm(20.0, 10.0),
//!     end: Point::from_mm(20.0, 30.0),
//! };
//! let command = Command::Edit { sheet, edit: Edit::Add { items: vec![wire] } };
//! document.apply(&Request { id: Uuid([3; 16]), author, command }).unwrap();
//!
//! // There is a dot where they meet, and all wires end at it.
//! let items = &document.project().schematics["demo.kicad_sch"].items;
//! assert_eq!(items.iter().filter(|item| matches!(item, Item::Line(_))).count(), 3);
//! assert_eq!(items.iter().filter(|item| matches!(item, Item::Junction(_))).count(), 1);
//!
//! let undo = Request { id: Uuid([4; 16]), author, command: Command::Undo };
//! document.apply(&undo).unwrap();
//! assert_eq!(document.project().schematics["demo.kicad_sch"].items.len(), 1);
//! ```
//!
//! # Undo
//!
//! Undo is for each author on their own: it reverses the last thing that they did, and leaves alone
//! what others have done since. If the same thing is now different from what the author left, it is
//! rejected. This goes by what is there, not by what happened in between: if somebody changed it
//! and changed it back, there is nothing to protect.
//!
//! # Wires
//!
//! After each edit, the wires around it are tidied by the rules of KiCad's editor. Wires in one
//! line are made one, and dots are added where three or more things connect, and removed where they
//! are of no use any longer. This is part of the edit, and undone with it.
//!
//! As in KiCad, a dot joins all wires at its place, and all buses there, and it is the same in all
//! uses of a sheet. So if a symbol has another unit in one of them, a dot that its pin needs there
//! is in the others as well.
//!
//! Dragging something leaves the netlist as it was, except for what it is put on. This goes by
//! KiCad's netlist, not by its dots: where wires or buses cross without a dot, anything else that
//! connects at the same place joins them, such as a label, a bus entry, or a no-connect marker. If
//! that is dragged away, it leaves a dot. If it is put there, it joins them as well, and there is a
//! dot if KiCad's editor would add one, which is not so for no-connect markers.
//!
//! A wire that gets longer bends where it runs into less that it is not connected to. If there is
//! something at both places where it can bend, it does connect to that, as nothing looks for a way
//! around it.
//!
//! If a symbol is put on a wire so that two of its pins are on it, the part between them is cut
//! out, so that the symbol is in the wire. What was attached to that part no longer is.
//!
//! # Symbols
//!
//! A new symbol comes with its definition from a library, which gets into the schematic, as in
//! KiCad. If there is another one with the same name already, such as from an older version of the
//! library, that stays as it is, and the new one gets a name such as `R_1`. New symbols have
//! references without a number, such as `R?`, until somebody [annotates](Command::Annotate) them.
//!
//! # Limits
//!
//! - Sheets can be changed, moved, and deleted, but not added yet.
//! - Sheets, text boxes, tables, images, and ellipses cannot be turned yet.
//! - Wires do not follow what is turned.
//! - Fields of symbols are where the library has them, and turn with the symbol. KiCad can also
//!   look for a better place for them.
//! - If a project does not allow references that were in use before, those that are given here are
//!   not added to the list of these in the project file.
//! - Each author can undo their last 200 edits, or fewer if these take a lot of memory, or those of
//!   all authors together.
//! - A sheet can only be edited if its symbols have no more than 200,000 pins.
//! - The units of a symbol do not share fields: if the value of one changes, the others keep
//!   theirs.
//! - References to other symbols in fields and texts, such as `${R1:VALUE}`, stay as they are.
//!   KiCad's dialogs turn `R1` into the ID of the symbol, and only this shows the value.
//! - Things connect where they are in exactly the same place. KiCad's editor also accepts dots that
//!   are 0.1 µm off a wire, which mostly matters for wires at odd angles, whose points are rounded.
//!
//! # Order
//!
//! There is one document, and whoever has it decides on the order of commands. The same commands in
//! the same order give the same document, including all IDs. Nothing here waits, reads a clock, or
//! makes up something random.

mod command;
mod cut;
mod document;
mod editor;
mod geometry;
mod place;
mod stretch;
mod tidy;
mod turn;
mod wires;

pub use {
    command::{Command, Edit, NewItem, Rejection, Request, Turn},
    document::{Applied, Document},
};
