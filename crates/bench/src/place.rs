//! Files the runner writes. It never overwrites one: a directory it is given
//! must be new or empty, every file and folder in it must not exist yet, and
//! cleanup removes only what this process created.
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

fn failed(action: &str, path: &Path, error: std::io::Error) -> String {
    format!("cannot {action} {}: {error}", path.display())
}

/// Creates `path` for this user alone. An existing path is an error.
fn private(path: &Path) -> Result<(), String> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|e| failed("create", path, e))
}

/// An absolute path to a directory that was missing or empty, and whether
/// this call created it.
fn claim(path: &Path) -> Result<(PathBuf, bool), String> {
    let path = std::path::absolute(path).map_err(|e| failed("resolve", path, e))?;
    match fs::read_dir(&path) {
        Ok(mut entries) => match entries.next() {
            None => Ok((path, false)),
            Some(_) => Err(format!(
                "{} is not empty. Give a new directory: nothing is overwritten.",
                path.display()
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| failed("create", parent, e))?;
            }
            private(&path)?;
            Ok((path, true))
        }
        Err(e) => Err(failed("open", &path, e)),
    }
}

fn create(path: &Path) -> Result<File, String> {
    File::create_new(path).map_err(|e| failed("create", path, e))
}

/// Receipts of one run. They stay.
pub struct Receipts(PathBuf);
impl Receipts {
    pub fn claim(path: &Path) -> Result<Self, String> {
        Ok(Self(claim(path)?.0))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.0.join(name);
        create(&path)?
            .write_all(bytes)
            .map_err(|e| failed("write", &path, e))
    }
}

/// Mail stores of one run, removed when it ends in success or failure.
pub struct Scratch {
    path: PathBuf,
    created: bool,
    keep: bool,
    folders: Vec<PathBuf>,
}
impl Scratch {
    pub fn claim(path: &Path, keep: bool) -> Result<Self, String> {
        let (path, created) = claim(path)?;
        Ok(Self {
            path,
            created,
            keep,
            folders: vec![],
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// A new folder inside the directory.
    pub fn folder(&mut self, name: &str) -> Result<PathBuf, String> {
        let path = self.path.join(name);
        private(&path)?;
        self.folders.push(path.clone());
        Ok(path)
    }
    /// A new folder with a copy of the closed store in `from`.
    pub fn copy(&mut self, from: &Path, name: &str) -> Result<PathBuf, String> {
        let to = self.folder(name)?;
        for file in databases(from)? {
            copy_bytes(&file, &to.join(file.file_name().unwrap_or_default()))?;
        }
        Ok(to)
    }
    pub fn remove(&mut self, folder: &Path) -> Result<(), String> {
        if let Some(index) = self.folders.iter().position(|f| f == folder) {
            fs::remove_dir_all(folder).map_err(|e| failed("remove", folder, e))?;
            self.folders.swap_remove(index);
        }
        Ok(())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        for folder in &self.folders {
            let _ = fs::remove_dir_all(folder);
        }
        if self.created {
            // Fails, as it should, when anything else was put there.
            let _ = fs::remove_dir(&self.path);
        }
    }
}

/// Database files of a closed store, by name.
pub fn databases(store: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = vec![];
    for entry in fs::read_dir(store).map_err(|e| failed("open", store, e))? {
        let entry = entry.map_err(|e| failed("list", store, e))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".db") {
            found.push(path);
        } else if name.ends_with("-wal") && entry.metadata().is_ok_and(|m| m.len() > 0) {
            return Err(format!("{} was not closed cleanly", store.display()));
        }
    }
    found.sort();
    Ok(found)
}

/// Copies the bytes. `std::fs::copy` clones on APFS, and the first write to
/// each shared extent of a clone would then pay for the separation.
fn copy_bytes(from: &Path, to: &Path) -> Result<(), String> {
    let mut source = File::open(from).map_err(|e| failed("open", from, e))?;
    let mut target = create(to)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => target
                .write_all(&buffer[..n])
                .map_err(|e| failed("write", to, e))?,
            Err(e) => return Err(failed("read", from, e)),
        }
    }
    target.sync_all().map_err(|e| failed("write", to, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory below the system's temporary one, removed at the end.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("spoke-{name}-{}", std::process::id()));
            private(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_used_directory_is_refused_and_left_alone() {
        let temp = Temp::new("place-used");
        let note = temp.0.join("note.txt");
        fs::write(&note, "mine").unwrap();
        assert!(Scratch::claim(&temp.0, false).is_err());
        assert!(Receipts::claim(&temp.0).is_err());
        assert!(Scratch::claim(&note, false).is_err());
        assert_eq!(fs::read_to_string(&note).unwrap(), "mine");
    }

    #[test]
    fn cleanup_removes_only_what_it_created() {
        let temp = Temp::new("place-clean");

        // A new directory goes away with everything the run put there.
        let new = temp.0.join("a/new");
        let mut scratch = Scratch::claim(&new, false).unwrap();
        let golden = scratch.folder("golden").unwrap();
        assert!(scratch.folder("golden").is_err());
        fs::write(golden.join("mail.db"), "rows").unwrap();
        fs::write(golden.join("mail.lock"), "").unwrap();
        let copy = scratch.copy(&golden, "work").unwrap();
        assert_eq!(databases(&copy).unwrap(), [copy.join("mail.db")]);
        assert_eq!(fs::read_dir(&copy).unwrap().count(), 1);
        scratch.remove(&copy).unwrap();
        assert!(!copy.exists() && golden.exists());
        drop(scratch);
        assert!(!new.exists() && temp.0.join("a").exists());

        // A file someone else added survives, and so does its directory.
        let shared = temp.0.join("shared");
        let mut scratch = Scratch::claim(&shared, false).unwrap();
        scratch.folder("golden").unwrap();
        fs::write(shared.join("note.txt"), "mine").unwrap();
        drop(scratch);
        assert!(shared.join("note.txt").exists() && !shared.join("golden").exists());

        // An empty directory that was there before stays.
        let empty = temp.0.join("empty");
        private(&empty).unwrap();
        drop(Scratch::claim(&empty, false).unwrap());
        assert!(empty.exists());

        // Nothing is removed on request.
        let kept = temp.0.join("kept");
        Scratch::claim(&kept, true)
            .unwrap()
            .folder("golden")
            .unwrap();
        assert!(kept.join("golden").exists());
    }

    #[test]
    fn receipts_are_written_once() {
        let temp = Temp::new("place-once");
        let receipts = Receipts::claim(&temp.0.join("out")).unwrap();
        receipts.write("receipt.json", b"first").unwrap();
        assert!(receipts.write("receipt.json", b"second").is_err());
        let kept = fs::read(receipts.path().join("receipt.json")).unwrap();
        assert_eq!(kept, b"first");
    }

    #[test]
    fn a_store_with_unmerged_writes_is_not_copied() {
        let temp = Temp::new("place-wal");
        fs::write(temp.0.join("mail.db"), "rows").unwrap();
        fs::write(temp.0.join("mail.db-wal"), "").unwrap();
        assert_eq!(databases(&temp.0).unwrap().len(), 1);
        fs::write(temp.0.join("mail.db-wal"), "more").unwrap();
        assert!(databases(&temp.0).is_err());
    }
}
