//! SQLite driver: files, and the libSQL server.

mod action;
mod backup;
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
    ALL_ROWS, Action, Actions, Address, Applied, Capabilities, Cell, Change, Changes,
    ConnectConfig, Container, Design, Dialect, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, Filters, Import, ImportPlan, ImportTable, Kind, Node, NodeKind, Planned, Product,
    Relation, Result, Search, Session, Shape, TableQuery, Target, Way, Work, async_trait,
    backup::{Contents, Copied, Copying, Place as Where},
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
    explain: true,
    measure: false,
    planning_runs: false,
    locks: false,
    replication: false,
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
    structure: true,
    editor: design::EDITOR,
    diagram: Some(Container::Connection),
};

const POCKETBASE: &str = "pocketbase";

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
            structure: false,
            editor: None,
            diagram: None,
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
];

pub struct SqliteDriver;

#[async_trait]
impl Driver for SqliteDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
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
}

enum Connector {
    File(file::File),
    Server(server::Server),
}

impl Connector {
    async fn connect(&self) -> Result<Box<dyn Connection>> {
        Ok(match self {
            Self::File(file) => Box::new(file.connect().await?),
            Self::Server(server) => {
                let connecting = timeout(CONNECT_TIMEOUT, server.connect()).await;
                Box::new(connecting.map_err(|_| no_answer())??)
            }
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

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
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
        let mut connection = self.connector.connect().await?;
        let table = introspect::table(&mut *connection, table_name(&query.path)?).await?;
        let key: Vec<_> = table.key.iter().map(|name| table.column(name)).collect();
        let mut statement = query.select(&table.name, &key.join(", "), |name| table.column(name));
        if let Some(rowid) = table.rowid
            && query.limit != ALL_ROWS
        {
            statement = statement.replacen('*', &format!("{rowid}, *"), 1);
        }
        Ok((connection, statement))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let mut connection = self.connector.connect().await?;
        let table = introspect::table(&mut *connection, table_name(path)?).await?;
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
        let mut connection = self.connector.connect().await?;
        introspect::relations(&mut *connection, table_name(path)?).await
    }

    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        if !path.is_empty() {
            return Err(Error::Unsupported("this holds no table".into()));
        }
        indexes::read(&mut *self.connector.connect().await?).await
    }

    async fn overview(&self, _path: &[String]) -> Result<Overview> {
        introspect::overview(&mut *self.connector.connect().await?).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        let mut connection = self.connector.connect().await?;
        introspect::definition(&mut *connection, table_name(path)?).await
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let mut connection = self.connector.connect().await?;
        action::plan(&mut *connection, table_name(path)?, kind, action).await
    }

    async fn act(&self, path: &[String], _action: &Action, sql: &str) -> Result<()> {
        table_name(path)?;
        action::run(&mut *self.connector.connect().await?, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let mut connection = self.connector.connect().await?;
        design::read(&mut *connection, table_name(path)?).await
    }

    async fn plan_design(
        &self,
        path: &[String],
        known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        let mut connection = self.connector.connect().await?;
        design::plan(
            &mut *connection,
            table_name(path)?,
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
        let mut connection = self.connector.connect().await?;
        explore::filters(&mut *connection, table_name(path)?).await
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let mut connection = self.connector.connect().await?;
        let table = introspect::table(&mut *connection, table_name(path)?).await?;
        Ok(script::target(table))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let mut connection = self.connector.connect().await?;
        let table = table_name(&query.path)?;
        let exploration = explore::plan(&mut *connection, table, query).await?;
        Ok((connection, exploration))
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let name = table_name(path)?;
        // PocketBase keeps its own tables in memory while it runs: the definition of the
        // collections, its settings and its accounts only change through it.
        if self.read_only || (self.is_pocketbase && name.starts_with('_')) {
            return Ok(Editing::default());
        }
        let mut connection = self.connector.connect().await?;
        Ok(introspect::table(&mut *connection, name).await?.editing())
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let mut connection = self.connector.connect().await?;
        let table = introspect::table(&mut *connection, table_name(path)?).await?;
        edit::preview(&mut *connection, &table, changes).await
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        let mut connection = self.connector.connect().await?;
        let table = introspect::table(&mut *connection, table_name(path)?).await?;
        edit::apply(&mut *connection, &table, changes).await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(format!("X'{}'", hexadecimal(bytes)))
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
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
    fn file(&self) -> Result<file::File> {
        match &self.connector {
            Connector::File(file) => Ok(file.clone()),
            Connector::Server(_) => Err(Error::Unsupported(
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
