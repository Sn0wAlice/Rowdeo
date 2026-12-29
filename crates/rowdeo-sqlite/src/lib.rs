//! SQLite driver: files, the libSQL server and Cloudflare D1.

mod action;
mod backup;
mod d1;
mod design;
mod edit;
mod explore;
mod file;
mod import;
mod indexes;
mod introspect;
mod plan;
mod script;
mod server;
mod split;
mod value;

use std::{path::Path, sync::Arc, time::Duration};

use rowdeo_core::{
    ALL_ROWS, Action, Actions, Address, Applied, Capabilities, Cell, Change, Changes, Column,
    ConnectConfig, Container, Databases, Design, Dialect, Driver, Editing, Error, Execution,
    Exploration, ExploreQuery, Filters, Import, ImportPlan, ImportTable, Kind, Node, NodeKind,
    Planned, Product, Relation, Result, Search, Session, Shape, TableQuery, Target, Way, Work,
    async_trait,
    backup::{Contents, Copied, Copying, Place as Where},
    counting,
    diagram::Overview,
    import::hexadecimal,
    lex::parameter_names,
    search::Holds,
};
use rusqlite::types::Value;
use tokio::{task::spawn_blocking, time::timeout};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const CAPABILITIES: Capabilities = Capabilities {
    foreign_keys: true,
    databases: None,
    explain: true,
    measure: false,
    planning_runs: false,
    explore: true,
    search: true,
    builder: true,
    lists: true,
    import: true,
    listen: false,
    backup: true,
    restore: true,
    new_table: Some(Container::Connection),
    transactions: true,
    actions: action::ACTIONS,
    indexes: true,
    migrations: true,
    activity: false,
    access: None,
    structure: true,
    editor: design::EDITOR,
    diagram: Some(Container::Connection),
    routines: None,
};

const POCKETBASE: &str = "pocketbase";
const D1: &str = "d1";

const PRODUCTS: &[Product] = &[
    Product {
        id: "sqlite",
        name: "SQLite",
        address: Address::File,
        read_only: true,
        hint: None,
        capabilities: CAPABILITIES,
    },
    // The same files, as PocketBase makes them. A product of its own to say where the file is, and
    // when not to open it.
    Product {
        id: POCKETBASE,
        name: "PocketBase",
        address: Address::File,
        read_only: true,
        hint: Some(
            "It is pb_data/data.db. If PocketBase runs in a container or on another machine, open a copy: sharing the file could damage it.",
        ),
        capabilities: Capabilities {
            // It only knows the tables that it made.
            new_table: None,
            actions: Actions::NONE,
            indexes: false,
            migrations: false,
            activity: false,
            access: None,
            structure: false,
            editor: None,
            diagram: None,
            routines: None,
            ..CAPABILITIES
        },
    },
    Product {
        id: "libsql",
        name: "libSQL",
        address: Address::Server {
            port: 8080,
            tls_port: Some(443),
            user: false,
        },
        // Only a token can be read-only, and the server does not say whether it is.
        read_only: false,
        hint: Some("The host without libsql://. An access token goes in Password, with no user."),
        capabilities: Capabilities {
            // The server forgets a connection that says nothing for 10 seconds.
            transactions: false,
            backup: false,
            restore: false,
            ..CAPABILITIES
        },
    },
    Product {
        id: D1,
        name: "Cloudflare D1",
        address: Address::Account,
        // Checked on each database: Cloudflare refuses the writes of a token that may only read.
        read_only: true,
        hint: Some(
            "A token for one account, with \"D1 Read\", or \"D1 Edit\" to write. Rowdeo finds the databases.",
        ),
        capabilities: Capabilities {
            databases: Some(Databases::Apart),
            new_table: Some(Container::Database),
            // It takes 100 values at most.
            lists: false,
            // It refuses BEGIN.
            transactions: false,
            indexes: false,
            migrations: false,
            activity: false,
            access: None,
            structure: false,
            editor: None,
            diagram: Some(Container::Database),
            backup: false,
            restore: false,
            ..CAPABILITIES
        },
    },
];

pub struct SqliteDriver;

