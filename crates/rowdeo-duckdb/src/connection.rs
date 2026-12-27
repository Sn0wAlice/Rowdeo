//! Runs statements on a thread of its own, since DuckDB blocks the one it is called from.

use std::{
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::Duration,
};

use duckdb::{
    InterruptHandle, Statement,
    arrow::{
        array::{Array, StringArray},
        record_batch::RecordBatch,
    },
    params_from_iter,
    types::{TimeUnit, Value, ValueRef},
};
use rowdeo_core::{
    Batch, Canceller, Cell, Column, Error, Execution, Result, Transaction, Values, async_trait,
    lex::bind,
};
use tokio::sync::oneshot;

use crate::{
    DIALECT,
    source::{LOCK, Lease, Source},
};

/// Between two attempts at stopping a statement.
const RETRY: Duration = Duration::from_millis(5);

/// What the thread shares with those who may stop it.
#[derive(Default)]
pub struct Control {
    stopped: AtomicBool,
    running: Mutex<Option<Arc<InterruptHandle>>>,
}

impl Control {
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Relaxed)
    }

    fn set_running(&self, handle: Option<Arc<InterruptHandle>>) {
        *self.running.lock().unwrap_or_else(PoisonError::into_inner) = handle;
    }

    /// Whether something had to be interrupted. DuckDB forgets an interruption that comes just
    /// before a statement starts: call this until it says no.
    fn interrupt(&self) -> bool {
        self.stopped.store(true, Relaxed);
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = &*running {
            handle.interrupt();
        }
        running.is_some()
    }
}

/// Rolls back, then lets go of the file, on drop.
pub struct Connection {
    requests: mpsc::Sender<Request>,
    control: Arc<Control>,
}

enum Request {
    Start(String, Vec<Cell>, oneshot::Sender<Result<Vec<Column>>>),
    Next(usize, oneshot::Sender<Result<Batch>>),
    Query(String, Vec<Cell>, oneshot::Sender<Result<Vec<Vec<Cell>>>>),
    Transaction(oneshot::Sender<Result<Transaction>>),
}

impl Connection {
    pub fn open(source: Arc<Source>) -> Result<Self> {
        let (requests, inbox) = mpsc::channel();
        let control = Arc::new(Control::default());
        let worker = Worker {
            source,
            control: control.clone(),
            keeps_state: false,
        };
        let work = move || worker.serve(&inbox);
        let started = thread::Builder::new().name("duckdb".into()).spawn(work);
        started.map_err(|error| Error::Connection(error.to_string()))?;
        Ok(Self { requests, control })
    }

    async fn ask<T>(
        &self,
        request: impl FnOnce(oneshot::Sender<Result<T>>) -> Request,
    ) -> Result<T> {
        let gone = || Error::Connection("the database was closed".into());
        let (reply, answer) = oneshot::channel();
        self.requests.send(request(reply)).map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// Runs a short statement of the driver to its end. Its columns must be texts.
    pub async fn query(&self, sql: &str, params: Vec<Cell>) -> Result<Vec<Vec<Cell>>> {
        self.ask(|reply| Request::Query(sql.to_owned(), params, reply))
            .await
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.control.interrupt() {
            let control = self.control.clone();
            thread::spawn(move || {
                while control.interrupt() {
                    thread::sleep(RETRY);
                }
            });
        }
    }
}

#[async_trait]
impl Execution for Connection {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Stop(self.control.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.ask(|reply| Request::Start(statement.to_owned(), vec![], reply))
            .await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let (sql, values) = bind(statement, DIALECT, values, false, |n| format!("${n}"))?;
        self.ask(|reply| Request::Start(sql, values, reply)).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        self.ask(|reply| Request::Next(max_rows, reply)).await
    }

