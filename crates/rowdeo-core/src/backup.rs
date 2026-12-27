//! A copy of a whole database in a new file. The copy is a database like the first one: restoring
//! it is to copy it again.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::{Canceller, Error, Result, async_trait};

/// What a backup would be, for the user to review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contents {
    pub holds: Vec<String>,
    pub leaves_out: Vec<String>,
    pub bytes: u64,
    /// The program that does the work, when it is not Rowdeo.
    pub tool: Option<String>,
    /// Each part of the backup to restore, in the words of the tool.
    pub entries: Vec<String>,
    /// What restoring could do, that the user must accept first. For a backup, why it may have
    /// holes.
    pub warning: Option<String>,
    /// What happens on the server meanwhile, and what the file is good for.
    pub notes: Vec<String>,
    /// How the names of such files end, when a tool writes them.
    pub extension: Option<&'static str>,
}

/// What a request on a server needs, and that a file does without.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Place {
    /// `None` for the database of the connection.
    pub database: Option<String>,
    /// Where the user says that the tools are.
    pub tools: Option<PathBuf>,
}

/// What was read in the new file once written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Copied {
    pub holds: Vec<String>,
    pub bytes: u64,
    /// Damage that the copy has too.
    pub damage: Option<String>,
    /// What the tool said, though it succeeded.
    pub notes: Option<String>,
}

/// How far a copy is. Cancelling it only asks: the copy then stops and removes what it wrote.
#[derive(Default)]
pub struct Copying {
    pub stopped: Arc<AtomicBool>,
    percent: AtomicU64,
    bytes: AtomicU64,
}

impl Copying {
    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Relaxed)
    }

    /// For a copy whose end is not known: all that can be said is what is there.
    pub fn wrote(&self, bytes: u64) {
        self.bytes.store(bytes, Relaxed);
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Relaxed)
    }

    /// To call between two pieces.
    pub fn reached(&self, done: u64, total: u64) -> Result<()> {
        if self.stopped.load(Relaxed) {
            return Err(Error::Cancelled);
        }
        self.percent.store(done * 100 / total.max(1), Relaxed);
        Ok(())
    }

    pub fn percent(&self) -> u64 {
        self.percent.load(Relaxed)
    }
}

#[async_trait]
impl Canceller for Copying {
    async fn cancel(&self) -> Result<()> {
        self.stop();
        Ok(())
    }
}

/// A file being written in a private folder next to its place. It only gets there in `finish`:
/// dropping this before leaves nothing.
pub struct NewFile {
    folder: TempDir,
    to: PathBuf,
    /// Endings of the files that the database keeps next to its own.
    sides: &'static [&'static str],
}

impl NewFile {
    pub fn create(to: &Path, sides: &'static [&'static str]) -> Result<Self> {
        let (Some(parent), Some(_)) = (to.parent().filter(|_| to.is_absolute()), to.file_name())
        else {
            return Err(Error::Unsupported("choose the full path of a file".into()));
        };
        let mut builder = tempfile::Builder::new();
        builder.prefix(".rowdeo-");
        let folder = builder.tempdir_in(parent).map_err(error)?;
        let new = Self {
            folder,
            to: to.to_owned(),
            sides,
        };
        new.check_free()?;
        Ok(new)
    }

    /// Where to write. It has the final name, since a database may take its own from it.
    pub fn path(&self) -> PathBuf {
        let name = self.to.file_name().unwrap_or_default();
        self.folder.path().join(name)
    }

    /// The database would take a file left there by another one for its own, and be damaged.
    fn check_free(&self) -> Result<()> {
        let sides = self.sides.iter().map(|side| beside(&self.to, side));
        for path in [self.to.clone()].into_iter().chain(sides) {
            // A link that leads nowhere is there too.
            if fs::symlink_metadata(&path).is_ok() {
                return Err(taken(&path));
            }
        }
        Ok(())
    }

    /// Its size. The database must be closed. Who may read `source` may read the new file: only the
    /// user when there is none.
    pub fn finish(self, source: Option<&Path>) -> Result<u64> {
        let written = self.path();
        let bytes = fs::metadata(&written).map_err(error)?.len();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = match source {
                Some(source) => fs::metadata(source).map_err(error)?.permissions().mode(),
                None => 0,
            };
            // A new file is its owner's to write.
            let permissions = fs::Permissions::from_mode(mode & 0o777 | 0o600);
            fs::set_permissions(&written, permissions).map_err(error)?;
        }
        #[cfg(not(unix))]
        let _ = source;
        let file = fs::OpenOptions::new().write(true).open(&written);
        file.and_then(|file| file.sync_all()).map_err(error)?;
        self.check_free()?;
        // Takes the name first, and fails if somebody has it: a rename alone would replace their
        // file, and not every disk can refuse to.
        match fs::File::create_new(&self.to) {
            Ok(_) => {}
            Err(refused) if refused.kind() == io::ErrorKind::AlreadyExists => {
                return Err(taken(&self.to));
            }
            Err(refused) => return Err(error(refused)),
        }
        if let Err(refused) = fs::rename(&written, &self.to) {
            fs::remove_file(&self.to).ok();
            return Err(error(refused));
        }
        Ok(bytes)
    }
}

/// `path` with `side` at its end.
pub fn beside(path: &Path, side: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(side);
    name.into()
}

/// The parts that are there, in words.
pub fn describe(parts: &[(u64, &str, &str)]) -> Vec<String> {
    let there = parts.iter().filter(|(count, ..)| *count > 0);
    there
        .map(|(count, one, many)| format!("{count} {}", if *count == 1 { one } else { many }))
        .collect()
}

fn taken(path: &Path) -> Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Error::Unsupported(format!(
        "{name} already exists in this folder, and Rowdeo never writes over a file. Choose another name."
    ))
}

pub fn error(error: io::Error) -> Error {
    Error::Unsupported(format!("The new file could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_takes_a_free_name() {
        let folder = tempfile::tempdir().unwrap();
        let left = || fs::read_dir(folder.path()).unwrap().count();
        let to = folder.path().join("new.db");
        let write = |new: &NewFile| fs::write(new.path(), "rows").unwrap();

        // Given up.
        let new = NewFile::create(&to, &["-wal"]).unwrap();
        write(&new);
        drop(new);
        assert_eq!(left(), 0);

        // Somebody takes the name, or that of a side file, before or while it is written.
        let new = NewFile::create(&to, &["-wal"]).unwrap();
        write(&new);
        fs::write(&to, "mine").unwrap();
        let refused = new.finish(Some(folder.path())).unwrap_err().to_string();
        assert!(refused.contains("already exists"), "{refused}");
        assert!(NewFile::create(&to, &[]).is_err());
        assert_eq!(fs::read_to_string(&to).unwrap(), "mine");
        fs::remove_file(&to).unwrap();
        fs::write(beside(&to, "-wal"), "old").unwrap();
        assert!(NewFile::create(&to, &["-wal"]).is_err());
        assert_eq!(left(), 1);

        let source = folder.path().join("source");
        fs::write(&source, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&source, fs::Permissions::from_mode(0o440)).unwrap();
        }
        let new = NewFile::create(&to, &[]).unwrap();
        write(&new);
        assert_eq!(new.finish(Some(&source)).unwrap(), 4);
        assert_eq!(fs::read_to_string(&to).unwrap(), "rows");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&to).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
        assert_eq!(left(), 3);
        assert!(NewFile::create(Path::new("new.db"), &[]).is_err());
    }
}
