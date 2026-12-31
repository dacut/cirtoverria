use {
    crate::{BoxFuture, Storage, StoredFile, Version, Written, check_path, is_project, too_large},
    cva_kicad_project::FileError,
    std::{
        collections::BTreeMap,
        future::ready,
        sync::{Mutex, MutexGuard, PoisonError},
    },
};

/// A storage in memory, for tests. Its files can change while it is in use.
#[derive(Debug, Default)]
pub struct MemoryStorage(Mutex<Files>);

#[derive(Debug, Default)]
struct Files {
    files: BTreeMap<String, StoredFile>,

    /// How many times files were written.
    writes: u64,
}

impl Files {
    fn insert(&mut self, path: String, contents: Vec<u8>) -> Version {
        self.writes += 1;
        let version = Version::new(self.writes.to_string());
        self.files.insert(path, StoredFile { contents, version: version.clone() });
        version
    }
}

impl MemoryStorage {
    /// Creates an empty storage.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes a file. Its version changes even if its contents are the same.
    pub fn insert(&self, path: impl Into<String>, contents: impl Into<Vec<u8>>) {
        self.files().insert(path.into(), contents.into());
    }

    /// Removes a file. Gives whether there was one.
    pub fn remove(&self, path: &str) -> bool {
        self.files().files.remove(path).is_some()
    }

    fn files(&self) -> MutexGuard<'_, Files> {
        // Nothing can panic halfway through a change.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives what `get` makes of the file at `path`, if there is one.
    fn get<T>(
        &self,
        path: &str,
        get: impl FnOnce(&StoredFile) -> Result<T, FileError>,
    ) -> Result<Option<T>, FileError> {
        check_path(path)?;
        self.files().files.get(path).map(get).transpose()
    }
}

impl<'a> FromIterator<(&'a str, &'a str)> for MemoryStorage {
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(files: I) -> Self {
        let storage = Self::new();
        for (path, contents) in files {
            storage.insert(path, contents);
        }
        storage
    }
}

impl Storage for MemoryStorage {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        let projects = self.files().files.keys().filter(|path| is_project(path)).cloned().collect();
        Box::pin(ready(Ok(projects)))
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        Box::pin(ready(self.get(path, |file| {
            if file.contents.len() > max_bytes {
                return Err(too_large(path, max_bytes));
            }
            Ok(file.clone())
        })))
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        Box::pin(ready(self.get(path, |file| Ok(file.version.clone()))))
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        contents: Vec<u8>,
        was: Option<&'a Version>,
    ) -> BoxFuture<'a, Result<Written, FileError>> {
        let write = || {
            check_path(path)?;
            let mut files = self.files();
            if files.files.get(path).map(|file| &file.version) != was {
                return Ok(Written::Changed);
            }
            Ok(Written::Done(files.insert(path.to_owned(), contents)))
        };
        Box::pin(ready(write()))
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        cva_kicad_project::FileErrorKind,
        std::{
            pin::pin,
            task::{Context, Poll, Waker},
        },
    };

    /// These futures never wait.
    fn now<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("not ready"),
        }
    }

    #[test]
    fn files() {
        let files = [("b/b.kicad_pro", "{}"), ("a.kicad_pro", "{}"), ("a.kicad_sch", "abc")];
        let storage: MemoryStorage = files.into_iter().collect();
        assert_eq!(now(storage.projects()).unwrap(), ["a.kicad_pro", "b/b.kicad_pro"]);
        storage.insert("b/c/c.kicad_pro", "{}");
        storage.insert("bb/b.kicad_pro", "{}");
        assert_eq!(now(storage.projects_in("b")).unwrap(), ["b/b.kicad_pro"]);
        assert_eq!(now(storage.projects_in("b/c")).unwrap(), ["b/c/c.kicad_pro"]);
        assert_eq!(now(storage.projects_in("c")), Ok(Vec::new()));
        assert_eq!(now(storage.projects_in("b/")).unwrap_err().kind, FileErrorKind::InvalidPath);
        assert!(storage.remove("b/c/c.kicad_pro") && storage.remove("bb/b.kicad_pro"));

        let first = now(storage.read("a.kicad_sch", 3)).unwrap().unwrap();
        assert_eq!(first.contents, b"abc");
        assert_eq!(now(storage.version("a.kicad_sch")).unwrap(), Some(first.version.clone()));
        let error = now(storage.read("a.kicad_sch", 2)).unwrap_err();
        assert_eq!(error.kind, FileErrorKind::TooLarge);
        let error = now(storage.read("../a.kicad_sch", 3)).unwrap_err();
        assert_eq!(error.kind, FileErrorKind::InvalidPath);

        storage.insert("a.kicad_sch", "abd");
        assert_ne!(now(storage.version("a.kicad_sch")).unwrap(), Some(first.version));
        assert!(storage.remove("a.kicad_sch") && !storage.remove("a.kicad_sch"));
        assert_eq!(now(storage.read("a.kicad_sch", 3)), Ok(None));
        assert_eq!(now(storage.version("a.kicad_sch")), Ok(None));
    }

    #[test]
    fn writing() {
        let storage = MemoryStorage::new();
        let write = |contents: &str, was: Option<&Version>| {
            now(storage.write("a", contents.into(), was)).unwrap()
        };
        let Written::Done(first) = write("1", None) else { panic!("there was none") };
        assert_eq!(write("2", None), Written::Changed);
        let Written::Done(second) = write("2", Some(&first)) else { panic!("nobody changed it") };
        assert_eq!(write("3", Some(&first)), Written::Changed);
        let file = now(storage.read("a", 1)).unwrap().unwrap();
        assert_eq!(file, StoredFile { contents: b"2".to_vec(), version: second });
        assert!(now(storage.write("../a", Vec::new(), None)).is_err());
    }
}
