//! Copies of what is not saved yet, for when the server stops.

use {
    crate::MAX_REMEMBERED,
    cva_kicad_common::Uuid,
    cva_storage::Version,
    serde::{Deserialize, Serialize},
    std::{
        collections::{BTreeMap, VecDeque},
        fs::{self, DirBuilder, File, TryLockError},
        io::{self, ErrorKind, Write as _},
        path::{Path, PathBuf},
        sync::Arc,
    },
};

/// The version of the format of [`Manifest`].
const FORMAT: u32 = 1;

const MANIFEST: &str = "manifest.json";

/// A directory on a local disk where a server keeps changes to projects until they are saved. If
/// the server stops, even at once, it has them again when it is started with the same directory.
///
/// It has a directory for each project that was edited. As long as a project has changes that are
/// not saved, it has these files, as they would be saved. What the manifest beside them lists is
/// what counts. It also has the IDs of the last commands, which stay there, so that a viewer that
/// lost its connection can send them again.
#[derive(Clone, Debug)]
pub struct RecoveryStore(Arc<Store>);

#[derive(Debug)]
struct Store {
    directory: PathBuf,

    /// No other server can use the directory as long as this is open.
    _lock: File,
}

impl RecoveryStore {
    /// Uses `directory`, which is made if there is none. It can be the same for several storages at
    /// the same time if they have other names, such as the paths of their directories. The name of
    /// a storage has to stay the same, or its changes are not found again.
    ///
    /// This fails if another server uses the directory for this storage.
    pub fn open(directory: impl AsRef<Path>, storage: &str) -> io::Result<Self> {
        let directory = directory.as_ref().join(directory_name(storage));
        create_directory(&directory)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("lock"))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::Error(error) => error,
            TryLockError::WouldBlock => {
                let message = format!("another server uses {}", directory.display());
                io::Error::new(ErrorKind::ResourceBusy, message)
            }
        })?;
        Ok(Self(Arc::new(Store { directory, _lock: lock })))
    }

    /// Where the changes to the project at `path` are.
    pub(crate) fn project(&self, path: &str) -> ProjectRecovery {
        ProjectRecovery {
            store: self.clone(),
            directory: self.0.directory.join(directory_name(path)),
            project: path.to_owned(),
            written: BTreeMap::new(),
            last_number: 0,
        }
    }
}

/// A name for the directory of something, since paths can have what names of files cannot.
fn directory_name(of: &str) -> String {
    Uuid::NIL.derive(of.bytes()).to_string()
}

/// Makes a directory, and those it is in. Others who use the computer cannot see what is in it, on
/// Unix.
fn create_directory(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        create_directory(parent)?;
    }
    let mut builder = DirBuilder::new();
    // Somebody else may have just made it.
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)?;
    path.parent().map_or(Ok(()), sync_directory)
}

/// Makes sure that new names in a directory stay if the computer stops. Only Unix has a way to do
/// this, and not every file system does it.
fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
        match File::open(path)?.sync_all() {
            Err(error)
                if !matches!(error.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported) =>
            {
                return Err(error);
            }
            _ => {}
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// A file with changes that are not saved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EditedFile {
    /// What was stored when it was first changed since it was last saved. `None` if there was no
    /// such file. If the file was written, but does not count as saved until others are that
    /// belong to it, this is what was written.
    pub(crate) base: Option<Version>,

    /// The file as it is now.
    pub(crate) text: Arc<str>,
}

/// Files with changes that are not saved, by path.
pub(crate) type EditedFiles = BTreeMap<String, EditedFile>;

/// The changes to a project that are not saved.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Unsaved {
    pub(crate) files: EditedFiles,

    /// The IDs of the last commands that were done, the latest at the end.
    pub(crate) commands: VecDeque<Uuid>,
}

/// Where the changes to a project are kept.
#[derive(Debug)]
pub(crate) struct ProjectRecovery {
    /// Keeps the directory locked.
    store: RecoveryStore,

    directory: PathBuf,
    project: String,

    /// The files that the manifest lists: what is in each, and its name in the directory.
    written: BTreeMap<String, (Arc<str>, String)>,

