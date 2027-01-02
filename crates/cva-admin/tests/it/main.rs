//! Tests of the command with a catalog in memory, and directories on the disk.

use {
    axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    },
    cva_access::{Action, Actions, Bundle, Grant, Principal, UserId},
    cva_admin::{Command, GrantArguments, NOT_ASKED, NOT_CHECKED, import, run},
    cva_catalog::{
        Actor, Catalog as _, Changed, Identity, Item, ItemId, ItemKind, MemoryCatalog, SignIn,
    },
    cva_protocol::{ProjectEntry, ProjectInfo},
    cva_server::{ServerOptions, router_with_catalog},
    cva_storage::project_directory,
    cva_storage_disk::DiskStorage,
    serde_json::from_slice,
    std::{
        fs,
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, SystemTime},
    },
    tower::ServiceExt as _,
    uuid::Uuid,
};

/// An empty directory for a test.
fn directory(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("admin-{name}"));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn write(path: PathBuf, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

const SCHEMATIC: &str = r#"(kicad_sch (version 20261123) (generator "eeschema")
    (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols)
    (sheet_instances (path "/" (page "1"))))"#;

async fn folder(catalog: &MemoryCatalog, name: &str, parent: &str) -> String {
    let command = Command::Folder { name: name.to_owned(), parent: parent.to_owned() };
    run(catalog, &command).await.unwrap()
}

/// The item that the command line would name `path`.
async fn item(catalog: &MemoryCatalog, path: &str) -> Item {
    let mut item = catalog.item(ItemId::ROOT).await.unwrap().unwrap();
    for name in path.split('/').filter(|name| !name.is_empty()) {
        let children = catalog.children(item.id).await.unwrap();
        item = children.into_iter().find(|child| child.name == name).unwrap();
    }
    item
}

async fn get(server: &Router, path: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::get(path).header("host", "localhost").body(Body::empty()).unwrap();
    let response = server.clone().oneshot(request).await.unwrap();
    let status = response.status();
    (status, to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec())
}

/// The directories of projects in a storage.
fn projects_in(storage: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(storage.join("v1/projects")) else { return Vec::new() };
    entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
}

