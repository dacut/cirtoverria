//! The examples in `examples` are what is sent. Tests of the viewer read the same files.

use {
    cva_protocol::{
        ClientMessage, Command, DrawingInfo, DrawingKind, Edit, ErrorInfo, FieldInfo, ItemInfo,
        LabelKind, Mirror, NewItem, PROTOCOL_VERSION, Permission, Position, ProjectEntry,
        ProjectInfo, SceneUpdate, ServerMessage, SessionInfo, SymbolInfo, Turn, UpdateHeader,
        UserInfo,
    },
    serde::{Serialize, de::DeserializeOwned},
    serde_json::Value,
    std::fmt::Debug,
};

/// Checks that a value is written as in the example, and that the example is read as the value.
fn check<T: Debug + DeserializeOwned + PartialEq + Serialize>(value: &T, example: &str) {
    let json: Value = serde_json::from_str(example).unwrap();
    assert_eq!(serde_json::to_value(value).unwrap(), json);
    assert_eq!(&serde_json::from_str::<T>(example).unwrap(), value);
}

fn position() -> Position {
    Position { instance: "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10".to_owned(), revision: 7 }
}

fn project() -> ProjectInfo {
    let (root, board) = ("demo/demo.kicad_sch", "demo/demo.kicad_pcb");
    let drawing = |id: &str, name: &str, file: &str, size, kind| DrawingInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        file: file.to_owned(),
        size,
        kind,
    };
    let sheet = |page: &str, parent: Option<&str>| DrawingKind::Sheet {
        page: page.to_owned(),
        parent: parent.map(str::to_owned),
    };
    let child = format!("{root}/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e");
    ProjectInfo {
        position: position(),
        name: "demo".to_owned(),
        error: None,
        problems: vec!["demo/none.kicad_sch (used by demo/demo.kicad_sch) does not exist".into()],
        unsaved: vec!["demo.kicad_sch".to_owned()],
        conflicts: Vec::new(),
        set_aside: Vec::new(),
        // The IDs happen to have paths in them. The files are named from the project's directory.
        drawings: vec![
            drawing(root, "demo", "demo.kicad_sch", Some([297.0, 210.0]), sheet("1", None)),
            drawing(&child, "Power", "none.kicad_sch", None, sheet("2", Some(root))),
            drawing(board, "demo", "demo.kicad_pcb", Some([420.0, 297.0]), DrawingKind::Board),
        ],
    }
}

#[test]
fn responses() {
    let permissions = vec![Permission::View, Permission::Edit, Permission::Save];
    let mut session = SessionInfo {
        protocol_version: PROTOCOL_VERSION,
        project_ids_last: false,
        permissions,
        user: None,
    };
    check(&session, include_str!("examples/session.json"));
    session.user = Some(UserInfo {
        id: "5f0c6a1e-9b2d-4c3e-8f4a-1b2c3d4e5f60".to_owned(),
        name: Some("Ada Lovelace".to_owned()),
        address: None,
        session_ends: 1_800_028_800,
        groups_known: true,
    });
    session.project_ids_last = true;
    check(&session, include_str!("examples/session-signed-in.json"));
    let entry = ProjectEntry {
        id: "8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d".to_owned(),
        path: "demo/demo.kicad_pro".to_owned(),
        name: "demo".to_owned(),
    };
    check(&vec![entry], include_str!("examples/projects.json"));
    check(&project(), include_str!("examples/project.json"));
    let item = ItemInfo {
        position: position(),
        kind: "label".to_owned(),
        text: Some("RESET".to_owned()),
        fields: vec![FieldInfo { name: "Netclass".to_owned(), value: "Slow".to_owned() }],
    };
    check(&item, include_str!("examples/item.json"));
    let symbol = SymbolInfo {
        library: "Device".to_owned(),
        name: "R".to_owned(),
        description: "Resistor".to_owned(),
        units: 1,
    };
    check(&vec![symbol], include_str!("examples/symbols.json"));
    let error = ErrorInfo { error: "there is no such project".to_owned() };
    check(&error, include_str!("examples/error.json"));
}

