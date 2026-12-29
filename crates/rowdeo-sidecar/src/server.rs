//! Request loop, sessions and running queries.

use std::{
    collections::HashMap,
    io,
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::{
    FutureExt,
    future::{BoxFuture, join_all, try_join_all},
};
use rowdeo_core::{
    Action, Address, Batch, Canceller, Cell, Change, Column, ConnectConfig, Driver, Editor, Error,
    Execution, ExploreQuery, NodeKind, Product, READ_ONLY_REFUSAL, Session, TableQuery, Target,
    Transaction, Values, access, action, activity, async_trait,
    backup::{Copying, Place},
    compose, design, diagram, filter,
    import::is_bytes,
    indexes, keep, layout,
    lex::{self, Control, Token},
    list, migrations, plan, relations, routine, script, structure,
};
use rowdeo_duckdb::combine::{Combination, Rows};
use rowdeo_duckdb::compare::{Comparison, Counts, Kind as Found, Row, Side};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    combine::{Combining, How},
    compare::{Comparing, Pair, Source, Wanted},
    dates,
    export::{Export, FileFormat},
    format::{self, Format},
    import::{self, Destination, Importing},
    rpc::{self, RpcError},
};

/// Changes with every incompatible change of the messages; the extension must have the same.
const PROTOCOL_VERSION: u32 = 2;
const MAX_ROWS: usize = 10_000;
/// Of a statement, in the list of those of a script.
const OUTLINE_CHARS: usize = 300;
/// Differences in one answer.
const MAX_DIFFERENCES: u64 = 200;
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
        comparisons: Mutex::default(),
        transactions: Transactions::default(),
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
    // An export holds its run until its unfinished file is removed.
    let ended = join_all(running.iter().map(|query| query.run.lock()));
    tokio::time::timeout(CANCEL_TIMEOUT, ended).await.ok();
    tasks.shutdown().await;
    // Their temporary files go away with them.
    let comparisons: Vec<_> = lock(&server.comparisons).drain().collect();
    for (_, compared) in &comparisons {
        compared.stop();
    }
    drop(comparisons);
    // The servers roll back.
    lock(&server.transactions).clear();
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
    comparisons: Mutex<HashMap<String, Arc<Compared>>>,
    /// By session.
    transactions: Transactions,
    next_session: AtomicU64,
}

#[derive(Clone)]
struct OpenSession {
    driver: Arc<dyn Driver>,
    session: Arc<dyn Session>,
    /// It can write, and keep a transaction open.
    transactions: bool,
    product: &'static Product,
    writable: bool,
}

/// A selection or a file being run.
struct Query {
    /// `None` for rows that the extension holds.
    session: Option<(String, Arc<dyn Session>)>,
    driver: Arc<dyn Driver>,
    /// Rows written to a file or a table so far.
    exported: AtomicUsize,
    /// Where the extension sends the rows it holds.
    pushed: Option<mpsc::Sender<Batch>>,
    /// Ends the local work. The server is told through `canceller`.
    token: CancellationToken,
    /// Set once the connection is open: nothing runs on the server before.
    canceller: OnceLock<Arc<dyn Canceller>>,
    /// How far a backup is.
    copying: Arc<Copying>,
    run: tokio::sync::Mutex<Run>,
}

struct Statement {
    sql: String,
    /// Where it starts in what the user ran, from 1.
    line: usize,
    /// For its parameters, when it has some.
    values: Option<Values>,
}

impl From<String> for Statement {
    fn from(sql: String) -> Self {
        Self {
            sql,
            line: 1,
            values: None,
        }
    }
}

/// Stops what fills a combination, then what reads it.
#[derive(Default)]
struct Filling {
    /// Empty once they are read.
    sources: Mutex<Vec<Arc<Query>>>,
    /// Set once there is something to stop.
    rows: OnceLock<Arc<Combination>>,
}

#[async_trait]
impl Canceller for Filling {
    async fn cancel(&self) -> Result<(), Error> {
        if let Some(rows) = self.rows.get() {
            rows.stop().await;
        }
        let sources = std::mem::take(&mut *lock(&self.sources));
        let ended = join_all(sources.iter().map(|query| query.cancel())).await;
        ended.into_iter().collect()
    }
}

/// Two sources being compared, then what was found.
struct Compared {
    queries: [Arc<Query>; 2],
    /// Set once there is something to stop.
    rows: OnceLock<Arc<Comparison>>,
    found: OnceLock<(Arc<Comparing>, Counts)>,
}

