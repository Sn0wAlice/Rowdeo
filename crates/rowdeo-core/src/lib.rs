//! Shared types, errors and the `Driver` trait. No database-specific code here.

pub mod access;
pub mod action;
pub mod activity;
pub mod address;
pub mod backup;
pub mod cluster;
pub mod compose;
pub mod ddl;
pub mod design;
pub mod diagram;
mod edit;
pub mod explore;
pub mod filter;
pub mod import;
pub mod indexes;
pub mod keep;
pub mod layout;
pub mod lex;
pub mod list;
pub mod migrations;
mod place;
pub mod plan;
mod product;
pub mod relations;
pub mod routine;
pub mod script;
pub mod search;
mod split;
pub mod structure;
mod table;
mod tls;
pub mod tool;

use std::{fmt, sync::Arc};

pub use action::{Action, Actions, Planned};
pub use async_trait::async_trait;
pub use design::{Changes, Design, Editor, Field, Part, PartKind, Work};
pub use edit::{Applied, Change, Editing, Effect, Values, value_of};
pub use explore::{Exploration, ExploreQuery};
pub use filter::Filters;
pub use import::{Container, Import, ImportPlan, ImportTable, Left, Shape};
pub use lex::Dialect;
pub use place::Place;
pub use plan::{Plan, Way};
pub use product::{Address, Capabilities, Databases, Product};
pub use relations::Relation;
pub use routine::{Replacement, Routine, Routines};
pub use script::{Kind, Target};
pub use search::Search;
use serde::{Deserialize, Serialize};
pub use split::split_statements;
pub use table::{ALL_ROWS, Sort, TableQuery, counting, size_text};
pub use tls::{tls_config, trusted_roots};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Messages reach the UI: drivers must never put a secret in them.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The server could not be reached, or the connection was lost.
    #[error("{0}")]
    Connection(String),
    /// The server refused or failed the request.
    #[error("{message}")]
    Server {
        /// Native error code: SQLSTATE for PostgreSQL, number for ClickHouse.
        code: Option<String>,
        message: String,
        /// Of the statement, from 1, when the server says where the mistake is.
        line: Option<usize>,
    },
    /// The driver cannot do this, e.g. read a column type.
    #[error("{0}")]
    Unsupported(String),
    #[error("query cancelled")]
    Cancelled,
}

impl Error {
    /// The same, with where it is in the statement. Only the server can tell.
    #[must_use]
    pub fn on_line(mut self, found: Option<usize>) -> Self {
        if let Self::Server { line, .. } = &mut self {
            *line = found;
        }
        self
    }

    /// The same, with what it means for the user after the words of the server.
    #[must_use]
    pub fn and(mut self, note: &str) -> Self {
        if let Self::Connection(message)
        | Self::Unsupported(message)
        | Self::Server { message, .. } = &mut self
        {
            message.push('\n');
            message.push_str(note);
        }
        self
    }
}

/// The number that comes right after `label` in the message of a server.
pub fn number_after(message: &str, label: &str) -> Option<usize> {
    let after = &message[message.rfind(label)? + label.len()..];
    let end = after.find(|c: char| !c.is_ascii_digit());
    after[..end.unwrap_or(after.len())].parse().ok()
}

/// Comes before the server's own words when it refuses a statement in read-only mode.
pub const READ_ONLY_REFUSAL: &str =
    "The server refused this statement: the connection is read-only.";

/// A password. Never printed, never serialized.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Writes that the server accepts in a read-only session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    /// Instead of "read-only", next to the name of the connection. The tree cuts it after a few
    /// letters: the first word must be enough to tell the difference.
    pub label: String,
    /// Why, and what to do about it.
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tls {
    /// The certificate and the host name are verified.
    #[default]
    Verify,
    /// Plaintext.
    Disable,
}

fn enabled() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectConfig {
    /// Empty for a file, like the port and the user.
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    /// May be empty when the server accepts that.
    #[serde(default)]
    pub user: String,
    /// Path of the database, for the products that are files.
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub password: Secret,
    /// The server's default database when absent.
    pub database: Option<String>,
    #[serde(default)]
    pub tls: Tls,
    /// Enforced by the server, not by reading the SQL.
    #[serde(default = "enabled")]
    pub read_only: bool,
    #[serde(default)]
    pub cluster: cluster::Cluster,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Database,
    Schema,
    Table,
    View,
    MaterializedView,
    Column,
    Procedure,
    Function,
}