/// A project that was added is one that a server with the catalog and the storage has.
#[tokio::test]
async fn projects_are_added_from_directories() {
    let directory = directory("import");
    let (source, storage) = (directory.join("source"), directory.join("storage"));
    write(source.join("amp.kicad_pro"), "{}");
    write(source.join("amp.kicad_sch"), SCHEMATIC);
    write(source.join("sheets/power.kicad_sch"), SCHEMATIC);
    write(source.join(".git/config"), "hidden");
    write(source.join(".hidden.kicad_pro"), "{}");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&directory, source.join("link")).unwrap();
    fs::create_dir_all(&storage).unwrap();

    let catalog = Arc::new(MemoryCatalog::new());
    folder(&catalog, "Boards", "/").await;
    let import_as = |name: Option<&str>, parent: &str| Command::Import {
        source: source.clone(),
        storage: storage.clone(),
        name: name.map(str::to_owned),
        parent: parent.to_owned(),
    };
    // The folder is found whatever the case of its name.
    let said = run(&*catalog, &import_as(Some("Amplifier"), "/boards")).await.unwrap();
    let added = item(&catalog, "Boards/Amplifier").await;
    assert_eq!((added.kind, added.in_trash), (ItemKind::Project, false));
    assert!(said.contains(&added.id.to_string()) && said.contains("/Boards/Amplifier"), "{said}");
    assert!(said.contains("3 files"), "{said}");

    let files = storage.join(project_directory(added.id.0));
    assert_eq!(fs::read_to_string(files.join("sheets/power.kicad_sch")).unwrap(), SCHEMATIC);
    for left_out in [".git", ".hidden.kicad_pro", "link"] {
        assert!(!files.join(left_out).exists(), "{left_out}");
    }

    // Without a name, it is called what its project file is.
    run(&*catalog, &import_as(None, "/")).await.unwrap();
    let second = item(&catalog, "amp").await;
    assert!(second.id != added.id && projects_in(&storage).len() == 2);

    let disk = Arc::new(DiskStorage::new(&storage).unwrap());
    let server = router_with_catalog(disk, catalog.clone(), ServerOptions::default());
    let (_, listed) = get(&server, "/api/projects").await;
    let listed: Vec<ProjectEntry> = from_slice(&listed).unwrap();
    let paths: Vec<&str> = listed.iter().map(|project| project.path.as_str()).collect();
    assert_eq!(paths, ["amp", "Boards/Amplifier"]);
    let (status, info) = get(&server, &format!("/api/project?project={}", added.id)).await;
    let info: ProjectInfo = from_slice(&info).unwrap();
    assert_eq!((status, info.name.as_str()), (StatusCode::OK, "Amplifier"));
    let mut sheets: Vec<&str> = info.drawings.iter().map(|drawing| drawing.file.as_str()).collect();
    sheets.sort_unstable();
    assert_eq!(sheets, ["amp.kicad_sch"]);
    assert!(info.error.is_none(), "{info:?}");

    // What cannot be added leaves nothing behind, in the catalog or in the storage.
    let before = (catalog.children(ItemId::ROOT).await.unwrap(), projects_in(&storage).len());
    let taken = run(&*catalog, &import_as(Some("AMP"), "/")).await.unwrap_err();
    assert!(taken.contains("name"), "{taken}");
    for (name, parent) in [("a/b", "/"), ("new", "/none"), ("new", "/amp")] {
        run(&*catalog, &import_as(Some(name), parent)).await.unwrap_err();
    }
    let from = |source: PathBuf| Command::Import {
        source,
        storage: storage.clone(),
        name: Some("new".to_owned()),
        parent: "/".to_owned(),
    };
    let none = run(&*catalog, &from(source.join("sheets"))).await.unwrap_err();
    assert!(none.contains("no project file"), "{none}");
    // A directory that the storage is in has the files of every project.
    write(directory.join("top.kicad_pro"), "{}");
    run(&*catalog, &from(directory.clone())).await.unwrap_err();
    // So does one in the storage that the directories of the projects are in.
    write(storage.join("v1/stray.kicad_pro"), "{}");
    run(&*catalog, &from(storage.join("v1"))).await.unwrap_err();
    fs::remove_file(storage.join("v1/stray.kicad_pro")).unwrap();
    // An ID that has files already is not given others, and keeps its own.
    let again = import(&*catalog, &storage, &source, Some("new"), ItemId::ROOT, added.id).await;
    again.unwrap_err();
    assert_eq!(fs::read_to_string(files.join("sheets/power.kicad_sch")).unwrap(), SCHEMATIC);
    write(source.join("second.kicad_pro"), "{}");
    let two = run(&*catalog, &import_as(Some("two"), "/")).await.unwrap_err();
    assert!(two.contains("more than one"), "{two}");
    let after = (catalog.children(ItemId::ROOT).await.unwrap(), projects_in(&storage).len());
    assert_eq!(after, before);
    fs::remove_file(source.join("second.kicad_pro")).unwrap();

    // The catalog can have kept a project although it said that it failed. The files are then
    // those of that project, and are not removed.
    catalog.lose_answer();
    run(&*catalog, &import_as(Some("Kept"), "/")).await.unwrap();
    let kept = storage.join(project_directory(item(&catalog, "Kept").await.id.0));
    assert_eq!(fs::read_to_string(kept.join("amp.kicad_sch")).unwrap(), SCHEMATIC);
}

fn grant(item: &str, principal: Principal) -> GrantArguments {
    GrantArguments {
        item: item.to_owned(),
        principal,
        bundle: None,
        actions: Actions::NONE,
        this_folder_only: false,
        reason: None,
    }
}

async fn grants_on(catalog: &MemoryCatalog, id: ItemId) -> Vec<Grant> {
    let mut grants = catalog.path(id).await.unwrap().swap_remove(0).grants;
    grants.sort_by_key(|grant| (grant.principal.clone(), grant.below));
    grants
}