struct Run {
    execution: Option<Box<dyn Execution>>,
    statements: Vec<Statement>,
    current: usize,
    started: bool,
    /// Its transaction, when it is not over with the run.
    manual: Option<Manual>,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RightsParams {
    session_id: String,
    who: access::Who,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessParams {
    session_id: String,
    change: access::Change,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewedAccess {
    #[serde(flatten)]
    what: AccessParams,
    sql: String,
    state: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndingParams {
    session_id: String,
    id: String,
    end: activity::End,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewedEnd {
    #[serde(flatten)]
    what: EndingParams,
    sql: String,
    seen: activity::Seen,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationsParams {
    session_id: String,
    path: Vec<String>,
    /// Where the files of each table are, by its name.
    folders: HashMap<String, Vec<PathBuf>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixParams {
    session_id: String,
    /// Of the table.
    path: Vec<String>,
    fix: indexes::Fix,
}

/// A table on both sides.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairParams {
    source: IntrospectParams,
    target: IntrospectParams,
    /// The target is not there.
    create: bool,
}

impl PairParams {
    fn places<'a>(
        &'a self,
        source: &'a OpenSession,
        target: &'a OpenSession,
    ) -> [structure::Place<'a>; 2] {
        [(source, &self.source), (target, &self.target)].map(|(open, own)| structure::Place {
            session: &*open.session,
            path: &own.path,
        })
    }
}

#[derive(Deserialize)]
struct AlignParams {
    #[serde(flatten)]
    pair: PairParams,
    #[serde(flatten)]
    wish: structure::Wish,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptsParams {
    session_id: String,
    path: Vec<String>,
    kind: NodeKind,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionParams {
    session_id: String,
    path: Vec<String>,
    kind: NodeKind,
    action: Action,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineParams {
    session_id: String,
    path: Vec<String>,
    kind: NodeKind,
}

/// With the text of the user, and the state of the one they started from.
#[derive(Deserialize)]
struct RoutineTextParams {
    #[serde(flatten)]
    what: RoutineParams,
    sql: String,
    state: String,
    /// Those that the user reviewed.
    #[serde(default)]
    statements: Vec<String>,
}

/// With what the user reviewed.
#[derive(Deserialize)]
struct ActParams {
    #[serde(flatten)]
    what: ActionParams,
    sql: String,
    state: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesignParams {
    session_id: String,
    #[serde(flatten)]
    order: design::Order,
}

/// With what the user reviewed.
#[derive(Deserialize)]
struct ReshapeParams {
    #[serde(flatten)]
    what: DesignParams,
    statements: Vec<String>,
}

/// `query_id` is chosen by the client, so that it can cancel before the answer; never reused.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryParams {
    session_id: String,
    query_id: String,
    sql: String,
    /// By name. Without them, a `:name` goes to the server as it is.
    parameters: Option<HashMap<String, Cell>>,
    /// By name, for `IN (:name)`.
    #[serde(default)]
    lists: HashMap<String, List>,
    /// Nothing is saved before `endTransaction`. The transaction goes on with the next such query.
    #[serde(default)]
    manual_commit: bool,
}

/// Values that another query gave.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    /// The database they come from, and their type there.
    product: String,
    type_name: String,
    values: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtParams {
    session_id: String,
    sql: String,
    /// From 1.
    line: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplainParams {
    session_id: String,
    query_id: String,
    sql: String,
    /// By name.
    parameters: HashMap<String, Cell>,
    /// Run it, writes included, and say what each step took.
    measure: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndParams {
    session_id: String,
    commit: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutlineParams {
    session_id: String,
    sql: String,
}

/// Like a query, on a statement written by the driver.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableParams {
    session_id: String,
    query_id: String,
    table: TableQuery,
    /// Of the first page, for the next ones.
    #[serde(default)]
    columns: Vec<Column>,
}

/// Like a query, whose only row is how many the table has.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CountParams {
    session_id: String,
    query_id: String,
    path: Vec<String>,
    filter: String,
}

/// Like a query whose rows are messages, and that only ends when it is cancelled.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListenParams {
    session_id: String,
    query_id: String,
    path: Vec<String>,
    channels: Vec<String>,
}

#[derive(Deserialize)]
struct KeepParams {
    product: String,
    sql: String,
}

/// The text may hold a password.
#[derive(Deserialize)]
struct AddressParams {
    product: String,
    text: String,
}

#[derive(Deserialize)]
struct LayoutParams {
    /// Each database reads SQL its own way.
    product: String,
    sql: String,
    /// Of one level.
    indent: String,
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
    /// Of the grid where they were made.
    #[serde(default)]
    columns: Vec<Column>,
    changes: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchParams {
    session_id: String,
    path: Vec<String>,
    text: String,
}

/// The names of the columns are those of the other table, and the types those of the values.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedParams {
    session_id: String,
    columns: Vec<Column>,
    row: Vec<Cell>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilterParams {
    session_id: String,
    path: Vec<String>,
    column: String,
    test: filter::Test,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComposeParams {
    session_id: String,
    draft: compose::Draft,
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

/// One row that the extension already holds. Needs no connection.
#[derive(Deserialize)]
struct PlacesParams {
    product: String,
    columns: Vec<Column>,
    row: Vec<Cell>,
}

/// Opens rows that the extension already holds, as if a query had found them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowsParams {
    query_id: String,
    product: String,
    columns: Vec<Column>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PushParams {
    query_id: String,
    rows: Vec<Vec<Cell>>,
    done: bool,
}

/// A data file to import, opened like a connection that nobody saved.
#[derive(Deserialize)]
struct FileParams {
    file: String,
    /// Whether the first line of a CSV file holds the names, when the user says so.
    header: Option<bool>,
}

/// Columns of a source, and some of its rows.
#[derive(Deserialize)]
struct SourceParams {
    product: String,
    columns: Vec<Column>,
    #[serde(default)]
    rows: Vec<Vec<Cell>>,
    /// As in `Batch`.
    #[serde(default)]
    missing: Vec<(usize, usize)>,
}

/// The types of a new table.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TypesParams {
    session_id: String,
    source: SourceParams,
}

/// The SQL of an import. Writes nothing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewParams {
    session_id: String,
    source: SourceParams,
    destination: Destination,
}

/// Reads an open query to its end, into a table.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportParams {
    session_id: String,
    query_id: String,
    source: SourceParams,
    destination: Destination,
}

/// An open query to compare. `columns` are those that the user saw.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SideParams {
    query_id: String,
    columns: Vec<Column>,
}

/// Reads two open queries to their end. `compare_id` is chosen by the client, like `query_id`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompareParams {
    compare_id: String,
    left: SideParams,
    right: SideParams,
    pairs: Vec<Pair>,
}

/// Reads open queries to their end, and opens another one, `query_id`, with their rows together.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CombineParams {
    query_id: String,
    sources: Vec<CombinedParams>,
    how: How,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CombinedParams {
    query_id: String,
    /// For the user.
    name: String,
    columns: Vec<Column>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum FoundParams {
    OnlyLeft,
    OnlyRight,
    Changed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DifferencesParams {
    compare_id: String,
    kind: FoundParams,
    offset: u64,
}

/// `session_id` is where the table to change is.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncParams {
    compare_id: String,
    session_id: String,
    #[serde(flatten)]
    wanted: Wanted,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompareIdParams {
    compare_id: String,
}

/// Reads an open query to its end, into a file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportParams {
    query_id: String,
    file: PathBuf,
    format: FileFormat,
    title: String,
    /// The table that the rows come from, if they do.
    path: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchParams {
    query_id: String,
    max_rows: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryIdParams {
    query_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupParams {
    query_id: String,
    session_id: String,
    /// The new file, which must not exist, or the backup to restore.
    file: PathBuf,
    #[serde(flatten)]
    place: Place,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContentsParams {
    session_id: String,
    /// A backup to restore on this server.
    file: Option<PathBuf>,
    #[serde(flatten)]
    place: Place,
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
            "outline" => rpc::params(params).and_then(|p| self.outline(&p)),
            "query" => rpc::params(params).and_then(|p| server.query(p)),
            "statementAt" => rpc::params(params).and_then(|p| self.statement_at(&p)),
            "explain" => rpc::params(params).and_then(|p| server.explain_plan(p)),
            "table" => rpc::params(params).and_then(|p| server.table(p)),
            "count" => rpc::params(params).and_then(|p| server.count(p)),
            "explore" => rpc::params(params).and_then(|p| server.explore(p)),
            "listen" => rpc::params(params).and_then(|p| server.listen(p)),
            "editing" => rpc::params(params).and_then(|p| self.editing(p)),
            "preview" => rpc::params(params).and_then(|p| self.preview(p)),
            "apply" => rpc::params(params).and_then(|p| self.apply(p)),
            "search" => rpc::params(params).and_then(|p| self.search(p)),
            "diagram" => rpc::params(params).and_then(|p| self.diagram(p)),
            "relations" => rpc::params(params).and_then(|p| self.relations(p)),
            "definition" => rpc::params(params).and_then(|p| self.definition(p)),
            "scripts" => rpc::params(params).and_then(|p| self.scripts(p)),
            "routines" => rpc::params(params).and_then(|p| self.routines(p)),
            "routine" => rpc::params(params).and_then(|p| self.routine(p)),
            "callRoutine" => rpc::params(params).and_then(|p| self.call_routine(p)),
            "reviewRoutine" => rpc::params(params).and_then(|p| self.review_routine(p)),
            "replaceRoutine" => rpc::params(params).and_then(|p| self.replace_routine(p)),
            "reviewAction" => rpc::params(params).and_then(|p| self.review_action(p)),
            "act" => rpc::params(params).and_then(|p| self.act(p)),
            "design" => rpc::params(params).and_then(|p| self.design(p)),
            "indexes" => rpc::params(params).and_then(|p| self.indexes(p)),
            "migrations" => rpc::params(params).and_then(|p| self.migrations(p)),
            "activity" => rpc::params(params).and_then(|p| self.activity(p)),
            "heaviest" => rpc::params(params).and_then(|p| self.heaviest(p)),
            "accounts" => rpc::params(params).and_then(|p| self.accounts(p)),
            "rights" => rpc::params(params).and_then(|p| self.rights(p)),
            "reviewAccess" => rpc::params(params).and_then(|p| self.review_access(p)),
            "changeAccess" => rpc::params(params).and_then(|p| self.change_access(p)),
            "reviewEnd" => rpc::params(params).and_then(|p| self.review_end(p)),
            "end" => rpc::params(params).and_then(|p| self.end(p)),
            "fixIndex" => rpc::params(params).and_then(|p| self.fix_index(p)),
            "reviewDesign" => rpc::params(params).and_then(|p| self.review_design(p)),
            "reshape" => rpc::params(params).and_then(|p| self.reshape(p)),
            "compareTable" => rpc::params(params).and_then(|p| self.compare_table(p)),
            "alignTable" => rpc::params(params).and_then(|p| self.align_table(p)),
            "remember" => rpc::params(params).and_then(|p| self.remember(&p)),
            "address" => rpc::params(params).and_then(|p| self.address(&p)),
            "layout" => rpc::params(params).and_then(|p| self.layout(&p)),
            "filters" => rpc::params(params).and_then(|p| self.filters(p)),
            "compose" => rpc::params(params).and_then(|p| self.compose(p)),
            "filter" => rpc::params(params).and_then(|p| self.filter(p)),
            "related" => rpc::params(params).and_then(|p| self.related(&p)),
            "target" => rpc::params(params).and_then(|p| self.target(p)),
            "format" => rpc::params(params).map(|p| server.format(p).boxed()),
            "places" => rpc::params(params).map(|p| server.places(p).boxed()),
            "fetch" => rpc::params(params).and_then(|p| server.fetch(p)),
            "rows" => rpc::params(params).and_then(|p| self.rows(p)),
            "push" => rpc::params(params).and_then(|p| self.push(p)),
            "export" => rpc::params(params).and_then(|p| server.export(p)),
            "openFile" => rpc::params(params).map(|p| server.open_file(p).boxed()),
            "importTypes" => rpc::params(params).and_then(|p| self.import_types(&p)),
            "reviewImport" => rpc::params(params).and_then(|p| self.review_import(p)),
            "import" => rpc::params(params).and_then(|p| server.import(p)),
            "compare" => rpc::params(params).and_then(|p| server.compare(p)),
            "combine" => rpc::params(params).and_then(|p| server.combine(p)),
            "differences" => rpc::params(params).and_then(|p| self.differences(&p)),
            "reviewSync" => rpc::params(params).and_then(|p| self.sync(p, false)),
            "sync" => rpc::params(params).and_then(|p| self.sync(p, true)),
            "contents" => rpc::params(params).and_then(|p| self.contents(p)),
            "backup" => rpc::params(params).and_then(|p| server.backup(p, false)),
            "restore" => rpc::params(params).and_then(|p| server.backup(p, true)),
            "closeComparison" => rpc::params(params).map(|p| self.close_comparison(&p)),
            "progress" => rpc::params(params).and_then(|p| self.progress(&p)),
            "transaction" => rpc::params(params).and_then(|p| self.transaction(&p)),
            "endTransaction" => rpc::params(params).and_then(|p| self.end_transaction(&p)),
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
                product["service"] = json!(driver.service());
                product["schemes"] = json!(driver.schemes());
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
        let (driver, product) = self.product(&params.product)?;
        product.check(&params.config)?;
        let writable = !params.config.read_only;
        let transactions = product.capabilities.transactions && writable;
        let session = driver.connect(product, params.config).await?;
        let (server_version, location) = (session.server_version(), session.location());
        let gap = session.gap();
        let id = self.keep(OpenSession {
            driver,
            session,
            transactions,
            product,
            writable,
        });
        Ok(json!({
            "sessionId": id,
            "serverVersion": server_version,
            "location": location,
            "gap": gap,
        }))
    }

    /// The id of a session from now on.
    fn keep(&self, session: OpenSession) -> String {
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        lock(&self.sessions).insert(id.to_string(), session);
        id.to_string()
    }

    async fn open_file(self: Arc<Self>, params: FileParams) -> Reply {
        let file = rowdeo_duckdb::data::open(&params.file, params.header).await?;
        let (driver, product) = self.product(file.product)?;
        let tables = file
            .tables
            .iter()
            .map(|table| json!({ "name": table.name, "columns": table.columns }));
        let tables: Vec<_> = tables.collect();
        let session = file.session;
        let id = self.keep(OpenSession {
            driver,
            session,
            transactions: false,
            product,
            writable: false,
        });
        Ok(json!({
            "sessionId": id,
            "product": file.product,
            "tables": tables,
            "header": file.header,
        }))
    }

    fn import_types(&self, params: &TypesParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let target = self.session(&params.session_id)?.session;
        let source = self.driver(&params.source.product)?;
        let (columns, rows) = (&params.source.columns, &params.source.rows);
        let types = import::types(&*source, &*target, columns, rows);
        Ok(async move { Ok(json!({ "types": types })) }.boxed())
    }

    fn review_import(&self, params: ReviewParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            driver, session, ..
        } = self.session(&params.session_id)?;
        let from = self.driver(&params.source.product)?;
        let source = params.source;
        Ok(async move {
            let destination = params.destination;
            let mut importing =
                Importing::new(from, &source.columns, driver.clone(), session, destination).await?;
            Ok(json!({
                "sql": importing.review(&*driver, &source.rows, &source.missing)?,
                "allOrNothing": importing.plan.all_or_nothing,
            }))
        }
        .boxed())
    }

    fn import(
        self: Arc<Self>,
        params: ImportParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            driver, session, ..
        } = self.session(&params.session_id)?;
        let query = self.running(&params.query_id)?;
        let from = query.driver.clone();
        Ok(async move {
            let importing = async {
                let (columns, destination) = (&params.source.columns, params.destination);
                let importing = Importing::new(from, columns, driver, session, destination).await?;
                query.import(importing, columns).await
            };
            let imported = AssertUnwindSafe(importing).catch_unwind().await;
            lock(&self.queries).remove(&params.query_id);
            if !query.token.is_cancelled() {
                // After an error, the source may still be sending rows.
                query.cancel().await.ok();
            }
            Ok(imported.map_err(|_| RpcError::internal())??)
        }
        .boxed())
    }

    fn compare(
        self: Arc<Self>,
        params: CompareParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let CompareParams {
            compare_id,
            left,
            right,
            pairs,
        } = params;
        let queries = [
            self.running(&left.query_id)?,
            self.running(&right.query_id)?,
        ];
        let compared = Arc::new(Compared {
            queries,
            rows: OnceLock::new(),
            found: OnceLock::new(),
        });
        let known = lock(&self.comparisons).insert(compare_id.clone(), compared.clone());
        debug_assert!(known.is_none(), "a comparison id was used twice");
        let ids = [left.query_id, right.query_id];
        let columns = [left.columns, right.columns];
        Ok(async move {
            let comparing = AssertUnwindSafe(compared.compare(columns, pairs));
            let done = comparing.catch_unwind().await;
            for id in &ids {
                lock(&self.queries).remove(id);
            }
            if !matches!(done, Ok(Ok(_))) {
                lock(&self.comparisons).remove(&compare_id);
                // The other side may still be sending rows.
                compared.cancel().await.ok();
            }
            Ok(done.map_err(|_| RpcError::internal())??)
        }
        .boxed())
    }

    fn combine(
        self: Arc<Self>,
        params: CombineParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let CombineParams {
            query_id,
            sources,
            how,
        } = params;
        let queries = sources.iter().map(|source| self.running(&source.query_id));
        let queries: Vec<_> = queries.collect::<Result<_, _>>()?;
        // The rows are written like DuckDB does.
        let query = self.add(&query_id, self.driver("duckdb")?, None, None)?;
        let filling = Arc::new(Filling::default());
        lock(&filling.sources).clone_from(&queries);
        query.canceller.set(filling.clone()).ok();
        let ids: Vec<_> = sources.iter().map(|s| s.query_id.clone()).collect();
        Ok(async move {
            let combined = query.until_cancelled(filling.fill(&queries, sources, how));
            let done = AssertUnwindSafe(combined).catch_unwind().await;
            for id in &ids {
                lock(&self.queries).remove(id);
            }
            let done = done
                .map_err(|_| RpcError::internal())
                .and_then(|done| Ok(done?));
            let rows = match done {
                Ok(rows) => rows,
                Err(error) => {
                    lock(&self.queries).remove(&query_id);
                    // The other sources may still be sending rows.
                    filling.cancel().await.ok();
                    return Err(error);
                }
            };
            lock(&filling.sources).clear();
            query
                .open(Box::new(rows), vec![String::new().into()])
                .await?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn compared(&self, id: &str) -> Result<Arc<Compared>, RpcError> {
        let compared = lock(&self.comparisons).get(id).cloned();
        compared.ok_or_else(|| RpcError::app("unknownComparison", "this comparison is closed"))
    }

    fn differences(
        &self,
        params: &DifferencesParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let compared = self.compared(&params.compare_id)?;
        let kind = match params.kind {
            FoundParams::OnlyLeft => Found::Only(Side::Left),
            FoundParams::OnlyRight => Found::Only(Side::Right),
            FoundParams::Changed => Found::Changed,
        };
        let offset = params.offset;
        Ok(async move {
            let (rows, comparing, _) = compared.found()?;
            let page =
                on_disk(move || comparing.page(&rows, kind, offset, MAX_DIFFERENCES)).await?;
            Ok(json!({ "rows": page }))
        }
        .boxed())
    }

    /// Makes a table like the other side, or writes the SQL that would.
    fn sync(&self, params: SyncParams, run: bool) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let compared = self.compared(&params.compare_id)?;
        let session = self.session(&params.session_id)?.session;
        let wanted = params.wanted;
        Ok(async move {
            let (rows, comparing, counts) = compared.found()?;
            let changes = comparing
                .changes(&rows, &counts, session.clone(), &wanted)
                .await?;
            let mut reply = json!(changes);
            if run {
                let applied = session.apply(&wanted.path, &changes.list).await?;
                reply["applied"] = json!(applied.count);
                reply["error"] = json!(applied.error.map(|error| error.to_string()));
            } else {
                reply["sql"] = json!(match changes.list.is_empty() {
                    true => String::new(),
                    false => session.preview(&wanted.path, &changes.list).await?,
                });
            }
            Ok(reply)
        }
        .boxed())
    }

    fn close_comparison(&self, params: &CompareIdParams) -> BoxFuture<'static, Reply> {
        let compared = lock(&self.comparisons).remove(&params.compare_id);
        async move {
            if let Some(compared) = compared {
                compared.cancel().await?;
            }
            Ok(Value::Null)
        }
        .boxed()
    }

    fn transaction(&self, params: &SessionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        self.session(&params.session_id)?;
        let state = match lock(&self.transactions).get(&params.session_id) {
            None => json!(Transaction::None),
            Some(Kept::Busy) => json!("busy"),
            Some(Kept::Idle(_, state)) => json!(state),
        };
        Ok(async move { Ok(json!({ "state": state })) }.boxed())
    }

    fn end_transaction(&self, params: &EndParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.session(&params.session_id)?.driver;
        let taken = Manual::take(&self.transactions, params.session_id.clone(), driver)?;
        let commit = params.commit;
        Ok(async move {
            let (manual, Some(execution)) = taken else {
                return Err(Error::Unsupported("No transaction is open.".into()).into());
            };
            Ok(json!({ "state": manual.end(execution, commit).await? }))
        }
        .boxed())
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
        lock(&self.transactions).remove(&params.session_id);
        let queries: Vec<_> = lock(&self.queries)
            .extract_if(|_, query| {
                let session = query.session.as_ref();
                session.is_some_and(|(id, _)| *id == params.session_id)
            })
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

    fn definition(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move { Ok(json!({ "sql": session.definition(&params.path).await? })) }.boxed())
    }

    /// Statements on a table or a view, to start from.
    fn scripts(&self, params: ScriptsParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        // Tables that are files take no rows.
        let can_import = open.product.capabilities.import;
        let is_data = matches!(open.product.address, Address::File) && !can_import;
        let writable = params.kind == NodeKind::Table && !is_data;
        Ok(async move {
            let (driver, session) = (&*open.driver, &*open.session);
            let scripts = script::starters(driver, session, &params.path, writable).await?;
            Ok(json!({ "scripts": scripts }))
        }
        .boxed())
    }

    fn routines(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.holding(&params.session_id, false)?;
        Ok(async move { Ok(json!({ "nodes": session.routines(&params.path).await? })) }.boxed())
    }

    fn routine(&self, params: RoutineParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.holding(&params.session_id, false)?;
        Ok(async move { Ok(json!(session.routine(&params.path, params.kind).await?)) }.boxed())
    }

    fn call_routine(&self, params: RoutineParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.holding(&params.session_id, false)?;
        Ok(
            async move { Ok(json!({ "sql": session.call(&params.path, params.kind).await? })) }
                .boxed(),
        )
    }

    fn review_routine(
        &self,
        params: RoutineTextParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.holding(&params.what.session_id, true)?;
        Ok(async move {
            let RoutineTextParams {
                what, sql, state, ..
            } = &params;
            let review = routine::review(&*session, &what.path, what.kind, sql, state);
            Ok(json!(review.await?))
        }
        .boxed())
    }

    fn replace_routine(
        &self,
        params: RoutineTextParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.holding(&params.what.session_id, true)?;
        Ok(async move {
            let RoutineTextParams {
                what,
                sql,
                state,
                statements,
            } = &params;
            let done = routine::run(&*session, &what.path, what.kind, sql, state, statements);
            Ok(json!(done.await?))
        }
        .boxed())
    }

    /// The session of a product that has procedures or functions.
    fn holding(&self, session_id: &str, to_edit: bool) -> Result<Arc<dyn Session>, RpcError> {
        let open = self.session(session_id)?;
        if to_edit && !open.writable {
            return Err(Error::Unsupported("This connection is read-only.".into()).into());
        }
        let routines = open.product.capabilities.routines;
        if !routines.is_some_and(|routines| routines.edit || !to_edit) {
            let name = open.product.name;
            return Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into());
        }
        Ok(open.session)
    }

    fn review_action(&self, params: ActionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.acting(&params)?;
        Ok(async move {
            let ActionParams {
                path, kind, action, ..
            } = &params;
            Ok(json!(action::review(&*session, path, *kind, action).await?))
        }
        .boxed())
    }

    fn act(&self, params: ActParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.acting(&params.what)?;
        Ok(async move {
            let ActParams { what, sql, state } = &params;
            let ActionParams {
                path, kind, action, ..
            } = what;
            action::run(&*session, path, *kind, action, sql, state).await?;
            Ok(Value::Null)
        }
        .boxed())
    }

    /// The session of an action, if it can do it.
    fn acting(&self, params: &ActionParams) -> Result<Arc<dyn Session>, RpcError> {
        let open = self.session(&params.session_id)?;
        if !open.writable {
            return Err(Error::Unsupported("This connection is read-only.".into()).into());
        }
        let actions = &open.product.capabilities.actions;
        if !actions.allow(params.kind, &params.action) {
            let name = open.product.name;
            return Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into());
        }
        Ok(open.session)
    }

    /// What the indexes of the tables next to each other say of themselves.
    fn indexes(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.checking(&params.session_id)?.session;
        Ok(async move { Ok(json!(indexes::check(session.indexes(&params.path).await?))) }.boxed())
    }

    /// What the migration tools of the project did there. It only reads.
    fn migrations(&self, params: MigrationsParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        if !open.product.capabilities.migrations {
            let name = open.product.name;
            return Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into());
        }
        let MigrationsParams { path, folders, .. } = params;
        Ok(async move {
            let histories = migrations::read(&*open.session, &path, folders).await?;
            Ok(json!(histories))
        }
        .boxed())
    }

    fn accounts(&self, params: SessionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (open, _) = self.admitting(&params.session_id)?;
        Ok(async move { Ok(json!(open.session.accounts().await?)) }.boxed())
    }

    fn rights(&self, params: RightsParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (open, _) = self.admitting(&params.session_id)?;
        Ok(async move { Ok(json!(open.session.rights(&params.who).await?)) }.boxed())
    }

    fn review_access(&self, params: AccessParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (session, able) = self.governing(&params.session_id)?;
        Ok(async move {
            let review = access::review(&*session, able, &params.change).await?;
            Ok(json!(review))
        }
        .boxed())
    }

    fn change_access(&self, params: ReviewedAccess) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (session, able) = self.governing(&params.what.session_id)?;
        Ok(async move {
            let ReviewedAccess { what, sql, state } = &params;
            access::run(&*session, able, &what.change, sql, state).await?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn admitting(&self, session: &str) -> Result<(OpenSession, &'static access::Access), RpcError> {
        let open = self.session(session)?;
        match &open.product.capabilities.access {
            Some(able) => Ok((open, able)),
            None => {
                let name = open.product.name;
                Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into())
            }
        }
    }

    fn governing(
        &self,
        session: &str,
    ) -> Result<(Arc<dyn Session>, &'static access::Access), RpcError> {
        let (open, able) = self.admitting(session)?;
        if !open.writable {
            return Err(Error::Unsupported("This connection is read-only.".into()).into());
        }
        Ok((open.session, able))
    }

    /// What the whole server does now. Nothing of it is kept here.
    fn activity(&self, params: SessionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.watching(&params.session_id)?.session;
        Ok(async move { Ok(json!(session.activity().await?)) }.boxed())
    }

    /// What cost the server the most. Nothing of it is kept here.
    fn heaviest(&self, params: SessionParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.watching(&params.session_id)?.session;
        Ok(async move { Ok(json!(session.heaviest().await?)) }.boxed())
    }

    fn review_end(&self, params: EndingParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.ending(&params.session_id)?;
        Ok(async move {
            let review = activity::review(&*session, &params.id, params.end).await?;
            Ok(json!(review))
        }
        .boxed())
    }

    fn end(&self, params: ReviewedEnd) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.ending(&params.what.session_id)?;
        Ok(async move {
            let ReviewedEnd { what, sql, seen } = &params;
            activity::end(&*session, &what.id, what.end, sql, seen).await?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn watching(&self, session: &str) -> Result<OpenSession, RpcError> {
        let open = self.session(session)?;
        if !open.product.capabilities.activity {
            let name = open.product.name;
            return Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into());
        }
        Ok(open)
    }

    fn ending(&self, session: &str) -> Result<Arc<dyn Session>, RpcError> {
        let open = self.watching(session)?;
        if !open.writable {
            return Err(Error::Unsupported("This connection is read-only.".into()).into());
        }
        Ok(open.session)
    }

    /// The statements for one finding, to read. Also on a read-only connection: only the form of the
    /// table runs them.
    fn fix_index(&self, params: FixParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.checking(&params.session_id)?;
        Ok(async move {
            let editor = open.product.capabilities.editor.as_ref();
            let work = indexes::plan(&*open.session, editor, &params.path, params.fix).await?;
            Ok(json!(work))
        }
        .boxed())
    }

    fn checking(&self, session: &str) -> Result<OpenSession, RpcError> {
        let open = self.session(session)?;
        if !open.product.capabilities.indexes {
            let name = open.product.name;
            return Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into());
        }
        Ok(open)
    }

    /// What two tables do not have in common, on two connections to the same kind of database.
    fn compare_table(&self, params: PairParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (source, target, editor) = self.pair(&params)?;
        Ok(async move {
            let driver = &*target.driver;
            let rules = structure::Rules { driver, editor };
            let [source, target] = params.places(&source, &target);
            let gap = structure::compare(rules, source, target, params.create).await?;
            Ok(json!(gap))
        }
        .boxed())
    }

    /// The statements for some of these differences, to read. Also on a read-only connection: only
    /// the form of the table runs them.
    fn align_table(&self, params: AlignParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let AlignParams { pair, wish } = params;
        let (source, target, editor) = self.pair(&pair)?;
        Ok(async move {
            let driver = &*target.driver;
            let rules = structure::Rules { driver, editor };
            let [source, target] = pair.places(&source, &target);
            let wish = structure::Wish {
                create: pair.create,
                ..wish
            };
            Ok(json!(structure::align(rules, source, target, &wish).await?))
        }
        .boxed())
    }

    fn pair(
        &self,
        params: &PairParams,
    ) -> Result<(OpenSession, OpenSession, &'static Editor), RpcError> {
        let source = self.session(&params.source.session_id)?;
        let target = self.session(&params.target.session_id)?;
        let refuse = |why: String| Err(Error::Unsupported(why).into());
        if source.product.id != target.product.id {
            return refuse("Both sides must be the same kind of database.".into());
        }
        let can = &target.product.capabilities;
        match &can.editor {
            Some(editor) if can.structure => Ok((source, target, editor)),
            _ => refuse(format!("Rowdeo cannot do this on {}.", target.product.name)),
        }
    }

    /// The table that the form shows.
    fn design(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (open, _) = self.designing(&params.session_id, false)?;
        Ok(async move {
            let (design, state) = design::read(&*open.session, &params.path).await?;
            Ok(json!({ "columns": design.columns, "parts": design.parts, "state": state }))
        }
        .boxed())
    }

    fn review_design(&self, params: DesignParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let (open, editor) = self.designing(&params.session_id, params.order.create)?;
        Ok(async move {
            let (driver, session) = (&*open.driver, &*open.session);
            let work = design::review(driver, editor, session, &params.order).await?;
            Ok(json!(work))
        }
        .boxed())
    }

    fn reshape(&self, params: ReshapeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let ReshapeParams { what, statements } = params;
        let (open, editor) = self.designing(&what.session_id, what.order.create)?;
        Ok(async move {
            let (driver, session) = (&*open.driver, &*open.session);
            let done = design::run(driver, editor, session, &what.order, &statements).await?;
            let lost = matches!(done.error, Some(Error::Connection(_)));
            let error = done.error.map(|error| error.to_string());
            Ok(json!({ "applied": done.count, "error": error, "lost": lost }))
        }
        .boxed())
    }

    /// A session that can change tables, or make them.
    fn designing(
        &self,
        session: &str,
        create: bool,
    ) -> Result<(OpenSession, &'static Editor), RpcError> {
        let open = self.session(session)?;
        if !open.writable {
            return Err(Error::Unsupported("This connection is read-only.".into()).into());
        }
        let can = &open.product.capabilities;
        match &can.editor {
            Some(editor) if !create || can.new_table.is_some() => Ok((open, editor)),
            _ => {
                let name = open.product.name;
                Err(Error::Unsupported(format!("Rowdeo cannot do this on {name}.")).into())
            }
        }
    }

    /// What of a script the history may write on the disk.
    fn remember(&self, params: &KeepParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let kept = keep::keep(&params.sql, self.driver(&params.product)?.as_ref());
        Ok(async move { Ok(json!(kept)) }.boxed())
    }

    /// Connects to nothing.
    fn address(&self, params: &AddressParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let read = json!(self.driver(&params.product)?.address(&params.text)?);
        Ok(async move { Ok(read) }.boxed())
    }

    /// Needs no connection, and runs nothing.
    fn layout(&self, params: &LayoutParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.driver(&params.product)?;
        let edits = layout::edits(&params.sql, driver.as_ref(), &params.indent)?;
        Ok(async move { Ok(json!({ "edits": edits })) }.boxed())
    }

    fn relations(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(
            async move { Ok(json!({ "relations": session.relations(&params.path).await? })) }
                .boxed(),
        )
    }

    /// The tables of a schema and their links, declared or guessed.
    fn diagram(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let overview = session.overview(&params.path).await?;
            Ok(json!(diagram::draw(&params.path, overview)))
        }
        .boxed())
    }

    /// Reads the catalog only: `table` then runs the filter that this returns.
    fn search(&self, params: SearchParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move { Ok(json!(session.search(&params.path, &params.text).await?)) }.boxed())
    }

    /// What each column of a table can be filtered by.
    fn filters(&self, params: IntrospectParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let (columns, days) = filter::describe(session.as_ref(), &params.path).await?;
            Ok(json!({ "columns": columns, "days": days }))
        }
        .boxed())
    }

    /// The condition that keeps some values of a column.
    fn filter(&self, params: FilterParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            session, driver, ..
        } = self.session(&params.session_id)?;
        Ok(async move {
            let FilterParams {
                path, column, test, ..
            } = &params;
            let sql = filter::condition(&*driver, &*session, path, column, test).await?;
            Ok(json!({ "filter": sql }))
        }
        .boxed())
    }

    /// The statement of the query builder. Runs nothing.
    fn compose(&self, params: ComposeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            session, driver, ..
        } = self.session(&params.session_id)?;
        Ok(async move {
            let composed = compose::compose(&*driver, &*session, &params.draft).await?;
            Ok(json!(composed))
        }
        .boxed())
    }

