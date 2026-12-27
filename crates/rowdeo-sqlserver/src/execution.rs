use std::sync::Arc;

use rowdeo_core::{
    Batch, Canceller, Column, Error, Execution, READ_ONLY_REFUSAL, Result, Transaction, async_trait,
};

use crate::client::{Client, Definition, Event, Stopper};

/// Rows asked at once from a cursor. They are still read one by one.
const FETCH: i32 = 1000;

pub struct SqlServerExecution {
    client: Client,
    read_only: bool,
    /// Runs the statements through a cursor that only reads. SQL Server has no read-only
    /// transaction, but it refuses such a cursor on anything else than one SELECT.
    cursors: bool,
    state: State,
    /// Nothing came yet from the last fetch of the cursor.
    last: bool,
}

enum State {
    Idle,
    /// The rows of the first result, then whatever follows.
    Rows,
    Cursor(i32),
    /// Nothing left to read, but not told yet.
    Done(Option<u64>),
}

impl SqlServerExecution {
    pub fn new(client: Client, read_only: bool, cursors: bool) -> Self {
        Self {
            client,
            read_only,
            cursors,
            state: State::Idle,
            last: false,
        }
    }

    async fn open(&mut self, statement: &str) -> Result<Vec<Column>> {
        let column = |column: &Definition| Column {
            name: column.name.clone(),
            type_name: column.type_.name.clone(),
        };
        if self.cursors {
            let (cursor, columns) = self.client.open_cursor(statement).await?;
            self.client.fetch(cursor, FETCH).await?;
            self.state = State::Cursor(cursor);
            let shown = &columns[..columns.len() - 1];
            return Ok(shown.iter().map(column).collect());
        }
        self.client.batch(statement).await?;
        let mut written = None;
        loop {
            match self.client.next().await? {
                Event::Columns(columns) => {
                    self.state = State::Rows;
                    return Ok(columns.iter().map(column).collect());
                }
                Event::Done(Some(count)) => written = Some(written.unwrap_or(0) + count),
                Event::Done(None) | Event::Row(_) => {}
                Event::End => {
                    self.state = State::Done(written);
                    return Ok(vec![]);
                }
            }
        }
    }

    /// Whether the statement has no more rows.
    async fn fill(&mut self, batch: &mut Batch, max_rows: usize) -> Result<bool> {
        let cursor = match self.state {
            State::Idle => return Err(Error::Unsupported("no statement is running".into())),
            State::Done(written) => {
                batch.affected = written;
                return Ok(true);
            }
            State::Rows => None,
            State::Cursor(cursor) => Some(cursor),
        };
        while !batch.is_full(max_rows) {
            // What the server sent before it was told to stop can be long to read.
            if self.client.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match (self.client.next().await?, cursor) {
                (Event::Row(row), None) => batch.push(row),
                (Event::Row(mut row), Some(_)) => {
                    self.last = false;
                    row.pop();
                    batch.push(row);
                }
                (Event::End, None) => return Ok(true),
                (Event::Columns(_), None) => {
                    while !matches!(self.client.next().await?, Event::End) {}
                    return Err(Error::Unsupported(
                        "This statement ran, but returned several results: Rowdeo only shows the first one."
                            .into(),
                    ));
                }
                (Event::End, Some(cursor)) if self.last => {
                    self.client.close_cursor(cursor).await?;
                    return Ok(true);
                }
                (Event::End, Some(cursor)) => {
                    self.last = true;
                    self.client.fetch(cursor, FETCH).await?;
                }
                _ => {}
            }
        }
        Ok(false)
    }

    /// A statement ends well when it is stopped.
    fn expect_running<T>(&self, result: T) -> Result<T> {
        match self.client.is_cancelled() {
            true => Err(Error::Cancelled),
            false => Ok(result),
        }
    }

    fn explain(&mut self, error: Error) -> Error {
        self.state = State::Idle;
        if self.client.is_cancelled() {
            return Error::Cancelled;
        }
        match error {
            Error::Server {
                code,
                message,
                line,
            } if self.cursors && code.as_deref().is_some_and(|c| REFUSALS.contains(&c)) => {
                let why = "Only a single SELECT can run here, without FOR XML or FOR JSON.";
                let message = match self.read_only {
                    true => format!("{READ_ONLY_REFUSAL}\n{why}\n{message}"),
                    false => format!("{why}\n{message}"),
                };
                Error::Server {
                    code,
                    message,
                    line,
                }
            }
            other => other,
        }
    }
}

/// How the server refuses a cursor: on something else than one SELECT, on a procedure that does
/// more, on FOR XML, FOR JSON and FOR BROWSE, on a SELECT that reads what an INSERT returns, and on
/// NEXT VALUE FOR.
const REFUSALS: [&str; 8] = [
    "16937", "16938", "2809", "6819", "13602", "16907", "10729", "11739",
];

/// A SELECT can move a sequence forward, except when the number of rows is limited. Nobody can undo
/// this setting, since only SELECT runs.
pub async fn guard(client: &mut Client) -> Result<()> {
    client.execute("SET ROWCOUNT 2147483647").await
}

/// Whether the server refuses what does not read.
pub async fn check_guard(client: &mut Client) -> Result<()> {
    match client.open_cursor("DECLARE @a int = 1").await {
        Err(Error::Server { code, .. })
            if code.as_deref().is_some_and(|c| REFUSALS.contains(&c)) =>
        {
            Ok(())
        }
        Err(error @ Error::Connection(_)) => Err(error),
        _ => Err(Error::Unsupported(
            "This server cannot enforce read-only: turn it off to connect.".into(),
        )),
    }
}

#[async_trait]
impl Execution for SqlServerExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(self.client.stopper())
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.last = true;
        let columns = self
            .open(statement)
            .await
            .and_then(|columns| self.expect_running(columns));
        columns.map_err(|error| self.explain(error))
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        let done = self.fill(&mut batch, max_rows).await;
        let done = done.and_then(|done| self.expect_running(done));
        batch.done = done.map_err(|error| self.explain(error))?;
        if batch.done {
            self.state = State::Idle;
        }
        Ok(batch)
    }

    async fn transaction(&mut self) -> Result<Transaction> {
        let rows = self.client.run("SELECT XACT_STATE()", &[]).await?;
        Ok(match rows.iter().flatten().flatten().next().map(|s| &**s) {
            Some("0") => Transaction::None,
            Some("-1") => Transaction::Failed,
            _ => Transaction::Open,
        })
    }

    async fn begin(&mut self) -> Result<()> {
        self.client.execute("BEGIN TRANSACTION").await
    }

    /// `BEGIN TRANSACTION` can be nested: only the last COMMIT saves.
    async fn end(&mut self, commit: bool) -> Result<()> {
        let sql = match commit {
            true => "WHILE @@TRANCOUNT > 0 COMMIT TRANSACTION",
            false => "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION",
        };
        self.client.execute(sql).await
    }
}

#[async_trait]
impl Canceller for Stopper {
    async fn cancel(&self) -> Result<()> {
        self.stop().await
    }
}