/// Grants are made as the command line says, recorded, and refused if they give what nobody of
/// that kind can have.
#[tokio::test]
async fn grants_are_made_and_recorded() {
    let directory = directory("grants");
    let (source, storage) = (directory.join("source"), directory.join("storage"));
    write(source.join("amp.kicad_pro"), "{}");
    fs::create_dir_all(&storage).unwrap();
    let catalog = MemoryCatalog::new();
    folder(&catalog, "Boards", "/").await;
    let import = Command::Import { source, storage, name: None, parent: "/Boards".to_owned() };
    run(&catalog, &import).await.unwrap();
    let (boards, amp) = (item(&catalog, "Boards").await, item(&catalog, "Boards/amp").await);
    let list = Actions::NONE.with(Action::FolderList);
    let hardware = Principal::Group { issuer: "https://login.example".into(), id: "hw".into() };

    // The usual first grant: whoever has signed in sees what is at the top, and no more.
    let first = GrantArguments {
        actions: list,
        this_folder_only: true,
        reason: Some("so that people find their folders".into()),
        ..grant("/", Principal::AuthenticatedUsers)
    };
    let said = run(&catalog, &Command::Grant(first)).await.unwrap();
    assert!(said.contains(NOT_CHECKED), "{said}");
    let expected = Grant {
        principal: Principal::AuthenticatedUsers,
        below: false,
        bundle: None,
        actions: list,
    };
    assert_eq!(grants_on(&catalog, ItemId::ROOT).await, std::slice::from_ref(&expected));
    let record = catalog.changes(ItemId::ROOT).await.unwrap();
    assert_eq!(record.len(), 1);
    assert_eq!(record[0].what, Changed::Granted(expected));
    let change = &record[0].change;
    assert_eq!(change.by, Actor::Command);
    assert_eq!(change.reason.as_deref(), Some("so that people find their folders"));

    // By ID or by names, for a folder and what is below it, or for a project.
    let editors = GrantArguments {
        bundle: Some(Bundle::Editor),
        actions: list.with(Action::FolderCreateProject),
        ..grant(&boards.id.to_string(), hardware.clone())
    };
    run(&catalog, &Command::Grant(editors)).await.unwrap();
    let viewers = GrantArguments {
        bundle: Some(Bundle::Viewer),
        ..grant("/boards/AMP", Principal::Everyone)
    };
    run(&catalog, &Command::Grant(viewers)).await.unwrap();
    let on_boards = grants_on(&catalog, boards.id).await;
    assert_eq!(on_boards.len(), 1);
    assert!(on_boards[0].below && on_boards[0].bundle == Some(Bundle::Editor));
    let on_amp = grants_on(&catalog, amp.id).await;
    assert_eq!(
        (on_amp.len(), on_amp[0].bundle, &on_amp[0].principal),
        (1, Some(Bundle::Viewer), &Principal::Everyone)
    );

    // Another grant for the same people takes the place of the first.
    let admins =
        GrantArguments { bundle: Some(Bundle::Admin), ..grant("/Boards", hardware.clone()) };
    run(&catalog, &Command::Grant(admins)).await.unwrap();
    let on_boards = grants_on(&catalog, boards.id).await;
    assert_eq!((on_boards.len(), on_boards[0].bundle), (1, Some(Bundle::Admin)));
    assert!(on_boards[0].actions.is_empty());

    let refused = [
        // It gives nothing.
        grant("/Boards", hardware.clone()),
        // Everyone can only look.
        GrantArguments { bundle: Some(Bundle::Commenter), ..grant("/Boards", Principal::Everyone) },
        GrantArguments {
            actions: list.with(Action::FolderCreateProject),
            ..grant("/Boards", Principal::Everyone)
        },
        // Whoever has signed in can be any stranger with an account, and so is no Admin.
        GrantArguments {
            bundle: Some(Bundle::Admin),
            ..grant("/Boards", Principal::AuthenticatedUsers)
        },
        GrantArguments {
            actions: list.with(Action::FolderChangeGrants),
            ..grant("/Boards", Principal::AuthenticatedUsers)
        },
        // What is for projects is for what is below, and so is a bundle.
        GrantArguments {
            bundle: Some(Bundle::Viewer),
            this_folder_only: true,
            ..grant("/Boards", hardware.clone())
        },
        GrantArguments {
            bundle: Some(Bundle::Admin),
            this_folder_only: true,
            ..grant("/Boards", hardware.clone())
        },
        // A project is not a folder.
        GrantArguments {
            actions: list,
            bundle: Some(Bundle::Viewer),
            ..grant("/Boards/amp", hardware.clone())
        },
        GrantArguments {
            bundle: Some(Bundle::Viewer),
            this_folder_only: true,
            ..grant("/Boards/amp", hardware.clone())
        },
        // Nothing is there, or nobody is meant.
        GrantArguments { bundle: Some(Bundle::Viewer), ..grant("/Boards/none", hardware.clone()) },
        GrantArguments { bundle: Some(Bundle::Viewer), ..grant("Boards", hardware.clone()) },
        GrantArguments {
            bundle: Some(Bundle::Viewer),
            ..grant("/Boards", Principal::Group { issuer: String::new(), id: "hw".into() })
        },
    ];
    let before = (grants_on(&catalog, boards.id).await, grants_on(&catalog, amp.id).await);
    for arguments in refused {
        let command = Command::Grant(arguments);
        assert!(run(&catalog, &command).await.is_err(), "{command:?}");
    }
    assert_eq!((grants_on(&catalog, boards.id).await, grants_on(&catalog, amp.id).await), before);
    assert_eq!(catalog.changes(boards.id).await.unwrap().len(), 2);

    // The list has each item under its folder, with its ID and who was granted what.
    catalog.trash(amp.id).await.unwrap();
    folder(&catalog, "Archive", "/Boards").await;
    let listed = run(&catalog, &Command::List).await.unwrap();
    let line = |text: &str| {
        let found = listed.lines().position(|line| line.contains(text));
        found.unwrap_or_else(|| panic!("no {text} in:\n{listed}"))
    };
    let (top, signed_in) = (line(&ItemId::ROOT.to_string()), line("signed in"));
    let (folder, group, below) = (line(&boards.id.to_string()), line("\"hw\""), line("Archive/"));
    assert!(top < signed_in && signed_in < folder && folder < group && group < below, "{listed}");
    assert!(listed.lines().nth(signed_in).unwrap().contains("this folder only"), "{listed}");
    assert!(listed.lines().nth(signed_in).unwrap().contains("folder:List"), "{listed}");
    assert!(listed.lines().nth(group).unwrap().contains("Admin"), "{listed}");
    let indent =
        |line: usize| listed.lines().nth(line).unwrap().chars().take_while(|c| *c == ' ').count();
    assert!(indent(top) < indent(folder) && indent(folder) < indent(below), "{listed}");
    // What is in the trash is not shown, and is only found by its ID.
    assert!(!listed.contains(&amp.id.to_string()), "{listed}");
    let again =
        GrantArguments { bundle: Some(Bundle::Editor), ..grant("/Boards/amp", hardware.clone()) };
    assert!(run(&catalog, &Command::Grant(again.clone())).await.is_err());
    let by_id = GrantArguments { item: amp.id.to_string(), ..again };
    run(&catalog, &Command::Grant(by_id)).await.unwrap();
    assert_eq!(grants_on(&catalog, amp.id).await.len(), 2);

    assert!(run(&catalog, &Command::Tables).await.is_err());
}