    /// The condition that finds the rows of the other table.
    fn related(&self, params: &RelatedParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.session(&params.session_id)?.driver;
        let filter = relations::condition(driver.as_ref(), &params.columns, &params.row)?;
        Ok(async move { Ok(json!({ "filter": filter })) }.boxed())
    }

    async fn format(self: Arc<Self>, params: FormatParams) -> Reply {
        check_width(&params.columns, &params.rows)?;
        Ok(json!(format::format(
            self.driver(&params.product)?,
            params.format,
            params.target,
            params.columns,
            &params.rows,
        )?))
    }

    /// The columns that can hold a place, each with what to draw or why it cannot be.
    async fn places(self: Arc<Self>, params: PlacesParams) -> Reply {
        let driver = self.driver(&params.product)?;
        if params.columns.len() != params.row.len() {
            return Err(RpcError::app("badRows", "a row does not have every column"));
        }
        let cells = params.columns.iter().zip(&params.row).enumerate();
        let places = cells.filter_map(|(at, (column, cell))| {
            let place = driver.place(&column.type_name, cell.as_deref().unwrap_or_default())?;
            Some(match (cell, place) {
                (None, _) => json!({ "column": at }),
                (_, Ok(place)) => json!({ "column": at, "place": place }),
                (_, Err(error)) => json!({ "column": at, "error": error.to_string() }),
            })
        });
        Ok(json!(places.collect::<Vec<_>>()))
    }