fn uuid(number: u8) -> String {
    format!("5c0f6ac6-5e0c-4c8c-9a6b-0000000000{number:02}")
}

fn commands(drawing: &str) -> Vec<ClientMessage> {
    let (item, name) = (uuid(20), "Value".to_owned());
    let (start, end) = ([0, 0], [10_000, -25_400]);
    let new_items = vec![
        NewItem::Wire { id: uuid(31), start, end },
        NewItem::Bus { id: uuid(32), start, end },
        NewItem::Line { id: uuid(33), start, end },
        NewItem::Junction { id: uuid(34), position: end },
        NewItem::NoConnect { id: uuid(35), position: end },
        NewItem::Label {
            id: uuid(36),
            kind: LabelKind::Hierarchical,
            text: "RESET".to_owned(),
            position: end,
            rotation: 180,
        },
        NewItem::Symbol {
            id: uuid(37),
            library: "Device".to_owned(),
            name: "R".to_owned(),
            unit: 1,
            position: end,
            rotation: 90,
            mirror: Some(Mirror::X),
        },
    ];
    let edits = [
        Edit::Move { items: vec![item.clone(), uuid(21)], by: end, keep_connected: true },
        Edit::Delete { items: vec![item.clone()] },
        Edit::Add { items: new_items },
        Edit::SetField { item: item.clone(), name: name.clone(), value: Some("10k".to_owned()) },
        Edit::SetField { item: item.clone(), name, value: None },
        Edit::SetText { item: item.clone(), text: "Two\nlines".to_owned() },
        Edit::Turn { items: vec![item], turn: Turn::UpsideDown },
    ];
    let edits = edits.map(|edit| Command::Edit { drawing: drawing.to_owned(), edit });
    let overwrite = vec!["demo.kicad_sch".to_owned()];
    let others = [
        Command::Undo,
        Command::Redo,
        Command::Save { overwrite },
        Command::Discard,
        Command::Annotate { drawing: Some(drawing.to_owned()), reset: true },
        Command::Annotate { drawing: None, reset: false },
        Command::Restore,
    ];
    let command = |(number, command)| ClientMessage::Command {
        id: uuid(number),
        author: "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01".to_owned(),
        command,
    };
    (1..).zip(edits.into_iter().chain(others)).map(command).collect()
}

#[test]
fn messages() {
    let drawing = "demo/demo.kicad_sch".to_owned();
    let client = [
        ClientMessage::Watch { drawing: drawing.clone(), position: position() },
        ClientMessage::Unwatch { drawing: drawing.clone() },
    ];
    check(&client.to_vec(), include_str!("examples/client-messages.json"));
    check(&commands(&drawing), include_str!("examples/commands.json"));

    let server = [
        ServerMessage::Project(position()),
        ServerMessage::Reload { drawing: drawing.clone() },
        ServerMessage::Gone { drawing },
        ServerMessage::Done { id: uuid(1), revision: 8 },
        ServerMessage::Rejected { id: uuid(2), error: "the item is locked".to_owned() },
        ServerMessage::Connection { id: uuid(3), renew_every: 300 },
        ServerMessage::SignInAgain,
        ServerMessage::NoLongerAllowed { error: "you are blocked on this server".to_owned() },
    ];
    check(&server.to_vec(), include_str!("examples/server-messages.json"));
}

#[test]
fn updates() {
    let header = UpdateHeader { drawing: "é.kicad_sch".to_owned(), from: 7, revision: 9 };
    let update = SceneUpdate { header, change: b"KSCC" };
    let message = update.encode();
    assert_eq!(SceneUpdate::decode(&message).as_ref(), Ok(&update));
    let json = r#"{"drawing":"é.kicad_sch","from":7,"revision":9}"#;
    assert_eq!(message, [&[json.len() as u8, 0, 0, 0], json.as_bytes(), b"KSCC"].concat());

    // Without all of the header, there is no telling what it is for.
    for length in 0..message.len() - 4 {
        assert!(SceneUpdate::decode(&message[..length]).is_err(), "{length}");
    }
    assert!(SceneUpdate::decode(&[0xff; 8]).is_err());
}
