use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rowdeo_core::{
    Batch, Canceller, Cell, Column, Error, Execution, Result, Transaction, Values, async_trait,
    lex::bind,
};

use tokio::time::sleep;

use crate::{
    Connector, DIALECT,
    client::{Client, Done, Reply},
};

pub struct MysqlExecution {
    client: Client,
    connector: Arc<Connector>,
    cancelled: Arc<AtomicBool>,
    /// The server has not answered to the statement yet.
    starting: Arc<AtomicBool>,
    state: State,
    /// Name of the open transaction that keeps the statement from writing.
    guard: Option<String>,
}

enum State {
    Idle,
    Rows,
    /// Nothing left to read, but not told yet.
    Done(Done),
}

impl MysqlExecution {
    pub fn new(client: Client, connector: Arc<Connector>) -> Self {
        Self {
            client,
            connector,
            cancelled: Arc::default(),
            starting: Arc::default(),
            state: State::Idle,
            guard: None,
        }
    }

    async fn guard(&mut self) -> Result<()> {
        if self.connector.read_only() {
            self.guard = Some(guard(&mut self.client).await?);
        }
        Ok(())
    }

    async fn unguard(&mut self) -> Result<()> {
        match self.guard.take() {
            Some(name) => unguard(&mut self.client, &name).await,
            None => Ok(()),
        }
    }

    async fn launch(&mut self, sql: &str, values: Option<&[Cell]>) -> Result<Vec<Column>> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        self.guard().await?;
        self.starting.store(true, Ordering::SeqCst);
        let reply = match values {
            Some(values) => self.client.start_with(sql, values).await,
            None => self.client.start(sql).await,
        };
        self.starting.store(false, Ordering::SeqCst);
        match reply {
            Ok(Reply::Rows(columns)) => {
                self.state = State::Rows;
                Ok(columns.iter().map(|column| column.column()).collect())
            }
            Ok(Reply::Done(done)) => {
                self.state = State::Done(done);
                Ok(vec![])
            }
            Err(error) => self.finished(Err(error)).await,
        }
    }

    /// What the statement ended with, once the connection is ready for the next one.
    async fn finished<T>(&mut self, result: Result<T>) -> Result<T> {
        self.state = State::Idle;
        let unguarded = match self.client.is_usable() {
            true => self.unguard().await,
            false => Ok(()),
        };
        // Some statements end well when they are stopped: SLEEP returns 1.
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        unguarded?;
        result.map_err(|error| self.connector.explain(error))
    }

    /// Procedures return several results, and the grid shows one.
    async fn finish(&mut self, done: Done) -> Result<()> {
        if self.client.skip_results(done).await? {
            return Err(Error::Unsupported(
                "This statement ran, but returned several results: Rowdeo only shows the first one."
                    .into(),
            ));
        }
        Ok(())
    }
}

/// `READ ONLY` alone does not hold: a procedure can commit, then start a transaction that writes.
/// In an XA transaction the server refuses every way out, except to who knows its name.
/// MySQL does not prepare these statements.
async fn guard(client: &mut Client) -> Result<String> {
    // Again each time: the statement before may have changed it.
    client.run("SET SESSION TRANSACTION READ ONLY", &[]).await?;
    let name = random_name()?;
    client.start_text(&format!("XA START '{name}'")).await?;
    Ok(name)
}

async fn unguard(client: &mut Client, name: &str) -> Result<()> {
    client.start_text(&format!("XA END '{name}'")).await?;
    client.start_text(&format!("XA ROLLBACK '{name}'")).await?;
    Ok(())
}

/// Whether the server knows such transactions, and keeps them closed.
pub async fn check_guard(client: &mut Client) -> Result<()> {
    let name = guard(client).await.map_err(cannot_guard)?;
    match client.run("COMMIT", &[]).await {
        Err(Error::Server { .. }) => unguard(client, &name).await,
        Err(error) => Err(error),
        Ok(_) => Err(cannot_guard(Error::Cancelled)),
    }
}

pub fn cannot_guard(error: Error) -> Error {
    match error {
        Error::Connection(_) => error,
        _ => Error::Unsupported(
            "This server cannot enforce read-only: turn it off to connect.".into(),
        ),
    }
}

fn random_name() -> Result<String> {
    let mut bytes = [0; 16];
    aws_lc_rs::rand::fill(&mut bytes)
        .map_err(|_| Error::Unsupported("this computer gives no random numbers".into()))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

#[async_trait]
impl Execution for MysqlExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(MysqlCanceller {
            id: self.client.id,
            connector: self.connector.clone(),
            cancelled: self.cancelled.clone(),
            starting: self.starting.clone(),
        })
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.launch(statement, None).await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let (sql, values) = bind(statement, DIALECT, values, true, |_| "?".into())?;
        self.launch(&sql, Some(&values)).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        let done = match self.state {
            State::Idle => return Err(Error::Unsupported("no statement is running".into())),
            State::Done(done) => {
                batch.affected = Some(done.affected);
                done
            }
            State::Rows => loop {
                if batch.is_full(max_rows) {
                    return Ok(batch);
                }
                match self.client.next_row().await {
                    Ok(Ok(row)) => batch.push(row),
                    Ok(Err(done)) => break done,
                    Err(error) => return self.finished(Err(error)).await,
                }
            },
        };
        let finished = self.finish(done).await;
        self.finished(finished).await?;
        batch.done = true;
        Ok(batch)
    }

    async fn transaction(&mut self) -> Result<Transaction> {
        Ok(match self.client.in_transaction().await? {
            true => Transaction::Open,
            false => Transaction::None,
        })
    }
}

struct MysqlCanceller {
    id: u32,
    connector: Arc<Connector>,
    cancelled: Arc<AtomicBool>,
    starting: Arc<AtomicBool>,
}

const NO_SUCH_THREAD: &str = "1094";

#[async_trait]
impl Canceller for MysqlCanceller {
    /// Closing the connection would not do: the server only notices when it sends rows.
    async fn cancel(&self) -> Result<()> {
        self.cancelled.store(true, Ordering::SeqCst);
        let mut client = self.connector.connect(None).await?;
        let kill = format!("KILL QUERY {}", self.id);
        // The server forgets an order that comes just before the statement: say it again.
        for _ in 0..20 {
            match client.run(&kill, &[]).await {
                // The connection is already closed.
                Err(Error::Server { code, .. }) if code.as_deref() == Some(NO_SUCH_THREAD) => break,
                result => result?,
            };
            sleep(Duration::from_millis(100)).await;
            if !self.starting.load(Ordering::SeqCst) {
                break;
            }
        }
        Ok(())
    }
}