/// An entry of the tree view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub kind: NodeKind,
    pub name: String,
    /// Shown next to the name, e.g. the type of a column.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    pub type_name: String,
}

/// Text of a value, or `None` for NULL. Never a number: JSON would lose precision.
pub type Cell = Option<String>;

/// A batch is also closed when it reaches this size, whatever its number of rows.
const MAX_BATCH_BYTES: usize = 1 << 20;

#[derive(Debug, Default)]
pub struct Batch {
    pub rows: Vec<Vec<Cell>>,
    /// The cells, by row and column, that stand for nothing at all rather than for NULL: the
    /// document does not have this field.
    pub missing: Vec<(usize, usize)>,
    /// The statement has no more rows.
    pub done: bool,
    /// Rows written, once done and when the server reports it.
    pub affected: Option<u64>,
    bytes: usize,
}

impl Batch {
    pub fn push(&mut self, row: Vec<Cell>) {
        self.bytes += row.iter().flatten().map(String::len).sum::<usize>();
        self.rows.push(row);
    }

    pub fn is_full(&self, max_rows: usize) -> bool {
        self.rows.len() >= max_rows || self.bytes >= MAX_BATCH_BYTES
    }
}

/// Where the transaction of a connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Transaction {
    None,
    Open,
    /// After an error, the server only accepts a rollback.
    Failed,
}

/// What queries and filters are written in. The interface leaves out what only means something in
/// SQL for the others.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    Sql,
    /// As in the MongoDB shell.
    Mongodb,
}

/// How the server reads names and texts, for the suggestions of the editor.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Syntax {
    pub language: Language,
    /// Goes around the names that need it, doubled inside. For `[`, that is `]`.
    pub quote: char,
    /// Without quotes, `Orders` means `orders`.
    pub folds_case: bool,
    /// `\` escapes the next character of a text.
    pub backslash_escapes: bool,
    /// `#` starts a comment.
    pub hash_comments: bool,
}

impl Default for Syntax {
    fn default() -> Self {
        Self {
            language: Language::Sql,
            quote: '"',
            folds_case: false,
            backslash_escapes: false,
            hash_comments: false,
        }
    }
}

#[async_trait]
pub trait Driver: Send + Sync {
    /// The databases it connects to.
    fn products(&self) -> &'static [Product];
    /// Cuts what the user runs into statements, usually with `split_statements`.
    fn split<'a>(&self, text: &'a str) -> Vec<&'a str>;
    /// How it reads SQL, for all that only helps to write it.
    fn dialect(&self) -> Dialect {
        Dialect::default()
    }
    fn syntax(&self) -> Syntax {
        Syntax::default()
    }
    /// A name in SQL text.
    fn quote(&self, name: &str) -> String {
        let quote = self.syntax().quote;
        let end = if quote == '[' { ']' } else { quote };
        let name = name.replace(end, &format!("{end}{end}"));
        format!("{quote}{name}{end}")
    }
    /// Whether a column without a name gets the very text of its expression, spaces included.
    fn headings_are_text(&self) -> bool {
        false
    }
    /// What a LEFT JOIN puts where nothing matches, for the user to know when it is not NULL.
    fn unmatched(&self) -> Option<&'static str> {
        None
    }
    /// Whether a statement may commit the transaction it runs in, even when it then fails.
    fn commits(&self, _statement: &str) -> bool {
        false
    }
    /// What a statement is about to do.
    fn effect(&self, statement: &str) -> Effect {
        let verb = lex::verb(statement, self.dialect());
        Effect {
            warning: lex::unfiltered(statement, self.dialect()),
            counts: matches!(&*verb, "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE"),
        }
    }
    /// How to write, in a new `table`, a column whose default value comes from a sequence, so that it
    /// gets one of its own. `None` when it cannot be the same.
    fn numbered(&self, _table: &str, _field: &Field) -> Option<Field> {
        None
    }
    /// The last column of a table whose rows do not all have the same fields: a JSON object with
    /// what does not fit in the other columns.
    fn others(&self) -> Option<&'static str> {
        None
    }
    /// What a type of a result holds.
    fn kind(&self, type_name: &str) -> Kind;
    /// A value in SQL text that the user copies: it means the same for a column of this type.
    /// An error when the grid does not show all of it.
    fn literal(&self, type_name: &str, value: &Cell) -> Result<String>;
    /// The filter of a column that shows values of this type, where it is not SQL. Not for
    /// `Test::Contains`, which `Session::search` answers.
    fn condition(
        &self,
        _column: &str,
        _type_name: &str,
        _test: &filter::Test,
    ) -> Option<Result<String>> {
        None
    }
    /// What the history may keep of a script, where it is not SQL.
    fn keep(&self, _script: &str) -> Option<keep::Kept> {
        None
    }
    /// What to draw for a value. `None` when the type holds no place, whatever the value.
    fn place(&self, _type_name: &str, _value: &str) -> Option<Result<Place>> {
        None
    }
    /// The service whose DNS records list the servers of a host. With one, a connection may name
    /// several servers, and `ConnectConfig::cluster` is read.
    fn service(&self) -> Option<&'static str> {
        None
    }
    /// What the addresses of its servers start with, before `://`.
    fn schemes(&self) -> &'static [&'static str] {
        &[]
    }
    /// Reads an address that the user pasted. An error never repeats it: it may hold a password.
    fn address(&self, text: &str) -> Result<cluster::Pasted> {
        if self.schemes().is_empty() {
            return Err(Error::Unsupported(
                "Rowdeo does not read addresses for this database: fill in the fields.".into(),
            ));
        }
        address::read(text, self.schemes())
    }
    /// `product` is one of its own, and accepts `config`.
    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>>;
}