#[async_trait]
impl Driver for SqliteDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["libsql"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split::split(text)
    }

    fn dialect(&self) -> Dialect {
        split::DIALECT
    }

    fn headings_are_text(&self) -> bool {
        true
    }

    fn kind(&self, type_name: &str) -> Kind {
        script::kind(type_name)
    }

    fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
        script::literal(type_name, value)
    }

    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        if product.id == D1 {
            let id = config.user.clone();
            let server = d1::cloudflare(config.password.clone());
            return connect_d1(
                server,
                &id,
                d1::API,
                None,
                config.read_only,
                config.database,
            )
            .await;
        }
        let read_only = config.read_only;
        let connector = match &config.file {
            Some(file) => Connector::File(file::File::new(file, read_only)?),
            None if config.database.is_some() => {
                return Err(Error::Unsupported(
                    "a libSQL address has only one database: leave Database empty".into(),
                ));
            }
            None => Connector::Server(server::Server::new(config)?),
        };
        // Opening a file reads nothing: this is what finds out that it is not a database.
        let sql = "SELECT sqlite_version(), (SELECT count(*) FROM sqlite_schema)";
        let mut connection = connector.connect().await?;
        let version = timeout(CONNECT_TIMEOUT, connection.query(sql, vec![])).await;
        let version = version.map_err(|_| no_answer())??;
        let version = version.first().and_then(|row| value::text(&row[0]));
        let version = version.unwrap_or_default();
        Ok(Arc::new(SqliteSession {
            version: match product.id {
                "sqlite" => format!("SQLite {version}"),
                _ => format!("{} (SQLite {version})", product.name),
            },
            is_pocketbase: product.id == POCKETBASE,
            connector,
            read_only,
        }))
    }
}

/// The account that `id` names, or the only one of the token. Public for the tests, which have a
/// server of their own: a connection never goes elsewhere than to `d1::cloudflare`.
#[doc(hidden)]
pub async fn connect_d1(
    server: ConnectConfig,
    id: &str,
    api: &str,
    root: Option<&str>,
    read_only: bool,
    database: Option<String>,
) -> Result<Arc<dyn Session>> {
    let account = d1::Account::open(server, id, api, root, read_only, database).await?;
    let account = Arc::new(account);
    let names = account.names();
    if let Some(first) = names.first().filter(|_| read_only) {
        // Says at once that the token may write, rather than when a database opens.
        let database = account.default();
        account
            .connect(Some(database.as_ref().unwrap_or(first)))
            .await?;
    }
    let count = names.len();
    let plural = if count == 1 { "" } else { "s" };
    Ok(Arc::new(SqliteSession {
        version: format!("Cloudflare D1 ({count} database{plural})"),
        is_pocketbase: false,
        connector: Connector::Account(account),
        read_only,
    }))
}

fn no_answer() -> Error {
    Error::Connection("the server did not answer in time".into())
}

