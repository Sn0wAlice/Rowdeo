//! SQL Server driver.

mod access;
mod action;
mod activity;
mod client;
mod definition;
mod design;
mod edit;
mod execution;
mod explore;
mod indexes;
mod introspect;
mod routine;
mod script;
mod search;
mod split;
mod transport;
mod value;

use std::{sync::Arc, time::Duration};

use client::Client;
use execution::SqlServerExecution;
use rowdeo_core::{
    ALL_ROWS, Action, Address, Applied, Capabilities, Cell, Change, Changes, ConnectConfig,
    Container, Databases, Design, Dialect, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, Filters, Kind, Node, NodeKind, Place, Planned, Product, Relation, Replacement,
    Result, Routine, Routines, Search, Session, Syntax, TableQuery, Target, Work,
    access::{Account, Accounts, Change as AccessChange, Rights, Who},
    activity::End,
    async_trait,
    diagram::Overview,
    import::hexadecimal,
};
use tokio::{
    sync::{Mutex, MutexGuard},
    time::timeout,
};
use transport::Security;

const DIALECT: Dialect = Dialect {
    backslash_escapes: false,
    backtick_quotes: false,
    bracket_quotes: true,
    dollar_quotes: false,
    nested_comments: true,
    hash_comments: false,
    spaced_dashes: false,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const PRODUCTS: &[Product] = &[Product {
    id: "sqlserver",
    name: "SQL Server",
    // TLS starts on the same port.
    address: Address::Server {
        port: 1433,
        tls_port: Some(1433),
        user: true,
    },
    read_only: true,
    hint: Some(
        "Named instances have a port of their own. Only SQL Server logins, not Windows ones.",
    ),
    capabilities: Capabilities {
        foreign_keys: true,
        databases: Some(Databases::Together),
        explain: false,
        measure: false,
        planning_runs: false,
        explore: true,
        search: true,
        builder: false,
        lists: false,
        import: false,
        listen: false,
        backup: false,
        restore: false,
        new_table: None,
        transactions: true,
        actions: action::ACTIONS,
        indexes: true,
        migrations: true,
        activity: true,
        access: Some(access::ACCESS),
        structure: true,
        editor: design::EDITOR,
        diagram: Some(Container::Schema),
        routines: Some(Routines {
            within: Container::Schema,
            edit: true,
        }),
    },
}];

pub struct SqlServerDriver;

#[async_trait]
impl Driver for SqlServerDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["sqlserver", "mssql"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split::statements(text)
    }

    fn dialect(&self) -> Dialect {
        DIALECT
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            quote: '[',
            ..Syntax::default()
        }
    }

    fn kind(&self, type_name: &str) -> Kind {
        script::kind(type_name)
    }

    fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
        script::literal(type_name, value)
    }

    fn place(&self, type_name: &str, value: &str) -> Option<Result<Place>> {
        match type_name {
            "geography" => Some(Place::from_sql_server(value, true).map(Place::on_globe)),
            "geometry" => Some(Place::from_sql_server(value, false)),
            _ => None,
        }
    }

    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let security = Security::new(config.tls, &config.host)?;
        let connector = Arc::new(Connector { config, security });
        let mut client = connector.connect(None).await?;
        if connector.config.read_only {
            // Another database may speak the same protocol.
            execution::check_guard(&mut client).await?;
        }
        let sql = "SELECT CONVERT(nvarchar(128), SERVERPROPERTY('ProductVersion')), DB_NAME(),
            COALESCE(SCHEMA_NAME(), 'dbo')";
        let mut about = client.run(sql, &[]).await?.into_iter().flatten().flatten();
        let version = about.next().unwrap_or_default();
        Ok(Arc::new(SqlServerSession {
            version: format!("{} {version}", product.name),
            location: about.collect(),
            connector,
            browsing: Mutex::new(client),
        }))
    }
}

struct SqlServerSession {
    connector: Arc<Connector>,
    version: String,
    /// Database and schema.
    location: Vec<String>,
    /// Connection used by the tree view.
    browsing: Mutex<Client>,
}

