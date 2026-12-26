//! Request loop, sessions and running queries.

use std::{
    collections::HashMap,
    io,
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{FutureExt, future::BoxFuture, future::join_all};
use rowdeo_core::{
    Canceller, Cell, Change, Column, ConnectConfig, Driver, Error, Execution, ExploreQuery,
    Session, TableQuery, Target, relations,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    format::{self, Format},
    rpc::{self, RpcError},
};

/// Changes with every incompatible change of the messages; the extension must have the same.
const PROTOCOL_VERSION: u32 = 2;
const MAX_ROWS: usize = 10_000;
const CANCEL_TIMEOUT: Duration = Duration::from_secs(10);

type Reply = Result<Value, RpcError>;

/// Answers requests until `shutdown` or the end of `input` (the extension is gone). Either way,
/// running queries are cancelled on their server first.
pub async fn serve(
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
    drivers: Vec<Arc<dyn Driver>>,
) -> io::Result<()> {
    let (replies, mut outgoing) = mpsc::channel::<String>(16);
    let writer = tokio::spawn(async move {
        while let Some(mut line) = outgoing.recv().await {
            line.push('\n');
            output.write_all(line.as_bytes()).await?;
            output.flush().await?;
        }
        io::Result::Ok(())
    });

    let server = Arc::new(Server {
        drivers,
        sessions: Mutex::default(),
        queries: Mutex::default(),
        next_session: AtomicU64::new(1),
    });
    let mut lines = BufReader::new(input).lines();
    let mut tasks = JoinSet::new();
    let mut initialized = false;
    let mut shutdown_id = None;
    let read = loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        while tasks.try_join_next().is_some() {}

        let request = match parse(&line) {
            Ok(request) => request,
            Err(error) => {
                replies
                    .send(rpc::response(&Value::Null, Err(error)))
                    .await
                    .ok();
                continue;
            }
        };
        let Some(id) = request.id else { continue };
        let reply = match request.method.as_str() {
            "shutdown" => {
                shutdown_id = Some(id);
                break Ok(());
            }
            "initialize" => {
                let reply = server.initialize(request.params);
                initialized |= reply.is_ok();
                async { reply }.boxed()
            }
            _ if !initialized => {
                async { Err(RpcError::app("notInitialized", "initialize comes first")) }.boxed()
            }
            method => server.dispatch(method, request.params),
        };
        let replies = replies.clone();
        tasks.spawn(async move {
            // A panic must not leave the extension waiting for an answer.
            let reply = AssertUnwindSafe(reply)
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(RpcError::internal()));
            replies.send(rpc::response(&id, reply)).await.ok();
        });
    };

    let running: Vec<_> = lock(&server.queries).drain().map(|(_, q)| q).collect();
    join_all(running.iter().map(|query| query.cancel())).await;
    tasks.shutdown().await;
    if let Some(id) = shutdown_id {
        replies.send(rpc::response(&id, Ok(Value::Null))).await.ok();
    }
    drop(replies);
    let written = writer.await.unwrap_or_else(|e| Err(io::Error::other(e)));
    read.and(written)
}

