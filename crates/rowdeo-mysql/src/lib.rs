//! MySQL driver, for the databases that speak its protocol.

mod access;
mod action;
mod activity;
mod backup;
mod cell;
mod client;
mod design;
mod edit;
mod execution;
mod explore;
mod import;
mod indexes;
mod introspect;
mod plan;
mod routine;
mod script;
mod search;
mod split;
mod value;

use std::{path::Path, sync::Arc, time::Duration};

use client::{Client, Protocol};
use rowdeo_core::{
    Action, Actions, Address, Applied, Capabilities, Cell, Change, Changes, ConnectConfig,
    Container, Databases, Design, Dialect, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, Filters, Import, ImportPlan, ImportTable, Kind, Node, NodeKind, Place, Planned,
    Product, READ_ONLY_REFUSAL, Relation, Replacement, Result, Routine, Routines, Search, Session,
    Shape, Syntax, TableQuery, Target, Tls, Way, Work,
    access::{Account, Accounts, Change as AccessChange, Rights, Who},
    activity::End,
    async_trait,
    backup::{Contents, Copied, Copying, Place as Where},
    design::with_doubt,
    diagram::Overview,
    import::hexadecimal,
    lex::{parameter_names, verb},
    tls_config,
};
use rustls::pki_types::ServerName;
use tokio::{
    sync::{Mutex, MutexGuard},
    time::timeout,
};

const DIALECT: Dialect = Dialect {
    backslash_escapes: true,
    backtick_quotes: true,
    bracket_quotes: false,
    dollar_quotes: false,
    nested_comments: false,
    hash_comments: true,
    spaced_dashes: true,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const MYSQL: Product = Product {
    id: "mysql",
    name: "MySQL",
    address: server(3306),
    read_only: true,
    hint: None,
    capabilities: Capabilities {
        foreign_keys: true,
        databases: Some(Databases::Together),
        explain: true,
        measure: true,
        planning_runs: true,
        explore: true,
        search: true,
        builder: true,
        lists: true,
        import: true,
        listen: false,
        // There is no way yet to give the password to its tools on Windows.
        backup: cfg!(unix),
        // A script can change the other databases of the server, and nothing prevents it.
        restore: false,
        new_table: Some(Container::Database),
        transactions: true,
        actions: action::ACTIONS,
        indexes: true,
        migrations: true,
        activity: true,
        access: Some(access::ACCESS),
        structure: true,
        editor: design::EDITOR,
        diagram: Some(Container::Database),
        routines: Some(Routines {
            within: Container::Database,
            edit: true,
        }),
    },
};

/// TLS starts on the same port as plaintext.
const fn server(port: u16) -> Address {
    Address::Server {
        port,
        tls_port: Some(port),
        user: true,
    }
}

const PRODUCTS: &[Product] = &[
    MYSQL,
    Product {
        id: "mariadb",
        name: "MariaDB",
        ..MYSQL
    },
    // Accepts READ ONLY and ignores it. Reading at a past date (`tidb_snapshot`) refuses most
    // writes, but not CREATE USER, and a SET_VAR hint turns it off for an INSERT.
    Product {
        id: "tidb",
        name: "TiDB",
        address: server(4000),
        read_only: false,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: true,
            databases: Some(Databases::Together),
            explain: true,
            // Not tried: the server of the tests cannot run it.
            measure: false,
            planning_runs: false,
            explore: true,
            search: true,
            builder: false,
            lists: false,
            import: true,
            listen: false,
            backup: false,
            restore: false,
            new_table: Some(Container::Database),
            transactions: true,
            actions: Actions::NONE,
            indexes: false,
            migrations: false,
            activity: false,
            access: None,
            structure: false,
            editor: None,
            diagram: None,
            routines: None,
        },
    },
    // Accepts `transaction_read_only`, and ignores it.
    Product {
        id: "singlestore",
        name: "SingleStore",
        address: server(3306),
        read_only: false,
        hint: None,
        capabilities: Capabilities {
            foreign_keys: false,
            databases: None,
            explain: false,
            measure: false,
            planning_runs: false,
            explore: true,
            // Not checked on this server yet.
            search: false,
            builder: false,
            lists: false,
            import: true,
            listen: false,
            backup: false,
            restore: false,
            new_table: Some(Container::Database),
            // Not checked on this server yet.
            transactions: false,
            actions: Actions::NONE,
            indexes: false,
            migrations: false,
            activity: false,
            access: None,
            structure: false,
            editor: None,
            diagram: None,
            routines: None,
        },
    },
    DORIS,
    Product {
        id: "starrocks",
        name: "StarRocks",
        ..DORIS
    },
];

