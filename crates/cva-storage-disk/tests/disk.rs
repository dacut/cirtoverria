//! Reads files on the real file system.

use {
    cva_kicad_project::FileErrorKind,
    cva_storage::{Storage as _, Version, Written},
    cva_storage_disk::DiskStorage,
    std::{
        fs::{self, File},
        path::{Path, PathBuf},
    },
};

/// An empty directory with a directory `root` in it, for the storage, and one outside of it.
fn directory(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("disk-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("root/a/b")).unwrap();
    fs::create_dir_all(dir.join("outside")).unwrap();
    dir
}

#[tokio::test]
async fn projects() {
    let dir = directory("projects");
    let root = dir.join("root");
    for file in ["z.kicad_pro", "a/b/x y.kicad_pro", "a/B.KICAD_PRO", "a/b/x.kicad_sch"] {
        fs::write(root.join(file), "{}").unwrap();
    }
    for hidden in [".git", "a/d.kicad_pro"] {
        fs::create_dir(root.join(hidden)).unwrap();
        fs::write(root.join(hidden).join("no.kicad_pro.txt"), "").unwrap();
    }
    for hidden in [".git/no.kicad_pro", "._z.kicad_pro"] {
        fs::write(root.join(hidden), "").unwrap();
    }
    let deep = "d/".repeat(60);
    fs::create_dir_all(root.join(&deep)).unwrap();
    fs::write(root.join(&deep).join("x.kicad_pro"), "{}").unwrap();
    let deep = format!("{deep}x.kicad_pro");

    let storage = DiskStorage::new(&root).unwrap();
    let projects = storage.projects().await.unwrap();
    assert_eq!(projects, ["a/B.KICAD_PRO", "a/b/x y.kicad_pro", &deep, "z.kicad_pro"]);

    assert!(DiskStorage::new(dir.join("none")).is_err());
    assert!(DiskStorage::new(root.join("z.kicad_pro")).is_err());

    // Without the directory, nothing is known to be missing.
    let check_unavailable = async || {
        let path = "z.kicad_pro";
        for error in [
            storage.projects().await.unwrap_err(),
            storage.read(path, 10).await.unwrap_err(),
            storage.version(path).await.unwrap_err(),
        ] {
            assert_eq!(error.kind, FileErrorKind::Unavailable, "{error}");
        }
    };
    let away = dir.join("away");
    fs::rename(&root, &away).unwrap();
    check_unavailable().await;
    fs::write(&root, "a file").unwrap();
    check_unavailable().await;
    fs::remove_file(&root).unwrap();

    // Another directory in its place, as when a disk is no longer mounted, with or without files.
    #[cfg(unix)]
    {
        fs::create_dir(&root).unwrap();
        check_unavailable().await;
        let file = root.join("z.kicad_pro");
        fs::write(&file, "other").unwrap();
        check_unavailable().await;
        fs::write(&file, "more than the limit").unwrap();
        check_unavailable().await;
        fs::remove_file(&file).unwrap();
        // These would be other errors if the directory were the right one.
        std::os::unix::fs::symlink("../outside", &file).unwrap();
        check_unavailable().await;
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        check_unavailable().await;
        fs::remove_dir_all(&root).unwrap();
    }

    // It works again once the directory is back.
    fs::rename(&away, &root).unwrap();
    assert_eq!(storage.projects().await.unwrap(), projects);
    assert_eq!(storage.read("z.kicad_pro", 10).await.unwrap().unwrap().contents, b"{}");
}

#[tokio::test]
async fn files() {
    let root = directory("files").join("root");
    let storage = DiskStorage::new(&root).unwrap();
    let (path, file) = ("a/x.kicad_sch", root.join("a/x.kicad_sch"));
    assert_eq!(storage.read(path, 10).await, Ok(None));
    assert_eq!(storage.version(path).await, Ok(None));
    assert_eq!(storage.read("a/none/x", 10).await, Ok(None));

    fs::write(&file, "0123456789").unwrap();
    let first = storage.read(path, 10).await.unwrap().unwrap();
    assert_eq!(first.contents, b"0123456789");
    assert_eq!(storage.version(path).await.unwrap(), Some(first.version.clone()));
    assert_eq!(storage.read(path, 9).await.unwrap_err().kind, FileErrorKind::TooLarge);
    assert_eq!(storage.read("a/x.kicad_sch/y", 10).await, Ok(None));

    // The same size and time, and put in place as programs do that replace files at once.
    fs::write(root.join("new"), "0123456780").unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    File::options().write(true).open(root.join("new")).unwrap().set_modified(modified).unwrap();
    fs::rename(root.join("new"), &file).unwrap();
    let second = storage.read(path, 10).await.unwrap().unwrap();
    assert_eq!(second.contents, b"0123456780");
    assert_ne!(second.version, first.version);

    for path in ["a/b", "a", "../outside", "/etc/hosts", ""] {
        let error = storage.read(path, 10).await.unwrap_err();
        assert_eq!((error.path.as_str(), error.kind), (path, FileErrorKind::InvalidPath));
        assert_eq!(storage.version(path).await.unwrap_err().kind, FileErrorKind::InvalidPath);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn links() {
    use std::os::unix::fs::symlink;

    let dir = directory("links");
    let root = dir.join("root");
    fs::write(dir.join("outside/secret.kicad_pro"), "secret").unwrap();
    fs::write(root.join("a/real.kicad_pro"), "real").unwrap();
    symlink("a/real.kicad_pro", root.join("inside.kicad_pro")).unwrap();
    symlink("../outside/secret.kicad_pro", root.join("file.kicad_pro")).unwrap();
    symlink("../outside/none.kicad_pro", root.join("none.kicad_pro")).unwrap();
    symlink("../outside", root.join("out")).unwrap();
    symlink("..", root.join("a/loop")).unwrap();
    symlink("../root", dir.join("outside/back")).unwrap();
    symlink("none", root.join("broken.kicad_pro")).unwrap();

    // The root itself can be a link.
    symlink("root", dir.join("link")).unwrap();
    let storage = DiskStorage::new(dir.join("link")).unwrap();
    assert_eq!(storage.root(), fs::canonicalize(&root).unwrap());

    assert_eq!(storage.read("inside.kicad_pro", 10).await.unwrap().unwrap().contents, b"real");
    assert_eq!(storage.read("a/loop/none", 10).await, Ok(None));
    // Nothing tells which of these are there.
    let mut messages = Vec::new();
    for path in [
        "file.kicad_pro",
        "none.kicad_pro",
        "broken.kicad_pro",
        "out/secret.kicad_pro",
        "out/none.kicad_pro",
        "out/none/x",
        "out/secret.kicad_pro/x",
        "a/loop/out/secret.kicad_pro",
        "a/loop/out/none",
        // This would lead back.
        "out/back/a/real.kicad_pro",
        "out/none/a/real.kicad_pro",
    ] {
        let error = storage.read(path, 10).await.unwrap_err();
        assert_eq!(error.kind, FileErrorKind::PermissionDenied, "{path}");
        assert_eq!(storage.version(path).await, Err(error.clone()), "{path}");
        messages.push(error.message);
    }
    messages.dedup();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(storage.projects().await.unwrap(), ["a/real.kicad_pro", "inside.kicad_pro"]);
}

/// Directories that are not ours to read do not keep others from being listed.
#[cfg(unix)]
#[tokio::test]
async fn unreadable() {
    use std::os::unix::fs::PermissionsExt as _;

    let root = directory("unreadable").join("root");
    fs::write(root.join("a/b/hidden.kicad_pro"), "{}").unwrap();
    fs::write(root.join("a/x.kicad_pro"), "{}").unwrap();
    let set_mode = |mode| fs::set_permissions(root.join("a/b"), fs::Permissions::from_mode(mode));
    set_mode(0o000).unwrap();
    let projects = DiskStorage::new(&root).unwrap().projects().await;
    let can_read_all = fs::read_dir(root.join("a/b")).is_ok();
    set_mode(0o755).unwrap();
    // An administrator can read it anyway.
    if !can_read_all {
        assert_eq!(projects.unwrap(), ["a/x.kicad_pro"]);
    }
}

/// The names of everything in a directory.
fn names(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).unwrap();
    let mut names: Vec<_> =
        entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn writing() {
    let root = directory("writing").join("root");
    let storage = DiskStorage::new(&root).unwrap();
    let write = async |path: &str, contents: &str, was: Option<&Version>| match storage
        .write(path, contents.into(), was)
        .await
        .unwrap()
    {
        Written::Done(version) => Some(version),
        Written::Changed => None,
    };
    let (path, file) = ("a/x.kicad_sch", root.join("a/x.kicad_sch"));

    let first = write(path, "first", None).await.unwrap();
    assert_eq!(storage.version(path).await, Ok(Some(first.clone())));
    let second = write(path, "second", Some(&first)).await.unwrap();
    assert_eq!(storage.version(path).await, Ok(Some(second.clone())));
    assert_eq!(fs::read(&file).unwrap(), b"second");

    // Somebody has changed, added, or removed it.
    for was in [None, Some(&first)] {
        assert_eq!(write(path, "third", was).await, None);
    }
    fs::write(&file, "others").unwrap();
    assert_eq!(write(path, "third", Some(&second)).await, None);
    assert_eq!(fs::read(&file).unwrap(), b"others");
    fs::remove_file(&file).unwrap();
    assert_eq!(write(path, "third", Some(&second)).await, None);
    assert_eq!(names(&root.join("a")), ["b"]);

    for (path, kind) in [
        ("none/x", FileErrorKind::Other),
        ("a/b", FileErrorKind::InvalidPath),
        ("../outside/x", FileErrorKind::InvalidPath),
    ] {
        assert_eq!(storage.write(path, Vec::new(), None).await.unwrap_err().kind, kind, "{path}");
    }

    // Of several at once, one is first.
    let was = write("y", "", None).await.unwrap();
    let writers: Vec<_> = (0..20_u8)
        .map(|index| {
            let (storage, was) = (storage.clone(), was.clone());
            tokio::spawn(async move { storage.write("y", vec![index], Some(&was)).await.unwrap() })
        })
        .collect();
    let mut written = Vec::new();
    for (index, writer) in (0..).zip(writers) {
        if let Written::Done(version) = writer.await.unwrap() {
            written.push((index, version));
        }
    }
    let [(index, version)] = &written[..] else { panic!("{written:?}") };
    let now = storage.read("y", 10).await.unwrap().unwrap();
    assert_eq!((now.contents, now.version), (vec![*index], version.clone()));
    assert_eq!(names(&root), ["a", "y"]);
}

#[cfg(unix)]
#[tokio::test]
async fn writing_keeps_links_and_permissions() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let dir = directory("writing-links");
    let root = dir.join("root");
    let (file, link) = (root.join("a/real"), root.join("link"));
    fs::write(&file, "old").unwrap();
    let set_mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(&file, 0o640);
    symlink("a/real", &link).unwrap();
    symlink("a", root.join("linked")).unwrap();
    symlink("../outside", root.join("out")).unwrap();
    let storage = DiskStorage::new(&root).unwrap();

    let was = storage.version("link").await.unwrap();
    let written = storage.write("link", b"new".to_vec(), was.as_ref()).await.unwrap();
    assert!(matches!(written, Written::Done(_)));
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&file).unwrap(), b"new");
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);

    assert!(storage.write("linked/new", Vec::new(), None).await.is_ok());
    assert_eq!(names(&root.join("a")), ["b", "new", "real"]);
    let error = storage.write("out/new", Vec::new(), None).await.unwrap_err();
    assert_eq!(error.kind, FileErrorKind::PermissionDenied);
    assert!(names(&dir.join("outside")).is_empty());

    // Files that are not to be written to stay as they are, and so do those in such directories.
    let is_denied = async |path: &str| {
        let was = storage.version(path).await.unwrap();
        let result = storage.write(path, b"no".to_vec(), was.as_ref()).await;
        result.is_err_and(|error| error.kind == FileErrorKind::PermissionDenied)
    };
    set_mode(&file, 0o440);
    // An administrator can write to it anyway.
    if File::options().write(true).open(&file).is_err() {
        assert!(is_denied("a/real").await);
        set_mode(&file, 0o640);
        set_mode(&root.join("a"), 0o500);
        let denied = is_denied("a/real").await;
        set_mode(&root.join("a"), 0o700);
        assert!(denied);
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }
    assert_eq!(names(&root.join("a")), ["b", "new", "real"]);
}
