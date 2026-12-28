//! Cloudflare D1: the databases of an account, over its HTTP API.
//! https://developers.cloudflare.com/api/resources/d1/

use std::{
    collections::HashSet,
    net::{Shutdown, TcpStream as Socket},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
    vec,
};

use http_body_util::{BodyExt, Limited};
use hyper::{Method, StatusCode, header::RETRY_AFTER};
use rowdeo_core::{
    Applied, Batch, Canceller, Cell, Change, Column, ConnectConfig, Error, Execution, Import,
    ImportPlan, ImportTable, Left, READ_ONLY_REFUSAL, Result, Target, Tls, Values, async_trait,
};
use rusqlite::types::Value;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value as Json, json};
use tokio::time::timeout;

use crate::{
    Connection,
    edit::{as_shown, finding, in_column, parameter, row_changed, statement, the_same, this_row},
    introspect::{self, Table},
    quote, script,
    server::{Sender, Server, connection_error},
    value::{self, Affinity, literal, typed},
};

/// The only place where a token goes.
pub fn cloudflare(token: rowdeo_core::Secret) -> ConnectConfig {
    ConnectConfig {
        host: "api.cloudflare.com".into(),
        port: 443,
        user: String::new(),
        file: None,
        password: token,
        database: None,
        tls: Tls::Verify,
        read_only: true,
        cluster: Default::default(),
    }
}

pub const API: &str = "/client/v4";

/// D1 stops a request after 30 seconds.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// A result has 50 MB at most, and the numbers of a binary value take more room in JSON.
const MAX_ANSWER_BYTES: usize = 200 << 20;
/// Cloudflare may close a connection that says nothing: a write sent on it would be lost in doubt.
const MAX_IDLE: Duration = Duration::from_secs(20);
/// Of the databases in one request.
const LIST: usize = 1000;
/// Of a table that is read whole.
const PAGE: usize = 5000;
/// Where they are too large for one answer: a row has 2 MB at most.
const SMALL_PAGE: usize = 20;
/// Of an import, in one request.
const ROWS: usize = 200;
/// Of what the changes of the table tab are about, in one request.
const FOUND: usize = 100;

pub struct Account {
    server: Server,
    /// Path of the databases.
    root: String,
    read_only: bool,
    chosen: Option<String>,
    databases: Mutex<Vec<Database>>,
    /// Those where the token was seen not to write.
    checked: Mutex<HashSet<String>>,
}

#[derive(Clone, Deserialize)]
struct Database {
    name: String,
    uuid: String,
}

#[derive(Deserialize)]
struct Named {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: Option<T>,
    #[serde(default)]
    errors: Option<Vec<Refusal>>,
    result_info: Option<Info>,
}

#[derive(Deserialize)]
struct Refusal {
    code: i64,
    message: String,
}

#[derive(Deserialize)]
struct Info {
    total_count: Option<usize>,
}

/// What a statement gives.
#[derive(Deserialize)]
struct Outcome {
    results: Rows,
    meta: Meta,
}

#[derive(Deserialize)]
struct Rows {
    columns: Vec<String>,
    rows: Vec<Vec<Json>>,
}

#[derive(Deserialize)]
struct Meta {
    changes: Option<u64>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Goes in a path: nothing that could lead elsewhere.
fn is_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

impl Account {
    /// `id` is empty when the token should tell. `root` replaces the account in the tests.
    pub async fn open(
        config: ConnectConfig,
        id: &str,
        api: &str,
        root: Option<&str>,
        read_only: bool,
        chosen: Option<String>,
    ) -> Result<Self> {
        if config.password.expose().trim().is_empty() {
            return Err(Error::Unsupported("Cloudflare D1 needs a token".into()));
        }
        let server = Server::new(config)?;
        let mut line = Line::default();
        let root = match root {
            Some(root) => root.to_owned(),
            None => {
                let id = match id.trim() {
                    "" => the_account(&server, &mut line, api).await?,
                    id if id.len() == 32 && is_id(id) => id.to_owned(),
                    _ => {
                        return Err(Error::Unsupported(
                            "an account ID has 32 letters and digits: copy it from the dashboard of Cloudflare".into(),
                        ));
                    }
                };
                format!("{api}/accounts/{id}/d1/database")
            }
        };
        let account = Self {
            server,
            root,
            read_only,
            chosen,
            databases: Mutex::default(),
            checked: Mutex::default(),
        };
        account.refresh(&mut line).await?;
        Ok(account)
    }

