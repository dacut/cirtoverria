//! Which projects there are, and where their files are.
//!
//! Without a catalog, the projects are those that the storage lists, and their IDs are only
//! [kept in memory](ProjectIds).
//!
//! With one, they are the projects of the catalog that are not in the trash, by the IDs that they
//! have there. The files of each are in the storage, in the
//! [directory for its ID](project_directory). What the storage has elsewhere is not a project.
//!
//! The catalog is asked each time somebody wants the list, and each time a project is opened that
//! is not open. So a project that is put in the trash stays open for those who have it open, and
//! can be joined by others until then. And a project that gets another name is shown with the old
//! one until then.

use {
    crate::{api::json, error::ApiError, ids::ProjectIds},
    axum::{body::Bytes, http::StatusCode},
    cva_catalog::{Catalog, CatalogError, CatalogErrorKind, Item, ItemId, ItemKind, MAX_DEPTH},
    cva_protocol::ProjectEntry,
    cva_storage::{Storage, project_directory},
    std::{collections::HashSet, sync::Arc},
    uuid::Uuid,
};

/// Which projects there are.
#[derive(Clone)]
pub(crate) enum Known {
    /// Those that the storage lists.
    Listed(ProjectIds),

    /// Those of a catalog.
    Cataloged(Arc<dyn Catalog>),
}

impl From<CatalogError> for ApiError {
    /// What went wrong can have the names of items, or say where the database is, which is not
    /// for everybody.
    fn from(error: CatalogError) -> Self {
        match error.kind {
            CatalogErrorKind::Unavailable | CatalogErrorKind::Busy => {
                let message = "the catalog of projects cannot be reached for now";
                Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
            }
            _ => Self::new(StatusCode::INTERNAL_SERVER_ERROR, "the catalog of projects failed"),
        }
    }
}

pub(crate) fn no_such_project() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "there is no such project")
}

/// The ID of a project in a catalog, if `id` can be one.
pub(crate) fn catalog_id(id: &str) -> Option<Uuid> {
    // Other ways to write a UUID would be other names for the same project.
    Uuid::try_parse(id).ok().filter(|uuid| uuid.as_hyphenated().to_string() == id)
}

/// The path in the storage of the project file of the project with this ID, and the name of the
/// project, if the catalog has such a project and it is not in the trash.
pub(crate) async fn catalog_project(
    catalog: &dyn Catalog,
    storage: &dyn Storage,
    id: Uuid,
) -> Result<(String, String), ApiError> {
    let name = match catalog.item(ItemId(id)).await? {
        Some(Item { kind: ItemKind::Project, in_trash: false, name, .. }) => name,
        _ => return Err(no_such_project()),
    };
    let mut files = storage.projects_in(&project_directory(id)).await?;
    let broken = |message| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message);
    match (files.pop(), files.is_empty()) {
        (Some(path), true) => Ok((path, name)),
        (None, _) => Err(broken("the project has no project file (.kicad_pro) in the storage")),
        (Some(_), false) => Err(broken("the project has more than one project file (.kicad_pro)")),
    }
}

/// The projects of a catalog that are not in the trash, as a list of [`ProjectEntry`] in JSON.
/// What is in a folder comes in the order of the names, and what is in a folder in it right after
/// that one. The `path` of a project is the names of the folders that it is in and its own.
pub(crate) async fn catalog_entries(catalog: &dyn Catalog) -> Result<Bytes, ApiError> {
    let mut entries = Vec::new();
    // The folders are asked for one after the other. A project that is moved meanwhile can be
    // found in both, and is listed once.
    let mut listed = HashSet::new();
    // What is still to be listed of each folder on the way down, with the path of that folder.
    let mut open = vec![(String::new(), catalog.children(ItemId::ROOT).await?.into_iter())];
    while let Some((prefix, items)) = open.last_mut() {
        let Some(item) = items.next() else {
            open.pop();
            continue;
        };
        let path = format!("{prefix}{}", item.name);
        match item.kind {
            ItemKind::Project if listed.insert(item.id) => {
                entries.push(ProjectEntry { id: item.id.to_string(), path, name: item.name });
            }
            ItemKind::Project => {}
            // A catalog has none that are deeper: twice as deep as they should be is the most
            // that a move can leave, when something is created in the folder meanwhile. If it
            // does after all, this still ends.
            ItemKind::Folder if open.len() <= 2 * MAX_DEPTH => {
                match catalog.children(item.id).await {
                    Ok(children) => open.push((path + "/", children.into_iter())),
                    // It was removed in the meantime.
                    Err(error) if error.kind == CatalogErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            ItemKind::Folder => {}
        }
    }
    Ok(json(&entries))
}
