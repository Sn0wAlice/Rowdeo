//! Databases that are files on this machine, read by the SQLite inside the sidecar.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::Duration,
};

use rowdeo_core::{
    Batch, Canceller, Column, Error, Execution, READ_ONLY_REFUSAL, Result, Transaction, Values,
    async_trait,
};
use rusqlite::{
    OpenFlags, Rows,
    config::DbConfig,
    ffi::{SQLITE_AUTH, SQLITE_BUSY, SQLITE_LOCKED, SQLITE_NOTADB, SQLITE_READONLY},
    hooks::{AuthAction, Authorization},
    types::{Value, ValueRef},
};
use tokio::sync::oneshot;

use crate::{Connection, value};

/// How long to wait for another program that is writing.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct File {
    path: PathBuf,
    read_only: bool,
}

impl File {
    pub fn new(path: &str, read_only: bool) -> Result<Self> {
        let path = Path::new(path);
        // This process has no folder of its own to start from. It also keeps SQLite from reading
        // `file:...?mode=...` and `:memory:` in it.
        if !path.is_absolute() {
            return Err(Error::Connection(
                "enter the full path of the file, from the root of the disk".into(),
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            read_only,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// SQLite blocks the thread it runs on: each connection has its own.
    pub async fn connect(&self) -> Result<FileConnection> {
        let (requests, inbox) = mpsc::channel();
        let (opened, opening) = oneshot::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (file, stopped) = (self.clone(), stop.clone());
        let work = move || {
            let running = Arc::new(AtomicBool::new(false));
            match file.open(stopped.clone(), running.clone()) {
                Ok(connection) => {
                    opened.send(Ok(())).ok();
                    Worker {
                        connection,
                        stopped,
                        running,
                        read_only: file.read_only,
                    }
                    .serve(&inbox);
                }
                Err(error) => {
                    opened.send(Err(error)).ok();
                }
            }
        };
        let started = thread::Builder::new().name("sqlite".into()).spawn(work);
        started.map_err(|error| Error::Connection(error.to_string()))?;
        opening.await.map_err(|_| gone())??;
        Ok(FileConnection { requests, stop })
    }

    pub fn open(
        &self,
        stop: Arc<AtomicBool>,
        running: Arc<AtomicBool>,
    ) -> Result<rusqlite::Connection> {
        let refused = |error| self::error(error, self.read_only);
        // Without SQLITE_OPEN_CREATE, a missing file is an error, here and in ATTACH.
        let access = if self.read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let flags = access | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection =
            rusqlite::Connection::open_with_flags(&self.path, flags).map_err(refused)?;
        // SQLite then quietly opens it read-only.
        if !self.read_only && connection.is_readonly("main").map_err(refused)? {
            return Err(Error::Connection(
                "this file cannot be written: check its permissions, or make the connection read-only"
                    .into(),
            ));
        }
        let configured = (|| {
            connection.busy_timeout(LOCK_TIMEOUT)?;
            // SQL must not be able to damage the file, nor what a file from somebody else holds
            // (views, triggers) to call functions with side effects.
            connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
            connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
            // Not `sqlite3_interrupt`: it does nothing to a statement that is about to start.
            connection.progress_handler(1000, Some(move || stop.load(Relaxed)))?;
            if self.read_only {
                // `VACUUM INTO` writes a new file even from a read-only connection. It attaches
                // that file while it runs; an ATTACH of the user is seen before, when prepared,
                // and opens the other file read-only too.
                connection.authorizer(Some(move |context: rusqlite::hooks::AuthContext<'_>| {
                    match context.action {
                        AuthAction::Attach { .. } if running.load(Relaxed) => Authorization::Deny,
                        _ => Authorization::Allow,
                    }
                }))?;
            }
            Ok(())
        })();
        configured.map_err(refused)?;
        Ok(connection)
    }
}

/// Rolls back, then closes the file, on drop.
pub struct FileConnection {
    requests: mpsc::Sender<Request>,
    stop: Arc<AtomicBool>,
}

enum Request {
    Start(String, Vec<Value>, oneshot::Sender<Result<Vec<Column>>>),
    Next(usize, oneshot::Sender<Result<Batch>>),
    Query(String, Vec<Value>, oneshot::Sender<Result<Vec<Vec<Value>>>>),
    Transaction(oneshot::Sender<Result<Transaction>>),
}

impl FileConnection {
    async fn ask<T>(
        &self,
        request: impl FnOnce(oneshot::Sender<Result<T>>) -> Request,
    ) -> Result<T> {
        let (reply, answer) = oneshot::channel();
        self.requests.send(request(reply)).map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }
}

fn gone() -> Error {
    Error::Connection("the database was closed".into())
}

impl Drop for FileConnection {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[async_trait]
impl Execution for FileConnection {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Stop(self.stop.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.ask(|reply| Request::Start(statement.to_owned(), vec![], reply))
            .await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let (sql, values) = value::bound(statement, values, value::numbered)?;
        self.ask(|reply| Request::Start(sql, values, reply)).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        self.ask(|reply| Request::Next(max_rows, reply)).await
    }

    async fn transaction(&mut self) -> Result<Transaction> {
        self.ask(Request::Transaction).await
    }
}

#[async_trait]
impl Connection for FileConnection {
    async fn query(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Vec<Value>>> {
        self.ask(|reply| Request::Query(sql.to_owned(), params, reply))
            .await
    }

    async fn wait_for_locks(&mut self, time: Duration) -> Result<()> {
        let sql = format!("PRAGMA busy_timeout = {}", time.as_millis());
        self.query(&sql, vec![]).await.map(drop)
    }
}

struct Stop(Arc<AtomicBool>);

#[async_trait]
impl Canceller for Stop {
    async fn cancel(&self) -> Result<()> {
        self.0.store(true, Relaxed);
        Ok(())
    }
}

/// The thread of a connection.
struct Worker {
    connection: rusqlite::Connection,
    stopped: Arc<AtomicBool>,
    /// A statement is running, not only being prepared.
    running: Arc<AtomicBool>,
    read_only: bool,
}

impl Worker {
    fn serve(&self, requests: &mpsc::Receiver<Request>) {
        while let Ok(request) = requests.recv() {
            match request {
                Request::Start(sql, values, reply) => self.run(&sql, values, reply, requests),
                Request::Next(_, reply) => {
                    let error = Error::Unsupported("no statement is running".into());
                    reply.send(Err(error)).ok();
                }
                Request::Transaction(reply) => {
                    // Some errors, like a full disk, roll back on their own.
                    let state = match self.connection.is_autocommit() {
                        true => Transaction::None,
                        false => Transaction::Open,
                    };
                    reply.send(Ok(state)).ok();
                }
                Request::Query(sql, params, reply) => {
                    let rows = self.query(&sql, params);
                    reply.send(rows.map_err(|e| error(e, self.read_only))).ok();
                }
            }
        }
    }

    /// The rows of a statement borrow it, so it lives here from its first batch to its last.
    fn run(
        &self,
        sql: &str,
        values: Vec<Value>,
        reply: oneshot::Sender<Result<Vec<Column>>>,
        requests: &mpsc::Receiver<Request>,
    ) {
        let refused = |e| error(e, self.read_only);
        // A short statement ends before SQLite asks whether to go on.
        if self.stopped.load(Relaxed) {
            reply.send(Err(Error::Cancelled)).ok();
            return;
        }
        let mut statement = match self.connection.prepare(sql) {
            Ok(statement) => statement,
            Err(error) => {
                reply.send(Err(refused(error))).ok();
                return;
            }
        };
        let columns: Vec<_> = statement
            .columns()
            .map(|column| Column {
                name: column.name().to_owned(),
                type_name: type_name(column.decl_type()),
            })
            .collect();
        let writes = columns.is_empty();
        let changes_before = self.connection.total_changes();
        let mut rows = match statement.query(rusqlite::params_from_iter(values)) {
            Ok(rows) => rows,
            Err(error) => {
                reply.send(Err(refused(error))).ok();
                return;
            }
        };
        reply.send(Ok(columns)).ok();
        while let Ok(Request::Next(max_rows, reply)) = requests.recv() {
            let batch = self.stepping(|| next_batch(&mut rows, max_rows));
            let mut batch = batch.map_err(refused);
            let more = matches!(&batch, Ok(batch) if !batch.done);
            if let Ok(batch) = &mut batch
                && batch.done
                && writes
            {
                // SQLite only counts for INSERT, UPDATE and DELETE, and keeps the last count.
                let changed = self.connection.total_changes() != changes_before;
                batch.affected = Some(if changed {
                    self.connection.changes()
                } else {
                    0
                });
            }
            reply.send(batch).ok();
            if !more {
                return;
            }
        }
    }

    fn query(&self, sql: &str, params: Vec<Value>) -> rusqlite::Result<Vec<Vec<Value>>> {
        let mut statement = self.connection.prepare(sql)?;
        let width = statement.column_count();
        self.stepping(|| {
            let mut rows = statement.query(rusqlite::params_from_iter(params))?;
            let mut all = vec![];
            while let Some(row) = rows.next()? {
                let values = (0..width).map(|i| row.get_ref(i).map(owned));
                all.push(values.collect::<rusqlite::Result<_>>()?);
            }
            Ok(all)
        })
    }

    fn stepping<T>(&self, step: impl FnOnce() -> T) -> T {
        self.running.store(true, Relaxed);
        let result = step();
        self.running.store(false, Relaxed);
        result
    }
}

fn next_batch(rows: &mut Rows<'_>, max_rows: usize) -> rusqlite::Result<Batch> {
    let mut batch = Batch::default();
    while !batch.is_full(max_rows) {
        let Some(row) = rows.next()? else {
            batch.done = true;
            break;
        };
        let width = row.as_ref().column_count();
        let cells = (0..width).map(|i| row.get_ref(i).map(|cell| value::text(&owned(cell))));
        batch.push(cells.collect::<rusqlite::Result<_>>()?);
    }
    Ok(batch)
}

/// SQLite does not check that a text is UTF-8.
fn owned(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::Integer(number),
        ValueRef::Real(number) => Value::Real(number),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

/// Of a column of the result: an expression has none, and any row may have any type.
pub fn type_name(declared: Option<&str>) -> String {
    let declared = declared.filter(|name| !name.is_empty());
    declared.unwrap_or("any").to_owned()
}

pub fn error(error: rusqlite::Error, read_only: bool) -> Error {
    let mut line = None;
    let (code, mut message) = match error {
        rusqlite::Error::SqliteFailure(failure, message) => {
            let message = message.unwrap_or_else(|| failure.to_string());
            (failure.extended_code.get(), message)
        }
        rusqlite::Error::SqlInputError {
            error,
            msg,
            sql,
            offset,
        } => {
            // -1 when it is nowhere in particular.
            let before = usize::try_from(offset).ok().and_then(|end| sql.get(..end));
            line = before.map(|before| 1 + before.matches('\n').count());
            (error.extended_code.get(), msg)
        }
        rusqlite::Error::InvalidParameterCount(..) => {
            return Error::Unsupported(
                "this statement has parameters: replace them with values".into(),
            );
        }
        other => return Error::Unsupported(other.to_string()),
    };
    match code & 0xff {
        rusqlite::ffi::SQLITE_INTERRUPT => return Error::Cancelled,
        SQLITE_AUTH if read_only => message = format!("{READ_ONLY_REFUSAL}\n{message}"),
        SQLITE_READONLY if read_only && code == SQLITE_READONLY => {
            message = format!("{READ_ONLY_REFUSAL}\n{message}");
        }
        // Reading needs to write something else than the data.
        SQLITE_READONLY if read_only => {
            message = "SQLite cannot read this database without writing next to it, to share it or to finish an interrupted write. Its folder does not allow that: copy the file, and those with the same name ending in -wal or -journal, to a folder of yours.".into();
        }
        SQLITE_BUSY | SQLITE_LOCKED => {
            message.push_str("\nAnother program is using it. Try again when it is done.");
        }
        SQLITE_NOTADB => message.push_str(". It may also be encrypted."),
        _ => {}
    }
    Error::Server {
        code: Some(code.to_string()),
        message,
        line,
    }
}