    /// Asks for the databases again: some may be new, or gone.
    async fn refresh(&self, line: &mut Line) -> Result<()> {
        let mut found: Vec<Database> = vec![];
        for page in 1.. {
            let path = format!("{}?page={page}&per_page={LIST}", self.root);
            let answer = line.get::<Vec<Database>>(&self.server, &path).await?;
            let some = answer.result.unwrap_or_default();
            let total = answer.result_info.and_then(|info| info.total_count);
            let is_last = some.is_empty();
            found.extend(some);
            if is_last || found.len() >= total.unwrap_or(0) {
                break;
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        *lock(&self.databases) = found;
        Ok(())
    }

    pub async fn databases(&self) -> Result<Vec<String>> {
        self.refresh(&mut Line::default()).await?;
        Ok(self.names())
    }

    pub fn names(&self) -> Vec<String> {
        let databases = lock(&self.databases);
        databases.iter().map(|one| one.name.clone()).collect()
    }

    /// Where queries run.
    pub fn default(&self) -> Option<String> {
        self.chosen
            .clone()
            .or_else(|| match &**lock(&self.databases) {
                [only] => Some(only.name.clone()),
                _ => None,
            })
    }

    pub async fn connect(self: &Arc<Self>, database: Option<&str>) -> Result<D1Connection> {
        let Some(name) = database.map(str::to_owned).or_else(|| self.default()) else {
            return Err(Error::Unsupported(match self.names().len() {
                0 => "This account has no D1 database.".into(),
                count => format!(
                    "This account has {count} databases, and a D1 query runs in one of them: choose it first."
                ),
            }));
        };
        let known = || {
            let databases = lock(&self.databases);
            databases.iter().find(|one| one.name == name).cloned()
        };
        let mut line = Line::default();
        let mut found = known();
        if found.is_none() {
            self.refresh(&mut line).await?;
            found = known();
        }
        let found = found.filter(|one| is_id(&one.uuid)).ok_or_else(|| {
            Error::Unsupported(format!(
                "There is no database \"{name}\" in this account any more."
            ))
        })?;
        let mut connection = D1Connection {
            path: format!("{}/{}/raw", self.root, found.uuid),
            account: self.clone(),
            line,
            columns: vec![],
            pages: None,
            rows: vec![].into_iter(),
            affected: None,
        };
        if self.read_only && !lock(&self.checked).contains(&found.uuid) {
            connection.cannot_write().await?;
            lock(&self.checked).insert(found.uuid);
        }
        Ok(connection)
    }
}

/// The account of a token, when it has only one.
async fn the_account(server: &Server, line: &mut Line, api: &str) -> Result<String> {
    let ask = "Fill in the account ID: the dashboard of Cloudflare shows it.";
    let path = format!("{api}/accounts?per_page=50");
    let answer = line.get::<Vec<Named>>(server, &path).await;
    let accounts = answer.map_err(|error| match error {
        Error::Server { .. } => error.and(ask),
        other => other,
    })?;
    match &*accounts.result.unwrap_or_default() {
        [] => Err(Error::Unsupported(format!(
            "This token does not say which account it is for. {ask}"
        ))),
        [only] if is_id(&only.id) => Ok(only.id.clone()),
        several => {
            let list = several
                .iter()
                .map(|one| format!("{}  {}", one.id, one.name));
            let list: Vec<_> = list.collect();
            Err(Error::Unsupported(format!(
                "This token reaches several accounts, and a connection is for one. Copy its ID into the form:\n{}",
                list.join("\n")
            )))
        }
    }
}

/// An HTTP connection, opened again when it was closed or silent for long.
#[derive(Default)]
struct Line {
    sender: Option<(Sender, Instant)>,
    stop: Arc<Stop>,
}

#[derive(Default)]
struct Stop {
    is_asked: AtomicBool,
    socket: Mutex<Option<Arc<Socket>>>,
}

/// D1 has no way to stop a request: this only stops waiting for it.
#[async_trait]
impl Canceller for Stop {
    async fn cancel(&self) -> Result<()> {
        self.is_asked.store(true, Ordering::SeqCst);
        if let Some(socket) = lock(&self.socket).as_ref() {
            // An error means that it is closed already.
            socket.shutdown(Shutdown::Both).ok();
        }
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if let Some(socket) = lock(&self.stop.socket).as_ref() {
            socket.shutdown(Shutdown::Both).ok();
        }
    }
}

impl Line {
    async fn ready(&mut self, server: &Server) -> Result<&mut Sender> {
        let is_open = match &mut self.sender {
            Some((sender, used)) => used.elapsed() < MAX_IDLE && sender.ready().await.is_ok(),
            None => false,
        };
        if !is_open {
            let (sender, socket) = timeout(crate::CONNECT_TIMEOUT, server.dial())
                .await
                .map_err(|_| crate::no_answer())??;
            *lock(&self.stop.socket) = Some(socket);
            self.sender = Some((sender, Instant::now()));
        }
        if self.stop.is_asked.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let (sender, _) = self.sender.as_mut().ok_or(Error::Cancelled)?;
        Ok(sender)
    }

    async fn get<T: DeserializeOwned>(
        &mut self,
        server: &Server,
        path: &str,
    ) -> Result<Envelope<T>> {
        self.send(server, Method::GET, path, String::new()).await
    }

    async fn send<T: DeserializeOwned>(
        &mut self,
        server: &Server,
        method: Method,
        path: &str,
        body: String,
    ) -> Result<Envelope<T>> {
        let request = server.request(method, path, body)?;
        let sender = self.ready(server).await?;
        let response = timeout(ANSWER_TIMEOUT, sender.send_request(request)).await;
        let response = response.map_err(|_| crate::no_answer())?;
        let (head, body) = response.map_err(connection_error)?.into_parts();
        if head.status.is_redirection() {
            // Going there would send the token to another address.
            return Err(Error::Connection(
                "the API sends its clients to another address, which Rowdeo does not follow".into(),
            ));
        }
        let body = Limited::new(body, MAX_ANSWER_BYTES).collect().await;
        let body = body
            .map_err(|error| Error::Connection(format!("the answer could not be read: {error}")))?
            .to_bytes();
        if let Some((_, used)) = &mut self.sender {
            *used = Instant::now();
        }
        if head.status == StatusCode::TOO_MANY_REQUESTS {
            let wait = head.headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok());
            let wait = wait.and_then(|seconds| seconds.parse::<u32>().ok());
            return Err(refused(
                429,
                format!(
                    "Cloudflare refuses more requests for now. It accepts 1,200 every five minutes from a user, for its whole API. Try again {}.",
                    wait.map_or("later".into(), |wait| format!("in {wait} seconds"))
                ),
            ));
        }
        // The error of a JSON reader may quote what it read, and that is data.
        let answer = serde_json::from_slice::<Envelope<Json>>(&body);
        let unexpected = || {
            Error::Connection(format!(
                "the server did not answer like the API of Cloudflare ({})",
                head.status
            ))
        };
        if !head.status.is_success() {
            let errors = answer.map_err(|_| unexpected())?.errors;
            let first = errors.unwrap_or_default().into_iter().next();
            let Refusal { code, message } = first.ok_or_else(unexpected)?;
            return Err(refused(code, message));
        }
        serde_json::from_slice(&body).map_err(|_| unexpected())
    }
}

fn refused(code: i64, message: String) -> Error {
    Error::Server {
        code: Some(code.to_string()),
        message,
        line: None,
    }
}

/// The token has not this right: https://developers.cloudflare.com/d1/observability/debug-d1/
/// A write gets the code of any SQL error, so only its words tell.
fn is_forbidden(error: &Error) -> bool {
    let Error::Server { code, message, .. } = error else {
        return false;
    };
    match code.as_deref() {
        Some("7403" | "10000") => true,
        Some("7500") => message.starts_with("You do not have permission"),
        _ => false,
    }
}

/// A table that is read whole, one page after the other.
pub struct Pages {
    pub table: String,
    /// The name that the number of a row answers to.
    pub rowid: &'static str,
    pub filter: String,
    after: Option<i64>,
    size: usize,
    is_last: bool,
}

impl Pages {
    pub fn new(table: String, rowid: &'static str, filter: String) -> Self {
        Self {
            table,
            rowid,
            filter,
            after: None,
            size: PAGE,
            is_last: false,
        }
    }