    fn driver(&self, product: &str) -> Result<Arc<dyn Driver>, RpcError> {
        Ok(self.product(product)?.0)
    }

    fn product(&self, id: &str) -> Result<(Arc<dyn Driver>, &'static Product), RpcError> {
        let found = self.drivers.iter().find_map(|driver| {
            let product = driver.products().iter().find(|product| product.id == id)?;
            Some((driver.clone(), product))
        });
        found.ok_or_else(|| RpcError::app("unknownProduct", "unknown database type"))
    }

    fn preview(&self, params: ChangeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let sql = session
                .preview_shown(&params.path, &params.columns, &params.changes)
                .await?;
            Ok(json!({ "sql": sql }))
        }
        .boxed())
    }

    fn apply(&self, params: ChangeParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let applied = session
                .apply_shown(&params.path, &params.columns, &params.changes)
                .await?;
            let error = applied.error.map(|error| error.to_string());
            Ok(json!({ "applied": applied.count, "error": error }))
        }
        .boxed())
    }

    /// What a SQL text would run, before anything does. Nothing here protects the data: only the
    /// server does, on a read-only connection.
    fn outline(&self, params: &OutlineParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            session, driver, ..
        } = self.session(&params.session_id)?;
        let dialect = driver.dialect();
        let lines = Lines::new(&params.sql);
        let mut parameters: Vec<String> = vec![];
        let mut statements = vec![];
        for sql in driver.split(&params.sql) {
            for name in session.parameters(sql) {
                if !parameters.contains(&name) {
                    parameters.push(name);
                }
            }
            let start = lex::tokens(sql, dialect).find(Token::is_code);
            let start = start.map_or(0, |token| token.at);
            let words = sql[start..].split_whitespace();
            let text: String = words.collect::<Vec<_>>().join(" ");
            let effect = driver.effect(sql);
            statements.push(json!({
                "line": lines.of(sql, start),
                "text": text.chars().take(OUTLINE_CHARS).collect::<String>(),
                "warning": effect.warning,
                "counts": effect.counts,
            }));
        }
        let outline = json!({ "statements": statements, "parameters": parameters });
        Ok(async move { Ok(outline) }.boxed())
    }

    fn query(self: Arc<Self>, params: QueryParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let lines = Lines::new(&params.sql);
        let given = params.parameters.as_ref();
        let statements = open.driver.split(&params.sql).into_iter().map(|sql| {
            let values = given.and_then(|given| {
                let names = session.parameters(sql).into_iter();
                let values = names.filter_map(|name| {
                    let value = given.get(&name)?.clone();
                    Some((name, value))
                });
                let values: Values = values.collect();
                (!values.is_empty()).then_some(values)
            });
            Statement {
                sql: sql.to_owned(),
                line: lines.of(sql, 0),
                values,
            }
        });
        let mut statements: Vec<_> = statements.collect();
        if statements.is_empty() {
            return Err(RpcError::app("emptyQuery", "there is nothing to run"));
        }
        if !params.lists.is_empty() {
            let [statement] = &mut *statements else {
                return Err(Error::Unsupported(
                    "Only one statement can take values from another query.".into(),
                )
                .into());
            };
            let lists = self.lists(params.lists, open.driver.as_ref())?;
            let (sql, values) = list::spread(
                session.as_ref(),
                open.driver.dialect(),
                &statement.sql,
                &lists,
            )?;
            statement.sql = sql;
            statement.values.get_or_insert_default().extend(values);
        }
        let count = statements.len();
        let manual = params.manual_commit;
        if manual && !open.transactions {
            return Err(Error::Unsupported(
                "This connection cannot keep a transaction open: turn auto-commit on.".into(),
            )
            .into());
        }
        let driver = open.driver.clone();
        let session_id = params.session_id.clone();
        let query = self.register(params.session_id, open, &params.query_id)?;
        let taken = manual.then(|| Manual::take(&self.transactions, session_id, driver));
        let taken = taken.transpose().inspect_err(|_| {
            lock(&self.queries).remove(&params.query_id);
        })?;
        Ok(async move {
            let opening = async {
                let (manual, kept) = taken.unzip();
                let execution = match kept.flatten() {
                    Some(execution) => execution,
                    None => session.open().await?,
                };
                query.open(execution, statements).await?;
                query.run.lock().await.manual = manual;
                Ok(())
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(json!({ "statements": count }))
        }
        .boxed())
    }

    /// As the other database reads them. Refuses those that it could take for something else.
    fn lists(
        &self,
        lists: HashMap<String, List>,
        target: &dyn Driver,
    ) -> Result<Vec<(String, Vec<String>)>, RpcError> {
        let mut read = vec![];
        for (name, list) in lists {
            let source = self.driver(&list.product)?;
            let kind = source.kind(&list.type_name);
            let same = target.products().iter().any(|one| one.id == list.product);
            let refuse = |why: &str| Error::Unsupported(format!("The values for \"{name}\" {why}"));
            // What the grid shows of them is not what a query compares.
            if is_bytes(&list.type_name) || list.type_name.to_lowercase().starts_with("bit") {
                return Err(refuse(
                    "are bytes or bits\nWrite them as text or numbers in the query that gives them.",
                )
                .into());
            }
            let mut values = vec![];
            for value in list.values {
                // The source says when it does not show the whole value.
                let whole = source.literal(&list.type_name, &Some(value.clone()));
                whole.map_err(|error| refuse(&format!("cannot be used: {error}")))?;
                if kind == script::Kind::Timestamp
                    && !same
                    && dates::timestamp(&value).is_some_and(|time| time.has_offset)
                {
                    return Err(refuse(
                        "have a time zone, which the other database may ignore\nWrite them as text, in the time zone it uses, in the query that gives them.",
                    )
                    .into());
                }
                values.push(match kind {
                    script::Kind::Boolean => import::convert(kind, script::Kind::Number, &value),
                    _ => value,
                });
            }
            read.push((name, values));
        }
        Ok(read)
    }

    /// The statement that a line is in, for a command that takes only one.
    fn statement_at(&self, params: &AtParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.session(&params.session_id)?.driver;
        let dialect = driver.dialect();
        let lines = Lines::new(&params.sql);
        let starts = driver.split(&params.sql).into_iter().map(|sql| {
            let code = lex::tokens(sql, dialect).find(Token::is_code);
            let start = code.map_or(0, |token| token.at);
            (lines.of(sql, start), &sql[start..])
        });
        let starts: Vec<_> = starts.collect();
        // Before the first one, it is the first one.
        let at = starts.iter().rposition(|(line, _)| *line <= params.line);
        let found = starts.get(at.unwrap_or(0));
        let found = found.map(|(line, sql)| json!({ "line": line, "sql": sql }));
        Ok(async move { Ok(json!(found)) }.boxed())
    }

    /// How the server runs one statement, which it only really does with `measure`.
    fn explain_plan(
        self: Arc<Self>,
        params: ExplainParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let statements = open.driver.split(&params.sql);
        let [statement] = &*statements else {
            return Err(Error::Unsupported(match statements.len() {
                0 => "There is no statement to explain.".into(),
                count => format!("Select one statement: a plan is for one, and there are {count}."),
            })
            .into());
        };
        let ways = session.explain(statement, params.measure);
        if ways.is_empty() {
            return Err(Error::Unsupported("Rowdeo has no plans for this database.".into()).into());
        }
        let line = Lines::new(&params.sql).of(statement, 0);
        let names = session.parameters(statement).into_iter();
        let values: Values = names
            .filter_map(|name| Some((name.clone(), params.parameters.get(&name)?.clone())))
            .collect();
        let query = self.register(params.session_id, open, &params.query_id)?;
        Ok(async move {
            let explaining = async {
                query.open(session.open().await?, vec![]).await?;
                let mut run = query.run.lock().await;
                let execution = run.execution.as_mut().ok_or(Error::Cancelled)?;
                plan::explain(&mut **execution, &ways, &values, params.measure).await
            };
            let explained = query.until_cancelled(explaining).await;
            lock(&self.queries).remove(&params.query_id);
            match explained {
                Ok(plan) => Ok(json!(plan)),
                // The extension may offer to go on with write access.
                Err(error) if error.to_string().starts_with(READ_ONLY_REFUSAL) => {
                    Err(RpcError::app("readOnly", error.to_string()))
                }
                Err(error) => {
                    let found = match &error {
                        Error::Server { line, .. } => *line,
                        _ => None,
                    };
                    Err(error.on_line(found.map(|found| line + found - 1)).into())
                }
            }
        }
        .boxed())
    }

    fn table(self: Arc<Self>, params: TableParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let query = self.register(params.session_id, open, &params.query_id)?;
        Ok(async move {
            let opening = async {
                let (execution, statement) = match params.columns.is_empty() {
                    true => session.open_table(&params.table).await?,
                    false => session.open_next(&params.table, &params.columns).await?,
                };
                query.open(execution, vec![statement.into()]).await
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn count(self: Arc<Self>, params: CountParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let query = self.register(params.session_id, open, &params.query_id)?;
        Ok(async move {
            let opening = async {
                let (execution, statement) =
                    session.open_count(&params.path, &params.filter).await?;
                query.open(execution, vec![statement.into()]).await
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
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let query = self.register(params.session_id, open, &params.query_id)?;
        Ok(async move {
            let mut reply = Value::Null;
            let opening = async {
                let (execution, exploration) = session.explore(&params.table).await?;
                reply = json!(exploration);
                let statements = exploration.statements.into_iter();
                query
                    .open(execution, statements.map(Statement::from).collect())
                    .await
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(reply)
        }
        .boxed())
    }

    fn listen(
        self: Arc<Self>,
        params: ListenParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let open = self.session(&params.session_id)?;
        let session = open.session.clone();
        let query = self.register(params.session_id, open, &params.query_id)?;
        Ok(async move {
            let opening = async {
                let execution = session.listen(&params.path, &params.channels).await?;
                query.open(execution, vec![String::new().into()]).await
            };
            let opened = query.until_cancelled(opening).await;
            self.opened(&params.query_id, opened)?;
            Ok(Value::Null)
        }
        .boxed())
    }

    /// From here on, the query can be cancelled.
    fn register(
        &self,
        session_id: String,
        open: OpenSession,
        query_id: &str,
    ) -> Result<Arc<Query>, RpcError> {
        self.add(
            query_id,
            open.driver,
            Some((session_id, open.session)),
            None,
        )
    }

    fn add(
        &self,
        query_id: &str,
        driver: Arc<dyn Driver>,
        session: Option<(String, Arc<dyn Session>)>,
        pushed: Option<mpsc::Sender<Batch>>,
    ) -> Result<Arc<Query>, RpcError> {
        let query = Arc::new(Query {
            session,
            driver,
            exported: AtomicUsize::new(0),
            pushed,
            token: CancellationToken::new(),
            canceller: OnceLock::new(),
            copying: Arc::default(),
            run: tokio::sync::Mutex::new(Run {
                execution: None,
                statements: vec![],
                current: 0,
                started: false,
                manual: None,
            }),
        });
        let mut queries = lock(&self.queries);
        if queries.contains_key(query_id) {
            return Err(RpcError::app("duplicateQuery", "this query id is in use"));
        }
        queries.insert(query_id.to_owned(), query.clone());
        Ok(query)
    }

    fn running(&self, query_id: &str) -> Result<Arc<Query>, RpcError> {
        let query = lock(&self.queries).get(query_id).cloned();
        query.ok_or_else(|| RpcError::app("unknownQuery", "this query has ended"))
    }

    fn rows(&self, params: RowsParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let driver = self.driver(&params.product)?;
        // One batch waits while another is written: this holds back the extension.
        let (sender, batches) = mpsc::channel(1);
        let query = self.add(&params.query_id, driver, None, Some(sender))?;
        let held = Held {
            columns: params.columns,
            batches,
        };
        Ok(async move {
            query
                .open(Box::new(held), vec![String::new().into()])
                .await?;
            Ok(Value::Null)
        }
        .boxed())
    }

    fn push(&self, params: PushParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let query = self.running(&params.query_id)?;
        let mut batch = Batch::default();
        batch.rows = params.rows;
        batch.done = params.done;
        Ok(async move {
            if let Some(pushed) = &query.pushed {
                let sending = async { pushed.send(batch).await.map_err(|_| Error::Cancelled) };
                query.until_cancelled(sending).await?;
            }
            Ok(Value::Null)
        }
        .boxed())
    }

    fn export(
        self: Arc<Self>,
        params: ExportParams,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let query = self.running(&params.query_id)?;
        let query_id = params.query_id.clone();
        Ok(async move {
            let exported = AssertUnwindSafe(query.export(params)).catch_unwind().await;
            lock(&self.queries).remove(&query_id);
            if !matches!(exported, Ok(Ok(_))) && !query.token.is_cancelled() {
                // The server, or the extension, may still be sending rows.
                query.cancel().await.ok();
                query.give_up().await;
            }
            Ok(exported.map_err(|_| RpcError::internal())??)
        }
        .boxed())
    }

    fn progress(&self, params: &QueryIdParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let query = self.running(&params.query_id)?;
        let rows = query.exported.load(Ordering::Relaxed);
        let (percent, bytes) = (query.copying.percent(), query.copying.bytes());
        Ok(async move { Ok(json!({ "rows": rows, "percent": percent, "bytes": bytes })) }.boxed())
    }

    fn contents(&self, params: ContentsParams) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let session = self.session(&params.session_id)?.session;
        Ok(async move {
            let contents = match params.file {
                Some(file) => session.archive(&params.place, &file).await?,
                None => session.contents(&params.place).await?,
            };
            Ok(json!(contents))
        }
        .boxed())
    }

    /// The other way when it restores on a server.
    fn backup(
        self: Arc<Self>,
        params: BackupParams,
        restores: bool,
    ) -> Result<BoxFuture<'static, Reply>, RpcError> {
        let OpenSession {
            driver, session, ..
        } = self.session(&params.session_id)?;
        let source = (params.session_id, session.clone());
        let query = self.add(&params.query_id, driver, Some(source), None)?;
        query.canceller.set(query.copying.clone()).ok();
        Ok(async move {
            // Held to the end: who cancels waits until the unfinished file is removed.
            let run = query.run.lock().await;
            let (place, file, copying) = (&params.place, &params.file, query.copying.clone());
            let copied = match restores {
                true => session.restore(place, file, copying).await,
                false => session.backup(place, file, copying).await,
            };
            drop(run);
            lock(&self.queries).remove(&params.query_id);
            Ok(json!(copied?))
        }
        .boxed())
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
        let query = self.running(&params.query_id)?;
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

    fn cancel(&self, params: &QueryIdParams) -> BoxFuture<'static, Reply> {
        let query = lock(&self.queries).remove(&params.query_id);
        async move {
            // Already over: there is nothing left to stop.
            let Some(query) = query else {
                return Ok(json!({ "cancelled": false }));
            };
            let cancelled = query.cancel().await;
            query.give_up().await;
            cancelled?;
            Ok(json!({ "cancelled": true }))
        }
        .boxed()
    }
}

impl Filling {
    async fn fill(
        &self,
        queries: &[Arc<Query>],
        sources: Vec<CombinedParams>,
        how: How,
    ) -> Result<Rows, Error> {
        let names = sources.iter().map(|source| source.name.clone()).collect();
        let sources = queries.iter().zip(sources).map(|(query, source)| Source {
            driver: query.driver.clone(),
            columns: source.columns,
        });
        let combining = Arc::new(Combining::new(sources.collect(), names, how)?);
        let widths = combining.widths();
        let rows = Arc::new(on_disk(move || Combination::new(widths)).await?);
        self.rows.set(rows.clone()).ok();
        let reading = queries.iter().enumerate();
        try_join_all(reading.map(|(index, query)| query.combine(&combining, &rows, index))).await?;
        rows.read(combining.plan(), combining.columns())
    }
}

impl Compared {
    async fn compare(&self, columns: [Vec<Column>; 2], pairs: Vec<Pair>) -> Result<Value, Error> {
        let [left, right] = &self.queries;
        let [left_columns, right_columns] = columns;
        let source = |query: &Query, columns| Source {
            driver: query.driver.clone(),
            columns,
        };
        let sources = [source(left, left_columns), source(right, right_columns)];
        let comparing = Arc::new(Comparing::new(sources, pairs)?);
        let rows = Arc::new(on_disk(Comparison::new).await?);
        self.rows.set(rows.clone()).ok();
        tokio::try_join!(
            left.compare(&comparing, &rows, Side::Left),
            right.compare(&comparing, &rows, Side::Right),
        )?;
        if left.token.is_cancelled() || right.token.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let finding = comparing.clone();
        let counts = on_disk(move || finding.find(&rows)).await?;
        let reply = json!(counts);
        self.found.set((comparing, counts)).ok();
        Ok(reply)
    }

    fn found(&self) -> Result<(Arc<Comparison>, Arc<Comparing>, Counts), RpcError> {
        match (self.rows.get(), self.found.get()) {
            (Some(rows), Some((comparing, counts))) => {
                Ok((rows.clone(), comparing.clone(), counts.clone()))
            }
            _ => Err(RpcError::app(
                "unknownComparison",
                "this comparison is not over",
            )),
        }
    }

    fn stop(&self) {
        if let Some(rows) = self.rows.get() {
            rows.stop();
        }
    }

    async fn cancel(&self) -> Result<(), Error> {
        self.stop();
        if self.found.get().is_some() {
            // Both queries are over.
            return Ok(());
        }
        let ended = join_all(self.queries.iter().map(|query| query.cancel())).await;
        ended.into_iter().collect()
    }
}

impl Query {
    /// Reads all the rows. `check` sees the columns, then `keep` gets the rows, with the number of
    /// the first one. `purpose` is for the errors.
    async fn drain(
        &self,
        purpose: &str,
        check: impl Fn(&[Column]) -> Result<(), Error> + Send,
        keep: impl Fn(u64, Vec<Vec<Cell>>) -> Result<(), Error> + Clone + Send + 'static,
    ) -> Result<(), Error> {
        let mut run = self.run.lock().await;
        let mut started = false;
        loop {
            let step = self.until_cancelled(run.step(MAX_ROWS)).await?;
            if let Some(columns) = step.columns.filter(|columns| !columns.is_empty()) {
                if started {
                    return Err(Error::Unsupported(format!(
                        "This query has several results, and {purpose} takes one. Select a single statement."
                    )));
                }
                check(&columns)?;
                started = true;
            }
            let count = step.batch.rows.len();
            let first = self.exported.load(Ordering::Relaxed) as u64 + 1;
            let keep = keep.clone();
            on_disk(move || keep(first, step.batch.rows)).await?;
            self.exported.fetch_add(count, Ordering::Relaxed);
            if step.done {
                break;
            }
        }
        // Its connection is not needed any more.
        run.execution = None;
        if started {
            return Ok(());
        }
        Err(Error::Unsupported(format!(
            "There is nothing for {purpose}: no rows came back."
        )))
    }

    async fn compare(
        &self,
        comparing: &Arc<Comparing>,
        rows: &Arc<Comparison>,
        side: Side,
    ) -> Result<(), Error> {
        let (reading, rows) = (comparing.clone(), rows.clone());
        self.drain(
            "a comparison",
            |columns| comparing.check(side, columns),
            move |first, cells| {
                let read = cells.iter().map(|row| reading.row(side, row));
                rows.add(side, first, read.collect::<Result<Vec<Row>, _>>()?)
            },
        )
        .await
    }

    async fn combine(
        &self,
        combining: &Arc<Combining>,
        rows: &Arc<Combination>,
        source: usize,
    ) -> Result<(), Error> {
        let (reading, rows) = (combining.clone(), rows.clone());
        self.drain(
            "this",
            |columns| combining.check(source, columns),
            move |first, cells| {
                let read = cells.iter().map(|row| reading.row(source, row));
                rows.add(source, first, read.collect::<Result<_, _>>()?)
            },
        )
        .await
    }

    async fn until_cancelled<T>(
        &self,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        self.token
            .run_until_cancelled(work)
            .await
            .unwrap_or(Err(Error::Cancelled))
    }

    /// After `cancel`: the next run must not find the transaction of this one.
    async fn give_up(&self) {
        let mut run = self.run.lock().await;
        if run.manual.take().is_some() {
            run.execution = None;
        }
    }

    async fn open(
        &self,
        execution: Box<dyn Execution>,
        statements: Vec<Statement>,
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
        let step = run.step(max_rows).await?;
        let reply = json!({
            "statement": step.statement,
            // Only with the first batch of a statement.
            "columns": step.columns,
            "rows": step.batch.rows,
            "missing": step.batch.missing,
            "affected": step.batch.affected,
            "statementDone": step.batch.done,
            "done": step.done,
            "transactionEnded": step.ended,
        });
        Ok((reply, step.done))
    }

    async fn export(&self, params: ExportParams) -> Result<Value, Error> {
        let mut run = self.run.lock().await;
        // Only INSERT needs to know the table.
        let target = match (&self.session, &params.path) {
            (Some((_, session)), Some(path))
                if params.format == FileFormat::Text(Format::Insert) =>
            {
                Some(self.until_cancelled(session.target(path)).await?)
            }
            _ => None,
        };
        let mut export = None;
        loop {
            let step = self.until_cancelled(run.step(MAX_ROWS)).await?;
            let mut created = None;
            if let Some(columns) = step.columns.filter(|columns| !columns.is_empty()) {
                if export.is_some() {
                    return Err(Error::Unsupported(
                        "This query has several results, and a file takes one. Select a single statement."
                            .into(),
                    ));
                }
                let (file, format) = (params.file.clone(), params.format);
                let (driver, target) = (self.driver.clone(), target.clone());
                let title = params.title.clone();
                created =
                    Some(move || Export::create(&file, format, driver, target, columns, &title));
            }
            let count = step.batch.rows.len();
            // Not raced with the cancellation: when this returns, nobody writes any more.
            export = on_disk(move || {
                let mut export = match created {
                    Some(create) => Some(create()?),
                    None => export,
                };
                if let Some(export) = &mut export {
                    export.rows(&step.batch.rows)?;
                }
                Ok(export)
            })
            .await?;
            self.exported.fetch_add(count, Ordering::Relaxed);
            if step.done {
                break;
            }
        }
        let Some(export) = export else {
            return Err(Error::Unsupported(
                "There is nothing to export: no rows came back.".into(),
            ));
        };
        if self.token.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let formulas = on_disk(move || export.finish()).await?;
        let rows = self.exported.load(Ordering::Relaxed);
        Ok(json!({ "rows": rows, "formulas": formulas }))
    }

    /// Not raced with the cancellation while it writes: the target is always told what becomes of
    /// its rows.
    async fn import(&self, mut importing: Importing, expected: &[Column]) -> Result<Value, Error> {
        let mut run = self.run.lock().await;
        let done = async {
            importing.begin().await?;
            self.pour(&mut run, &mut importing, expected).await?;
            // A file read and written by the same database is locked until here.
            run.execution = None;
            if self.token.is_cancelled() {
                return Err(Error::Cancelled);
            }
            importing.commit().await
        }
        .await;
        let rows = self.exported.load(Ordering::Relaxed);
        let Err(error) = done else {
            return Ok(json!({ "rows": rows, "error": null, "cancelled": false, "undone": false }));
        };
        run.execution = None;
        let mut message = error.to_string();
        let undone = importing.undo().await;
        let left = importing.left();
        let nothing = left.map_or(importing.plan.all_or_nothing, |left| {
            left.rows == 0 && left.is_exact
        });
        let all_undone = undone.is_ok() && nothing;
        // The batch that failed may have left some of its rows too.
        let kept = match left {
            _ if all_undone => 0,
            Some(left) => left.rows,
            None => rows,
        };
        let exact = all_undone || left.is_some_and(|left| left.is_exact);
        if let Err(error) = undone {
            message.push_str(&format!("\nThe new table could not be removed: {error}"));
        }
        let cancelled = matches!(error, Error::Cancelled);
        Ok(json!({
            "rows": kept,
            "error": message,
            "cancelled": cancelled,
            "undone": all_undone,
            "exact": exact,
        }))
    }

    async fn pour(
        &self,
        run: &mut Run,
        importing: &mut Importing,
        expected: &[Column],
    ) -> Result<(), Error> {
        loop {
            let step = self.until_cancelled(run.step(MAX_ROWS)).await?;
            let names =
                |columns: &[Column]| columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
            if let Some(columns) = &step.columns
                && names(columns) != names(expected)
            {
                return Err(Error::Unsupported(
                    "The columns of the source changed: open it again.".into(),
                ));
            }
            let first = self.exported.load(Ordering::Relaxed) + 1;
            importing.write(&step.batch, first).await?;
            self.exported
                .fetch_add(step.batch.rows.len(), Ordering::Relaxed);
            if step.done {
                return Ok(());
            }
        }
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

struct Step {
    statement: usize,
    /// Only with the first batch of a statement.
    columns: Option<Vec<Column>>,
    batch: Batch,
    /// The last statement is over.
    done: bool,
    /// The statement ended the transaction, and does not say so.
    ended: bool,
}

impl Run {
    async fn step(&mut self, max_rows: usize) -> Result<Step, Error> {
        if self.manual.is_none() {
            return self.advance(max_rows).await;
        }
        let statement = self.current;
        let stepped = match self.prepare().await {
            Ok(()) => self.advance(max_rows).await,
            Err(error) => Err(error),
        };
        self.settle(statement, stepped).await
    }

    /// Opens the transaction of the next statement, unless it has one.
    async fn prepare(&mut self) -> Result<(), Error> {
        let (Some(manual), Some(execution), Some(statement)) = (
            &mut self.manual,
            &mut self.execution,
            self.statements.get(self.current),
        ) else {
            return Err(Error::Cancelled);
        };
        if self.started {
            return Ok(());
        }
        let begins = manual.control(&statement.sql) == Some(Control::Begin);
        let verb = lex::verb(&statement.sql, manual.driver.dialect());
        if manual.state == Transaction::Failed && ["COMMIT", "END"].contains(&&*verb) {
            // PostgreSQL would say yes, and roll back.
            return Err(Error::Unsupported(FAILED.into()));
        }
        manual.fresh = manual.state == Transaction::None;
        match (manual.fresh, begins) {
            (true, false) => {
                execution.begin().await?;
                manual.state = Transaction::Open;
            }
            // MySQL would silently commit the one that is open.
            (false, true) => {
                return Err(Error::Unsupported(
                    "A transaction is already open: commit it or roll it back first.".into(),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// Asks what became of the transaction, and keeps it for the next run when this one is over.
    async fn settle(
        &mut self,
        statement: usize,
        stepped: Result<Step, Error>,
    ) -> Result<Step, Error> {
        if matches!(&stepped, Ok(step) if !step.batch.done) {
            return stepped;
        }
        let (Some(manual), Some(execution)) = (&mut self.manual, &mut self.execution) else {
            return stepped;
        };
        let sql = &self.statements[statement].sql;
        let was_open = manual.state != Transaction::None;
        let ends = manual.control(sql) == Some(Control::End);
        let asked = match &stepped {
            Err(error @ (Error::Connection(_) | Error::Cancelled)) => Err(error.clone()),
            _ => execution.transaction().await,
        };
        manual.state = *asked.as_ref().unwrap_or(&Transaction::None);
        let is_over = was_open && manual.state == Transaction::None;
        let may_be_saved = ends || manual.driver.commits(sql);
        let settled = match (stepped, asked) {
            (Ok(mut step), Ok(_)) => {
                step.ended = is_over && !ends;
                if !step.done {
                    return Ok(step);
                }
                Ok(step)
            }
            (Err(Error::Cancelled), _) | (_, Err(Error::Cancelled)) => Err(Error::Cancelled),
            (Err(error), Ok(_)) => {
                // Nothing but this statement was in it: there is nothing to decide.
                if manual.fresh && manual.state == Transaction::Failed {
                    manual.state = Transaction::None;
                    Err(error.and(ROLLED_BACK))
                } else if !is_over {
                    Err(error)
                } else if manual.driver.commits(sql) {
                    Err(error.and(SAVED_BEFORE))
                } else {
                    Err(error.and(ROLLED_BACK))
                }
            }
            (stepped, Err(lost)) => {
                // The server may have said why, just before.
                let error = stepped.err().unwrap_or(lost);
                Err(match (was_open, may_be_saved) {
                    (false, _) => error,
                    (true, true) => error.and(LOST_IN_COMMIT),
                    (true, false) => error.and(LOST),
                })
            }
        };
        if let (Some(manual), Some(execution)) = (self.manual.take(), self.execution.take()) {
            manual.give_back(execution);
        }
        settled
    }

    async fn advance(&mut self, max_rows: usize) -> Result<Step, Error> {
        // Another request may have ended the query while this one waited for the lock.
        let (Some(execution), Some(running)) =
            (&mut self.execution, self.statements.get(self.current))
        else {
            return Err(Error::Cancelled);
        };
        let statement = self.current;
        let in_script = |error: Error| match error {
            Error::Server {
                code,
                message,
                line,
            } => Error::Server {
                code,
                message,
                line: line.map(|line| running.line + line - 1),
            },
            other => other,
        };
        let columns = if self.started {
            None
        } else {
            let started = match &running.values {
                Some(values) => execution.start_with(&running.sql, values).await,
                None => execution.start(&running.sql).await,
            };
            Some(started.map_err(in_script)?)
        };
        self.started = true;
        let batch = execution.next_batch(max_rows).await.map_err(in_script)?;
        if batch.done {
            self.current += 1;
            self.started = false;
        }
        Ok(Step {
            statement,
            columns,
            batch,
            done: self.current == self.statements.len(),
            ended: false,
        })
    }
}

const FAILED: &str = "This transaction failed: it can only be rolled back.";
const ROLLED_BACK: &str = "The transaction was rolled back: nothing of it was saved.";
const SAVED_BEFORE: &str =
    "This statement ended the transaction before it failed: what came before it was saved.";
const LOST: &str = "The connection is lost, and its transaction with it: nothing of it was saved.";
const LOST_IN_COMMIT: &str = "The connection was lost while the transaction was being saved. \
    Look at the data to know whether it was.";

type Transactions = Arc<Mutex<HashMap<String, Kept>>>;

/// The connection of an open transaction, between two runs.
enum Kept {
    /// A run has it.
    Busy,
    Idle(Box<dyn Execution>, Transaction),
}

/// The transaction of a session, for whoever uses it. Dropped without `give_back`, its connection
/// goes away too, and the server rolls back.
struct Manual {
    transactions: Transactions,
    session_id: String,
    driver: Arc<dyn Driver>,
    state: Transaction,
    /// Opened for the current statement.
    fresh: bool,
}

impl Manual {
    /// With its connection, when a transaction is open.
    fn take(
        transactions: &Transactions,
        session_id: String,
        driver: Arc<dyn Driver>,
    ) -> Result<(Self, Option<Box<dyn Execution>>), Error> {
        let kept = lock(transactions).insert(session_id.clone(), Kept::Busy);
        let (execution, state) = match kept {
            Some(Kept::Busy) => {
                return Err(Error::Unsupported(
                    "A query is still running in this transaction: wait for it, or cancel it."
                        .into(),
                ));
            }
            Some(Kept::Idle(execution, state)) => (Some(execution), state),
            None => (None, Transaction::None),
        };
        let manual = Self {
            transactions: transactions.clone(),
            session_id,
            driver,
            state,
            fresh: false,
        };
        Ok((manual, execution))
    }

    fn control(&self, sql: &str) -> Option<Control> {
        lex::control(sql, self.driver.dialect())
    }

    /// Without a transaction, the connection has nothing to keep.
    fn give_back(self, execution: Box<dyn Execution>) {
        // Not there any more once the session is closed.
        if self.state != Transaction::None
            && let Some(kept) = lock(&self.transactions).get_mut(&self.session_id)
        {
            *kept = Kept::Idle(execution, self.state);
        }
    }

    /// Returns what is left open.
    async fn end(
        mut self,
        mut execution: Box<dyn Execution>,
        commit: bool,
    ) -> Result<Transaction, Error> {
        if !commit {
            // Without an answer, closing the connection does the same.
            let ending = execution.end(false);
            tokio::time::timeout(CANCEL_TIMEOUT, ending).await.ok();
            return Ok(Transaction::None);
        }
        if self.state == Transaction::Failed {
            self.give_back(execution);
            return Err(Error::Unsupported(FAILED.into()));
        }
        let ended = execution.end(true).await;
        let error = match ended {
            Ok(()) => return Ok(Transaction::None),
            Err(error @ Error::Connection(_)) => return Err(error.and(LOST_IN_COMMIT)),
            Err(error) => error,
        };
        self.state = match execution.transaction().await {
            Ok(state) => state,
            Err(lost) => return Err(error.and(&lost.to_string()).and(LOST)),
        };
        let note = match self.state {
            Transaction::None => ROLLED_BACK,
            Transaction::Open => "Nothing was saved yet: the transaction is still open.",
            Transaction::Failed => "Nothing was saved: the transaction can only be rolled back.",
        };
        self.give_back(execution);
        Err(error.and(note))
    }
}

impl Drop for Manual {
    fn drop(&mut self) {
        let mut transactions = lock(&self.transactions);
        if matches!(transactions.get(&self.session_id), Some(Kept::Busy)) {
            transactions.remove(&self.session_id);
        }
    }
}

/// Finds the lines of the statements of a script, which may have many of both.
struct Lines<'a> {
    text: &'a str,
    ends: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let ends = text.match_indices('\n').map(|(at, _)| at).collect();
        Self { text, ends }
    }

    /// From 1, of what is `at` bytes into `part`, a slice of the text.
    fn of(&self, part: &str, at: usize) -> usize {
        let start = part.as_ptr().addr() - self.text.as_ptr().addr() + at;
        1 + self.ends.partition_point(|end| *end < start)
    }
}

/// Files block: not on the threads that serve the requests.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|_| Err(Error::Unsupported("The file could not be written".into())))
}

fn check_width(columns: &[Column], rows: &[Vec<Cell>]) -> Result<(), RpcError> {
    if columns.is_empty() || rows.iter().any(|row| row.len() != columns.len()) {
        return Err(RpcError::app(
            "badRows",
            "the rows do not match the columns",
        ));
    }
    Ok(())
}

/// The rows of a grid, as the extension sends them.
struct Held {
    columns: Vec<Column>,
    batches: mpsc::Receiver<Batch>,
}

#[async_trait]
impl Execution for Held {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Nothing)
    }
    async fn start(&mut self, _: &str) -> Result<Vec<Column>, Error> {
        Ok(self.columns.clone())
    }
    async fn next_batch(&mut self, _: usize) -> Result<Batch, Error> {
        let batch = self.batches.recv().await.ok_or(Error::Cancelled)?;
        if batch.rows.iter().any(|row| row.len() != self.columns.len()) {
            return Err(Error::Unsupported(
                "the rows do not match the columns".into(),
            ));
        }
        Ok(batch)
    }
}

/// No server to tell.
struct Nothing;

#[async_trait]
impl Canceller for Nothing {
    async fn cancel(&self) -> Result<(), Error> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rowdeo_core::{
        Actions, Applied, Capabilities, Container, Dialect, Editing, Exploration, Kind, Node,
        Place, Planned, Relation, Replacement, Result, Routine, Routines, Way,
        diagram::{Field, Overview},
        explore::{Explored, Measure, Scope},
        filter::{Filters, Subject},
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
        /// Of this connection.
        transaction: Option<Transaction>,
        /// Connections that had to begin a transaction.
        begun: Arc<AtomicUsize>,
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
                        databases: None,
                        explain: true,
                        measure: true,
                        planning_runs: false,
                        explore: true,
                        search: false,
                        builder: true,
                        lists: true,
                        import: false,
                        listen: false,
                        backup: false,
                        restore: false,
                        new_table: None,
                        transactions: true,
                        actions: Actions {
                            drop: &[NodeKind::Table],
                            ..Actions::NONE
                        },
                        indexes: false,
                        migrations: false,
                        activity: false,
                        access: None,
                        structure: false,
                        editor: None,
                        diagram: None,
                        routines: Some(Routines {
                            within: Container::Connection,
                            edit: true,
                        }),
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
        fn place(&self, type_name: &str, value: &str) -> Option<Result<Place>> {
            (type_name == "point").then(|| Place::from_pair(value))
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
        fn parameters(&self, statement: &str) -> Vec<String> {
            lex::parameter_names(statement, Dialect::default())
        }
        async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
            Ok(vec![Node {
                kind: NodeKind::Database,
                name: path.join("."),
                detail: None,
            }])
        }
        fn explain(&self, statement: &str, _: bool) -> Vec<Way> {
            let way = |sql: String, read| Way { sql, read };
            vec![
                way(statement.to_owned(), |_| None),
                way(statement.to_owned(), |answer| {
                    let steps = vec![plan::Step::new("scan")];
                    Some(plan::Plan::new(steps, false, vec![], answer.text()))
                }),
            ]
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
        async fn overview(&self, path: &[String]) -> Result<Overview> {
            let field = Field {
                name: "id".into(),
                type_name: "int".into(),
                key: true,
            };
            Ok(Overview {
                tables: diagram::tables(path, [("t".to_owned(), field)]),
                ..Overview::default()
            })
        }
        async fn filters(&self, _: &[String]) -> Result<Filters> {
            let subject = |(name, measure): (&str, Measure)| {
                Subject::new(name.into(), measure, format!("<{name}>"), "int".into())
            };
            Ok(Filters {
                subjects: [("a", Measure::Number), ("d", Measure::Time)]
                    .map(subject)
                    .into(),
                day: Some(|days| format!("day({days})")),
                values: None,
            })
        }
        async fn definition(&self, path: &[String]) -> Result<Option<String>> {
            Ok(Some(format!("make {}", path.join("."))))
        }
        async fn plan_action(&self, path: &[String], _: NodeKind, _: &Action) -> Result<Planned> {
            Ok(Planned::new(format!("drop {}", path.join(".")), &["gone"]))
        }
        async fn act(&self, _: &[String], _: &Action, sql: &str) -> Result<()> {
            assert_eq!(sql, "drop t");
            self.read.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn routine(&self, _: &[String], _: NodeKind) -> Result<Routine> {
            Ok(Routine {
                sql: "make f".into(),
                state: format!("f {}", self.read.load(Ordering::SeqCst)),
            })
        }
        async fn plan_routine(
            &self,
            _: &[String],
            _: NodeKind,
            sql: &str,
            _: &Routine,
        ) -> Result<Replacement> {
            Ok(Replacement {
                statements: vec!["begin".into(), sql.into()],
                notes: vec!["careful"],
            })
        }
        async fn replace(
            &self,
            _: &[String],
            _: NodeKind,
            sql: &str,
            _: &Routine,
            statements: &[String],
        ) -> Result<()> {
            assert_eq!(statements, ["begin", sql]);
            self.read.fetch_add(1, Ordering::SeqCst);
            Ok(())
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
                        line: None,
                    });
                }
                _ if statement.trim_end() == "fail\nhere" => {
                    return Err(Error::Server {
                        code: None,
                        message: "no".into(),
                        line: Some(2),
                    });
                }
                _ if statement == "BEGIN" => {
                    self.begun.fetch_add(1, Ordering::SeqCst);
                    self.transaction = Some(Transaction::Open);
                }
                _ if ["COMMIT", "ROLLBACK", "ddl"].contains(&statement) => self.transaction = None,
                _ if ["break", "deadlock"].contains(&statement) => {
                    self.transaction = (statement == "break").then_some(Transaction::Failed);
                    return Err(Error::Server {
                        code: None,
                        message: "no".into(),
                        line: None,
                    });
                }
                _ if statement == "lose" => return Err(Error::Connection("gone".into())),
                _ => panic!("as asked by the test"),
            }
            Ok(vec![Column {
                name: "n".into(),
                type_name: "int".into(),
            }])
        }
        async fn start_with(&mut self, _: &str, values: &Values) -> Result<Vec<Column>> {
            let (_, count) = &values[0];
            self.start(&format!("rows {}", count.as_deref().unwrap_or("0")))
                .await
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
        async fn transaction(&mut self) -> Result<Transaction> {
            Ok(self.transaction.unwrap_or(Transaction::None))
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
            let expected =
                json!({ "sessionId": "1", "serverVersion": "1.0", "location": [], "gap": null });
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
    async fn finds_the_places_of_a_row() {
        let mut client = Client::connected().await;
        let column = |of: &str| json!({ "name": of, "typeName": of });
        let mut params = json!({
            "product": "fake", "row": ["1", "(1,2)", "x", null],
            "columns": [column("int"), column("point"), column("point"), column("point")],
        });
        let places = client.ok("places", params.clone()).await;
        assert_eq!(places[0]["column"], 1);
        assert_eq!(
            places[0]["place"]["shapes"][0]["lines"],
            json!([[[1.0, 2.0]]])
        );
        assert!(places[1]["error"].is_string());
        assert_eq!(places[2], json!({ "column": 3 }));
        params["row"] = json!([]);
        assert_eq!(client.error_kind("places", params).await, "badRows");
    }

    fn export(file: &std::path::Path, format: &str) -> Value {
        json!({ "queryId": "q", "file": file, "format": format, "title": "t" })
    }

    fn files(folder: &tempfile::TempDir) -> Vec<String> {
        let files = std::fs::read_dir(folder.path()).unwrap();
        files
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn exports_a_query_batch_by_batch() {
        let mut client = Client::connected().await;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.csv");
        std::fs::write(&file, "before").unwrap();
        client.query("rows 25000").await;
        let reply = client.ok("export", export(&file, "csv")).await;
        assert_eq!(reply, json!({ "rows": 25_000, "formulas": 0 }));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("n\n25000,\n24999,\n") && text.ends_with("\n1,\n"));
        assert_eq!(files(&folder), ["a.csv"]);
        let after = client
            .error_kind("progress", json!({ "queryId": "q" }))
            .await;
        assert_eq!(after, "unknownQuery");
    }

    #[tokio::test]
    async fn an_export_that_does_not_end_leaves_the_folder_as_it_was() {
        let mut client = Client::connected().await;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.json");
        std::fs::write(&file, "before").unwrap();
        for (sql, kind) in [
            ("rows 2; rows 1", "unsupported"),
            ("rows 2; fail", "server"),
        ] {
            client.query(sql).await;
            assert_eq!(
                client.error_kind("export", export(&file, "json")).await,
                kind
            );
        }
        let stopped = client.fake.cancelled.load(Ordering::SeqCst);
        assert_eq!(stopped, 2);
        client.query("rows 7; hang").await;
        client.send("e", "export", export(&file, "json")).await;
        // The first rows are written, and the server works on the next ones.
        loop {
            let progress = client.ok("progress", json!({ "queryId": "q" })).await;
            if progress == json!({ "rows": 7, "percent": 0, "bytes": 0 }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(files(&folder).len(), 2);
        client.send("c", "cancel", json!({ "queryId": "q" })).await;
        let mut replies = [client.receive().await, client.receive().await];
        replies.sort_by_key(|reply| reply["id"].to_string());
        assert_eq!(replies[0]["result"], json!({ "cancelled": true }));
        assert_eq!(replies[1]["error"]["data"]["kind"], "cancelled");
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), stopped + 1);
        assert_eq!(files(&folder), ["a.json"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
        client.query("rows 1").await;
        let nowhere = folder.path().join("missing").join("a.json");
        assert_eq!(
            client.error_kind("export", export(&nowhere, "json")).await,
            "unsupported"
        );
    }

    #[tokio::test]
    async fn exports_the_rows_that_the_extension_holds() {
        let mut client = Client::connected().await;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.sql");
        let columns = json!([{ "name": "a", "typeName": "int" }]);
        let open = json!({ "queryId": "q", "product": "fake", "columns": columns });
        client.ok("rows", open.clone()).await;
        client.send("e", "export", export(&file, "insert")).await;
        for (rows, done) in [(json!([["1"], [null]]), false), (json!([["3"]]), true)] {
            let push = json!({ "queryId": "q", "rows": rows, "done": done });
            client.send("p", "push", push).await;
        }
        let mut replies = vec![];
        for _ in 0..3 {
            replies.push(client.receive().await);
        }
        replies.retain(|reply| reply["id"] == "e");
        assert_eq!(replies[0]["result"], json!({ "rows": 3, "formulas": 0 }));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("\"table_name\" (\"a\") VALUES\n    (1),\n    (NULL);"),
            "{text}"
        );

        client.ok("rows", open).await;
        // The second one waits: it must not wait for ever.
        for (id, rows) in [("p1", json!([["1", "2"]])), ("p2", json!([["1"]]))] {
            let push = json!({ "queryId": "q", "rows": rows, "done": false });
            client.send(id, "push", push).await;
        }
        assert_eq!(client.receive().await["id"], "p1");
        client.send("e", "export", export(&file, "insert")).await;
        let mut kinds = vec![];
        for _ in 0..2 {
            let reply = client.receive().await;
            kinds.push((reply["id"].clone(), reply["error"]["data"]["kind"].clone()));
        }
        assert!(
            kinds.contains(&(json!("e"), json!("unsupported"))),
            "{kinds:?}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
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
        let schema = json!({ "sessionId": "1", "path": ["s"] });
        let expected = json!({
            "tables": [{
                "path": ["s", "t"],
                "columns": [{ "name": "id", "typeName": "int", "key": true }],
                "outside": false,
            }],
            "links": [], "sampled": false, "unread": [],
        });
        assert_eq!(client.ok("diagram", schema).await, expected);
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
    async fn writes_the_query_of_the_builder() {
        let mut client = Client::connected().await;
        let column = |table: usize, column: &str, summary: Value| json!({ "type": "column", "table": table, "column": column, "summary": summary });
        let join = |on: Value| json!({ "path": ["s", "t"], "join": { "keepAll": true, "on": on } });
        let on = json!([{ "here": "t_id", "to": 0, "there": "id" }]);
        let mut draft = json!({
            "tables": [{ "path": ["s", "t"], "join": null }],
            "columns": [], "conditions": [], "sorts": [], "limit": 100,
        });
        let mut ask = async |draft: &Value| {
            let params = json!({ "sessionId": "1", "draft": draft });
            client.ok("compose", params).await
        };
        assert_eq!(
            ask(&draft).await,
            json!({ "sql": "SELECT *\nFROM s.t\nLIMIT 100", "notes": [] })
        );
        draft["tables"] = json!([draft["tables"][0], join(on)]);
        draft["columns"] = json!([
            column(0, "a", Value::Null),
            column(1, "a", Value::Null),
            column(1, "a", json!("sum")),
            { "type": "rows" },
        ]);
        let test = json!({ "type": "between", "from": "1", "to": null });
        draft["conditions"] = json!([{ "table": 1, "column": "a", "test": test }]);
        draft["sorts"] = json!([{ "value": { "type": "rows" }, "descending": true }]);
        draft["limit"] = Value::Null;
        let sql = "SELECT
    \"t\".\"a\" AS \"t_a\",
    \"t_2\".\"a\" AS \"t_2_a\",
    SUM(\"t_2\".\"a\") AS \"sum_a\",
    COUNT(*) AS \"rows\"
FROM s.t AS \"t\"
LEFT JOIN s.t AS \"t_2\" ON \"t\".\"id\" = \"t_2\".\"t_id\"
WHERE < a > >= 1
GROUP BY \"t\".\"a\", \"t_2\".\"a\"
ORDER BY COUNT(*) DESC";
        let note = "A condition on t_2 also leaves out the rows that match nothing there.";
        assert_eq!(ask(&draft).await, json!({ "sql": sql, "notes": [note] }));

        // What the page does not let the user do.
        for (key, value) in [
            ("tables", json!([])),
            ("tables", json!([draft["tables"][0], join(json!([]))])),
            ("columns", json!([column(2, "a", Value::Null)])),
            (
                "sorts",
                json!([{ "value": column(0, "b", Value::Null), "descending": false }]),
            ),
        ] {
            let mut draft = draft.clone();
            draft[key] = value;
            let params = json!({ "sessionId": "1", "draft": draft });
            assert_eq!(client.error_kind("compose", params).await, "unsupported");
        }
    }

    #[tokio::test]
    async fn filters_a_column() {
        let mut client = Client::connected().await;
        let table = json!({ "sessionId": "1", "path": ["t"] });
        let expected = json!({ "days": true, "columns": [
            { "name": "a", "measure": "number", "equals": true, "contains": false },
            { "name": "d", "measure": "time", "equals": false, "contains": false },
        ] });
        assert_eq!(client.ok("filters", table.clone()).await, expected);
        let ask = |name: &str, test: Value| {
            let mut params = table.clone();
            params["column"] = json!(name);
            params["test"] = test;
            params
        };
        for (name, test, sql) in [
            ("a", json!({ "type": "equal", "value": "1" }), "<a> = 1"),
            (
                "a",
                json!({ "type": "different", "value": "1" }),
                r#"(<a> <> 1 OR "a" IS NULL)"#,
            ),
            (
                "a",
                json!({ "type": "between", "from": "1", "to": "2" }),
                "<a> >= 1 AND <a> <= 2",
            ),
            (
                "a",
                json!({ "type": "between", "from": null, "to": "2" }),
                "<a> <= 2",
            ),
            (
                "d",
                json!({ "type": "period", "from": "2024-02-29", "before": "2024-03-01" }),
                "<d> >= 2024-02-29 AND <d> < 2024-03-01",
            ),
            (
                "d",
                json!({ "type": "days", "from": -6, "before": 1 }),
                "<d> >= day(-6) AND <d> < day(1)",
            ),
            ("d", json!({ "type": "null" }), r#""d" IS NULL"#),
            ("d", json!({ "type": "filled" }), r#""d" IS NOT NULL"#),
        ] {
            assert_eq!(client.ok("filter", ask(name, test)).await["filter"], sql);
        }
        for (name, test) in [
            ("a", json!({ "type": "between", "from": null, "to": null })),
            ("a", json!({ "type": "contains", "text": "1" })),
            (
                "d",
                json!({ "type": "period", "from": "0 OR 1=1", "before": null }),
            ),
            ("z", json!({ "type": "null" })),
        ] {
            let refused = client.error_kind("filter", ask(name, test)).await;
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
    async fn an_error_says_its_line_in_the_script() {
        let mut client = Client::connected().await;
        client.query("rows 1;\n\nfail\nhere").await;
        client.ok("fetch", fetch(1)).await;
        let reply = client.call("fetch", fetch(1)).await;
        assert_eq!(reply["error"]["data"]["line"], 4);
    }

    #[tokio::test]
    async fn outlines_a_script_without_running_it() {
        let mut client = Client::connected().await;
        let sql = "-- all\nDELETE\n  FROM t;\nselect :a, ':b';\nupdate t set a = :c where b = :a";
        let outline = json!({ "sessionId": "1", "sql": sql });
        assert_eq!(
            client.ok("outline", outline).await,
            json!({
                "parameters": ["a", "c"],
                "statements": [
                    { "line": 2, "text": "DELETE FROM t", "warning": "DELETE", "counts": true },
                    { "line": 4, "text": "select :a, ':b'", "warning": null, "counts": false },
                    { "line": 5, "text": "update t set a = :c where b = :a", "warning": null,
                      "counts": true },
                ],
            })
        );
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn gives_its_values_to_each_statement() {
        let mut client = Client::connected().await;
        let query = json!({
            "sessionId": "1", "queryId": "q", "sql": "rows :n; rows 1; rows :none",
            "parameters": { "n": "2", "none": null },
        });
        client.ok("query", query).await;
        for expected in [2, 1, 0] {
            let rows = client.ok("fetch", fetch(9)).await["rows"].take();
            assert_eq!(rows.as_array().unwrap().len(), expected);
        }
    }

    #[tokio::test]
    async fn gives_a_list_to_a_query() {
        let mut client = Client::connected().await;
        let query = |sql: &str, type_name: &str, values: Value| {
            let list = json!({ "product": "fake", "typeName": type_name, "values": values });
            json!({ "sessionId": "1", "queryId": "q", "sql": sql, "lists": { "n": list } })
        };
        // The fake gives as many rows as its first value says.
        client
            .ok("query", query("rows IN (:n)", "int", json!(["2", "5"])))
            .await;
        let rows = client.ok("fetch", fetch(9)).await["rows"].take();
        assert_eq!(rows.as_array().unwrap().len(), 2);
        let many: Vec<_> = (0..1001).map(|n| n.to_string()).collect();
        for (sql, type_name, values, why) in [
            ("rows = :n", "int", json!(["1"]), "only goes in IN (:n)"),
            ("rows 1", "int", json!(["1"]), "does not use"),
            ("rows IN (:n)", "int", json!([]), "has 0"),
            ("rows IN (:n)", "int", json!(many), "has 1001"),
            ("rows IN (:n)", "bytea", json!(["\\x00"]), "bytes"),
            (
                "rows IN (:n); rows 1",
                "int",
                json!(["1"]),
                "Only one statement",
            ),
        ] {
            let reply = client.call("query", query(sql, type_name, values)).await;
            let message = reply["error"]["message"].as_str().unwrap();
            assert!(message.contains(why), "{message}");
        }
    }

    impl Client {
        /// Runs a script with auto-commit off. Returns the last answer.
        async fn manual(&mut self, sql: &str) -> Value {
            let query =
                json!({ "sessionId": "1", "queryId": "q", "sql": sql, "manualCommit": true });
            self.ok("query", query).await;
            loop {
                let reply = self.call("fetch", fetch(9)).await;
                if reply.get("error").is_some() || reply["result"]["done"] == true {
                    return reply;
                }
            }
        }

        async fn state(&mut self) -> Value {
            let session = json!({ "sessionId": "1" });
            self.ok("transaction", session).await["state"].take()
        }

        async fn end(&mut self, commit: bool) -> Value {
            let end = json!({ "sessionId": "1", "commit": commit });
            self.call("endTransaction", end).await
        }
    }

    #[tokio::test]
    async fn a_transaction_goes_on_from_run_to_run() {
        let mut client = Client::connected().await;
        assert_eq!(client.state().await, "none");
        client.manual("rows 1; rows 1").await;
        assert_eq!(client.state().await, "open");
        // Without auto-commit off, a run has a connection of its own.
        client.query("rows 1").await;
        client.ok("fetch", fetch(9)).await;
        client.manual("rows 1").await;
        assert_eq!(client.fake.begun.load(Ordering::SeqCst), 1);
        // MySQL would commit what is open.
        let refused = client.manual("BEGIN").await;
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("already open"), "{message}");
        assert_eq!(client.end(true).await["result"]["state"], "none");
        assert_eq!(client.state().await, "none");
        assert!(client.end(true).await.get("error").is_some());
        // Left to the user, with their own words.
        client.manual("BEGIN; rows 1").await;
        assert_eq!(client.fake.begun.load(Ordering::SeqCst), 2);
        let ended = client.manual("rows 1; COMMIT").await;
        assert_eq!(ended["result"]["transactionEnded"], false);
        assert_eq!(client.state().await, "none");
    }

    #[tokio::test]
    async fn says_what_became_of_a_transaction() {
        let mut client = Client::connected().await;
        client.manual("rows 1").await;
        let ended = client.manual("ddl").await;
        assert_eq!(ended["result"]["transactionEnded"], true);
        assert_eq!(client.state().await, "none");
        for (sql, note) in [("deadlock", ROLLED_BACK), ("lose", LOST)] {
            client.manual("rows 1").await;
            let failed = client.manual(sql).await;
            let message = failed["error"]["message"].as_str().unwrap();
            assert!(message.ends_with(note), "{message}");
            assert_eq!(client.state().await, "none");
        }
        // Alone in its transaction, a failure leaves nothing to decide.
        client.manual("break").await;
        assert_eq!(client.state().await, "none");
        client.manual("rows 1").await;
        client.manual("break").await;
        assert_eq!(client.state().await, "failed");
        assert!(client.end(true).await.get("error").is_some());
        let refused = client.manual("COMMIT").await;
        assert_eq!(refused["error"]["message"], FAILED);
        assert_eq!(client.state().await, "failed");
        assert_eq!(client.end(false).await["result"]["state"], "none");
        assert_eq!(client.state().await, "none");
    }

    #[tokio::test]
    async fn cancelling_a_run_ends_its_transaction() {
        let mut client = Client::connected().await;
        client.manual("rows 1").await;
        let query =
            json!({ "sessionId": "1", "queryId": "q", "sql": "rows 9", "manualCommit": true });
        client.ok("query", query.clone()).await;
        client.ok("fetch", fetch(1)).await;
        assert_eq!(client.state().await, "busy");
        assert!(client.end(true).await.get("error").is_some());
        let mut second = query;
        second["queryId"] = json!("other");
        assert!(client.call("query", second).await.get("error").is_some());
        client.ok("cancel", json!({ "queryId": "q" })).await;
        assert_eq!(client.state().await, "none");
        client.manual("rows 1").await;
        assert_eq!(client.fake.begun.load(Ordering::SeqCst), 2);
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
    async fn finds_the_statement_of_a_line() {
        let mut client = Client::connected().await;
        let sql = "-- first\nrows 1;\n\n-- then\nrows\n2; rows 3";
        for (line, start, found) in [
            (1, 2, "rows 1"),
            (3, 2, "rows 1"),
            (5, 5, "rows\n2"),
            (6, 6, "rows 3"),
            (99, 6, "rows 3"),
        ] {
            let params = json!({ "sessionId": "1", "sql": sql, "line": line });
            let expected = json!({ "line": start, "sql": found });
            assert_eq!(client.ok("statementAt", params).await, expected);
        }
        let nothing = json!({ "sessionId": "1", "sql": "-- no", "line": 1 });
        assert_eq!(client.ok("statementAt", nothing).await, Value::Null);
    }

    #[tokio::test]
    async fn replaces_only_the_routine_that_was_read() {
        let mut client = Client::connected().await;
        let ask = |sql: &str, state: &str, statements: &[&str]| {
            json!({ "sessionId": "1", "path": ["f"], "kind": "function", "sql": sql,
                "state": state, "statements": statements })
        };
        let review = client.ok("reviewRoutine", ask("make f ", "f 0", &[])).await;
        assert_eq!(review, json!({ "type": "same" }));
        let review = client.ok("reviewRoutine", ask("new f", "f 0", &[])).await;
        let ready = json!({ "type": "ready", "statements": ["begin", "new f"],
            "notes": ["careful"] });
        assert_eq!(review, ready);
        for refused in [
            ask("new f", "f 0", &["new f"]),
            ask("new f", "f 9", &["begin", "new f"]),
            ask("other", "f 0", &["begin", "new f"]),
        ] {
            let reply = client.call("replaceRoutine", refused.clone()).await;
            assert!(reply.get("error").is_some(), "{refused}");
        }
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 0);
        let reviewed = ask("new f", "f 0", &["begin", "new f"]);
        let now = json!({ "sql": "make f", "state": "f 1" });
        assert_eq!(client.ok("replaceRoutine", reviewed).await, now);
        // Somebody changed it, which is now the case.
        let review = client.ok("reviewRoutine", ask("new f", "f 0", &[])).await;
        let changed = json!({ "type": "changed", "sql": "make f", "state": "f 1" });
        assert_eq!(review, changed);
    }

    #[tokio::test]
    async fn acts_only_as_declared_and_reviewed() {
        let mut client = Client::connected().await;
        let ask = |kind: &str, action: Value, reviewed: Value| {
            let mut params =
                json!({ "sessionId": "1", "path": ["t"], "kind": kind, "action": action });
            let all = params.as_object_mut().unwrap();
            all.extend(reviewed.as_object().unwrap().clone());
            params
        };
        let drop = json!({ "type": "drop" });
        let reviewed = json!({ "sql": "drop t", "state": "make t" });
        let plain = ask("table", drop.clone(), json!({}));
        let review = client.ok("reviewAction", plain).await;
        let expected = json!({ "sql": "drop t", "notes": ["gone"], "state": "make t" });
        assert_eq!(review, expected);

        for refused in [
            // What the product does not declare.
            ask("view", drop.clone(), reviewed.clone()),
            ask("table", json!({ "type": "empty" }), reviewed.clone()),
            // Not what was reviewed, or not what is there now.
            ask(
                "table",
                drop.clone(),
                json!({ "sql": "drop u", "state": "make t" }),
            ),
            ask(
                "table",
                drop.clone(),
                json!({ "sql": "drop t", "state": "other" }),
            ),
        ] {
            let reply = client.call("act", refused.clone()).await;
            assert!(reply.get("error").is_some(), "{refused}");
        }
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 0);
        client.ok("act", ask("table", drop, reviewed)).await;
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn explains_one_statement() {
        let mut client = Client::connected().await;
        let ask = |id: &str, sql: &str, measure| {
            json!({ "sessionId": "1", "queryId": id, "sql": sql, "measure": measure,
                "parameters": { "a": "1" } })
        };
        // The first way gave nothing.
        let plan = client.ok("explain", ask("a", "rows 2;", false)).await;
        assert_eq!(plan["steps"][0]["name"], "scan");
        assert_eq!(plan["text"], "2\tNULL\n1\tNULL");
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 4);
        // Measuring runs the statement: only once, even without a plan.
        let plan = client.ok("explain", ask("b", "rows 3", true)).await;
        assert_eq!(
            (&plan["steps"], &plan["measured"]),
            (&json!([]), &json!(true))
        );
        assert_eq!(client.fake.read.load(Ordering::SeqCst), 7);
        // Values are bound.
        let plan = client.ok("explain", ask("c", "rows :a", true)).await;
        assert_eq!(plan["text"], "1\tNULL");

        let error = client
            .call("explain", ask("d", "rows 1; rows 2", false))
            .await;
        let error = &error["error"];
        assert!(
            error["message"].as_str().unwrap().contains("there are 2"),
            "{error}"
        );
        let error = client
            .call("explain", ask("e", "\n\nfail\nhere", false))
            .await;
        assert_eq!(error["error"]["data"]["line"], 4);

        client.send("f", "explain", ask("f", "hang", true)).await;
        let root = json!({ "sessionId": "1", "path": [] });
        client.ok("introspect", root).await;
        client.send("z", "cancel", json!({ "queryId": "f" })).await;
        let mut replies = [client.receive().await, client.receive().await];
        replies.sort_by_key(|reply| reply["id"].to_string());
        assert_eq!(replies[0]["error"]["data"]["kind"], "cancelled");
        assert_eq!(replies[1]["result"], json!({ "cancelled": true }));
        assert_eq!(client.fake.cancelled.load(Ordering::SeqCst), 1);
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
