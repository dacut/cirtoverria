//! Adding a project from a directory.

use {
    cap_fs_ext::DirExt as _,
    cap_std::{
        ambient_authority,
        fs::{Dir, OpenOptions},
    },
    cva_catalog::{
        Catalog, CatalogError, CatalogErrorKind, Item, ItemId, ItemKind, NewItem, name_key,
    },
    cva_storage::{Storage as _, check_path, is_project, project_directory},
    cva_storage_disk::DiskStorage,
    std::{
        fs,
        io::{self, ErrorKind, Write as _},
        path::Path,
    },
};

/// The files of a project to copy, and what was left out.
#[derive(Debug, Default)]
struct Found {
    /// The path of each from the directory of the project, with `/` between the steps.
    files: Vec<String>,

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
            found.files.push(path);
        }
    }
    Ok(())
}

/// Makes the directory `name` in `directory` unless it is there, and opens it. A link in its
/// place is not followed, and is an error.
fn make_directory(directory: &Dir, name: &str) -> io::Result<Dir> {
    if let Err(error) = directory.create_dir(name)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    directory.open_dir_nofollow(name)
}

/// Copies the files at `paths` in `source` to the same paths in the directory `project`, which
/// has to be empty.
///
/// The files were found a moment ago, and somebody can have put a link in the place of one or of
/// a directory since. Neither side follows links, so nothing from elsewhere is copied, and nothing
/// is written elsewhere.
async fn copy(source: &DiskStorage, paths: &[String], project: &Dir) -> Result<(), String> {
    for path in paths {
        let failed = |error: io::Error| format!("{path}: {error}");
        let read = source.read(path, usize::MAX).await.map_err(|error| error.to_string())?;
        let Some(file) = read else {
            return Err(format!("{path}: it was removed or replaced by a link meanwhile"));
        };
        let (directories, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut directory = project.try_clone().map_err(failed)?;
        for step in directories.split('/').filter(|step| !step.is_empty()) {
            directory = make_directory(&directory, step).map_err(failed)?;
        }
        // It gets the usual permissions of a new file, and not those of the one that it is a copy
        // of, which may be one that nobody can write to.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut to = directory.open_with(name, &options).map_err(failed)?;
        to.write_all(&file.contents).and_then(|()| to.sync_all()).map_err(failed)?;
    }
    Ok(())
}

/// Adds the KiCad project in the directory `source` to the catalog, as a project with the ID `id`
/// in `folder`. It is called `name`, or what its project file is called.
///
/// Its files are copied to the directory for the ID ([`project_directory`]) in the directory
/// `storage`, which is the one that the server is started with. Hidden files and links are left
/// out. The storage cannot be in `source`, as the files of all its projects would be copied then.
///
/// The files come first, and the catalog last: if this stops in between, there are files that no
/// project has, and not a project without files. If the catalog refuses the project, its files
/// are removed again. If the catalog does not say whether it has it, they are kept.
///
/// This needs a Tokio runtime, as the storage that the files are read from does.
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
    let in_storage = |error: io::Error| format!("{}: {error}", storage.display());
    let in_source = |error: io::Error| format!("{}: {error}", source.display());
    // Without links, so that one directory is in the other if it is so by name.
    let source_at = fs::canonicalize(source).map_err(in_source)?;
    let storage_at = fs::canonicalize(storage).map_err(in_storage)?;
    let directory = project_directory(id.0);
    let (above, own) = directory.rsplit_once('/').unwrap_or(("", &directory));
    // Also if the source is in the storage, and the directories of the projects are in it.
    if storage_at.join(above).starts_with(&source_at) {
        let message = "has its projects in the directory of the project, so the files of every \
                       one of them would become files of this one: put the project in a \
                       directory of its own";
        return Err(format!("the storage {} {message}", storage.display()));
    }

    let mut found = Found::default();
    find(&source_at, "", &mut found)?;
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
    let source_files = DiskStorage::new(&source_at).map_err(in_source)?;

    let mut projects =
        Dir::open_ambient_dir(&storage_at, ambient_authority()).map_err(in_storage)?;
    for step in above.split('/').filter(|step| !step.is_empty()) {
        projects = make_directory(&projects, step).map_err(in_storage)?;
    }
    // This fails if there is one already. So everything in it is from here, and removing it
    // takes nothing from a project that has the ID.
    projects.create_dir(own).map_err(|error| format!("{directory}: {error}"))?;
    let remove = || {
        let _ = projects.remove_dir_all(own);
    };
    let copied = match projects.open_dir_nofollow(own) {
        Ok(project) => copy(&source_files, &found.files, &project).await,
        Err(error) => Err(format!("{directory}: {error}")),
    };
    if let Err(error) = copied {
        remove();
        return Err(error);
    }

    let new = NewItem { id, kind: ItemKind::Project, parent: folder, name: name.to_owned() };
    if let Err(error) = catalog.create(&new).await {
        // The catalog can have the project although it did not say so, such as when the database
        // went away right after it kept it.
        let is_unknown = matches!(
            error.kind,
            CatalogErrorKind::Unavailable | CatalogErrorKind::Busy | CatalogErrorKind::Other
        );
        let now = if is_unknown { catalog.item(id).await } else { Ok(None) };
        match now {
            // Nothing else has the ID. Somebody can have renamed or moved the project since.
            Ok(Some(Item { kind: ItemKind::Project, .. })) => {}
            Ok(_) => {
                remove();
                return Err(failed(error));
            }
            Err(_) => {
                let at = storage.join(&directory);
                return Err(format!(
                    "{error}\nThe catalog does not say whether it has the project now, so its \
                     files are kept, in {}. Look for {id} with `cva-admin list`, and remove them \
                     if it is not there.",
                    at.display()
                ));
            }
        }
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

#[cfg(all(test, unix))]
mod tests {
    use {super::*, std::os::unix::fs::symlink};

    /// A link that takes the place of a file or a directory after they were found is not copied
    /// through, as it can lead to the files of somebody else.
    #[tokio::test]
    async fn links_put_there_meanwhile() {
        let root = std::env::temp_dir().join(format!("cva-admin-{}", std::process::id()));
        let (source, other, to) = (root.join("source"), root.join("other"), root.join("to"));
        for directory in [&source, &other, &to] {
            fs::create_dir_all(directory.join("sheets")).unwrap();
        }
        fs::write(source.join("amp.kicad_pro"), "{}").unwrap();
        fs::write(other.join("secret.kicad_sch"), "secret").unwrap();
        fs::write(other.join("sheets/secret.kicad_sch"), "secret").unwrap();
        symlink(other.join("secret.kicad_sch"), source.join("secret.kicad_sch")).unwrap();
        fs::remove_dir(source.join("sheets")).unwrap();
        symlink(other.join("sheets"), source.join("sheets")).unwrap();

        let from = DiskStorage::new(&source).unwrap();
        let project = Dir::open_ambient_dir(&to, ambient_authority()).unwrap();
        let copied = copy(&from, &["amp.kicad_pro".to_owned()], &project).await;
        let file = copy(&from, &["secret.kicad_sch".to_owned()], &project).await;
        let below = copy(&from, &["sheets/secret.kicad_sch".to_owned()], &project).await;
        let is_there = |path: &str| to.join(path).exists();
        let found = (
            is_there("amp.kicad_pro"),
            is_there("secret.kicad_sch"),
            is_there("sheets/secret.kicad_sch"),
        );
        fs::remove_dir_all(&root).unwrap();
        assert_eq!((copied, found), (Ok(()), (true, false, false)));
        assert!(file.is_err() && below.is_err(), "{file:?} {below:?}");
    }
}