/// A connection for the driver's own statements too.
#[async_trait]
trait Connection: Execution {
    /// Runs a short statement to its end.
    async fn query(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Vec<Value>>>;

    /// How long to wait for the locks of others. A server decides for itself: libSQL refuses to be
    /// told, and forgets the transaction.
    async fn wait_for_locks(&mut self, _time: Duration) -> Result<()> {
        Ok(())
    }

    /// SQL that is true for the tables that the server accepts to describe, from the SQL of their
    /// name. One that it refuses fails the whole statement.
    fn describes(&self, _name: &str) -> String {
        "TRUE".into()
    }

    /// Each row that a statement reads is counted, and may be paid.
    fn is_billed(&self) -> bool {
        false
    }

    /// The next statements have these columns: a protocol that rounds numbers can then ask for
    /// each value in a way that keeps it. With `pages`, they read a whole table.
    fn expect(&mut self, _columns: Vec<Column>, _pages: Option<d1::Pages>) {}
}

enum Connector {
    File(file::File),
    Server(server::Server),
    /// Its databases are the first level of the tree.
    Account(Arc<d1::Account>),
}

impl Connector {
    async fn connect(&self) -> Result<Box<dyn Connection>> {
        Ok(match self {
            Self::File(file) => Box::new(file.connect().await?),
            Self::Server(server) => {
                let connecting = timeout(CONNECT_TIMEOUT, server.connect()).await;
                Box::new(connecting.map_err(|_| no_answer())??)
            }
            Self::Account(account) => Box::new(account.connect(None).await?),
        })
    }
}

/// Holds no connection: an open file could keep other programs from writing, or from replacing it.
struct SqliteSession {
    connector: Connector,
    version: String,
    read_only: bool,
    is_pocketbase: bool,
}

#[async_trait]
impl Session for SqliteSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        match &self.connector {
            Connector::Account(account) => account.default().into_iter().collect(),
            _ => vec![],
        }
    }

    fn reach(&self, path: &[String]) -> Result<()> {
        match (path.first(), self.location().first()) {
            (Some(asked), Some(own)) if self.is_account() && asked != own => {
                Err(Error::Unsupported(format!(
                    "This query runs in the database {own}, and D1 cannot read {asked} from there."
                )))
            }
            _ => Ok(()),
        }
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        if let Connector::Account(account) = &self.connector {
            let database = |name| Node {
                kind: NodeKind::Database,
                name,
                detail: None,
            };
            return match path {
                [] => Ok(account
                    .databases()
                    .await?
                    .into_iter()
                    .map(database)
                    .collect()),
                [name] => {
                    let mut connection = account.connect(Some(name)).await?;
                    let mut nodes = introspect::tables(&mut connection).await?;
                    // Those of the storage of D1, which nobody can read.
                    nodes.retain(|node| !node.name.starts_with("_cf_"));
                    Ok(nodes)
                }
                [_, _] => {
                    let (mut connection, relation) = self.at(path).await?;
                    introspect::columns(&mut *connection, relation).await
                }
                _ => Ok(vec![]),
            };
        }
        let mut connection = self.connector.connect().await?;
        match path {
            [] => introspect::tables(&mut *connection).await,
            [relation] => introspect::columns(&mut *connection, relation).await,
            _ => Ok(vec![]),
        }
    }

    fn parameters(&self, statement: &str) -> Vec<String> {
        parameter_names(statement, split::DIALECT)
    }

    fn explain(&self, statement: &str, measure: bool) -> Vec<Way> {
        if measure {
            // The server has no such thing.
            return vec![];
        }
        plan::ways(statement)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        Ok(self.connector.connect().await?)
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let (mut connection, name) = self.at(&query.path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        let key: Vec<_> = table.key.iter().map(|name| table.column(name)).collect();
        let mut statement = query.select(&table.name, &key.join(", "), |name| table.column(name));
        if let Some(rowid) = table.rowid
            && query.limit != ALL_ROWS
        {
            statement = statement.replacen('*', &format!("{rowid}, *"), 1);
        }
        let rowid = table.rowid.filter(|_| query.limit != ALL_ROWS);
        let columns = rowid.map(|name| (name, "INTEGER")).into_iter();
        let others = table.columns.iter().map(|c| (&*c.name, &*c.type_name));
        let columns = columns.chain(others).map(|(name, type_name)| Column {
            name: name.into(),
            type_name: file::type_name(Some(type_name)),
        });
        let whole = query.limit == ALL_ROWS && query.sort.is_none();
        let pages = table.number().filter(|_| whole);
        let pages =
            pages.map(|rowid| d1::Pages::new(table.name.clone(), rowid, query.filter.clone()));
        connection.expect(columns.collect(), pages);
        Ok((connection, statement))
    }

    /// Without what `open_table` expects of the rows of the table.
    async fn open_count(
        &self,
        path: &[String],
        filter: &str,
    ) -> Result<(Box<dyn Execution>, String)> {
        let (mut connection, name) = self.at(path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        let query = TableQuery {
            path: path.to_vec(),
            filter: filter.to_owned(),
            sort: None,
            limit: ALL_ROWS,
            offset: 0,
        };
        let statement = query.select(&table.name, "", |name| table.column(name));
        Ok((connection, counting(&statement)?))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let (mut connection, name) = self.at(path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        // Any column can hold any type, and the text of a binary value is not what the grid shows.
        let text_sql = value::literal(&Value::Text(text.into()));
        let columns = table.columns.iter().map(|column| {
            let name = table.column(&column.name);
            let condition = format!(
                "(typeof({name}) <> 'blob' AND instr(lower({name}), lower({text_sql})) > 0)"
            );
            (column.name.clone(), Holds::Text, condition)
        });
        Ok(Search::new(text, columns))
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        let (mut connection, name) = self.at(path).await?;
        let mut relations = introspect::relations(&mut *connection, name).await?;
        for relation in &mut relations {
            relation.path.splice(0..0, path[..path.len() - 1].to_vec());
        }
        Ok(relations)
    }

    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        if !path.is_empty() {
            return Err(Error::Unsupported("this holds no table".into()));
        }
        indexes::read(&mut *self.connector.connect().await?).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        let mut connection: Box<dyn Connection> = match (&self.connector, path) {
            (Connector::Account(account), [database]) => {
                Box::new(account.connect(Some(database)).await?)
            }
            (Connector::Account(_), _) | (_, [_, ..]) => {
                return Err(Error::Unsupported("this holds no table".into()));
            }
            _ => self.connector.connect().await?,
        };
        introspect::overview(&mut *connection, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        let (mut connection, name) = self.at(path).await?;
        introspect::definition(&mut *connection, name).await
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let (mut connection, name) = self.at(path).await?;
        action::plan(&mut *connection, name, kind, action).await
    }

    async fn act(&self, path: &[String], _action: &Action, sql: &str) -> Result<()> {
        action::run(&mut *self.at(path).await?.0, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let (mut connection, name) = self.at(path).await?;
        design::read(&mut *connection, name).await
    }

    async fn plan_design(
        &self,
        path: &[String],
        known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        let (mut connection, name) = self.at(path).await?;
        design::plan(
            &mut *connection,
            name,
            known,
            changes,
            create,
            matches!(self.connector, Connector::Server(_)),
        )
        .await
    }

    async fn reshape(&self, _path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        design::run(&mut *self.connector.connect().await?, work).await
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        let (mut connection, name) = self.at(path).await?;
        explore::filters(&mut *connection, name).await
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let (mut connection, name) = self.at(path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        Ok(script::target(table))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let (mut connection, table) = self.at(&query.path).await?;
        let exploration = explore::plan(&mut *connection, table, query).await?;
        let columns = ["part", "value", "upper", "count", "filter"].map(|name| Column {
            name: name.into(),
            type_name: file::type_name(None),
        });
        connection.expect(columns.into(), None);
        Ok((connection, exploration))
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let name = path.last().map_or("", |name| &**name);
        // PocketBase keeps its own tables in memory while it runs: the definition of the
        // collections, its settings and its accounts only change through it.
        if self.read_only || (self.is_pocketbase && name.starts_with('_')) {
            return Ok(Editing::default());
        }
        let (mut connection, name) = self.at(path).await?;
        Ok(introspect::table(&mut *connection, name).await?.editing())
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        if let (Connector::Account(account), [database, name]) = (&self.connector, path) {
            let mut connection = account.connect(Some(database)).await?;
            let table = introspect::table(&mut connection, name).await?;
            return connection.preview(&table, changes).await;
        }
        let (mut connection, name) = self.at(path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        edit::preview(&mut *connection, &table, changes).await
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        if let (Connector::Account(account), [database, name]) = (&self.connector, path) {
            let mut connection = account.connect(Some(database)).await?;
            let table = introspect::table(&mut connection, name).await?;
            return connection.apply(&table, changes).await;
        }
        let (mut connection, name) = self.at(path).await?;
        let table = introspect::table(&mut *connection, name).await?;
        edit::apply(&mut *connection, &table, changes).await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(format!("X'{}'", hexadecimal(bytes)))
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        if let (Connector::Account(account), [database, name]) = (&self.connector, &*table.path) {
            let connection = account.connect(Some(database)).await?;
            let (import, plan) = d1::D1Import::new(connection, table, name).await?;
            return Ok((Box::new(import), plan));
        }
        let name = table_name(&table.path)?;
        if self.is_pocketbase && (table.create || name.starts_with('_')) {
            return Err(Error::Unsupported(
                "PocketBase makes its tables itself, and keeps those that start with _".into(),
            ));
        }
        let connection = self.connector.connect().await?;
        let (import, plan) = import::SqliteImport::new(connection, table, name).await?;
        Ok((Box::new(import), plan))
    }

    async fn contents(&self, _: &Where) -> Result<Contents> {
        let (file, is_pocketbase) = (self.file()?, self.is_pocketbase);
        on_disk(move || backup::contents(&file, is_pocketbase)).await
    }

    async fn backup(&self, _: &Where, to: &Path, copying: Arc<Copying>) -> Result<Copied> {
        let (file, to) = (self.file()?, to.to_owned());
        on_disk(move || backup::copy(&file, &to, &copying)).await
    }
}

impl SqliteSession {
    fn is_account(&self) -> bool {
        matches!(self.connector, Connector::Account(_))
    }

    /// A connection where the table at `path` is, and the name of the table.
    async fn at<'a>(&self, path: &'a [String]) -> Result<(Box<dyn Connection>, &'a str)> {
        if let (Connector::Account(account), [database, name]) = (&self.connector, path) {
            return Ok((Box::new(account.connect(Some(database)).await?), name));
        }
        let name = match self.is_account() {
            true => table_name(&[])?,
            false => table_name(path)?,
        };
        Ok((self.connector.connect().await?, name))
    }

    fn file(&self) -> Result<file::File> {
        match &self.connector {
            Connector::File(file) => Ok(file.clone()),
            _ => Err(Error::Unsupported(
                "Rowdeo cannot back up this database".into(),
            )),
        }
    }
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let done = spawn_blocking(work).await;
    done.unwrap_or_else(|_| Err(Error::Unsupported("The file could not be copied".into())))
}

fn table_name(path: &[String]) -> Result<&str> {
    match path {
        [name] => Ok(name),
        _ => Err(Error::Unsupported("this is not a table".into())),
    }
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
