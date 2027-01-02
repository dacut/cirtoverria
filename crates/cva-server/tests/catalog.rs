//! Tests of a server whose projects are in a catalog, with both in memory.

mod common;

use {
    crate::common::*,
    axum::Router,
    cva_catalog::{
        Catalog as _, CatalogError, CatalogErrorKind, ItemId, ItemKind, MemoryCatalog, NewItem,
    },
    cva_protocol::{ErrorInfo, ProjectEntry, ProjectInfo, SessionInfo},
    cva_server::{ServerOptions, router_with_catalog},
    cva_storage::{MemoryStorage, Storage as _, project_directory},
    std::sync::Arc,
    uuid::Uuid,
};

const BOARDS: u128 = 1;
const AMPLIFIER: u128 = 2;
const DEMO: u128 = 3;
const EMPTY: u128 = 4;
const OLD: u128 = 5;
const TWO: u128 = 6;

fn id(number: u128) -> ItemId {
    // Not the first few numbers, so that upper and lower case differ.
    ItemId(Uuid::from_u128(0xABCD_EF00_0000_4000_8000_0000_0000_0000 + number))
}

/// Where the file `name` of the project with this number is in the storage.
fn file(number: u128, name: &str) -> String {
    format!("{}/{name}", project_directory(id(number).0))
}

async fn create(catalog: &MemoryCatalog, number: u128, kind: ItemKind, parent: ItemId, name: &str) {
    let new = NewItem { id: id(number), kind, parent, name: name.to_owned() };
    catalog.create(&new).await.unwrap();
}

/// A catalog with a few projects, and a storage with the files of most of them.
async fn catalog_and_storage() -> (Arc<MemoryCatalog>, Arc<MemoryStorage>) {
    let catalog = MemoryCatalog::new();
    create(&catalog, BOARDS, ItemKind::Folder, ItemId::ROOT, "Boards").await;
    create(&catalog, AMPLIFIER, ItemKind::Project, id(BOARDS), "Amplifier").await;
    create(&catalog, DEMO, ItemKind::Project, ItemId::ROOT, "demo").await;
    create(&catalog, EMPTY, ItemKind::Project, ItemId::ROOT, "empty").await;
    create(&catalog, OLD, ItemKind::Project, ItemId::ROOT, "old").await;
    create(&catalog, TWO, ItemKind::Project, ItemId::ROOT, "two").await;
    catalog.trash(id(OLD)).await.unwrap();

    let storage = MemoryStorage::new();
    let sheet = schematic(&[10; 3]);
    for (number, name) in [(AMPLIFIER, "amp"), (DEMO, "demo"), (OLD, "old"), (TWO, "one")] {
        storage.insert(file(number, &format!("{name}.kicad_pro")), "{}");
        storage.insert(file(number, &format!("{name}.kicad_sch")), sheet.as_str());
    }
    storage.insert(file(TWO, "other.kicad_pro"), "{}");
    // Only what is in the directory itself is the project.
    storage.insert(file(AMPLIFIER, "copy/copy.kicad_pro"), "{}");
    // The catalog has none of these.
    storage.insert("stray/stray.kicad_pro", "{}");
    storage.insert(file(99, "unknown.kicad_pro"), "{}");
    (Arc::new(catalog), Arc::new(storage))
}

fn url(number: u128) -> String {
    format!("/api/project?project={}", id(number))
}

async fn get_error(server: &Router, path: &str) -> (u16, String) {
    let response = request(server, path, "localhost").await;
    let status = response.status().as_u16();
    let error: ErrorInfo = serde_json::from_slice(&body(response).await).unwrap();
    (status, error.error)
}

async fn list(server: &Router) -> Vec<(String, String, String)> {
    let projects: Vec<ProjectEntry> = get(server, "/api/projects").await;
    projects.into_iter().map(|project| (project.id, project.path, project.name)).collect()
}

fn entry(number: u128, path: &str, name: &str) -> (String, String, String) {
    (id(number).to_string(), path.to_owned(), name.to_owned())
}