/// Accepts READ ONLY, and ignores it.
const DORIS: Product = Product {
    id: "doris",
    name: "Apache Doris",
    address: server(9030),
    read_only: false,
    hint: None,
    capabilities: Capabilities {
        foreign_keys: false,
        databases: None,
        explain: false,
        measure: false,
        planning_runs: false,
        explore: true,
        // Not checked on this server yet.
        search: false,
        builder: false,
        lists: false,
        import: false,
        listen: false,
        backup: false,
        restore: false,
        new_table: None,
        transactions: false,
        actions: Actions::NONE,
        indexes: false,
        migrations: false,
        activity: false,
        access: None,
        structure: false,
        editor: None,
        diagram: None,
        routines: None,
    },
};

pub struct MysqlDriver;

#[async_trait]
impl Driver for MysqlDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["mysql", "mariadb"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split::statements(text)
    }

    fn dialect(&self) -> Dialect {
        DIALECT
    }

    fn headings_are_text(&self) -> bool {
        true
    }

    /// Most statements commit before they run, and again after: CREATE, ALTER, DROP, GRANT...
    fn commits(&self, statement: &str) -> bool {
        const NEVER: [&str; 11] = [
            "SELECT", "INSERT", "UPDATE", "DELETE", "REPLACE", "WITH", "TABLE", "VALUES", "SHOW",
            "EXPLAIN", "DESCRIBE",
        ];
        !NEVER.contains(&&*verb(statement, DIALECT))
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            quote: '`',
            folds_case: false,
            backslash_escapes: true,
            hash_comments: true,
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
        (type_name == "geometry").then(|| Place::from_srid_wkb(value))
    }

    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let connector = Arc::new(Connector::new(config)?);
        let mut client = connector.connect(None).await?;
        if connector.read_only() {
            // The address may be that of another database than the one chosen.
            execution::check_guard(&mut client).await?;
        }
        let (rows, _) = client.run("SELECT VERSION()", &[]).await?;
        let version = rows.into_iter().flatten().flatten().next();
        let (location, _) = client.run("SELECT DATABASE()", &[]).await?;
        Ok(Arc::new(MysqlSession {
            connector,
            product: product.id,
            foreign_keys: product.capabilities.foreign_keys,
            location: location.into_iter().flatten().flatten().collect(),
            version: format!("{} {}", product.name, version.unwrap_or_default()),
            browsing: Mutex::new(client),
        }))
    }
}

struct MysqlSession {
    connector: Arc<Connector>,
    product: &'static str,
    foreign_keys: bool,
    version: String,
    /// The database, if one was chosen.
    location: Vec<String>,
    /// Connection used by the tree view.
    browsing: Mutex<Client>,
}

impl MysqlSession {
    async fn browse(&self) -> Result<MutexGuard<'_, Client>> {
        let mut client = self.browsing.lock().await;
        // Servers close the connections that are idle for long.
        if !client.is_usable() || client.run("SELECT 1", &[]).await.is_err() {
            *client = self.connector.connect(None).await?;
        }
        Ok(client)
    }

    fn database<'a>(&'a self, place: &'a Where) -> Result<&'a str> {
        let database = place.database.as_ref().or(self.location.first());
        database
            .map(String::as_str)
            .ok_or_else(|| Error::Unsupported("choose a database first".into()))
    }

    /// The filter must not add a statement.
    fn expect_one(&self, client: &mut Client, statement: &str) -> Result<()> {
        client.protocol = match self.product {
            // Prepared, it leaves out the microseconds.
            "starrocks" => Protocol::Text,
            _ => Protocol::Prepared,
        };
        if split::statements(statement).len() != 1 {
            return Err(Error::Unsupported("a filter cannot hold a \";\"".into()));
        }
        Ok(())
    }

    fn execution(&self, client: Client) -> Box<dyn Execution> {
        let connector = self.connector.clone();
        Box::new(execution::MysqlExecution::new(client, connector))
    }
}

