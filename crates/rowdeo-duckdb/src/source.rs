//! What a connection reads: a database file, or a data file that DuckDB shows as a view.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use duckdb::{AccessMode, Config, Connection};
use rowdeo_core::{Error, READ_ONLY_REFUSAL, Result, number_after};

use crate::{
    connection::Control,
    quote,
    reader::{self, Table},
    script::text_literal,
    sheets,
};

/// How long to wait for somebody else who has the file.
const LOCK_TIMEOUT: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_millis(50);

/// Nothing is downloaded behind the user's back, and nothing they did not ask for is loaded.
pub const NO_DOWNLOAD: [(&str, &str); 2] = [
    ("autoinstall_known_extensions", "false"),
    ("autoload_known_extensions", "false"),
];

/// Opening a file read-only only protects this file: a statement could still write others, reach
/// the network or load code. This stops all of it, for good: the last line locks the others.
/// Without a folder for temporary files, there is no path left where COPY may write.
pub const LOCK: &str = "SET temp_directory = '';
    SET allow_community_extensions = false;
    SET allow_extension_repositories = 'forbidden';
    SET allow_persistent_secrets = false;
    SET enable_external_access = false;
    SET allowed_configs = ['TimeZone'];
    SET lock_configuration = true;";

/// Up to this size, all the lines of a CSV file are read to guess its types: DuckDB only looks at
/// the first 20480, and fails on a later one that does not fit.
const SMALL_CSV: u64 = 16 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Parquet,
    Excel,
    Avro,
    Arrow,
}

pub struct Source {
    path: PathBuf,
    read_only: bool,
    /// `None` for a DuckDB database.
    format: Option<Format>,
    /// The call that reads a CSV file, when more is known of it than DuckDB guesses.
    pub csv: Option<String>,
    /// What Rowdeo read of the file, as long as its date and size stay the same.
    tables: Mutex<Option<Known>>,
}

type Known = (SystemTime, u64, Arc<Vec<Table>>);

/// An open connection. Others can have the file once it is dropped.
pub struct Lease {
    /// `None` only while it is dropped.
    connection: Option<Connection>,
    /// The database file it shares.
    shared: Option<PathBuf>,
}

/// A database file that is open in this process. The locks of DuckDB only work between processes:
/// here, nothing else would keep a file from being open twice, and damaged.
struct Open {
    root: Connection,
    read_only: bool,
    leases: usize,
    /// Nobody else may have it, not even to read.
    alone: bool,
}

// ponytail: one lock for all files, held while one opens. One per file if a slow disk makes the
// others wait.
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Open>>> = LazyLock::new(Mutex::default);
static CLOSED: Condvar = Condvar::new();

fn open_files() -> MutexGuard<'static, HashMap<PathBuf, Open>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lease {
    pub fn connection(&self) -> &Connection {
        self.connection.as_ref().expect("only taken on drop")
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(path) = &self.shared else { return };
        let mut open = open_files();
        // Closed under the lock: the next one to open the file must find it free.
        self.connection = None;
        if let Some(file) = open.get_mut(path) {
            file.leases -= 1;
            if file.leases == 0 {
                open.remove(path);
                CLOSED.notify_all();
            }
        }
    }
}

impl Source {
    pub fn new(path: &str, read_only: bool, format: Option<Format>) -> Result<Self> {
        let path = Path::new(path);
        // This process has no folder of its own to start from.
        if !path.is_absolute() {
            return Err(Error::Connection(
                "enter the full path of the file, from the root of the disk".into(),
            ));
        }
        // DuckDB would create a missing one. Without links, a file has one name only.
        let found = fs::canonicalize(path).and_then(|path| Ok((fs::metadata(&path)?, path)));
        let (metadata, path) = found.map_err(|error| Error::Connection(error.to_string()))?;
        if !metadata.is_file() {
            return Err(Error::Connection("this is a folder, not a file".into()));
        }
        Ok(Self {
            path,
            read_only,
            format,
            csv: None,
            tables: Mutex::default(),
        })
    }

    pub fn is_data(&self) -> bool {
        self.format.is_some()
    }

    /// The same settings on no file at all.
    pub fn empty(&self) -> Self {
        Self {
            path: self.path.clone(),
            read_only: false,
            format: self.format,
            csv: Some("(SELECT 1)".into()),
            tables: Mutex::default(),
        }
    }

    /// All its lines are read to guess its types.
    pub fn is_small(&self) -> bool {
        self.bytes().is_some_and(|bytes| bytes <= SMALL_CSV)
    }

    /// Its path, in SQL.
    pub fn literal(&self) -> Result<String> {
        let path = self
            .path
            .to_str()
            .ok_or_else(|| Error::Connection("the path of this file is not valid text".into()))?;
        Ok(text_literal(path))
    }