    async fn transaction(&mut self) -> Result<Transaction> {
        self.ask(Request::Transaction).await
    }
}

struct Stop(Arc<Control>);

#[async_trait]
impl Canceller for Stop {
    async fn cancel(&self) -> Result<()> {
        while self.0.interrupt() {
            tokio::time::sleep(RETRY).await;
        }
        Ok(())
    }
}

struct Worker {
    source: Arc<Source>,
    control: Arc<Control>,
    /// The user ran something whose effects end with the connection, like SET or BEGIN.
    keeps_state: bool,
}

impl Worker {
    fn serve(mut self, requests: &mpsc::Receiver<Request>) {
        // Given back between two statements when nothing would be lost: an open file keeps other
        // programs from using it.
        let mut lease: Option<Lease> = None;
        while let Ok(request) = requests.recv() {
            let opened = match lease.take() {
                Some(lease) => Ok(lease),
                None => self.source.open(&self.control),
            };
            match (request, opened) {
                (Request::Start(sql, values, reply), Ok(opened)) => {
                    self.run(&opened, &sql, &values, reply, requests);
                    if self.keeps_state {
                        lease = Some(opened);
                    }
                }
                (Request::Query(sql, params, reply), Ok(opened)) => {
                    let rows = self.running(&opened, || query(&opened, &sql, params));
                    let rows = rows.map_err(|error| self.error(error));
                    self.keeps_state = sql == "BEGIN" || (self.keeps_state && sql != "COMMIT");
                    if self.keeps_state {
                        lease = Some(opened);
                    } else {
                        // Before the answer: what comes next may need the file.
                        drop(opened);
                    }
                    reply.send(rows).ok();
                }
                (Request::Transaction(reply), Ok(opened)) => {
                    let state = self.running(&opened, || transaction(&opened));
                    if self.keeps_state {
                        lease = Some(opened);
                    }
                    reply.send(state.map_err(|error| self.error(error))).ok();
                }
                (Request::Next(_, reply), opened) => {
                    lease = opened.ok();
                    let error = Error::Unsupported("no statement is running".into());
                    reply.send(Err(error)).ok();
                }
                (Request::Start(_, _, reply), Err(error)) => drop(reply.send(Err(error))),
                (Request::Query(_, _, reply), Err(error)) => drop(reply.send(Err(error))),
                (Request::Transaction(reply), Err(error)) => drop(reply.send(Err(error))),
            }
        }
    }

    /// While `work` runs, it can be interrupted.
    fn running<T>(
        &self,
        lease: &Lease,
        work: impl FnOnce() -> duckdb::Result<T>,
    ) -> duckdb::Result<T> {
        self.control
            .set_running(Some(lease.connection().interrupt_handle()));
        let result = if self.control.is_stopped() {
            Err(duckdb::Error::DuckDBFailure(
                duckdb::ffi::Error::new(duckdb::ffi::DuckDBError),
                None,
            ))
        } else {
            work()
        };
        self.control.set_running(None);
        result
    }

    fn error(&self, error: duckdb::Error) -> Error {
        if self.control.is_stopped() {
            return Error::Cancelled;
        }
        self.source.error(error)
    }