#[async_trait]
impl Session for MysqlSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        self.location.clone()
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let mut client = self.browse().await?;
        match path {
            [] => introspect::databases(&mut client).await,
            [database] => introspect::tables(&mut client, database).await,
            [database, table] => introspect::columns(&mut client, database, table).await,
            _ => Ok(vec![]),
        }
    }

    fn parameters(&self, statement: &str) -> Vec<String> {
        // Not checked on these servers yet. Remove a name once `check` passes.
        match self.product {
            "singlestore" | "doris" | "starrocks" => vec![],
            _ => parameter_names(statement, DIALECT),
        }
    }

    fn explain(&self, statement: &str, measure: bool) -> Vec<Way> {
        plan::ways(self.product, statement, measure)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        let mut client = self.connector.connect(None).await?;
        if matches!(self.product, "doris" | "starrocks") {
            client.protocol = Protocol::Text;
        }
        Ok(self.execution(client))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let (database, table) = table_path(&query.path)?;
        let key = introspect::primary_key(&mut *self.browse().await?, database, table).await?;
        let key: Vec<_> = key.iter().map(|name| quote(name)).collect();
        let table = format!("{}.{}", quote(database), quote(table));
        let statement = query.select(&table, &key.join(", "), quote);
        // So that the filter can name other tables of the database.
        let mut client = self.connector.connect(Some(database)).await?;
        self.expect_one(&mut client, &statement)?;
        Ok((self.execution(client), statement))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let (database, table) = table_path(path)?;
        search::plan(&mut *self.browse().await?, database, table, text).await
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        // Not checked on these servers yet. Remove a name once its `follows_relations` passes.
        if matches!(self.product, "singlestore" | "doris" | "starrocks") {
            return Ok(vec![]);
        }
        introspect::relations(&mut *self.browse().await?, self.foreign_keys, path).await
    }

    async fn accounts(&self) -> Result<Accounts> {
        let read = access::accounts(&mut *self.browse().await?, self.product == "mariadb").await;
        read.map_err(|error| {
            error.and("Your account needs to read the tables of the mysql database for this.")
        })
    }
    async fn rights(&self, who: &Who) -> Result<Rights> {
        access::rights(&mut *self.browse().await?, who, self.product == "mariadb").await
    }
    async fn plan_access(
        &self,
        change: &AccessChange,
        account: Option<&Account>,
    ) -> Result<Planned> {
        let (mariadb, encrypted) = (self.product == "mariadb", self.connector.tls.is_some());
        let mut client = self.browse().await?;
        access::plan(&mut client, change, account, mariadb, encrypted).await
    }
    async fn change_access(&self, change: &AccessChange, account: Option<&Account>) -> Result<()> {
        let sql = access::statement(change, account, self.product == "mariadb")?;
        let mut client = self.connector.connect(None).await?;
        // A password is written with its backslashes doubled.
        let mode = "SET SESSION sql_mode = REPLACE(@@sql_mode, 'NO_BACKSLASH_ESCAPES', '')";
        client.run(mode, &[]).await?;
        let done = action::run(&mut client, &sql).await;
        done.map_err(|error| self.connector.explain(error))
    }
    async fn activity(&self) -> Result<rowdeo_core::activity::Activity> {
        activity::read(&mut *self.browse().await?, self.product == "mariadb").await
    }
    async fn heaviest(&self) -> Result<rowdeo_core::activity::Heaviest> {
        activity::heaviest(&mut self.connector.connect(None).await?).await
    }
    fn plan_end(&self, id: &str, end: End) -> Result<Planned> {
        activity::plan(id, end)
    }
    async fn end(&self, id: &str, end: End) -> Result<()> {
        let mut client = self.connector.connect(None).await?;
        client.run(&activity::plan(id, end)?.sql, &[]).await?;
        Ok(())
    }
    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [database] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        let is_mariadb = self.product == "mariadb";
        indexes::read(&mut *self.browse().await?, database, is_mariadb).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        introspect::overview(&mut *self.browse().await?, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        // Not checked on these servers yet. Remove a name once its `shows_definitions` passes.
        if matches!(self.product, "singlestore" | "doris" | "starrocks") {
            return Ok(None);
        }
        let (database, table) = table_path(path)?;
        // For a view too.
        let sql = format!("SHOW CREATE TABLE {}.{}", quote(database), quote(table));
        let (mut rows, _) = self.browse().await?.run(&sql, &[]).await?;
        let sql = rows.pop().and_then(|mut row| row.swap_remove(1));
        Ok(sql.map(|sql| format!("{sql};\n")))
    }

    async fn state(&self, path: &[String]) -> Result<Option<String>> {
        let definition = self.definition(path).await?;
        Ok(definition.map(|sql| action::without_counter(&sql)))
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let (database, table) = table_path(path)?;
        Ok(action::plan(database, table, kind, action))
    }

    async fn act(&self, path: &[String], _action: &Action, sql: &str) -> Result<()> {
        let (database, _) = table_path(path)?;
        let mut client = self.connector.connect(Some(database)).await?;
        let done = action::run(&mut client, sql).await;
        done.map_err(|error| self.connector.explain(error))
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let (database, _) = table_path(path)?;
        let sql = self.definition(path).await?;
        design::read(&sql.unwrap_or_default(), database)
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        let (database, table) = table_path(path)?;
        design::plan(database, table, changes, create)
    }

    async fn reshape(&self, path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        let (database, _) = table_path(path)?;
        let mut client = self.connector.connect(Some(database)).await?;
        let (count, error) = design::run(&mut client, work).await?;
        let error = error.map(|error| with_doubt(self.connector.explain(error)));
        Ok(Applied { count, error })
    }

    async fn routines(&self, path: &[String]) -> Result<Vec<Node>> {
        let [database] = path else {
            return Err(Error::Unsupported("this is not a database".into()));
        };
        routine::list(&mut *self.browse().await?, database).await
    }

    async fn routine(&self, path: &[String], kind: NodeKind) -> Result<Routine> {
        let path = table_path(path)?;
        routine::read(&mut *self.browse().await?, self.product, path, kind).await
    }

    async fn call(&self, path: &[String], kind: NodeKind) -> Result<String> {
        routine::call(&mut *self.browse().await?, table_path(path)?, kind).await
    }

    async fn plan_routine(
        &self,
        path: &[String],
        kind: NodeKind,
        sql: &str,
        known: &Routine,
    ) -> Result<Replacement> {
        routine::plan(self.product, path, kind, sql, known)
    }

    async fn replace(
        &self,
        path: &[String],
        kind: NodeKind,
        _sql: &str,
        known: &Routine,
        statements: &[String],
    ) -> Result<()> {
        let (database, _) = table_path(path)?;
        let mut client = self.connector.connect(Some(database)).await?;
        let done = routine::replace(&mut client, self.product, path, kind, known, statements).await;
        done.map_err(|error| self.connector.explain(error))
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        // Not checked on these servers yet. Remove a name once its tests pass.
        if matches!(self.product, "tidb" | "singlestore" | "doris" | "starrocks") {
            return Ok(Filters::default());
        }
        let (database, table) = table_path(path)?;
        explore::filters(&mut *self.browse().await?, database, table).await
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let (database, table) = table_path(path)?;
        script::target(&mut *self.browse().await?, database, table).await
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let (database, table) = table_path(&query.path)?;
        let mut client = self.connector.connect(Some(database)).await?;
        let exploration = explore::plan(&mut client, self.product, database, table, query).await?;
        for statement in &exploration.statements {
            self.expect_one(&mut client, statement)?;
        }
        Ok((self.execution(client), exploration))
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let (database, table) = table_path(path)?;
        if self.connector.read_only() {
            return Ok(Editing::default());
        }
        introspect::editing(&mut *self.browse().await?, database, table).await
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let (database, table) = table_path(path)?;
        let table = edit::Table::read(&mut *self.browse().await?, database, table).await?;
        table.preview(changes)
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        let (database, table) = table_path(path)?;
        let table = edit::Table::read(&mut *self.browse().await?, database, table).await?;
        let mut client = self.connector.connect(Some(database)).await?;
        let applied = table.apply(&mut client, changes).await;
        applied.map_err(|error| self.connector.explain(error))
    }

    async fn contents(&self, place: &Where) -> Result<Contents> {
        let (database, tools) = (self.database(place)?, place.tools.as_deref());
        let mut client = self.browse().await?;
        backup::contents(&self.connector, &mut client, self.product, database, tools).await
    }

    async fn backup(&self, place: &Where, to: &Path, copying: Arc<Copying>) -> Result<Copied> {
        let (database, tools) = (self.database(place)?, place.tools.as_deref());
        let client = self.browse().await?;
        let (connector, product) = (&self.connector, self.product);
        backup::dump(connector, client, product, database, tools, to, &copying).await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(format!("0x{}", hexadecimal(bytes)))
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        let path = table_path(&table.path)?;
        let mut client = self.connector.connect(Some(path.0)).await?;
        let known = match table.create {
            true => None,
            false => Some((
                edit::Table::read(&mut client, path.0, path.1).await?,
                script::target(&mut client, path.0, path.1).await?,
            )),
        };
        let connector = self.connector.clone();
        let (import, plan) = import::MysqlImport::new(client, connector, table, path, known)?;
        Ok((Box::new(import), plan))
    }
}