    /// Size of a data file.
    pub fn bytes(&self) -> Option<u64> {
        self.format?;
        fs::metadata(&self.path).ok().map(|file| file.len())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens a database file read-only, and keeps everybody from writing to it, and the rest of
    /// this process from having it at all.
    pub fn open_alone(&self) -> Result<Lease> {
        let source = Self {
            path: self.path.clone(),
            read_only: true,
            format: None,
            csv: None,
            tables: Mutex::default(),
        };
        source.lease_when_free(&Control::default(), true)
    }

    /// Blocks while somebody else has the file, up to a point.
    pub fn open(&self, control: &Control) -> Result<Lease> {
        if let Some(format) = self.format {
            let connection = self.open_data(format)?;
            return Ok(Lease {
                connection: Some(connection),
                shared: None,
            });
        }
        self.lease_when_free(control, false)
    }

    fn lease_when_free(&self, control: &Control, alone: bool) -> Result<Lease> {
        let start = Instant::now();
        let mut open = open_files();
        loop {
            if control.is_stopped() {
                return Err(Error::Cancelled);
            }
            let refused = match open.get_mut(&self.path) {
                Some(file) if file.alone => Error::Connection(
                    "Rowdeo is copying this file. Try again when it is done.".into(),
                ),
                Some(_) if alone => Error::Connection(
                    "This file is in use in Rowdeo. Close its results and end its transaction, then try again.".into(),
                ),
                Some(file) if file.read_only == self.read_only => {
                    let connection = file.root.try_clone().map_err(|error| self.error(error))?;
                    file.leases += 1;
                    return Ok(self.lease(connection));
                }
                Some(_) => Error::Connection(
                    "This file is in use by another Rowdeo connection, which is not read-only when this one is, or the reverse. Close its results, then try again.".into(),
                ),
                None => match self.open_database() {
                    Ok((root, connection)) => {
                        let read_only = self.read_only;
                        let file = Open { root, read_only, leases: 1, alone };
                        open.insert(self.path.clone(), file);
                        return Ok(self.lease(connection));
                    }
                    Err(error) if is_locked(&error) => Error::Connection(format!(
                        "Another program is using this file. DuckDB lets only one write to it, and nobody read it meanwhile: close it there, then try again.\n{error}"
                    )),
                    Err(error) => return Err(self.error(error)),
                },
            };
            if start.elapsed() > LOCK_TIMEOUT {
                return Err(refused);
            }
            let waited = CLOSED.wait_timeout(open, RETRY);
            open = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn lease(&self, connection: Connection) -> Lease {
        Lease {
            connection: Some(connection),
            shared: Some(self.path.clone()),
        }
    }

    fn open_database(&self) -> duckdb::Result<(Connection, Connection)> {
        let mode = if self.read_only {
            AccessMode::ReadOnly
        } else {
            AccessMode::ReadWrite
        };
        let root = Connection::open_with_flags(&self.path, config()?.access_mode(mode)?)?;
        if self.read_only {
            root.execute_batch(LOCK)?;
        }
        let connection = root.try_clone()?;
        Ok((root, connection))
    }

    /// A database in memory, with a view named after the file, or one for each sheet.
    fn open_data(&self, format: Format) -> Result<Connection> {
        let failed = |error| self.error(error);
        let connection = Connection::open_in_memory_with_flags(config().map_err(failed)?);
        let connection = connection.map_err(failed)?;
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let read = match format {
            Format::Csv | Format::Parquet => {
                let file = self.literal()?;
                match (format, &self.csv) {
                    (Format::Parquet, _) => format!("read_parquet({file})"),
                    (_, Some(read)) => read.clone(),
                    _ if self.is_small() => {
                        format!("read_csv({file}, sample_size = -1)")
                    }
                    _ => format!("read_csv({file})"),
                }
            }
            Format::Excel | Format::Avro | Format::Arrow => {
                let tables = self.tables(format, &name)?;
                reader::create_views(&connection, tables).map_err(failed)?;
                if self.read_only {
                    connection.execute_batch(LOCK).map_err(failed)?;
                }
                return Ok(connection);
            }
        };
        let view = format!("CREATE VIEW {} AS FROM {read}", quote(&name));
        connection.execute_batch(&view).map_err(failed)?;
        Ok(connection)
    }

    /// Reading a workbook is long: once is enough.
    fn tables(&self, format: Format, name: &str) -> Result<Arc<Vec<Table>>> {
        let failed = |error: String| Error::Connection(error);
        let stamp = || {
            let file = fs::metadata(&self.path)?;
            Ok((file.modified()?, file.len()))
        };
        let (date, size) = stamp().map_err(|error: std::io::Error| failed(error.to_string()))?;
        let mut known = self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, bytes, tables)) = &*known
            && (*at, *bytes) == (date, size)
        {
            return Ok(tables.clone());
        }
        let tables = match format {
            Format::Excel => sheets::read(&self.path),
            Format::Avro => reader::avro(&self.path, name),
            _ => reader::arrow(&self.path, name),
        };
        let tables = Arc::new(tables.map_err(|error| failed(error.to_string()))?);
        *known = Some((date, size, tables.clone()));
        Ok(tables)
    }

    pub fn error(&self, error: duckdb::Error) -> Error {
        let mut message = error.to_string();
        let kind = message
            .split(" Error: ")
            .next()
            .unwrap_or_default()
            .to_owned();
        if kind == "INTERRUPT" {
            return Error::Cancelled;
        }
        // What the engine says when it refuses, whatever the statement was.
        let refused = kind == "Permission"
            || message.contains("read-only mode")
            || message.contains("disabled by configuration")
            || message.contains("disabled through configuration")
            || message.contains("configuration has been locked");
        if self.read_only && refused {
            message = format!("{READ_ONLY_REFUSAL}\n{message}");
        }
        Error::Server {
            code: None,
            line: number_after(&message, "\nLINE "),
            message,
        }
    }
}

pub fn config() -> duckdb::Result<Config> {
    let mut config = Config::default();
    for (name, value) in NO_DOWNLOAD {
        config = config.with(name, value)?;
    }
    Ok(config)
}

/// By another process.
fn is_locked(error: &duckdb::Error) -> bool {
    let message = error.to_string();
    message.contains("Could not set lock on file")
        || message.contains("being used by another process")
}