    /// The rows of a statement borrow it, so it lives here from its first batch to its last.
    fn run(
        &mut self,
        lease: &Lease,
        sql: &str,
        values: &[Cell],
        reply: oneshot::Sender<Result<Vec<Column>>>,
        requests: &mpsc::Receiver<Request>,
    ) {
        let connection = lease.connection();
        let mut statement = match self.running(lease, || connection.prepare(sql)) {
            Ok(statement) => statement,
            Err(error) => {
                reply.send(Err(self.error(error))).ok();
                return;
            }
        };
        if statement.parameter_count() != values.len() {
            let error = "Rowdeo only gives values to :name";
            reply.send(Err(Error::Unsupported(error.into()))).ok();
            return;
        }
        // DuckDB writes the values as text itself: only it knows all its types. It can only do so
        // for what returns rows and writes nothing.
        let texts = match self.running(lease, || as_text(connection, sql, values)) {
            Ok(texts) => texts,
            Err(error) => {
                reply.send(Err(self.error(error))).ok();
                return;
            }
        };
        let Some((mut texts, columns)) = texts else {
            let ran = self.running(lease, || run_other(connection, &mut statement, sql, values));
            match ran {
                Ok((columns, batch)) => {
                    self.keeps_state |= !only_writes(sql);
                    reply.send(Ok(columns)).ok();
                    send_all(batch, requests);
                }
                Err(error) => drop(reply.send(Err(self.error(error)))),
            }
            return;
        };
        drop(statement);
        let mut batches = match self.running(lease, || texts.stream_arrow(params_from_iter(values)))
        {
            Ok(batches) => batches,
            Err(error) => {
                reply.send(Err(self.error(error))).ok();
                return;
            }
        };
        reply.send(Ok(columns)).ok();
        let mut pending: Option<(RecordBatch, usize)> = None;
        while let Ok(Request::Next(max_rows, reply)) = requests.recv() {
            let batch = self.running(lease, || {
                let mut batch = Batch::default();
                while !batch.is_full(max_rows) {
                    let (rows, at) = match pending.take() {
                        Some(pending) => pending,
                        None => match batches.next().transpose()? {
                            Some(rows) => (rows, 0),
                            None => {
                                batch.done = true;
                                break;
                            }
                        },
                    };
                    if at < rows.num_rows() {
                        batch.push(rows.columns().iter().map(|c| text(c, at)).collect());
                        pending = Some((rows, at + 1));
                    }
                }
                Ok(batch)
            });
            let more = matches!(&batch, Ok(batch) if !batch.done);
            let batch = batch.map_err(|error| self.error(error));
            reply.send(batch).ok();
            if !more {
                return;
            }
        }
    }
}

pub fn text(column: &dyn Array, row: usize) -> Cell {
    let texts = column.as_any().downcast_ref::<StringArray>();
    texts
        .filter(|texts| texts.is_valid(row))
        .map(|texts| texts.value(row).to_owned())
}

/// Such a statement leaves nothing in the connection. Any other one may: SET, PREPARE, CREATE TEMP.
/// Wrong either way does no harm to the data.
fn only_writes(sql: &str) -> bool {
    let word = sql.split(|c: char| !c.is_ascii_alphabetic()).next();
    let word = word.unwrap_or_default().to_ascii_uppercase();
    matches!(&*word, "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "COPY")
}

/// Gives the rows of a statement that is already done.
fn send_all(mut all: Batch, requests: &mpsc::Receiver<Request>) {
    let mut rows = std::mem::take(&mut all.rows).into_iter().peekable();
    while let Ok(Request::Next(max_rows, reply)) = requests.recv() {
        let mut batch = Batch::default();
        while !batch.is_full(max_rows) && rows.peek().is_some() {
            batch.push(rows.next().unwrap_or_default());
        }
        batch.done = rows.peek().is_none();
        if batch.done {
            batch.affected = all.affected;
        }
        let done = batch.done;
        reply.send(Ok(batch)).ok();
        if done {
            return;
        }
    }
}

/// `is_autocommit` always says yes. Out of a transaction, each statement has one of its own.
fn transaction(lease: &Lease) -> duckdb::Result<Transaction> {
    let id = || query(lease, "SELECT CAST(txid_current() AS VARCHAR)", vec![]);
    let ids = id().and_then(|first| Ok((first, id()?)));
    match ids {
        Ok((first, second)) if first == second => Ok(Transaction::Open),
        Ok(_) => Ok(Transaction::None),
        Err(error) if error.to_string().contains("transaction is aborted") => {
            Ok(Transaction::Failed)
        }
        Err(error) => Err(error),
    }
}

/// A short statement of the driver, whose columns are all texts.
fn query(lease: &Lease, sql: &str, params: Vec<Cell>) -> duckdb::Result<Vec<Vec<Cell>>> {
    let mut statement = lease.connection().prepare(sql)?;
    let mut rows = statement.query(params_from_iter(params))?;
    let mut all = vec![];
    while let Some(row) = rows.next()? {
        let width = row.as_ref().column_count();
        // BEGIN and COMMIT answer with something else.
        let cells = (0..width).map(|index| match row.get_ref(index)? {
            ValueRef::Text(text) => Ok(Some(String::from_utf8_lossy(text).into_owned())),
            _ => Ok(None),
        });
        all.push(cells.collect::<duckdb::Result<_>>()?);
    }
    Ok(all)
}

/// Whether DuckDB can read this. Asked to an empty database: a mistake would end the transaction of
/// the user. There, all but a mistake in the syntax is about what does not exist.
fn is_syntax(sql: &str) -> bool {
    static EMPTY: LazyLock<duckdb::Result<Mutex<duckdb::Connection>>> = LazyLock::new(|| {
        let connection = duckdb::Connection::open_in_memory()?;
        connection.execute_batch(LOCK)?;
        Ok(Mutex::new(connection))
    });
    let Ok(empty) = &*EMPTY else {
        return false;
    };
    let empty = empty.lock().unwrap_or_else(PoisonError::into_inner);
    let refused = empty.prepare(sql).err();
    !refused.is_some_and(|error| {
        let error = error.to_string();
        // The second one is for a WITH that writes, which must stay on its own.
        error.starts_with("Parser Error") || error.contains("data-modifying statement")
    })
}

/// The same rows with every value as text, and the columns as they were. `None` when DuckDB does
/// not take the statement as a part of another one.
fn as_text<'a>(
    connection: &'a duckdb::Connection,
    sql: &str,
    values: &[Cell],
) -> duckdb::Result<Option<(Statement<'a>, Vec<Column>)>> {
    // `BEGIN` alone would be read as the name of a table.
    let one_word = sql.bytes().all(|byte| byte.is_ascii_alphabetic());
    // The line break ends a comment.
    let describe = format!("SELECT column_name, column_type FROM (DESCRIBE {sql}\n)");
    if one_word || !is_syntax(&describe) {
        return Ok(None);
    }
    let mut describe = connection.prepare(&describe)?;
    let columns = describe.query_map(params_from_iter(values), |row| {
        let type_name: String = row.get(1)?;
        Ok(Column {
            name: row.get(0)?,
            // The type of NULL alone comes with quotes.
            type_name: type_name.trim_matches('"').to_owned(),
        })
    });
    let columns: Vec<_> = columns?.collect::<duckdb::Result<_>>()?;
    let values: Vec<_> = (1..=columns.len())
        .map(|i| format!("CAST(#{i} AS VARCHAR)"))
        .collect();
    let sql = format!("SELECT {} FROM ({sql}\n)", values.join(", "));
    Ok(Some((connection.prepare(&sql)?, columns)))
}

/// Statements that write, or tell about the database. They run to their end at once.
fn run_other(
    connection: &duckdb::Connection,
    statement: &mut Statement<'_>,
    sql: &str,
    values: &[Cell],
) -> duckdb::Result<(Vec<Column>, Batch)> {
    let mut batch = Batch::default();
    batch.done = true;
    // The rows of RETURNING, as DuckDB writes them. Each value comes with its type.
    let texts = format!(
        "WITH written AS ({sql}\n)
        SELECT CAST(COLUMNS(*) AS VARCHAR), typeof(COLUMNS(*)) FROM written"
    );
    if is_syntax(&texts) {
        let mut texts = connection.prepare(&texts)?;
        let mut rows = texts.query(params_from_iter(values))?;
        let names = rows.as_ref().map(|statement| statement.column_names());
        let names = names.unwrap_or_default();
        let width = names.len() / 2;
        let mut columns: Vec<_> = names
            .into_iter()
            .take(width)
            .map(|name| Column {
                name,
                type_name: "VARCHAR".into(),
            })
            .collect();
        while let Some(row) = rows.next()? {
            if batch.rows.is_empty() {
                for (index, column) in columns.iter_mut().enumerate() {
                    column.type_name = row.get(width + index)?;
                }
            }
            let cells = (0..width).map(|index| row.get(index));
            batch.push(cells.collect::<duckdb::Result<_>>()?);
        }
        return Ok(counted(columns, batch));
    }
    let mut rows = statement.query(params_from_iter(values))?;
    let mut columns = vec![];
    if let Some(statement) = rows.as_ref() {
        for index in 0..statement.column_count() {
            columns.push(Column {
                name: statement.column_name(index)?.clone(),
                type_name: format!("{:?}", statement.column_logical_type(index)).to_uppercase(),
            });
        }
    }
    while let Some(row) = rows.next()? {
        let cells = columns.iter().enumerate().map(|(index, column)| {
            let value = match (row.get_ref(index)?.to_owned(), &*column.type_name) {
                (Value::Null, _) => return Ok(None),
                (Value::Text(text), _) => return Ok(Some(text)),
                (Value::Timestamp(TimeUnit::Microsecond, time), "TIMESTAMPTZ") => {
                    // Bound as it is, it would lose its time zone.
                    let sql = "SELECT CAST(make_timestamptz(?) AS VARCHAR)";
                    return connection.query_row(sql, [time], |row| row.get(0));
                }
                (value, _) => value,
            };
            connection.query_row("SELECT CAST(? AS VARCHAR)", [value], |row| row.get(0))
        });
        batch.push(cells.collect::<duckdb::Result<_>>()?);
    }
    Ok(counted(columns, batch))
}

/// A statement that returns nothing answers with a column of its own.
fn counted(columns: Vec<Column>, mut batch: Batch) -> (Vec<Column>, Batch) {
    match &*columns {
        [only] if only.name == "Count" => {
            let count = batch.rows.first().and_then(|row| row[0].as_ref());
            batch.affected = count.and_then(|count| count.parse().ok());
            batch.rows.clear();
            (vec![], batch)
        }
        [only] if only.name == "Success" && batch.rows.is_empty() => (vec![], batch),
        _ => (columns, batch),
    }
}