impl SqlServerSession {
    async fn browse(&self) -> Result<MutexGuard<'_, Client>> {
        let mut client = self.browsing.lock().await;
        // It may have been idle for long.
        if !client.is_usable() || client.run("SELECT 1", &[]).await.is_err() {
            *client = self.connector.connect(None).await?;
        }
        Ok(client)
    }

    /// For the statements of Rowdeo that hold a filter of the user. T-SQL needs nothing between
    /// two statements, so the server itself makes sure that there is only one, and that it reads.
    async fn reader(&self, database: &str) -> Result<SqlServerExecution> {
        // So that the filter can name other tables of the database.
        let client = self.connector.connect(Some(database)).await?;
        let read_only = self.connector.config.read_only;
        Ok(SqlServerExecution::new(client, read_only, true))
    }
}

#[async_trait]
impl Session for SqlServerSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        self.location.clone()
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let mut client = self.browse().await?;
        match path {
            [] => introspect::databases(&mut client, &self.location).await,
            [database] => introspect::schemas(&mut client, database).await,
            [database, schema] => introspect::tables(&mut client, database, schema).await,
            [database, schema, table] => {
                let path = Path {
                    database,
                    schema,
                    table,
                };
                introspect::columns(&mut client, path).await
            }
            _ => Ok(vec![]),
        }
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        let client = self.connector.connect(None).await?;
        let read_only = self.connector.config.read_only;
        Ok(Box::new(SqlServerExecution::new(
            client, read_only, read_only,
        )))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let path = Path::of(&query.path)?;
        let mut key = introspect::primary_key(&mut *self.browse().await?, path).await?;
        // The server refuses to sort twice by the same column.
        key.retain(|name| query.sort.as_ref().is_none_or(|sort| sort.column != *name));
        let key: Vec<_> = key.iter().map(|name| quote(name)).collect();
        let mut statement = query.select(&path.name(), &key.join(", "), quote);
        let reader = self.reader(path.database).await?;
        if query.limit == ALL_ROWS {
            return Ok((Box::new(reader), statement));
        }
        let limit = format!(" LIMIT {} OFFSET {}", query.limit, query.offset);
        statement.truncate(statement.len() - limit.len());
        if key.is_empty() && query.sort.is_none() {
            // Pages need an order, whatever it is.
            statement.push_str(" ORDER BY (SELECT NULL)");
        }
        statement.push_str(&format!(
            " OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
            query.offset, query.limit
        ));
        Ok((Box::new(reader), statement))
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        action::plan(Path::of(path)?, kind, action)
    }

    async fn act(&self, path: &[String], _action: &Action, sql: &str) -> Result<()> {
        // Only a cursor is held to reading, and this is none.
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let path = Path::of(path)?;
        let mut client = self.connector.connect(Some(path.database)).await?;
        action::run(&mut client, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        design::read(&mut *self.browse().await?, Path::of(path)?).await
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        design::plan(&mut *self.browse().await?, Path::of(path)?, changes, create).await
    }

    async fn reshape(&self, path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        // As in `act`.
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let database = Path::of(path)?.database;
        design::run(self.connector.connect(Some(database)).await?, work).await
    }

    async fn routines(&self, path: &[String]) -> Result<Vec<Node>> {
        let [database, schema] = path else {
            return Err(Error::Unsupported("this is not a schema".into()));
        };
        routine::list(&mut *self.browse().await?, database, schema).await
    }

    async fn routine(&self, path: &[String], kind: NodeKind) -> Result<Routine> {
        routine::read(&mut *self.browse().await?, Path::of(path)?, kind).await
    }

    async fn call(&self, path: &[String], kind: NodeKind) -> Result<String> {
        routine::call(&mut *self.browse().await?, Path::of(path)?, kind).await
    }

    async fn plan_routine(
        &self,
        path: &[String],
        kind: NodeKind,
        sql: &str,
        known: &Routine,
    ) -> Result<Replacement> {
        routine::plan(path, kind, sql, known)
    }

    async fn replace(
        &self,
        path: &[String],
        kind: NodeKind,
        _sql: &str,
        _known: &Routine,
        statements: &[String],
    ) -> Result<()> {
        // As in `act`.
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let path = Path::of(path)?;
        let mut client = self.connector.connect(Some(path.database)).await?;
        routine::replace(&mut client, path, kind, statements).await
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        explore::filters(&mut *self.browse().await?, Path::of(path)?).await
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        script::target(&mut *self.browse().await?, Path::of(path)?).await
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let path = Path::of(&query.path)?;
        let exploration = explore::plan(&mut *self.browse().await?, path, query).await?;
        Ok((Box::new(self.reader(path.database).await?), exploration))
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        introspect::relations(&mut *self.browse().await?, path).await
    }

    async fn accounts(&self) -> Result<Accounts> {
        access::accounts(&mut *self.browse().await?).await
    }
    async fn rights(&self, who: &Who) -> Result<Rights> {
        access::rights(&mut *self.browse().await?, who).await
    }
    async fn plan_access(
        &self,
        change: &AccessChange,
        _account: Option<&Account>,
    ) -> Result<Planned> {
        let encrypted = self.connector.config.tls == rowdeo_core::Tls::Verify;
        access::plan(change, &self.location[0], encrypted)
    }
    async fn change_access(&self, change: &AccessChange, _account: Option<&Account>) -> Result<()> {
        // Only a cursor is held to reading, and this is none.
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let mut client = self.connector.connect(Some(&self.location[0])).await?;
        access::run(&mut client, change).await
    }
    async fn activity(&self) -> Result<rowdeo_core::activity::Activity> {
        activity::read(&mut *self.browse().await?).await
    }
    async fn heaviest(&self) -> Result<rowdeo_core::activity::Heaviest> {
        activity::heaviest(&mut self.connector.connect(None).await?).await
    }
    fn plan_end(&self, id: &str, _end: End) -> Result<Planned> {
        activity::plan(id)
    }
    async fn end(&self, id: &str, _end: End) -> Result<()> {
        // Only a cursor is held to reading, and this is none.
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let mut client = self.connector.connect(None).await?;
        client.execute(&activity::plan(id)?.sql).await
    }
    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [database, schema] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        indexes::read(&mut *self.browse().await?, database, schema).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        introspect::overview(&mut *self.browse().await?, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        definition::read(&mut *self.browse().await?, Path::of(path)?).await
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        search::plan(&mut *self.browse().await?, Path::of(path)?, text).await
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let path = Path::of(path)?;
        if self.connector.config.read_only {
            return Ok(Editing::default());
        }
        introspect::editing(&mut *self.browse().await?, path).await
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(format!("0x{}", hexadecimal(bytes)))
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let mut client = self.browse().await?;
        let table = edit::Table::read(&mut client, Path::of(path)?).await?;
        table.preview(&mut client, changes).await
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let path = Path::of(path)?;
        let table = edit::Table::read(&mut *self.browse().await?, path).await?;
        let mut client = self.connector.connect(Some(path.database)).await?;
        table.apply(&mut client, changes).await
    }
}