/// Database and table.
fn table_path(path: &[String]) -> Result<(&str, &str)> {
    match path {
        [database, table] => Ok((database, table)),
        _ => Err(Error::Unsupported("this is not a table".into())),
    }
}

fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// Opens connections with the user's settings.
struct Connector {
    config: ConnectConfig,
    /// `None` for plaintext.
    tls: Option<client::Tls>,
}

impl Connector {
    fn new(config: ConnectConfig) -> Result<Self> {
        let tls = match config.tls {
            Tls::Verify => {
                let host = ServerName::try_from(config.host.clone())
                    .map_err(|_| Error::Connection("this host name is not valid".into()))?;
                Some((Arc::new(tls_config()?).into(), host))
            }
            Tls::Disable => None,
        };
        Ok(Self { config, tls })
    }

    fn read_only(&self) -> bool {
        self.config.read_only
    }

    /// To `database`, or to the one of the settings.
    async fn connect(&self, database: Option<&str>) -> Result<Client> {
        let database = database.or(self.config.database.as_deref());
        let connecting = async {
            let mut client = Client::connect(&self.config, database, self.tls.as_ref()).await?;
            // With the order of the texts that the server prefers.
            client.run("SET NAMES utf8mb4", &[]).await?;
            // The grid only reads the rows it shows. By default, the server closes a connection
            // that leaves it waiting for a minute.
            client
                .run("SET SESSION net_write_timeout = 86400", &[])
                .await?;
            if self.read_only() {
                let set = client.run("SET SESSION TRANSACTION READ ONLY", &[]).await;
                set.map_err(execution::cannot_guard)?;
            }
            Ok(client)
        };
        timeout(CONNECT_TIMEOUT, connecting)
            .await
            .map_err(|_| Error::Connection("the server did not answer in time".into()))?
    }

    fn explain(&self, error: Error) -> Error {
        match error {
            Error::Server {
                code,
                message,
                line,
            } if self.read_only()
                && code.as_deref().is_some_and(|code| REFUSALS.contains(&code)) =>
            {
                let message = format!("{READ_ONLY_REFUSAL}\n{message}");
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

/// Writing in a read-only transaction, trying to change it, and trying to leave it.
const REFUSALS: [&str; 3] = ["1792", "1568", "1399"];
