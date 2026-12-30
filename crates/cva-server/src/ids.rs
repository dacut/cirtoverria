//! The IDs of projects, and how their files are named.
//!
//! Viewers only know a project by its ID, and its files by their paths from its directory. So
//! nothing that they send says where something is in the storage, and a project can be at another
//! place later without anything changing for them.
//!
//! There is no catalog yet that keeps IDs. So the server makes them up as it finds projects, and
//! only keeps them in memory, until it stops. The paths are from the list of the storage, so they
//! are spelled as the storage spells them. Then a project has one ID even where two spellings are
//! the same file, as on macOS and Windows.
//!
//! A project that is gone keeps its ID, as it may be back: a checkout with Git or a disk that was
//! unplugged looks the same as a deleted project. So this only grows, by a few hundred bytes for
//! each path that ever had a project.

use {
    crate::error::ApiError,
    axum::http::StatusCode,
    cva_kicad_common::Uuid,
    std::{
        collections::HashMap,
        sync::{Arc, Mutex, MutexGuard, PoisonError},
    },
};

/// The IDs that projects were given, by their paths in the storage.
#[derive(Clone, Default)]
pub(crate) struct ProjectIds(Arc<Mutex<Known>>);

#[derive(Default)]
struct Known {
    ids: HashMap<Arc<str>, Uuid>,
    paths: HashMap<Uuid, Arc<str>>,
}

impl ProjectIds {
    /// The ID of the project at `path`, which is a new one if it had none. The path has to be
    /// spelled as the storage lists it.
    pub(crate) fn id(&self, path: &str) -> Result<Uuid, ApiError> {
        let mut known = self.known();
        if let Some(id) = known.ids.get(path) {
            return Ok(*id);
        }
        let (id, path) = (random_uuid()?, Arc::<str>::from(path));
        known.ids.insert(path.clone(), id);
        known.paths.insert(id, path);
        Ok(id)
    }

    /// The path of the project with this ID, if it is one that [`id`](Self::id) gave.
    pub(crate) fn path(&self, id: &str) -> Option<Arc<str>> {
        let id: Uuid = id.parse().ok()?;
        self.known().paths.get(&id).cloned()
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // Nothing can panic halfway through a change.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A UUID that nobody can guess.
pub(crate) fn random_uuid() -> Result<Uuid, ApiError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("no random numbers: {error}"))
    })?;
    // What tells random UUIDs from others.
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    Ok(Uuid(bytes))
}

/// The directory of the project at `project`, with a slash at the end unless it is the root of the
/// storage.
pub(crate) fn directory_of(project: &str) -> &str {
    &project[..project.rfind('/').map_or(0, |slash| slash + 1)]
}

/// How viewers name the file at `path` in the storage, for a project in `directory`: its path from
/// there. A file that is not in the directory, which only a project that shares files with others
/// can have, gets `../` for each step that leads out of it.
pub(crate) fn file_name(directory: &str, path: &str) -> String {
    if let Some(name) = path.strip_prefix(directory) {
        return name.to_owned();
    }
    let mut steps = directory.split_terminator('/').peekable();
    let mut rest = path;
    while let (Some(step), Some((first, others))) = (steps.peek(), rest.split_once('/'))
        && *step == first
    {
        steps.next();
        rest = others;
    }
    let mut name = "../".repeat(steps.count());
    name.push_str(rest);
    name
}

/// The path in the storage of the file that viewers name `name`, for a project in `directory`.
/// `None` if no file has this name. Whether the project can use the file is not looked at.
pub(crate) fn file_path(directory: &str, name: &str) -> Option<String> {
    let mut steps: Vec<&str> = directory.split_terminator('/').collect();
    for step in name.split('/') {
        match step {
            "" | "." => return None,
            ".." => {
                steps.pop()?;
            }
            step => steps.push(step),
        }
    }
    Some(steps.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_keep_their_ids() {
        let ids = ProjectIds::default();
        let a = ids.id("a/a.kicad_pro").unwrap();
        let b = ids.id("a/A.kicad_pro").unwrap();
        assert!(a != b && ids.id("a/a.kicad_pro").unwrap() == a);
        assert_eq!(ids.path(&a.to_string()).as_deref(), Some("a/a.kicad_pro"));
        assert_eq!(ids.path(&b.to_string()).as_deref(), Some("a/A.kicad_pro"));
        // A path is not an ID, and neither is the ID of something else.
        for unknown in ["a/a.kicad_pro", "", "00000000-0000-0000-0000-000000000000"] {
            assert_eq!(ids.path(unknown), None, "{unknown}");
        }
        // Another server gives other IDs.
        assert!(ProjectIds::default().id("a/a.kicad_pro").unwrap() != a);
    }

    #[test]
    fn files_are_named_from_the_directory_of_the_project() {
        assert_eq!(directory_of("demo.kicad_pro"), "");
        assert_eq!(directory_of("a/b/demo.kicad_pro"), "a/b/");
        for (directory, path, name) in [
            ("", "demo.kicad_sch", "demo.kicad_sch"),
            ("", "sub/x.kicad_sch", "sub/x.kicad_sch"),
            ("a/b/", "a/b/demo.kicad_sch", "demo.kicad_sch"),
            ("a/b/", "a/b/sub/x.kicad_sch", "sub/x.kicad_sch"),
            ("a/b/", "a/x.kicad_sch", "../x.kicad_sch"),
            ("a/b/", "x.kicad_sch", "../../x.kicad_sch"),
            ("a/b/", "a/c/x.kicad_sch", "../c/x.kicad_sch"),
            ("a/b/", "c/b/x.kicad_sch", "../../c/b/x.kicad_sch"),
            // A name that starts like the directory is not in it.
            ("a/b/", "a/bc/x.kicad_sch", "../bc/x.kicad_sch"),
            ("a/b/", "a/b", "../b"),
        ] {
            assert_eq!(file_name(directory, path), name, "{directory} {path}");
            assert_eq!(file_path(directory, name).as_deref(), Some(path), "{directory} {name}");
        }
        // Names that lead nowhere, or that are other ways to write one of the above.
        for (directory, name) in [
            ("", "../x"),
            ("a/", "../../x"),
            ("a/", ""),
            ("a/", "/x"),
            ("a/", "x//y"),
            ("a/", "./x"),
            ("a/", "x/"),
        ] {
            assert_eq!(file_path(directory, name), None, "{directory} {name}");
        }
        assert_eq!(file_path("a/b/", "c/../x").as_deref(), Some("a/b/x"));
    }
}