/// Whoever runs the server sees who has signed in, and can block them.
#[tokio::test]
async fn users_are_shown_and_blocked() {
    let catalog = MemoryCatalog::new();
    assert!(!run(&catalog, &Command::Users).await.unwrap().is_empty());

    let session = |number: u128, subject: &str, groups: Option<Vec<String>>| SignIn {
        new_id: UserId(Uuid::from_u128(number)),
        identity: Identity { issuer: "https://login.example".into(), subject: subject.into() },
        name: Some(format!("Name of {subject}")),
        address: Some(format!("{subject}@example.com")),
        // 2027-01-15 08:00 UTC.
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        groups,
    };
    let ada = catalog.sign_in(&session(1, "ada", Some(vec!["hardware".into()]))).await.unwrap();
    let grace = catalog.sign_in(&session(2, "grace", None)).await.unwrap();
    let shown = run(&catalog, &Command::Users).await.unwrap();
    for user in [&ada, &grace] {
        let told =
            [&user.id.to_string(), user.name.as_ref().unwrap(), user.address.as_ref().unwrap()];
        assert!(told.iter().all(|text| shown.contains(*text)), "{shown}");
    }
    assert!(shown.contains("hardware") && shown.contains("2027-01-15 08:00"), "{shown}");
    assert!(!shown.contains("blocked"), "{shown}");
    // Groups that the login server did not say are not shown as none.
    let of_grace = shown.split_once(&grace.id.to_string()).unwrap().1;
    assert!(of_grace.contains("did not say") && !of_grace.contains("none"), "{shown}");

    let block = |user: String, blocked| Command::Block { user, blocked };
    let done = run(&catalog, &block(ada.id.to_string(), true)).await.unwrap();
    assert!(done.contains(NOT_ASKED), "{done}");
    assert!(catalog.user(ada.id).await.unwrap().unwrap().blocked_since.is_some());
    assert!(catalog.user(grace.id).await.unwrap().unwrap().blocked_since.is_none());
    assert!(run(&catalog, &Command::Users).await.unwrap().contains("blocked since"));
    run(&catalog, &block(ada.id.to_string(), false)).await.unwrap();
    assert!(catalog.user(ada.id).await.unwrap().unwrap().blocked_since.is_none());

    // What a login server said cannot look like a line of its own, such as that of somebody
    // who is blocked.
    let lines = run(&catalog, &Command::Users).await.unwrap().lines().count();
    let mut forged = session(2, "grace", None);
    forged.name = Some("Grace\n    blocked since 2027-01-01 00:00 UTC".to_owned());
    forged.address = Some("grace@example.com\n\u{1b}[2J".to_owned());
    catalog.sign_in(&forged).await.unwrap();
    let shown = run(&catalog, &Command::Users).await.unwrap();
    assert_eq!(shown.lines().count(), lines, "{shown}");
    assert!(!shown.contains('\u{1b}'), "{shown}");

    for nobody in [Uuid::from_u128(3).to_string(), "ada".to_owned(), String::new()] {
        assert!(run(&catalog, &block(nobody.clone(), true)).await.is_err(), "{nobody}");
    }
}