/// A saved connection the user opened.
#[async_trait]
pub trait Session: Send + Sync {
    fn server_version(&self) -> String;
    /// What a read-only session cannot refuse to this user, when the driver knows of something.
    fn gap(&self) -> Option<Gap> {
        None
    }
    /// Path of the node where queries look for a table named without its schema or database.
    fn location(&self) -> Vec<String> {
        vec![]
    }
    /// Refuses a table that no query of this connection can read, even by its full name.
    fn reach(&self, _path: &[String]) -> Result<()> {
        Ok(())
    }
    /// Children of the node at `path` (names from the root); each driver has its own levels.
    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>>;
    /// Names of the values that the user must give for a statement. None when the database cannot
    /// bind them.
    fn parameters(&self, _statement: &str) -> Vec<String> {
        vec![]
    }
    /// Ways to know how the server would run a statement, the best one first: the next one is for
    /// a server that refuses it, or answers without a plan. With `measure`, how it did run it: the
    /// statement really runs, writes included, so there is one way only.
    fn explain(&self, _statement: &str, _measure: bool) -> Vec<Way> {
        vec![]
    }
    /// Opens a dedicated server connection to run statements on.
    async fn open(&self) -> Result<Box<dyn Execution>>;
    /// Opens a connection where the table is, with the statement that reads it.
    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)>;
    /// Opens a connection where the table is, with the statement that counts its rows: one row of
    /// one value.
    async fn open_count(
        &self,
        path: &[String],
        filter: &str,
    ) -> Result<(Box<dyn Execution>, String)> {
        let query = TableQuery {
            path: path.to_vec(),
            filter: filter.to_owned(),
            sort: None,
            limit: ALL_ROWS,
            offset: 0,
        };
        let (execution, statement) = self.open_table(&query).await?;
        Ok((execution, counting(&statement)?))
    }
    /// The same for what comes after a first page, which had these columns. Only a database whose
    /// columns come from its rows needs them.
    async fn open_next(
        &self,
        query: &TableQuery,
        _columns: &[Column],
    ) -> Result<(Box<dyn Execution>, String)> {
        self.open_table(query).await
    }
    /// Opens a connection where the table is, with the statements of its dashboard. Only for the
    /// products that have `Capabilities::explore`.
    async fn explore(&self, _query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        Err(Error::Unsupported(
            "this database cannot be explored".into(),
        ))
    }
    /// The links of the table at `path` with others: its foreign keys, those that refer to it, and
    /// what the names suggest where nothing is declared.
    async fn relations(&self, _path: &[String]) -> Result<Vec<Relation>> {
        Ok(vec![])
    }
    /// The indexes of all the tables of the node at `path`, the one that holds them, and what the
    /// server counted. Only for the products that have `Capabilities::indexes`.
    async fn indexes(&self, _path: &[String]) -> Result<indexes::Catalog> {
        Err(Error::Unsupported(
            "Rowdeo cannot check the indexes of this database".into(),
        ))
    }
    /// What the whole server does now. Only for the products that have `Capabilities::activity`.
    async fn activity(&self) -> Result<activity::Activity> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the activity of this database".into(),
        ))
    }
    /// What cost the server the most, from what it counts itself: nothing is turned on for it.
    /// Goes with `activity`, on a connection of its own, since it can take a while.
    async fn heaviest(&self) -> Result<activity::Heaviest> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the heaviest statements of this database".into(),
        ))
    }
    /// The statement that `end` runs, to read. `id` is one that `activity` gave.
    fn plan_end(&self, _id: &str, _end: activity::End) -> Result<Planned> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// Runs the statement of `plan_end`. Only `activity::end` calls it.
    async fn end(&self, _id: &str, _end: activity::End) -> Result<()> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// The accounts of the server. Only for the products that have `Capabilities::access`.
    async fn accounts(&self) -> Result<access::Accounts> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the accounts of this database".into(),
        ))
    }
    /// What was given to one of them.
    async fn rights(&self, _who: &access::Who) -> Result<access::Rights> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the rights of this database".into(),
        ))
    }
    /// The single statement that `change_access` runs, to read, with `access::HIDDEN` for a password.
    /// `account` is the one that changes, as it is now.
    async fn plan_access(
        &self,
        _change: &access::Change,
        _account: Option<&access::Account>,
    ) -> Result<Planned> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// Runs the statement of `plan_access`. Only `access::run` calls it. Where the server would write
    /// the password in its logs, it gets a verifier instead.
    async fn change_access(
        &self,
        _change: &access::Change,
        _account: Option<&access::Account>,
    ) -> Result<()> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// The tables in `path`, with their columns and their keys. `Capabilities::diagram` says what
    /// `path` names.
    async fn overview(&self, _path: &[String]) -> Result<diagram::Overview> {
        Err(Error::Unsupported(
            "Rowdeo cannot draw the tables of this database.".into(),
        ))
    }
    /// The statements that make the table or the view at `path`: those of the server where it keeps
    /// them, or else written from its catalog. `None` when Rowdeo cannot read them there.
    async fn definition(&self, _path: &[String]) -> Result<Option<String>> {
        Ok(None)
    }
    /// What tells that the table or the view at `path` changed since it was read. `None` when it is
    /// not there. It leaves out what changes with the rows.
    async fn state(&self, path: &[String]) -> Result<Option<String>> {
        self.definition(path).await
    }
    /// The statement of an action, for the user to review. Writes nothing. This and `act` are only
    /// for what `Capabilities::actions` has. The statement names the kind, so that the server
    /// refuses when it is now another one, and never reaches other objects: no `CASCADE`.
    async fn plan_action(
        &self,
        _path: &[String],
        _kind: NodeKind,
        _action: &Action,
    ) -> Result<Planned> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// Runs `sql`, which `plan_action` gave, through `action::run`. It does not wait for ever for
    /// the locks of others.
    async fn act(&self, _path: &[String], _action: &Action, _sql: &str) -> Result<()> {
        Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ))
    }
    /// The table at `path` for the form of `design`. This and what follows are only for the products
    /// that have `Capabilities::editor`.
    async fn design(&self, _path: &[String]) -> Result<Design> {
        Err(Error::Unsupported(
            "Rowdeo cannot change the tables of this database".into(),
        ))
    }
    /// The same, to compare it with a table of another schema: what is not in the schema of every
    /// database is named with its own, whatever the connection finds without it.
    async fn full_design(&self, path: &[String]) -> Result<Design> {
        self.design(path).await
    }
    /// The statements that make these changes, for the user to review. Writes nothing. With
    /// `create`, the table is a new one. It never writes `CASCADE`, and says what the server does
    /// without a word.
    async fn plan_design(
        &self,
        _path: &[String],
        _known: &Design,
        _changes: &Changes,
        _create: bool,
    ) -> Result<Work> {
        Err(Error::Unsupported(
            "Rowdeo cannot change the tables of this database".into(),
        ))
    }
    /// Runs `work`, which `plan_design` made of these changes, through `design::run`, on a
    /// connection of its own. It does not wait for ever for the locks of others.
    async fn reshape(&self, _path: &[String], _changes: &Changes, _work: &Work) -> Result<Applied> {
        Err(Error::Unsupported(
            "Rowdeo cannot change the tables of this database".into(),
        ))
    }
    /// The procedures and functions in `path`, which `Capabilities::routines` names. Those of the
    /// server itself and of its extensions are left out. Where several can share a name, the types
    /// of their parameters come after it: `f(integer, text)`. This and what follows are only for
    /// the products that have this capability.
    async fn routines(&self, _path: &[String]) -> Result<Vec<Node>> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the procedures of this database".into(),
        ))
    }
    /// One of them. An error when it is not there, or when this account may not read its text.
    async fn routine(&self, _path: &[String], _kind: NodeKind) -> Result<Routine> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the procedures of this database".into(),
        ))
    }
    /// A script that calls it, for the user to complete and run like any other.
    async fn call(&self, _path: &[String], _kind: NodeKind) -> Result<String> {
        Err(Error::Unsupported(
            "Rowdeo cannot read the procedures of this database".into(),
        ))
    }
    /// The statements that put `sql` in place of `known`, for the user to review. Writes nothing.
    /// It refuses a text that makes another routine, with `routine::header`.
    async fn plan_routine(
        &self,
        _path: &[String],
        _kind: NodeKind,
        _sql: &str,
        _known: &Routine,
    ) -> Result<Replacement> {
        Err(Error::Unsupported(
            "Rowdeo cannot change the procedures of this database".into(),
        ))
    }
    /// Runs `statements`, which `plan_routine` gave, through `routine::run`. An error means that the
    /// old one is still there, or says what is.
    async fn replace(
        &self,
        _path: &[String],
        _kind: NodeKind,
        _sql: &str,
        _known: &Routine,
        _statements: &[String],
    ) -> Result<()> {
        Err(Error::Unsupported(
            "Rowdeo cannot change the procedures of this database".into(),
        ))
    }
    /// How to find `text` in the table at `path`, as the grid would show it. Only for the products
    /// that have `Capabilities::search`.
    async fn search(&self, _path: &[String], _text: &str) -> Result<Search> {
        Err(Error::Unsupported(
            "this database cannot be searched".into(),
        ))
    }
    /// How to compare the columns of the table at `path`. Without them, the headers have no filter.
    async fn filters(&self, _path: &[String]) -> Result<Filters> {
        Ok(Filters::default())
    }
    /// How to write the rows of the table at `path` as SQL text.
    async fn target(&self, path: &[String]) -> Result<Target>;
    /// What the table at `path` accepts.
    async fn editing(&self, path: &[String]) -> Result<Editing>;
    /// The SQL that `apply` would run, for the user to review. Writes nothing.
    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String>;
    /// An error means that nothing was written.
    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied>;
    /// `preview` and `apply` for changes made in a grid that had these columns. Only a database whose
    /// types come from its rows needs them.
    async fn preview_shown(
        &self,
        path: &[String],
        _columns: &[Column],
        changes: &[Change],
    ) -> Result<String> {
        self.preview(path, changes).await
    }
    async fn apply_shown(
        &self,
        path: &[String],
        _columns: &[Column],
        changes: &[Change],
    ) -> Result<Applied> {
        self.apply(path, changes).await
    }
    /// The SQL type of a column in a new table. NULL must fit in it.
    fn column_type(&self, _shape: Shape) -> String {
        "text".into()
    }
    /// The type that keeps the values of such a column of another database, when `Shape` would
    /// lose some of what they are.
    fn same_type(&self, _source: Language, _type_name: &str) -> Option<String> {
        None
    }
    /// How it writes bytes. `None` when Rowdeo cannot write them there.
    fn bytes(&self, _bytes: &[u8]) -> Option<String> {
        None
    }
    /// Gets ready to write rows, without writing anything yet. Only for the products that have
    /// `Capabilities::import`.
    async fn import(&self, _table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        Err(Error::Unsupported(
            "Rowdeo cannot import into this database".into(),
        ))
    }
    /// Listens to channels of the node at `path`, on a connection of its own, and creates nothing.
    /// Returns once the server listens. The rows then come as messages do, without an end: the
    /// number of the message, its channel, its text, and more if the server says it. When nobody
    /// reads them fast enough the oldest ones are lost, and their numbers are missing. Only for
    /// the products that have `Capabilities::listen`.
    async fn listen(&self, _path: &[String], _channels: &[String]) -> Result<Box<dyn Execution>> {
        Err(Error::Unsupported(
            "this database has no channels to listen to".into(),
        ))
    }
    /// What `backup` would hold, and leave out. Both only for the products that have
    /// `Capabilities::backup`.
    async fn contents(&self, _place: &backup::Place) -> Result<backup::Contents> {
        Err(Error::Unsupported(
            "Rowdeo cannot back up this database".into(),
        ))
    }
    /// Copies the whole database into a new file, which must not exist. After an error or a
    /// cancellation, there is no file.
    async fn backup(
        &self,
        _place: &backup::Place,
        _to: &std::path::Path,
        _copying: Arc<backup::Copying>,
    ) -> Result<backup::Copied> {
        Err(Error::Unsupported(
            "Rowdeo cannot back up this database".into(),
        ))
    }
    /// What a backup holds, to restore it on this server. The backup of a file is a database like
    /// the others: open it, then use `contents` and `backup`.
    async fn archive(
        &self,
        _place: &backup::Place,
        _file: &std::path::Path,
    ) -> Result<backup::Contents> {
        Err(Error::Unsupported(
            "Rowdeo cannot restore a backup on this server".into(),
        ))
    }
    /// Restores it into a new database, `place.database`, which must not exist. After an error or
    /// a cancellation, there is none, or the error says so.
    async fn restore(
        &self,
        _place: &backup::Place,
        _file: &std::path::Path,
        _copying: Arc<backup::Copying>,
    ) -> Result<backup::Copied> {
        Err(Error::Unsupported(
            "Rowdeo cannot restore a backup on this server".into(),
        ))
    }
}