    /// The last number that a file got for its name.
    last_number: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct Manifest {
    format: u32,

    /// The path of the project, for people who look for something.
    project: String,

    files: Vec<ManifestFile>,
    commands: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct ManifestFile {
    path: String,

    /// The text of [`EditedFile::base`].
    base: Option<String>,

    /// The name of the file with the text.
    text: String,
}

impl ProjectRecovery {
    /// Reads what was written last. This waits for the disk, as [`write`](Self::write) does.
    pub(crate) fn read(&mut self) -> io::Result<Unsaved> {
        let manifest = match fs::read(self.directory.join(MANIFEST)) {
            Ok(manifest) => manifest,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Unsaved::default()),
            Err(error) => return Err(error),
        };
        let manifest: Manifest = serde_json::from_slice(&manifest)?;
        let invalid = |message: &str| io::Error::new(ErrorKind::InvalidData, message.to_owned());
        if manifest.format != FORMAT {
            return Err(invalid("they are from another version of this server"));
        }
        if manifest.project != self.project {
            return Err(invalid("they are of another project"));
        }

        let mut unsaved = Unsaved::default();
        for ManifestFile { path, base, text: name } in manifest.files {
            let number = name.split('.').next().and_then(|number| number.parse().ok());
            self.last_number = self.last_number.max(number.ok_or_else(|| invalid("a bad name"))?);
            let text: Arc<str> = fs::read_to_string(self.directory.join(&name))?.into();
            self.written.insert(path.clone(), (text.clone(), name));
            unsaved.files.insert(path, EditedFile { base: base.map(Version::new), text });
        }
        let commands = manifest.commands.iter().map(|id| id.parse());
        unsaved.commands = commands.collect::<Result<_, _>>().map_err(|_| invalid("a bad ID"))?;
        Ok(unsaved)
    }

    /// Replaces what was written last, all at once. When this returns, it stays even if the
    /// computer stops. If it fails, there is still what was written before.
    pub(crate) fn write(&mut self, unsaved: &Unsaved) -> io::Result<()> {
        let result = self.write_all(unsaved);
        // This also removes what was written in vain, which would fill the disk after some time. If
        // some of these stay, the next time removes them.
        let _ = self.remove_others();
        result
    }

    fn write_all(&mut self, unsaved: &Unsaved) -> io::Result<()> {
        create_directory(&self.directory)?;
        let mut written = BTreeMap::new();
        for (path, EditedFile { text, .. }) in &unsaved.files {
            let name = match self.written.get(path) {
                Some((old, name)) if Arc::ptr_eq(old, text) => name.clone(),
                _ => {
                    self.last_number += 1;
                    let name = format!("{}.txt", self.last_number);
                    self.write_file(&name, text.as_bytes())?;
                    name
                }
            };
            written.insert(path.clone(), (text.clone(), name));
        }

        let file = |(path, EditedFile { base, .. }): (&String, &EditedFile)| ManifestFile {
            path: path.clone(),
            base: base.as_ref().map(|base| base.as_str().to_owned()),
            text: written[path].1.clone(),
        };
        let skipped = unsaved.commands.len().saturating_sub(MAX_REMEMBERED);
        let manifest = Manifest {
            format: FORMAT,
            project: self.project.clone(),
            files: unsaved.files.iter().map(file).collect(),
            commands: unsaved.commands.iter().skip(skipped).map(Uuid::to_string).collect(),
        };
        const NEW_MANIFEST: &str = "manifest.new";
        self.write_file(NEW_MANIFEST, &serde_json::to_vec_pretty(&manifest)?)?;
        // The names of the files have to be there before what refers to them is.
        sync_directory(&self.directory)?;
        fs::rename(self.directory.join(NEW_MANIFEST), self.directory.join(MANIFEST))?;
        self.written = written;
        sync_directory(&self.directory)
    }

    fn write_file(&self, name: &str, contents: &[u8]) -> io::Result<()> {
        let mut file = File::create(self.directory.join(name))?;
        file.write_all(contents)?;
        file.sync_all()
    }

    /// Removes the files that the manifest does not list.
    fn remove_others(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let is_listed = self.written.values().any(|(_, written)| name == written.as_str());
            if name != MANIFEST && !is_listed {
                // One that cannot be removed does not keep the others.
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// The directory, for messages. Where it is on the computer is nobody else's business.
    pub(crate) fn name(&self) -> String {
        let of_store = self.store.0.directory.file_name().unwrap_or_default().display();
        format!("{of_store}/{}", directory_name(&self.project))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unsaved(files: &[(&str, Option<&str>, &str)], commands: usize) -> Unsaved {
        let file = |&(path, base, text): &(&str, Option<&str>, &str)| {
            (path.to_owned(), EditedFile { base: base.map(Version::new), text: text.into() })
        };
        let commands = (0..commands as u128).map(|number| Uuid(number.to_be_bytes()));
        Unsaved { files: files.iter().map(file).collect(), commands: commands.collect() }
    }

    fn names(directory: &Path) -> Vec<String> {
        let names = fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().file_name());
        let mut names: Vec<_> = names.map(|name| name.into_string().unwrap()).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn what_was_written_last_is_read() {
        let root = std::env::temp_dir().join(format!("cva-recovery-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = RecoveryStore::open(&root, "designs").unwrap();
        let reopened = || store.project("é/a.kicad_pro").read().unwrap();
        let mut project = store.project("é/a.kicad_pro");
        assert_eq!(project.read().unwrap(), Unsaved::default());

        let mut first = unsaved(&[("a", Some("1"), "A"), ("b", None, "B\n")], 2);
        project.write(&first).unwrap();
        assert_eq!(reopened(), first);
        assert_eq!(names(&project.directory), ["1.txt", "2.txt", "manifest.json"]);

        // Only what is different is written again.
        first.files.get_mut("b").unwrap().text = "C".into();
        project.write(&first).unwrap();
        assert_eq!((reopened(), names(&project.directory).len()), (first.clone(), 3));
        assert!(project.directory.join("1.txt").exists() && project.written["b"].1 == "3.txt");

        // What was left halfway does not count, and is not in the way.
        for name in ["4.txt", "7.txt", "manifest.new"] {
            fs::write(project.directory.join(name), "half").unwrap();
        }
        assert_eq!(reopened(), first);
        project = store.project("é/a.kicad_pro");
        project.read().unwrap();
        let second = unsaved(&[("b", Some("2"), "D")], 5);
        project.write(&second).unwrap();
        assert_eq!((reopened(), names(&project.directory).len()), (second.clone(), 2));

        // What was written in vain is removed.
        fs::create_dir(project.directory.join("manifest.new")).unwrap();
        for text in ["E", "F"] {
            assert!(project.write(&unsaved(&[("b", Some("2"), text)], 5)).is_err());
        }
        assert_eq!((reopened(), names(&project.directory).len()), (second.clone(), 3));
        fs::remove_dir(project.directory.join("manifest.new")).unwrap();

        // Others have nothing to do with it.
        assert_eq!(store.project("é/b.kicad_pro").read().unwrap(), Unsaved::default());
        assert_eq!(
            RecoveryStore::open(&root, "designs").unwrap_err().kind(),
            ErrorKind::ResourceBusy
        );
        let other = RecoveryStore::open(&root, "others").unwrap();
        assert_eq!(other.project("é/a.kicad_pro").read().unwrap(), Unsaved::default());

        // It has only so many commands.
        project.write(&unsaved(&[], MAX_REMEMBERED + 3)).unwrap();
        let commands = reopened().commands;
        assert_eq!((commands.len(), commands[0]), (MAX_REMEMBERED, Uuid(3_u128.to_be_bytes())));

        // What cannot be read is not taken for nothing.
        for manifest in ["{", r#"{"format": 2, "project": "", "files": [], "commands": []}"#] {
            fs::write(project.directory.join(MANIFEST), manifest).unwrap();
            assert!(store.project("é/a.kicad_pro").read().is_err());
        }
        assert!(project.name().ends_with(&directory_name("é/a.kicad_pro")));

        drop((project, store, other));
        assert!(RecoveryStore::open(&root, "designs").is_ok());
        fs::remove_dir_all(&root).unwrap();
    }
}