fn parse(line: &str) -> Result<rpc::Request, RpcError> {
    let message: Value = serde_json::from_str(line).map_err(|_| RpcError::parse())?;
    serde_json::from_value(message).map_err(|_| RpcError::invalid_request())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Server {
    drivers: Vec<Arc<dyn Driver>>,
    sessions: Mutex<HashMap<String, OpenSession>>,
    queries: Mutex<HashMap<String, Arc<Query>>>,
    next_session: AtomicU64,
}

#[derive(Clone)]
struct OpenSession {
    driver: Arc<dyn Driver>,
    session: Arc<dyn Session>,
}

/// A selection or a file being run.
struct Query {
    session_id: String,
    /// Ends the local work. The server is told through `canceller`.
    token: CancellationToken,
    /// Set once the connection is open: nothing runs on the server before.
    canceller: OnceLock<Arc<dyn Canceller>>,
    run: tokio::sync::Mutex<Run>,
}

struct Run {
    execution: Option<Box<dyn Execution>>,
    statements: Vec<String>,
    current: usize,
    started: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    protocol_version: u32,
}

#[derive(Deserialize)]
struct ConnectParams {
    product: String,
    config: ConnectConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionParams {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IntrospectParams {
    session_id: String,
    path: Vec<String>,
}

/// `query_id` is chosen by the client, so that it can cancel before the answer; never reused.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryParams {
    session_id: String,
    query_id: String,
    sql: String,
}

/// Like a query, on a statement written by the driver.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableParams {
    session_id: String,
    query_id: String,
    table: TableQuery,
}

/// Like a query, on the statements of a dashboard.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExploreParams {
    session_id: String,
    query_id: String,
    table: ExploreQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeParams {
    session_id: String,
    path: Vec<String>,
    changes: Vec<Change>,
}

/// The names of the columns are those of the other table, and the types those of the values.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedParams {
    session_id: String,
    columns: Vec<Column>,
    row: Vec<Cell>,
}