/// Statements running one after the other on one server connection, closed on drop.
#[async_trait]
pub trait Execution: Send {
    /// Stops whatever this execution is running, now or later.
    fn canceller(&self) -> Arc<dyn Canceller>;
    /// Starts a single statement. The previous one must be done.
    async fn start(&mut self, statement: &str) -> Result<Vec<Column>>;
    /// The same with the values of `Session::parameters`, which are never written in the SQL.
    async fn start_with(&mut self, _statement: &str, _values: &Values) -> Result<Vec<Column>> {
        Err(Error::Unsupported(
            "Rowdeo cannot give values to a query of this database".into(),
        ))
    }
    /// Reads the next rows from the server, and no more than needed to fill a batch.
    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch>;
    /// What the server says of the transaction, between two statements. This and what follows are
    /// only for the products that have `Capabilities::transactions`.
    async fn transaction(&mut self) -> Result<Transaction> {
        Err(Error::Unsupported(
            "Rowdeo cannot keep a transaction open on this database".into(),
        ))
    }
    async fn begin(&mut self) -> Result<()> {
        self.start("BEGIN").await?;
        while !self.next_batch(1).await?.done {}
        Ok(())
    }
    /// After an error, `transaction` says whether it is still open.
    async fn end(&mut self, commit: bool) -> Result<()> {
        let statement = if commit { "COMMIT" } else { "ROLLBACK" };
        self.start(statement).await?;
        while !self.next_batch(1).await?.done {}
        Ok(())
    }
}

/// Runs one statement to its end, without its rows.
pub async fn finish(execution: &mut dyn Execution, statement: &str) -> Result<()> {
    execution.start(statement).await?;
    while !execution.next_batch(100).await?.done {}
    Ok(())
}

#[async_trait]
pub trait Canceller: Send + Sync {
    /// Returns once the server was told to stop the running statement.
    async fn cancel(&self) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_not_printed() {
        assert_eq!(format!("{:?}", Secret::new("hunter2")), "<redacted>");
    }

    #[test]
    fn a_batch_is_bounded_in_bytes() {
        let mut batch = Batch::default();
        batch.push(vec![None, Some("x".into())]);
        assert!(!batch.is_full(2));
        batch.push(vec![Some("x".repeat(MAX_BATCH_BYTES))]);
        assert!(batch.is_full(1000));
    }
}