/// Of a table or view.
#[derive(Clone, Copy)]
struct Path<'a> {
    database: &'a str,
    schema: &'a str,
    table: &'a str,
}

impl<'a> Path<'a> {
    fn of(path: &'a [String]) -> Result<Self> {
        match path {
            [database, schema, table] => Ok(Self {
                database,
                schema,
                table,
            }),
            _ => Err(Error::Unsupported("this is not a table".into())),
        }
    }

    /// In SQL, for a connection to its database.
    fn name(&self) -> String {
        format!("{}.{}", quote(self.schema), quote(self.table))
    }
}

fn quote(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// Opens connections with the user's settings.
struct Connector {
    config: ConnectConfig,
    security: Security,
}

impl Connector {
    /// To `database`, or to the one of the settings.
    async fn connect(&self, database: Option<&str>) -> Result<Client> {
        let database = database.or(self.config.database.as_deref());
        let connecting = async {
            let mut client = Client::connect(&self.config, database, &self.security).await?;
            // The second one: as in the tools of Microsoft, or indexed views and computed columns
            // cannot be written.
            client
                .execute("SET TEXTSIZE 2147483647; SET ARITHABORT ON;")
                .await?;
            if self.config.read_only {
                execution::guard(&mut client).await?;
            }
            Ok(client)
        };
        timeout(CONNECT_TIMEOUT, connecting)
            .await
            .map_err(|_| Error::Connection("the server did not answer in time".into()))?
    }
}