/// The projects are those of the catalog, by its IDs and names, whatever else the storage has.
#[tokio::test]
async fn projects_are_those_of_the_catalog() {
    let (catalog, storage) = catalog_and_storage().await;
    let server = router_with_catalog(storage.clone(), catalog.clone(), options());
    let expected = [
        entry(AMPLIFIER, "Boards/Amplifier", "Amplifier"),
        entry(DEMO, "demo", "demo"),
        entry(EMPTY, "empty", "empty"),
        entry(TWO, "two", "two"),
    ];
    assert_eq!(list(&server).await, expected);

    // It is called what the catalog says, and its files are named from its own directory.
    let amplifier: ProjectInfo = get(&server, &url(AMPLIFIER)).await;
    assert_eq!(amplifier.name, "Amplifier");
    let files: Vec<&str> = amplifier.drawings.iter().map(|drawing| drawing.file.as_str()).collect();
    assert_eq!(files, ["amp.kicad_sch"]);
    assert!(amplifier.error.is_none() && amplifier.problems.is_empty(), "{amplifier:?}");

    // Not a project, not there, or not the one way to write an ID.
    let upper = id(DEMO).to_string().to_uppercase();
    let simple = id(DEMO).0.as_simple().to_string();
    let stray = "stray/stray.kicad_pro".to_owned();
    for missing in
        [id(OLD).to_string(), id(BOARDS).to_string(), id(99).to_string(), upper, simple, stray]
    {
        let error = get_error(&server, &format!("/api/project?project={missing}")).await;
        assert_eq!(error, (404, "there is no such project".to_owned()), "{missing}");
    }
    // In the catalog, but not as it should be in the storage.
    for (broken, why) in [(EMPTY, "no project file"), (TWO, "more than one")] {
        let (status, message) = get_error(&server, &url(broken)).await;
        assert!(status == 422 && message.contains(why), "{status} {message}");
    }

    // Another name and another folder change nothing about the ID, or about the files.
    let before = storage.read(&file(DEMO, "demo.kicad_pro"), 100).await.unwrap();
    catalog.rename(id(DEMO), "Preamplifier").await.unwrap();
    catalog.move_to(id(DEMO), id(BOARDS)).await.unwrap();
    catalog.restore(id(OLD)).await.unwrap();
    let expected = [
        entry(AMPLIFIER, "Boards/Amplifier", "Amplifier"),
        entry(DEMO, "Boards/Preamplifier", "Preamplifier"),
        entry(EMPTY, "empty", "empty"),
        entry(OLD, "old", "old"),
        entry(TWO, "two", "two"),
    ];
    assert_eq!(list(&server).await, expected);
    assert_eq!(get::<ProjectInfo>(&server, &url(DEMO)).await.name, "Preamplifier");
    assert_eq!(get::<ProjectInfo>(&server, &url(OLD)).await.name, "old");
    assert_eq!(storage.read(&file(DEMO, "demo.kicad_pro"), 100).await.unwrap(), before);

    // Another server with the same catalog knows the projects by the same IDs, and says that they
    // last, so that no viewer takes another project at the same path for its own.
    let other = router_with_catalog(storage, catalog, options());
    assert!(get::<SessionInfo>(&other, "/api/session").await.project_ids_last);
    assert_eq!(list(&other).await, expected);
    assert_eq!(get::<ProjectInfo>(&other, &url(AMPLIFIER)).await.name, "Amplifier");
}

/// No project gets the files of another, whatever the server is told.
#[tokio::test]
async fn projects_only_have_their_own_files() {
    let (catalog, storage) = catalog_and_storage().await;
    let other = format!("../{}/demo.kicad_sch", id(DEMO));
    let project = format!(
        r#"{{"schematic": {{"top_level_sheets": [{{"uuid":
            "00000000-0000-0000-0000-000000000001", "name": "a", "filename": "{other}"}}]}}}}"#
    );
    storage.insert(file(AMPLIFIER, "amp.kicad_pro"), project);
    let options = ServerOptions { share_files: true, ..options() };
    let server = router_with_catalog(storage, catalog, options);
    let amplifier: ProjectInfo = get(&server, &url(AMPLIFIER)).await;
    let problems = amplifier.problems.join("\n");
    assert!(problems.contains("outside of the project's directory"), "{amplifier:?}");
    for drawing in &amplifier.drawings {
        let scene = format!("/api/scene?project={}&drawing={}", id(AMPLIFIER), drawing.id);
        let response = request(&server, &scene, "localhost").await;
        let scene = cva_scene::Scene::decode(&body(response).await).unwrap();
        assert!(scene.items.is_empty(), "{}", drawing.id);
    }
}

/// Without the catalog, nothing is listed or opened, and nobody is told why in detail. What is
/// open stays so.
#[tokio::test]
async fn the_catalog_can_be_gone_for_a_while() {
    let (catalog, storage) = catalog_and_storage().await;
    let server = router_with_catalog(storage, catalog.clone(), options());
    let _: ProjectInfo = get(&server, &url(AMPLIFIER)).await;

    let secret = "postgres://somebody@database.internal";
    for kind in [CatalogErrorKind::Unavailable, CatalogErrorKind::Busy, CatalogErrorKind::Other] {
        catalog.fail_with(Some(CatalogError::new(kind, secret)));
        let expected = if kind == CatalogErrorKind::Other { 500 } else { 503 };
        for path in ["/api/projects".to_owned(), url(DEMO)] {
            let (status, message) = get_error(&server, &path).await;
            assert!(status == expected && !message.contains("database"), "{status} {message}");
        }
        assert_eq!(get::<ProjectInfo>(&server, &url(AMPLIFIER)).await.name, "Amplifier");
    }

    catalog.fail_with(None);
    assert_eq!(list(&server).await.len(), 4);
    assert_eq!(get::<ProjectInfo>(&server, &url(DEMO)).await.name, "demo");
}
