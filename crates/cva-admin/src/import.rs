//! Adding a project from a directory.

use {
    cva_catalog::{Catalog, CatalogError, Item, ItemId, ItemKind, NewItem, name_key},
    cva_storage::{check_path, is_project, project_directory},
    std::{
        fs, io,
        path::{Path, PathBuf},
    },
};

/// The files of a project to copy, and what was left out.
#[derive(Debug, Default)]
struct Found {
    /// Where each is, and its path from the directory of the project, with `/` between the steps.
    files: Vec<(PathBuf, String)>,

    /// The paths of the project files at the top.
    projects: Vec<String>,

    /// How many hidden files, links, and other things that are not files were left out.
    left_out: usize,
}

fn failed(error: CatalogError) -> String {
    error.to_string()
}

/// Looks for the files in `directory` and in those in it. `prefix` is its path from the directory
/// of the project, with a `/` at the end unless it is that one.
fn find(directory: &Path, prefix: &str, found: &mut Found) -> Result<(), String> {
    let unreadable = |error: io::Error| format!("{}: {error}", directory.display());
    let mut entries = fs::read_dir(directory)
        .and_then(Iterator::collect::<io::Result<Vec<_>>>)
        .map_err(unreadable)?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        // The server could not read anything else from its storage either.
        let Some(name) = name.to_str() else {
            let path = entry.path();
            return Err(format!("{}: the name is not Unicode", path.display()));
        };
        let kind = entry.file_type().map_err(unreadable)?;
        // The storage leaves these out as well, and a link could lead anywhere.
        if name.starts_with('.') || !(kind.is_dir() || kind.is_file()) {
            found.left_out += 1;
            continue;
        }
        let path = format!("{prefix}{name}");
        check_path(&path).map_err(|error| error.to_string())?;
        if kind.is_dir() {
            find(&entry.path(), &format!("{path}/"), found)?;
        } else {
            if prefix.is_empty() && is_project(&path) {
                found.projects.push(path.clone());
            }
            found.files.push((entry.path(), path));
        }
    }
    Ok(())
}

/// Adds the KiCad project in the directory `source` to the catalog, as a project with the ID `id`
/// in `folder`. It is called `name`, or what its project file is called.
///
/// Its files are copied to the directory for the ID ([`project_directory`]) in the directory
/// `storage`, which is the one that the server is started with. Hidden files and links are left
/// out. The files come first, and the catalog last: if this stops in between, there are files
/// that no project has, and not a project without files.
///
/// Gives what was copied, for people.
pub async fn import(
    catalog: &dyn Catalog,
    storage: &Path,
    source: &Path,
    name: Option<&str>,
    folder: ItemId,
    id: ItemId,
) -> Result<String, String> {
    let mut found = Found::default();
    find(source, "", &mut found)?;
    let project_file = match &found.projects[..] {
        [project_file] => project_file,
        [] => return Err(format!("{} has no project file (.kicad_pro)", source.display())),
        _ => {
            let message = "has more than one project file (.kicad_pro), and a project has one";
            return Err(format!("{} {message}", source.display()));
        }
    };
    let name =
        name.map_or_else(|| project_file.rsplit_once('.').map_or("", |(name, _)| name), |n| n);
    // Before anything is copied, as far as that can be known.
    name_key(name).map_err(failed)?;
    match catalog.item(folder).await.map_err(failed)? {
        Some(Item { kind: ItemKind::Folder, in_trash: false, .. }) => {}
        Some(item) => return Err(format!("{:?} is not a folder that is there", item.name)),
        None => return Err(format!("there is no folder {folder}")),
    }
    if !storage.is_dir() {
        return Err(format!("{} is not a directory", storage.display()));
    }

    let directory = storage.join(project_directory(id.0));
    let copy = || {
        for (from, path) in &found.files {
            let to = directory.join(path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(from, &to)?;
        }
        io::Result::Ok(())
    };
    let new = NewItem { id, kind: ItemKind::Project, parent: folder, name: name.to_owned() };
    let added = match copy() {
        Ok(()) => catalog.create(&new).await.map_err(failed),
        Err(error) => Err(format!("{}: {error}", directory.display())),
    };
    if let Err(error) = added {
        // Nothing else is in the directory, as nothing else has this ID.
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }

    let files = match found.files.len() {
        1 => "1 file".to_owned(),
        files => format!("{files} files"),
    };
    Ok(match found.left_out {
        0 => files,
        left_out => format!("{files} (left out: {left_out} hidden or not files)"),
    })
}