/// Rows that the extension already holds, for the clipboard. Needs no connection.
#[derive(Deserialize)]
struct FormatParams {
    product: String,
    format: Format,
    /// `None` when the rows are not those of a known table.
    target: Option<Target>,
    columns: Vec<Column>,
    rows: Vec<Vec<Cell>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchParams {
    query_id: String,
    max_rows: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelParams {
    query_id: String,
}

impl Server {
    /// The lookups happen here, in the order of the requests; only the returned future is
    /// concurrent. So a `cancel` always finds the `query` sent just before it.
    fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> BoxFuture<'static, Reply> {
        let server = self.clone();
        let reply = match method {
            "connect" => rpc::params(params).map(|p| server.connect(p).boxed()),
            "disconnect" => rpc::params(params).and_then(|p| self.disconnect(&p)),
            "introspect" => rpc::params(params).and_then(|p| self.introspect(p)),
            "query" => rpc::params(params).and_then(|p| server.query(p)),
            "table" => rpc::params(params).and_then(|p| server.table(p)),
            "explore" => rpc::params(params).and_then(|p| server.explore(p)),
            "editing" => rpc::params(params).and_then(|p| self.editing(p)),
            "preview" => rpc::params(params).and_then(|p| self.preview(p)),
            "apply" => rpc::params(params).and_then(|p| self.apply(p)),
            "relations" => rpc::params(params).and_then(|p| self.relations(p)),
            "related" => rpc::params(params).and_then(|p| self.related(&p)),
            "target" => rpc::params(params).and_then(|p| self.target(p)),
            "format" => rpc::params(params).map(|p| server.format(p).boxed()),
            "fetch" => rpc::params(params).and_then(|p| server.fetch(p)),
            "cancel" => rpc::params(params).map(|p| self.cancel(&p)),
            _ => Err(RpcError::unknown_method(method)),
        };
        reply.unwrap_or_else(|error| async { Err(error) }.boxed())
    }

    fn initialize(&self, params: Value) -> Reply {
        let params: InitializeParams = rpc::params(params)?;
        if params.protocol_version != PROTOCOL_VERSION {
            return Err(RpcError::app(
                "protocolVersion",
                format!(
                    "the extension speaks protocol {} and the sidecar {PROTOCOL_VERSION}",
                    params.protocol_version
                ),
            ));
        }
        let products = self.drivers.iter().flat_map(|driver| {
            driver.products().iter().map(|product| {
                let mut product = json!(product);
                product["syntax"] = json!(driver.syntax());
                product
            })
        });
        Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "version": env!("CARGO_PKG_VERSION"),
            "products": products.collect::<Vec<_>>(),
        }))
    }

    async fn connect(self: Arc<Self>, params: ConnectParams) -> Reply {
        let (driver, product) = self
            .drivers
            .iter()
            .flat_map(|driver| {
                driver
                    .products()
                    .iter()
                    .map(move |product| (driver, product))
            })
            .find(|(_, product)| product.id == params.product)
            .ok_or_else(|| RpcError::app("unknownProduct", "unknown database type"))?;
        product.check(&params.config)?;
        let driver = driver.clone();
        let session = driver.connect(product, params.config).await?;
        let (server_version, location) = (session.server_version(), session.location());
        let id = self
            .next_session
            .fetch_add(1, Ordering::Relaxed)
            .to_string();
        lock(&self.sessions).insert(id.clone(), OpenSession { driver, session });
        Ok(json!({ "sessionId": id, "serverVersion": server_version, "location": location }))
    }

    fn session(&self, id: &str) -> Result<OpenSession, RpcError> {
        lock(&self.sessions)
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::app("unknownSession", "this connection is closed"))
    }

    fn disconnect(&self, params: &SessionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        self.session(&params.session_id)?;
        lock(&self.sessions).remove(&params.session_id);
        let queries: Vec<_> = lock(&self.queries)
            .extract_if(|_, query| query.session_id == params.session_id)
            .map(|(_, query)| query)
            .collect();
        Ok(async move {
            let results = join_all(queries.iter().map(|query| query.cancel())).await;
            results.into_iter().collect::<Result<Vec<_>, _>>()?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn introspect(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move { Ok(json!({ "nodes": session.introspect(&params.path).await? })) }.boxed())
    }

    fn editing(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move { Ok(json!(session.editing(&params.path).await?)) }.boxed())
    }

    fn target(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move { Ok(json!(session.target(&params.path).await?)) }.boxed())
    }

    fn relations(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(
            async move { Ok(json!({ "relations": session.relations(&params.path).await? })) }
                .boxed(),
        )
    }

    /// The condition that finds the rows of the other table.
    fn related(&self, params: &RelatedParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.session(&params.session_id)?.driver;
        let filter = relations::condition(driver.as_ref(), &params.columns, &params.row)?;
        Ok(async move { Ok(json!({ "filter": filter })) }.boxed())
    }

    async fn format(self: Arc<Self>, params: FormatParams) -> Reply {
        let width = params.columns.len();
        if width == 0 || params.rows.iter().any(|row| row.len() != width) {
            return Err(RpcError::app(
                "badRows",
                "the rows do not match the columns",
            ));
        }
        let speaks = |driver: &&Arc<dyn Driver>| {
            let mut products = driver.products().iter();
            products.any(|product| product.id == params.product)
        };
        let driver = self.drivers.iter().find(speaks);
        let driver =
            driver.ok_or_else(|| RpcError::app("unknownProduct", "unknown database type"))?;
        Ok(json!(format::format(
            driver.as_ref(),
            params.format,
            params.target,
            &params.columns,
            &params.rows,
        )?))
    }

    fn preview(&self, params: ChangeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let sql = session.preview(&params.path, &params.changes).await?;
            Ok(json!({ "sql": sql }))
        }
        .boxed())
    }

    fn apply(&self, params: ChangeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let applied = session.apply(&params.path, &params.changes).await?;
            let error = applied.error.map(|error| error.to_string());
            Ok(json!({ "applied": applied.count, "error": error }))
        }
        .boxed())
    }

    fn query(self: Arc<Self>, params: QueryParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession { driver, session } = self.session(&params.session_id)?;
        let statements: Vec<_> = driver
            .split(&params.sql)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if statements.is_empty() {
            return Err(RpcError::app("emptyQuery", "there is nothing to run"));
        }
        let count = statements.len();
        let query = self.register(params.session_id, &params.query_id)?;
        Ok(async move {
            let opening = async { query.open(session.open().await?, statements).await };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(json!({ "statements": count }))
        }
        .boxed())
    }

    fn table(self: Arc<Self>, params: TableParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        let query = self.register(params.session_id, &params.query_id)?;
        Ok(async move {
            let opening = async {
                let (execution, statement) = session.open_table(&params.table).await?;
                query.open(execution, vec![statement]).await
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn explore(
        self: Arc<Self>,
        params: ExploreParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        let query = self.register(params.session_id, &params.query_id)?;
        Ok(async move {
            let mut reply = Value::Null;
            let opening = async {
                let (execution, exploration) = session.explore(&params.table).await?;
                reply = json!(exploration);
                query.open(execution, exploration.statements).await
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(reply)
        }
        .boxed())
    }

    /// From here on, the query can be cancelled.
    fn register(&self, session_id: String, query_id: &str) -> Result<Arc<Query>, RpcError> {
        let query = Arc::new(Query {
            session_id,
            token: CancellationToken::new(),
            canceller: OnceLock::new(),
            run: tokio::sync::Mutex::new(Run {
                execution: None,
                statements: vec![],
                current: 0,
                started: false,
            }),
        });
        let mut queries = lock(&self.queries);
        if queries.contains_key(query_id) {
            return Err(RpcError::app("duplicateQuery", "this query id is in use"));
        }
        queries.insert(query_id.to_owned(), query.clone());
        Ok(query)
    }

    fn opened(&self, query_id: &str, result: Result<(), Error>) -> Result<(), RpcError> {
        if result.is_err() {
            lock(&self.queries).remove(query_id);
        }
        Ok(result?)
    }

    /// One batch of the current statement, starting it if needed. The client asks for the next
    /// batch when it wants it: this is the backpressure, down to the database.
    fn fetch(self: Arc<Self>, params: FetchParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let query = lock(&self.queries)
            .get(&params.query_id)
            .cloned()
            .ok_or_else(|| RpcError::app("unknownQuery", "this query has ended"))?;
        Ok(async move {
            let max_rows = params.max_rows.clamp(1, MAX_ROWS);
            let fetching = query.until_cancelled(query.next_batch(max_rows));
            // Caught here so that a panic ends the query like any other error.
            let fetched = AssertUnwindSafe(fetching).catch_unwind().await;
            if !matches!(&fetched, Ok(Ok((_, false)))) {
                lock(&self.queries).remove(&params.query_id);
            }
            Ok(fetched.map_err(|_| RpcError::internal())??.0)
        }
        .boxed())
    }

    fn cancel(&self, params: &CancelParams) -> BoxFuture<'static, Reply> {
        let query = lock(&self.queries).remove(&params.query_id);
        async move {
            // Already over: there is nothing left to stop.
            let Some(query) = query else {
                return Ok(json!({ "cancelled": false }));
            };
            query.cancel().await?;
            Ok(json!({ "cancelled": true }))
        }
        .boxed()
    }
}

impl Query {
    async fn until_cancelled<T>(
        &self,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        self.token
            .run_until_cancelled(work)
            .await
            .unwrap_or(Err(Error::Cancelled))
    }

    async fn open(
        &self,
        execution: Box<dyn Execution>,
        statements: Vec<String>,
    ) -> Result<(), Error> {
        let mut run = self.run.lock().await;
        run.statements = statements;
        self.canceller.set(execution.canceller()).ok();
        run.execution = Some(execution);
        Ok(())
    }

    /// The answer to `fetch`, and whether the whole query is done.
    async fn next_batch(&self, max_rows: usize) -> Result<(Value, bool), Error> {
        let mut run = self.run.lock().await;
        let run = &mut *run;
        // Another `fetch` may have ended the query while this one waited for the lock.
        let (Some(execution), Some(statement)) =
            (&mut run.execution, run.statements.get(run.current))
        else {
            return Err(Error::Cancelled);
        };
        let index = run.current;
        let columns = if run.started {
            None
        } else {
            Some(execution.start(statement).await?)
        };
        run.started = true;
        let batch = execution.next_batch(max_rows).await?;
        if batch.done {
            run.current += 1;
            run.started = false;
        }
        let done = run.current == run.statements.len();
        let reply = json!({
            "statement": index,
            // Only with the first batch of a statement.
            "columns": columns,
            "rows": batch.rows,
            "affected": batch.affected,
            "statementDone": batch.done,
            "done": done,
        });
        Ok((reply, done))
    }

    /// Returns once the server was told to stop. The connection closes when the last user of
    /// this query lets go of it.
    async fn cancel(&self) -> Result<(), Error> {
        self.token.cancel();
        let Some(canceller) = self.canceller.get() else {
            return Ok(());
        };
        tokio::time::timeout(CANCEL_TIMEOUT, canceller.cancel())
            .await
            .unwrap_or_else(|_| {
                Err(Error::Connection(
                    "the server did not answer the cancellation".into(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use rowdeo_core::{
        Address, Applied, Batch, Capabilities, Dialect, Editing, Exploration, Kind, Node, NodeKind,
        Product, Relation, Result, async_trait,
        explore::{Explored, Measure, Scope},
        split_statements,
    };
    use tokio::io::{DuplexStream, Lines, ReadHalf, WriteHalf};

    use super::*;

    /// Stands in for a database to test the protocol alone; real ones are tested in the driver
    /// crates. The statements are `rows N`, `hang`, `fail` and `panic`.
    #[derive(Default, Clone)]
    struct Fake {
        cancelled: Arc<AtomicUsize>,
        read: Arc<AtomicUsize>,
        left: usize,
    }

    #[async_trait]
    impl Driver for Fake {
        fn products(&self) -> &'static [Product] {
            const {
                &[Product {
                    id: "fake",
                    name: "Fake",
                    address: Address::Server {
                        port: 1,
                        tls_port: Some(2),
                        user: true,
                    },
                    read_only: false,
                    hint: None,
                    capabilities: Capabilities {
                        foreign_keys: false,
                        explain: false,
                        locks: false,
                        replication: false,
                        explore: true,
                    },
                }]
            }
        }
        fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
            split_statements(text, Dialect::default())
        }
        fn kind(&self, _: &str) -> Kind {
            Kind::Number
        }
        fn literal(&self, _: &str, value: &Cell) -> Result<String> {
            Ok(value.clone().unwrap_or("NULL".into()))
        }
        async fn connect(&self, _: &'static Product, _: ConnectConfig) -> Result<Arc<dyn Session>> {
            Ok(Arc::new(self.clone()))
        }
    }

    #[async_trait]
    impl Session for Fake {
        fn server_version(&self) -> String {
            "1.0".into()
        }
        async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
            Ok(vec![Node {
                kind: NodeKind::Database,
                name: path.join("."),
                detail: None,
            }])
        }
        async fn open(&self) -> Result<Box<dyn Execution>> {
            Ok(Box::new(self.clone()))
        }
        async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
            Ok((self.open().await?, format!("rows {}", query.limit)))
        }
        async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
            let exploration = Exploration {
                scope: Scope::Sample { rows: 9 },
                total: None,
                columns: vec![Explored {
                    name: query.path.join("."),
                    type_name: "int".into(),
                    measure: Measure::Number,
                }],
                statements: vec!["rows 1".into(), "hang".into()],
            };
            Ok((self.open().await?, exploration))
        }
        async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
            Ok(vec![Relation {
                path: path.to_vec(),
                incoming: true,
                guessed: true,
                columns: vec!["id".into()],
                others: vec!["a_id".into()],
            }])
        }
        async fn target(&self, path: &[String]) -> Result<Target> {
            Ok(Target {
                name: path.join("."),
                key: vec!["id".into()],
                ..Target::default()
            })
        }
        async fn editing(&self, _: &[String]) -> Result<Editing> {
            Ok(Editing::default())
        }
        async fn preview(&self, _: &[String], changes: &[Change]) -> Result<String> {
            Ok(format!("{changes:?}"))
        }
        async fn apply(&self, _: &[String], changes: &[Change]) -> Result<Applied> {
            Ok(Applied {
                count: changes.len() - 1,
                error: Some(Error::Cancelled),
            })
        }
    }

    #[async_trait]
    impl Execution for Fake {
        fn canceller(&self) -> Arc<dyn Canceller> {
            Arc::new(self.clone())
        }
        async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
            match statement.split_once(' ') {
                Some(("rows", count)) => self.left = count.parse().unwrap(),
                _ if statement == "hang" => std::future::pending().await,
                _ if statement == "fail" => {
                    return Err(Error::Server {
                        code: Some("42".into()),
                        message: "no".into(),
                    });
                }
                _ => panic!("as asked by the test"),
            }
            Ok(vec![Column {
                name: "n".into(),
                type_name: "int".into(),
            }])
        }
        async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
            let mut batch = Batch::default();
            while self.left > 0 && !batch.is_full(max_rows) {
                batch.push(vec![Some(self.left.to_string()), None]);
                self.left -= 1;
                self.read.fetch_add(1, Ordering::SeqCst);
            }
            batch.done = self.left == 0;
            Ok(batch)
        }
    }

    #[async_trait]
    impl Canceller for Fake {
        async fn cancel(&self) -> Result<()> {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct Client {
        input: WriteHalf<DuplexStream>,
        output: Lines<BufReader<ReadHalf<DuplexStream>>>,
        serving: tokio::task::JoinHandle<io::Result<()>>,
        fake: Fake,
    }

    impl Client {
        fn start() -> Self {
            let fake = Fake::default();
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let (their_input, their_output) = tokio::io::split(theirs);
            let (our_input, our_output) = tokio::io::split(ours);
            let driver: Arc<dyn Driver> = Arc::new(fake.clone());
            Self {
                input: our_output,
                output: BufReader::new(our_input).lines(),
                serving: tokio::spawn(serve(their_input, their_output, vec![driver])),
                fake,
            }
        }

        async fn connected() -> Self {
            let mut client = Self::start();
            client
                .ok("initialize", json!({ "protocolVersion": 2 }))
                .await;
            let config = json!({ "host": "h", "port": 1, "user": "u", "password": "hunter2", "readOnly": false });
            let reply = client
                .ok("connect", json!({ "product": "fake", "config": config }))
                .await;
            let expected = json!({ "sessionId": "1", "serverVersion": "1.0", "location": [] });
            assert_eq!(reply, expected);
            client
        }

        async fn send(&mut self, id: &str, method: &str, params: Value) {
            let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            self.send_raw(&request.to_string()).await;
        }

        async fn send_raw(&mut self, line: &str) {
            let line = format!("{line}\n");
            self.input.write_all(line.as_bytes()).await.unwrap();
        }

        async fn receive(&mut self) -> Value {
            let line = tokio::time::timeout(Duration::from_secs(5), self.output.next_line());
            serde_json::from_str(&line.await.unwrap().unwrap().unwrap()).unwrap()
        }

        async fn call(&mut self, method: &str, params: Value) -> Value {
            self.send(method, method, params).await;
            let reply = self.receive().await;
            assert_eq!(reply["id"], method);
            reply
        }

        async fn ok(&mut self, method: &str, params: Value) -> Value {
            let mut reply = self.call(method, params).await;
            assert!(reply.get("error").is_none(), "{reply}");
            reply["result"].take()
        }

        async fn error_kind(&mut self, method: &str, params: Value) -> Value {
            self.call(method, params).await["error"]["data"]["kind"].take()
        }

        async fn query(&mut self, sql: &str) -> Value {
            let params = json!({ "sessionId": "1", "queryId": "q", "sql": sql });
            self.ok("query", params).await
        }
    }

    fn fetch(max_rows: usize) -> Value {
        json!({ "queryId": "q", "maxRows": max_rows })
    }

    #[tokio::test]
    async fn checks_the_protocol_version_first() {
        let mut client = Client::start();
        let early = client.error_kind("connect", json!({})).await;
        assert_eq!(early, "notInitialized");
        let old = json!({ "protocolVersion": 0 });
        assert_eq!(
            client.error_kind("initialize", old).await,
            "protocolVersion"
        );
        assert_eq!(
            client.error_kind("connect", json!({})).await,
            "notInitialized"
        );
        let reply = client
            .ok("initialize", json!({ "protocolVersion": 2 }))
            .await;
        assert_eq!(reply["products"][0]["id"], "fake");
        // Read-only is the default, and this product cannot enforce it.
        let params = json!({ "product": "fake", "config": { "host": "h" } });
        assert_eq!(client.error_kind("connect", params).await, "unsupported");
    }

    #[tokio::test]
    async fn answers_malformed_messages_without_quoting_them() {
        let mut client = Client::connected().await;
        client.send_raw("{ hunter2").await;
        assert_eq!(client.receive().await["error"]["code"], -32700);
        client.send_raw("[]").await;
        assert_eq!(client.receive().await["error"]["code"], -32600);
        assert_eq!(
            client.call("nope", json!({})).await["error"]["code"],
            -32601
        );
        let config = json!({ "host": "h", "port": "hunter2", "user": "u", "password": "hunter2" });
        let reply = client
            .call("connect", json!({ "product": "fake", "config": config }))
            .await;
        assert_eq!(reply["error"]["code"], -32602);
        assert!(!reply.to_string().contains("hunter2"));
    }

    #[tokio::test]
    async fn runs_statements_in_order_and_reads_only_what_is_asked() {
        let mut client = Client::connected().await;
        assert_eq!(
            client.query("rows 3; rows 1").await,
            json!({ "statements": 2 })
        );
        let first = client.ok("fetch", fetch(2)).await;
        assert_eq!(first["rows"], json!([["3", null], ["2", null]]));
        assert_eq!(
            first["columns"],
            json!([{ "name": "n", "typeName": "int" }])
        );
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 2);
        let second = client.ok("fetch", fetch(2)).await;
        assert_eq!(second["columns"], Value::Null);
        assert_eq!(
            (&second["statementDone"], &second["done"]),
            (&json!(true), &json!(false))
        );
        let third = client.ok("fetch", fetch(2)).await;
        assert_eq!(
            (&third["statement"], &third["done"]),
            (&json!(1), &json!(true))
        );
        assert_eq!(client.error_kind("fetch", fetch(2)).await, "unknownQuery");
        let late = client.ok("cancel", json!({ "queryId": "q" })).await;
        assert_eq!(late, json!({ "cancelled": false }));
    }

    #[tokio::test]
    async fn explores_a_table_one_statement_at_a_time() {
        let mut client = Client::connected().await;
        let table = json!({ "path": ["a", "b"], "filter": "", "whole": false });
        let params = json!({ "sessionId": "1", "queryId": "q", "table": table });
        let reply = client.ok("explore", params).await;
        let column = json!({ "name": "a.b", "typeName": "int", "measure": "number" });
        let scope = json!({ "type": "sample", "rows": 9 });
        assert_eq!(
            reply,
            json!({ "scope": scope, "total": null, "columns": [column] })
        );
        let first = client.ok("fetch", fetch(9)).await;
        assert_eq!(
            (&first["statementDone"], &first["done"]),
            (&json!(true), &json!(false))
        );
        client.send("f", "fetch", fetch(9)).await;
        client.send("c", "cancel", json!({ "queryId": "q" })).await;
        let mut replies = [client.receive().await, client.receive().await];
        replies.sort_by_key(|reply| reply["id"].to_string());
        assert_eq!(replies[1]["error"]["data"]["kind"], "cancelled");
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn writes_rows_as_text() {
        let mut client = Client::connected().await;
        let table = json!({ "sessionId": "1", "path": ["a", "b"] });
        let target = client.ok("target", table).await;
        let column = |name: &str| json!({ "name": name, "typeName": "int" });
        let mut params = json!({
            "product": "fake", "format": "update", "target": target,
            "columns": [column("id"), column("n")], "rows": [["1", null]],
        });
        let sql = "UPDATE a.b SET \"n\" = NULL WHERE \"id\" = 1;\n";
        let expected = json!({ "text": sql, "formulas": 0, "nulls": 0 });
        assert_eq!(client.ok("format", params.clone()).await, expected);
        // The rows of a query have no table, so no key.
        params["target"] = Value::Null;
        let refused = client.error_kind("format", params.clone()).await;
        assert_eq!(refused, "unsupported");
        params["format"] = "insert".into();
        let reply = client.ok("format", params.clone()).await;
        assert!(reply["text"].to_string().contains("table_name"));
        params["rows"] = json!([["1"]]);
        assert_eq!(client.error_kind("format", params).await, "badRows");
    }

    #[tokio::test]
    async fn finds_the_rows_of_another_table() {
        let mut client = Client::connected().await;
        let table = json!({ "sessionId": "1", "path": ["a", "b"] });
        let expected = json!({ "relations": [{
            "path": ["a", "b"], "incoming": true, "guessed": true,
            "columns": ["id"], "others": ["a_id"],
        }] });
        assert_eq!(client.ok("relations", table).await, expected);
        let column = |name: &str| json!({ "name": name, "typeName": "int" });
        let columns = [column("a"), column("b\"")];
        let mut params = json!({ "sessionId": "1", "columns": columns, "row": ["1", "2"] });
        assert_eq!(
            client.ok("related", params.clone()).await,
            json!({ "filter": r#""a" = 1 AND "b""" = 2"# })
        );
        for row in [json!(["1", null]), json!(["1"])] {
            params["row"] = row;
            let refused = client.error_kind("related", params.clone()).await;
            assert_eq!(refused, "unsupported");
        }
    }

    #[tokio::test]
    async fn an_error_ends_the_query() {
        let mut client = Client::connected().await;
        client.query("fail; rows 1").await;
        let reply = client.call("fetch", fetch(1)).await;
        assert_eq!(reply["error"]["message"], "no");
        assert_eq!(
            reply["error"]["data"],
            json!({ "kind": "server", "code": "42" })
        );
        assert_eq!(client.error_kind("fetch", fetch(1)).await, "unknownQuery");
    }

    #[tokio::test]
    async fn a_panic_is_answered_and_ends_the_query() {
        let mut client = Client::connected().await;
        client.query("panic").await;
        assert_eq!(
            client.call("fetch", fetch(1)).await["error"]["code"],
            -32603
        );
        client
            .ok("introspect", json!({ "sessionId": "1", "path": ["a"] }))
            .await;
        assert_eq!(client.error_kind("fetch", fetch(1)).await, "unknownQuery");
    }

    #[tokio::test]
    async fn cancel_reaches_the_server_and_frees_the_pending_fetch() {
        let mut client = Client::connected().await;
        client.query("hang").await;
        client.send("f", "fetch", fetch(1)).await;
        // Other requests are served while a query runs.
        client
            .ok("introspect", json!({ "sessionId": "1", "path": [] }))
            .await;
        client.send("c", "cancel", json!({ "queryId": "q" })).await;
        let mut replies = [client.receive().await, client.receive().await];
        replies.sort_by_key(|reply| reply["id"].to_string());
        assert_eq!(replies[0]["result"], json!({ "cancelled": true }));
        assert_eq!(replies[1]["error"]["data"]["kind"], "cancelled");
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disconnect_cancels_the_queries_of_the_session() {
        let mut client = Client::connected().await;
        client.query("hang").await;
        client.ok("disconnect", json!({ "sessionId": "1" })).await;
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);
        assert_eq!(client.error_kind("fetch", fetch(1)).await, "unknownQuery");
        let gone = json!({ "sessionId": "1", "path": [] });
        assert_eq!(
            client.error_kind("introspect", gone).await,
            "unknownSession"
        );
    }

    #[tokio::test]
    async fn stops_cleanly_on_shutdown_and_when_the_extension_dies() {
        let mut client = Client::connected().await;
        client.query("hang").await;
        client.send("f", "fetch", fetch(1)).await;
        client.send("s", "shutdown", Value::Null).await;
        let mut last = client.receive().await;
        if last["id"] == "f" {
            last = client.receive().await;
        }
        assert_eq!(last, json!({ "jsonrpc": "2.0", "id": "s", "result": null }));
        client.serving.await.unwrap().unwrap();
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);

        let mut client = Client::connected().await;
        client.query("hang").await;
        client.input.shutdown().await.unwrap();
        client.serving.await.unwrap().unwrap();
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);
    }
}
