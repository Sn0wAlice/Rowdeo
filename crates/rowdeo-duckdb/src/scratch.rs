//! A DuckDB for the rows of other servers, while they are compared or combined: little memory, and
//! a private folder for the rest.

use std::{
    fs::{self, File},
    io,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use duckdb::{Config, Connection, InterruptHandle};
use rowdeo_core::{Error, Result};
use tempfile::TempDir;

use crate::{script::text_literal, source::NO_DOWNLOAD};

const PREFIX: &str = "rowdeo-rows-";
const LOCK: &str = "lock";
const MEMORY: &str = "256MB";
const DISK: &str = "10GB";
/// Between two attempts at stopping a statement.
const RETRY: Duration = Duration::from_millis(5);

/// Its calls block. The rows go away with it.
pub struct Scratch {
    connection: Mutex<Connection>,
    handle: Arc<InterruptHandle>,
    stopped: AtomicBool,
    running: AtomicBool,
    // After the connection, which has files open in it.
    _lock: File,
    pub(crate) _folder: TempDir,
}

impl Scratch {
    /// `tables` is the SQL that makes them.
    pub fn new(tables: &str) -> Result<Self> {
        let place = std::env::temp_dir();
        sweep(&place);
        let made = private_folder(&place);
        let (folder, lock) =
            made.map_err(|error| Error::Unsupported(format!("No temporary folder: {error}")))?;
        let connection = open(&folder, tables).map_err(explain)?;
        Ok(Self {
            handle: connection.interrupt_handle(),
            connection: Mutex::new(connection),
            stopped: AtomicBool::new(false),
            running: AtomicBool::new(false),
            _lock: lock,
            _folder: folder,
        })
    }

    /// Runs one statement: DuckDB forgets an interruption that comes between two.
    pub fn run<T>(&self, work: impl FnOnce(&Connection) -> duckdb::Result<T>) -> Result<T> {
        let connection = self.connection.lock();
        let connection = connection.unwrap_or_else(PoisonError::into_inner);
        self.step(|| work(&connection))
    }

    /// Gives the connection for longer. Each part that takes time goes through `step`.
    pub fn hold<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let connection = self.connection.lock();
        work(&connection.unwrap_or_else(PoisonError::into_inner))
    }

    pub fn step<T>(&self, work: impl FnOnce() -> duckdb::Result<T>) -> Result<T> {
        self.running.store(true, SeqCst);
        let done = (!self.stopped.load(SeqCst)).then(work);
        self.running.store(false, SeqCst);
        match done {
            Some(Ok(done)) => Ok(done),
            Some(Err(error)) if !self.stopped.load(SeqCst) => Err(explain(error)),
            _ => Err(Error::Cancelled),
        }
    }

    /// Ends what runs, and refuses the rest. Whether something was running.
    pub fn stop(&self) -> bool {
        self.stopped.store(true, SeqCst);
        self.handle.interrupt();
        self.running.load(SeqCst)
    }

    /// Returns once nothing runs: DuckDB forgets an interruption that comes just before a statement.
    pub async fn stopped(&self) {
        while self.stop() {
            tokio::time::sleep(RETRY).await;
        }
    }
}

/// Only this user can read it. The lock says that it is in use, and ends with the process.
fn private_folder(place: &Path) -> io::Result<(TempDir, File)> {
    let mut folder = tempfile::Builder::new();
    folder.prefix(PREFIX);
    // On Windows, the temporary folder of a user is private already.
    #[cfg(unix)]
    folder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let folder = folder.tempdir_in(place)?;
    // Under its final name, it is always locked.
    let new = folder.path().join("new");
    let lock = File::create(&new)?;
    lock.try_lock()?;
    fs::rename(new, folder.path().join(LOCK))?;
    Ok((folder, lock))
}

/// Removes the folders of processes that were killed: they may hold rows.
fn sweep(place: &Path) {
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        let is_ours = entry.file_name().to_string_lossy().starts_with(PREFIX);
        // Not through a link that somebody else left there.
        if is_ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let lock = File::options().write(true).open(entry.path().join(LOCK));
            if lock.is_ok_and(|lock| lock.try_lock().is_ok()) {
                fs::remove_dir_all(entry.path()).ok();
            }
        }
    }
}

fn open(folder: &TempDir, tables: &str) -> duckdb::Result<Connection> {
    let mut config = Config::default();
    for (name, value) in NO_DOWNLOAD {
        config = config.with(name, value)?;
    }
    let connection = Connection::open_in_memory_with_flags(config)?;
    // `preserve_insertion_order` stays on: without it, rows read as a stream forget their ORDER BY.
    let place = text_literal(&folder.path().to_string_lossy());
    connection.execute_batch(&format!(
        "SET temp_directory = {place};
        SET max_temp_directory_size = '{DISK}';
        SET memory_limit = '{MEMORY}';
        SET threads = 2;
        SET allow_community_extensions = false;
        SET enable_external_access = false;
        SET lock_configuration = true;
        {tables}"
    ))?;
    Ok(connection)
}

fn explain(error: duckdb::Error) -> Error {
    let message = error.to_string();
    if message.contains("Out of Memory") || message.contains("max_temp_directory_size") {
        return Error::Unsupported(format!(
            "There is not enough room for these rows: Rowdeo uses up to {DISK} of temporary files.\n{message}"
        ));
    }
    Error::Unsupported(format!("DuckDB could not go through these rows: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// They may be production data.
    #[test]
    fn leaves_no_rows_behind() {
        let place = tempfile::tempdir().unwrap();
        let (used, lock) = private_folder(place.path()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(used.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let (killed, its_lock) = private_folder(place.path()).unwrap();
        fs::write(killed.path().join("rows"), "secret").unwrap();
        sweep(place.path());
        assert!(used.path().exists() && killed.path().exists());
        drop(its_lock);
        sweep(place.path());
        assert!(used.path().exists() && !killed.path().exists());
        drop(lock);
    }
}