    fn sql(&self) -> String {
        let Self { table, rowid, .. } = self;
        let mut conditions = vec![];
        if !self.filter.trim().is_empty() {
            // The line break ends a comment.
            conditions.push(format!("({}\n)", self.filter));
        }
        conditions.extend(self.after.map(|after| format!("{rowid} > {after}")));
        let conditions = match conditions.is_empty() {
            true => String::new(),
            false => format!(" WHERE {}", conditions.join(" AND ")),
        };
        format!(
            "SELECT *, {rowid} FROM {table}{conditions} ORDER BY {rowid} LIMIT {}",
            self.size
        )
    }
}

pub struct D1Connection {
    account: Arc<Account>,
    path: String,
    line: Line,
    /// Those of the statement that comes, when Rowdeo wrote it: its values are then all exact.
    columns: Vec<Column>,
    pages: Option<Pages>,
    // ponytail: D1 gives the whole result at once, up to 50 MB. It stays here until it is read.
    rows: vec::IntoIter<Vec<Json>>,
    affected: Option<u64>,
}

/// JSON has one type of number, and JavaScript rounds the largest ones: numbers travel as text,
/// after a letter for their type.
fn exact(sql: &str, width: usize) -> String {
    let columns: Vec<_> = (0..width).map(|index| format!("c{index}")).collect();
    let tagged = columns.iter().map(|c| {
        format!(
            "CASE typeof({c}) WHEN 'integer' THEN 'i' || {c} WHEN 'real' THEN 'r' || quote({c}) WHEN 'text' THEN 't' || {c} ELSE {c} END"
        )
    });
    let tagged: Vec<_> = tagged.collect();
    format!(
        "WITH rowdeo_rows ({}) AS ({sql}\n) SELECT {} FROM rowdeo_rows",
        columns.join(", "),
        tagged.join(", ")
    )
}

fn blob(numbers: &[Json]) -> Option<Value> {
    let bytes = numbers.iter().map(|n| u8::try_from(n.as_u64()?).ok());
    Some(Value::Blob(bytes.collect::<Option<_>>()?))
}

/// A value that `exact` wrote.
fn tagged(json: Json) -> Result<Value> {
    let value = match &json {
        Json::Null => Some(Value::Null),
        Json::Array(numbers) => blob(numbers),
        Json::String(text) => match text.split_at_checked(1) {
            Some(("i", number)) => number.parse().ok().map(Value::Integer),
            Some(("r", number)) => number.parse().ok().map(Value::Real),
            Some(("t", text)) => Some(Value::Text(text.into())),
            _ => None,
        },
        _ => None,
    };
    value.ok_or_else(unreadable)
}

fn unreadable() -> Error {
    Error::Connection("the API of Cloudflare gave a value that Rowdeo cannot read".into())
}

/// From here on, JavaScript gives the same number to several integers.
const ROUNDED: u64 = 1 << 53;

/// A value of a statement that Rowdeo did not write.
fn plain(json: Json) -> Result<Cell> {
    Ok(match json {
        Json::Null => None,
        Json::String(text) => Some(text),
        Json::Bool(value) => Some(u8::from(value).to_string()),
        Json::Array(numbers) => value::text(&blob(&numbers).ok_or_else(unreadable)?),
        Json::Number(number) => {
            let size = number.as_i64().map(i64::unsigned_abs);
            match (size.or(number.as_u64()), number.as_f64()) {
                (Some(size), _) if size >= ROUNDED => Some(format!("≈{number}")),
                (Some(_), _) => Some(number.to_string()),
                // Beyond the integers of 64 bits, once rounded: JavaScript wrote it like one.
                (None, Some(real)) if real == i64::MIN as f64 => Some(format!("≈{}", i64::MIN)),
                (None, Some(real)) => value::text(&Value::Real(real)),
                (None, None) => return Err(unreadable()),
            }
        }
        Json::Object(_) => return Err(unreadable()),
    })
}

/// What stands for a value: the API only takes texts. The `+` leaves it without an affinity, as if
/// it had been given with its type.
fn place(n: usize, value: &Value) -> String {
    match value {
        Value::Null => format!("nullif(?{n}, ?{n})"),
        Value::Integer(_) => format!("+CAST(?{n} AS INTEGER)"),
        Value::Real(_) => format!("+CAST(?{n} AS REAL)"),
        Value::Text(_) => format!("?{n}"),
        Value::Blob(_) => format!("unhex(?{n})"),
    }
}

fn argument(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Text(text) => text.clone(),
        Value::Blob(bytes) => rowdeo_core::import::hexadecimal(bytes),
        number => literal(number),
    }
}

/// A statement, and its values where `place` stands.
type Step = (String, Vec<Value>);

/// The marks of what `failure` reads.
const CHANGED: &str = "changed";
const STORED: &str = "stored";

/// SQL that fails, and that takes the whole request back: D1 has nothing else to stop with.
fn fail(why: &str, index: usize, column: usize) -> String {
    format!("json_extract('{{}}', 'rowdeo:{why}:{index}:{column}')")
}

/// What `fail` said.
fn failure(error: &Error) -> Option<(&'static str, usize, usize)> {
    let Error::Server { message, .. } = error else {
        return None;
    };
    let (_, mark) = message.split_once("'rowdeo:")?;
    let mut parts = mark.split_once('\'')?.0.split(':');
    let why = parts.next()?;
    let why = [CHANGED, STORED].into_iter().find(|known| *known == why)?;
    Some((
        why,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}

fn check(condition: &str, index: usize) -> String {
    let failed = fail(CHANGED, index, 0);
    format!("SELECT CASE WHEN {condition} THEN 1 ELSE {failed} END")
}

/// The first values of a statement, compared with what the row has once it is written.
fn stored(table: &Table, values: &Values, written: &[Value], index: usize) -> String {
    let checks = values.iter().zip(written).enumerate();
    let checks = checks.map(|(at, ((name, _), value))| {
        let (column, place) = (table.column(name), place(at + 1, value));
        let failed = fail(STORED, index, at);
        format!("WHEN NOT (+{column} IS {place} COLLATE BINARY) THEN {failed}")
    });
    let checks: Vec<_> = checks.collect();
    match checks.is_empty() {
        true => " RETURNING 1".into(),
        false => format!(" RETURNING CASE {} ELSE 1 END", checks.join(" ")),
    }
}

fn not_stored() -> Error {
    Error::Unsupported("the database would store something else than this value".into())
}

const IN_DOUBT: &str = "D1 may have done it all the same: refresh to see.";

impl D1Connection {
    async fn post(&mut self, body: Json) -> Result<Vec<Outcome>> {
        let Self {
            account,
            path,
            line,
            ..
        } = self;
        let sent = line.send(&account.server, Method::POST, path, body.to_string());
        let answer: Envelope<Vec<Outcome>> = sent.await.map_err(|error| match error {
            Error::Connection(_) if !account.read_only => error.and(IN_DOUBT),
            Error::Server {
                code,
                message,
                line,
            } if account.read_only => {
                let error = Error::Server {
                    code,
                    message,
                    line,
                };
                match is_forbidden(&error) {
                    true => read_only(error),
                    false => error,
                }
            }
            other => other,
        })?;
        answer.result.ok_or_else(unreadable)
    }

    async fn one(&mut self, sql: &str, params: &[Value]) -> Result<Outcome> {
        let params: Vec<_> = params.iter().map(argument).collect();
        let mut outcomes = self.post(json!({ "sql": sql, "params": params })).await?;
        outcomes.pop().ok_or_else(unreadable)
    }

    /// All of them, or none.
    async fn batch(&mut self, steps: &[Step]) -> Result<Vec<Outcome>> {
        let steps = steps.iter().map(|(sql, params)| {
            let params: Vec<_> = params.iter().map(argument).collect();
            json!({ "sql": sql, "params": params })
        });
        let steps: Vec<_> = steps.collect();
        self.post(json!({ "batch": steps })).await
    }

    /// Only the server can say whether the token may write, and it lets any token ask for a change
    /// that changes nothing. So this one is real, and the error that follows undoes it.
    async fn cannot_write(&mut self) -> Result<()> {
        let missing = "rowdeo: no such table";
        let steps = [
            r#"CREATE TABLE "rowdeo: can this token write" (a)"#.to_owned(),
            format!("SELECT * FROM {}", quote(missing)),
        ];
        match self.batch(&steps.map(|sql| (sql, vec![]))).await {
            Err(Error::Server { message, .. }) if message.starts_with(READ_ONLY_REFUSAL) => Ok(()),
            // Only the second statement can fail with this name: the first one went through.
            Err(error) if !error.to_string().contains(missing) => Err(error),
            _ => Err(Error::Unsupported(
                "Cloudflare lets this token write, so nothing can make it read-only. Reading only needs a connection whose token just has \"D1 Read\". This token only works on a read-write connection.".into(),
            )),
        }
    }

    async fn run(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Column>> {
        self.rows = vec![].into_iter();
        self.affected = None;
        if let Some(pages) = &mut self.pages {
            (pages.after, pages.is_last) = (None, false);
            self.next_page().await?;
            return Ok(self.columns.clone());
        }
        if !self.columns.is_empty() {
            let sql = exact(sql, self.columns.len());
            self.rows = self.one(&sql, params).await?.results.rows.into_iter();
            return Ok(self.columns.clone());
        }
        let Outcome { results, meta } = self.one(sql, params).await?;
        if results.columns.is_empty() {
            self.affected = meta.changes;
        }
        self.rows = results.rows.into_iter();
        // The API does not say the types.
        let columns = results.columns.into_iter().map(|name| Column {
            name,
            type_name: "any".into(),
        });
        Ok(columns.collect())
    }

    async fn next_page(&mut self) -> Result<()> {
        let width = self.columns.len() + 1;
        loop {
            let Some(pages) = &self.pages else {
                return Ok(());
            };
            let sql = exact(&pages.sql(), width);
            let answer = self.one(&sql, &[]).await;
            let Some(pages) = &mut self.pages else {
                return Ok(());
            };
            let mut rows = match answer {
                // It may be too large: D1 says it with words only.
                Err(Error::Server { code, .. })
                    if pages.size > SMALL_PAGE && code.as_deref() != Some("429") =>
                {
                    pages.size = SMALL_PAGE;
                    continue;
                }
                answer => answer?.results.rows,
            };
            pages.is_last = rows.len() < pages.size;
            for row in &mut rows {
                if let Some(Value::Integer(number)) = row.pop().map(tagged).transpose()? {
                    pages.after = Some(number);
                }
            }
            self.rows = rows.into_iter();
            return Ok(());
        }
    }

    /// The rows that the changes are about, with the type of each value.
    async fn find(
        &mut self,
        table: &Table,
        changes: &[Change],
    ) -> Result<Vec<Option<Vec<(String, Value)>>>> {
        let mut all = Vec::with_capacity(changes.len());
        for changes in changes.chunks(FOUND) {
            let rows: Vec<_> = changes.iter().filter_map(row_of).collect();
            let steps = rows.iter().map(|row| {
                let (sql, params) = finding(table, row, place)?;
                Ok((exact(&sql, row.len()), params))
            });
            let steps = steps.collect::<Result<Vec<_>>>()?;
            let mut outcomes = match steps.is_empty() {
                true => vec![],
                false => self.batch(&steps).await?,
            }
            .into_iter();
            for change in changes {
                all.push(match row_of(change) {
                    None => Some(vec![]),
                    Some(row) => {
                        let rows = outcomes.next().ok_or_else(unreadable)?.results.rows;
                        let rows = rows
                            .into_iter()
                            .map(|row| row.into_iter().map(tagged).collect());
                        the_same(rows.collect::<Result<_>>()?, row)
                    }
                });
            }
        }
        Ok(all)
    }

    pub async fn preview(&mut self, table: &Table, changes: &[Change]) -> Result<String> {
        let found = self.find(table, changes).await?;
        let mut script = "-- D1 runs them all, or none.\n".to_owned();
        for (index, (change, found)) in changes.iter().zip(found).enumerate() {
            let found = found.unwrap_or_else(|| {
                // Changed meanwhile: `apply` will say so.
                row_of(change).map_or(vec![], |row| as_shown(table, row))
            });
            let sql = statement(table, change, &found, |value| literal(&value));
            script.push_str(&sql.map_err(|error| error.of_change(index, changes))?);
            script.push_str(";\n");
        }
        Ok(script)
    }

    /// All the changes, or none: they go in one request, which also checks that nothing else
    /// changed the rows since they were read.
    pub async fn apply(&mut self, table: &Table, changes: &[Change]) -> Result<Applied> {
        let found = self.find(table, changes).await?;
        let mut steps = vec![];
        for (index, (change, found)) in changes.iter().zip(found).enumerate() {
            let found = found.ok_or_else(|| row_changed().of_change(index, changes))?;
            let added = change_steps(table, change, &found, index);
            steps.extend(added.map_err(|error| error.of_change(index, changes))?);
        }
        let written = self.batch(&steps).await;
        written.map_err(|error| match failure(&error) {
            Some((CHANGED, index, _)) => row_changed().of_change(index, changes),
            Some((_, index, column)) => {
                let name = match changes.get(index) {
                    Some(Change::Insert { values } | Change::Update { values, .. }) => {
                        values.get(column).map(|(name, _)| &**name)
                    }
                    _ => None,
                };
                in_column(not_stored(), name.unwrap_or_default()).of_change(index, changes)
            }
            None => error,
        })?;
        Ok(Applied {
            count: changes.len(),
            error: None,
        })
    }
}

fn read_only(error: Error) -> Error {
    match error {
        Error::Server {
            code,
            message,
            line,
        } => Error::Server {
            code,
            message: format!("{READ_ONLY_REFUSAL}\n{message}"),
            line,
        },
        other => other,
    }
}

fn row_of(change: &Change) -> Option<&Values> {
    match change {
        Change::Insert { .. } => None,
        Change::Update { row, .. } | Change::Delete { row } => Some(row),
    }
}

/// The row is still what was read, then the change, then it changed one row.
fn change_steps(
    table: &Table,
    change: &Change,
    found: &Vec<(String, Value)>,
    index: usize,
) -> Result<Vec<Step>> {
    let mut steps = vec![];
    if row_of(change).is_some() {
        let mut params = vec![];
        let mut same = this_row(table, found, |v| parameter(&mut params, v, place))?;
        for (name, value) in found {
            if table.key.contains(name) {
                continue;
            }
            let column = table.column(name);
            let value = parameter(&mut params, value.clone(), place);
            same.push_str(&format!(" AND +{column} IS {value} COLLATE BINARY"));
        }
        let condition = format!("(SELECT count(*) FROM {} WHERE {same}) = 1", table.name);
        steps.push((check(&condition, index), params));
    }
    let mut params = vec![];
    let mut sql = statement(table, change, found, |v| parameter(&mut params, v, place))?;
    let values: &Values = match change {
        Change::Insert { values } | Change::Update { values, .. } => values,
        Change::Delete { .. } => &vec![],
    };
    // They come first in the statement, in this order.
    sql.push_str(&stored(table, values, &params[..values.len()], index));
    steps.push((sql, params));
    steps.push((check("changes() = 1", index), vec![]));
    Ok(steps)
}

#[async_trait]
impl Execution for D1Connection {
    fn canceller(&self) -> Arc<dyn Canceller> {
        self.line.stop.clone()
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.run(statement, &[]).await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let (sql, values) = value::bound(statement, values, place)?;
        self.run(&sql, &values).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        while !batch.is_full(max_rows) {
            let Some(row) = self.rows.next() else {
                if self.pages.as_ref().is_some_and(|pages| !pages.is_last) {
                    self.next_page().await?;
                    continue;
                }
                batch.affected = self.affected.take();
                batch.done = true;
                break;
            };
            let is_exact = !self.columns.is_empty();
            let cells = row.into_iter().map(|cell| match is_exact {
                true => tagged(cell).map(|value| value::text(&value)),
                false => plain(cell),
            });
            batch.push(cells.collect::<Result<_>>()?);
        }
        Ok(batch)
    }
}

#[async_trait]
impl Connection for D1Connection {
    /// Cloudflare keeps these for itself.
    fn describes(&self, name: &str) -> String {
        format!(r"{name} NOT LIKE '\_cf\_%' ESCAPE '\'")
    }

    /// Only for the catalog: its numbers are small, and its parameters are names.
    async fn query(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Vec<Value>>> {
        let rows = self.one(sql, &params).await?.results.rows.into_iter();
        let value = |json| {
            Ok(match json {
                Json::Null => Value::Null,
                Json::String(text) => Value::Text(text),
                Json::Number(number) => match number.as_i64() {
                    Some(number) => Value::Integer(number),
                    None => Value::Real(number.as_f64().ok_or_else(unreadable)?),
                },
                _ => return Err(unreadable()),
            })
        };
        rows.map(|row| row.into_iter().map(value).collect())
            .collect()
    }

    fn is_billed(&self) -> bool {
        true
    }

    fn expect(&mut self, columns: Vec<Column>, pages: Option<Pages>) {
        (self.columns, self.pages) = (columns, pages);
    }
}

/// Writes the rows of a file or of another table, some at each request: those of a request are all
/// written, or none.
pub struct D1Import {
    connection: D1Connection,
    create: Option<String>,
    name: String,
    columns: Vec<(String, Affinity)>,
    table: Option<Table>,
    /// This import made the table, which must go if it fails. Never a guess: it may be the user's.
    is_made: bool,
    written: usize,
    is_exact: bool,
}

impl D1Import {
    pub async fn new(
        mut connection: D1Connection,
        table: &ImportTable,
        name: &str,
    ) -> Result<(Self, ImportPlan)> {
        let (create, target) = if table.create {
            let definitions = table.definitions(quote)?;
            let target = Target {
                name: quote(name),
                ..Target::default()
            };
            let create = format!("CREATE TABLE {} {definitions}", target.name);
            (Some(create), target)
        } else {
            let known = introspect::table(&mut connection, name).await?;
            (None, script::target(known))
        };
        let columns = table.columns.iter();
        let import = Self {
            connection,
            create: create.clone(),
            name: name.to_owned(),
            columns: columns.map(|c| (c.name.clone(), Affinity::None)).collect(),
            table: None,
            is_made: false,
            written: 0,
            is_exact: true,
        };
        let plan = ImportPlan {
            all_or_nothing: create.is_some(),
            create,
            target,
            columns: table.columns.clone(),
        };
        Ok((import, plan))
    }
}

#[async_trait]
impl Import for D1Import {
    async fn begin(&mut self) -> Result<()> {
        if let Some(create) = &self.create {
            let made = self.connection.one(create, &[]).await;
            self.is_made = made.is_ok();
            // Without an answer, an empty table may stay.
            self.is_exact = matches!(made, Ok(_) | Err(Error::Server { .. }));
            made?;
        }
        let table = introspect::table(&mut self.connection, &self.name).await?;
        for (name, affinity) in &mut self.columns {
            *affinity = table.affinity(name);
        }
        self.table = Some(table);
        Ok(())
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let table = self.table.as_ref().ok_or_else(row_changed)?;
        for (part, rows) in rows.chunks(ROWS).enumerate() {
            let first = first + part * ROWS;
            let mut steps = vec![];
            for (index, cells) in rows.iter().enumerate() {
                let named = self.columns.iter().zip(cells);
                let values: Values = named
                    .map(|((name, _), v)| (name.clone(), v.clone()))
                    .collect();
                let mut params = vec![];
                for ((name, affinity), cell) in self.columns.iter().zip(cells) {
                    let value = typed(cell, *affinity, None);
                    let at = |error| in_column(error, name).of_rows(first + index, 1);
                    params.push(value.map_err(at)?);
                }
                let names: Vec<_> = self.columns.iter().map(|(name, _)| quote(name)).collect();
                let places = params.iter().enumerate().map(|(at, v)| place(at + 1, v));
                let places: Vec<_> = places.collect();
                let sql = format!(
                    "INSERT INTO {} ({}) VALUES ({}){}",
                    table.name,
                    names.join(", "),
                    places.join(", "),
                    stored(table, &values, &params, index)
                );
                steps.push((sql, params));
                steps.push((check("changes() = 1", index), vec![]));
            }
            if let Err(error) = self.connection.batch(&steps).await {
                self.is_exact &= matches!(error, Error::Server { .. });
                return Err(match failure(&error) {
                    Some((CHANGED, index, _)) => {
                        let error = Error::Unsupported("the table did not take this row".into());
                        error.of_rows(first + index, 1)
                    }
                    Some((_, index, column)) => {
                        let name = self.columns.get(column).map(|(name, _)| &**name);
                        in_column(not_stored(), name.unwrap_or_default()).of_rows(first + index, 1)
                    }
                    None => error.of_rows(first, rows.len()),
                });
            }
            self.written += rows.len();
        }
        Ok(())
    }

    async fn commit(&mut self) -> Result<()> {
        self.is_made = false;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        if self.is_made {
            // The connection may be what failed, or what the user stopped.
            self.connection.line = Line::default();
            let sql = format!("DROP TABLE IF EXISTS {}", quote(&self.name));
            self.connection.one(&sql, &[]).await?;
            (self.is_made, self.written, self.is_exact) = (false, 0, true);
        }
        Ok(())
    }

    fn left(&self) -> Option<Left> {
        Some(Left {
            rows: self.written,
            is_exact: self.is_exact,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_which_numbers_are_rounded() {
        let row = r#"[1, 9007199254740991, 9007199254740992, 9223372036854776000, -9007199254740992,
            0.1, 1e100, null, "≈", [0, 255]]"#;
        let row: Vec<Json> = serde_json::from_str(row).unwrap();
        let cells = row.into_iter().map(|cell| plain(cell).unwrap());
        let cells: Vec<_> = cells.map(|cell| cell.unwrap_or("NULL".into())).collect();
        let expected = [
            "1",
            "9007199254740991",
            "≈9007199254740992",
            "≈9223372036854776000",
            "≈-9007199254740992",
            "0.1",
            "1e100",
            "NULL",
            "≈",
            "X'00FF'",
        ];
        assert_eq!(cells, expected);
    }

    #[test]
    fn reads_what_a_failed_check_says() {
        let error = |message: &str| refused(7500, message.into());
        let said = "bad JSON path: 'rowdeo:stored:12:3': SQLITE_ERROR";
        assert_eq!(failure(&error(said)), Some((STORED, 12, 3)));
        for other in [
            "bad JSON path: 'rowdeo:else:1:1'",
            "UNIQUE constraint failed",
            "'rowdeo:",
        ] {
            assert_eq!(failure(&error(other)), None);
        }
    }

    #[test]
    fn only_ids_go_in_a_path() {
        assert!(is_id("00000000-0000-0000-0000-00000000000f"));
        for text in ["", "..", "a/b", "a?b", "é"] {
            assert!(!is_id(text), "{text}");
        }
    }
}
