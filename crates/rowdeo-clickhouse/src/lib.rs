//! ClickHouse driver, over the native protocol.

mod access;
mod action;
mod activity;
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
mod text;

use std::{
    net::{Shutdown, TcpStream as Socket},
    sync::Arc,
    time::Duration,
};

use futures_util::StreamExt;
use nativeclick::{Client, ClientOptions, NativeclickError, block::Block};
use rowdeo_core::{
    Action, Address, Applied, Capabilities, Cell, Change, Changes, ConnectConfig, Container,
    Databases, Design, Dialect, Driver, Editing, Error, Execution, Exploration, ExploreQuery,
    Filters, Gap, Import, ImportPlan, ImportTable, Kind, Node, NodeKind, Place, Planned, Product,
    READ_ONLY_REFUSAL, Relation, Replacement, Result, Routine, Routines, Search, Session, Shape,
    Syntax, TableQuery, Target, Tls, Way, Work,
    access::{Account, Accounts, Change as AccessChange, Rights, Who},
    activity::End,
    async_trait,
    design::carry_out,
    diagram::Overview,
    finish,
    layout::layout,
    number_after,
    search::Holds,
    split_statements, tls_config,
};
use rustls::pki_types::ServerName;
use tokio::{net::TcpStream, sync::Mutex, time::timeout};
use tokio_rustls::TlsConnector;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const SESSION_SETTINGS: [&str; 5] = [
    // Types on a single line.
    "print_pretty_type_names = 0",
    // The client buffers a few dozen blocks: smaller ones bound the memory.
    "max_block_size = 8192",
    // The client sends these three with every query. `readonly = 1` refuses that, unless they
    // already have the same value.
    "output_format_native_write_json_as_string = 1",
    "output_format_native_use_flattened_dynamic_and_json_serialization = 1",
    "date_time_input_format = 'best_effort'",
];

const PRODUCTS: &[Product] = &[Product {
    id: "clickhouse",
    name: "ClickHouse",
    address: Address::Server {
        port: 9000,
        tls_port: Some(9440),
        user: true,
    },
    read_only: true,
    hint: Some("The port of the native protocol, not the HTTP one (8123 or 8443)."),
    capabilities: Capabilities {
        foreign_keys: false,
        databases: Some(Databases::Together),
        explain: true,
        measure: false,
        planning_runs: false,
        explore: true,
        search: true,
        builder: true,
        lists: true,
        import: true,
        listen: false,
        backup: false,
        restore: false,
        new_table: Some(Container::Database),
        transactions: false,
        actions: action::ACTIONS,
        indexes: true,
        migrations: true,
        activity: true,
        access: Some(access::ACCESS),
        structure: true,
        editor: design::EDITOR,
        diagram: Some(Container::Database),
        routines: Some(Routines {
            within: Container::Connection,
            edit: true,
        }),
    },
}];

const DIALECT: Dialect = Dialect {
    backslash_escapes: true,
    backtick_quotes: true,
    bracket_quotes: false,
    dollar_quotes: true,
    nested_comments: true,
    hash_comments: true,
    spaced_dashes: false,
};

pub struct ClickHouseDriver;

#[async_trait]
impl Driver for ClickHouseDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["clickhouse"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split_statements(text, DIALECT)
    }

    fn dialect(&self) -> Dialect {
        DIALECT
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            backslash_escapes: true,
            hash_comments: true,
            ..Syntax::default()
        }
    }

    fn quote(&self, name: &str) -> String {
        quote(name)
    }

    fn unmatched(&self) -> Option<&'static str> {
        Some(
            "Where nothing matches, ClickHouse gives 0 or an empty text rather than NULL, unless the column is Nullable. A count counts them too.",
        )
    }

    fn kind(&self, type_name: &str) -> Kind {
        script::kind(type_name)
    }

    fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
        script::literal(type_name, value)
    }

    fn place(&self, type_name: &str, value: &str) -> Option<Result<Place>> {
        match type_name {
            "Point" => Some(Place::from_pair(value)),
            "LineString" | "MultiLineString" => Some(Place::from_lines(value)),
            "Ring" | "Polygon" | "MultiPolygon" => Some(Place::from_rings(value)),
            _ => None,
        }
    }

    async fn connect(
        &self,
        _product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let connector = Connector::new(config)?;
        let connection = connector.connect().await?;
        let sql = "SELECT currentDatabase(), ''";
        let location = introspect::text_pairs(&connection.client, sql).await?;
        let gap = if connector.config.read_only {
            match introspect::grants(&connection.client).await {
                Ok(grants) => gap(&grants),
                Err(error @ Error::Connection(_)) => return Err(error),
                Err(_) => Some(unknown_gap()),
            }
        } else {
            None
        };
        let server = connection.client.server_info();
        Ok(Arc::new(ClickHouseSession {
            version: format!(
                "{} {}.{}.{}",
                server.name, server.version_major, server.version_minor, server.version_patch
            ),
            location: location.into_iter().map(|(name, _)| name).collect(),
            gap,
            connector,
            browsing: Mutex::new(Arc::new(connection)),
        }))
    }
}

struct ClickHouseSession {
    connector: Connector,
    version: String,
    /// The database.
    location: Vec<String>,
    gap: Option<Gap>,
    /// Connection used by the tree view.
    browsing: Mutex<Arc<Connection>>,
}

impl ClickHouseSession {
    async fn browse(&self) -> Result<Arc<Connection>> {
        let mut browsing = self.browsing.lock().await;
        if browsing.client.is_closed() {
            *browsing = Arc::new(self.connector.connect().await?);
        }
        Ok(browsing.clone())
    }
}

#[async_trait]
impl Session for ClickHouseSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn gap(&self) -> Option<Gap> {
        self.gap.clone()
    }

    fn location(&self) -> Vec<String> {
        self.location.clone()
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let connection = self.browse().await?;
        match path {
            [] => introspect::databases(&connection.client).await,
            [database] => introspect::tables(&connection.client, database).await,
            [database, table] => introspect::columns(&connection.client, database, table).await,
            _ => Ok(vec![]),
        }
    }

    fn parameters(&self, statement: &str) -> Vec<String> {
        execution::parameters(statement)
    }

    fn explain(&self, statement: &str, measure: bool) -> Vec<Way> {
        if measure {
            // The server has no such thing.
            return vec![];
        }
        plan::ways(statement)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        let connection = self.connector.connect().await?;
        Ok(Box::new(execution::ClickHouseExecution::new(connection)))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let (database, table) = table_path(&query.path)?;
        let browsing = self.browse().await?;
        let key = introspect::sorting_key(&browsing.client, database, table).await?;
        let table = format!("{}.{}", quote(database), quote(table));
        let statement = query.select(&table, &key, quote);
        Ok((self.open().await?, statement))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let (database, table) = table_path(&query.path)?;
        let browsing = self.browse().await?;
        let exploration = explore::plan(&browsing.client, database, table, query).await?;
        Ok((self.open().await?, exploration))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let (database, table) = table_path(path)?;
        let browsing = self.browse().await?;
        let columns = introspect::readable_columns(&browsing.client, database, table).await?;
        let text_sql = edit::literal(&Some(text.to_owned()));
        let columns = columns.into_iter().map(|(name, type_name)| {
            let condition = format!(
                "positionCaseInsensitiveUTF8(toString({}), {text_sql}) > 0",
                quote(&name)
            );
            // What the server writes about itself, this search included, is not the user's data.
            let holds = match database {
                "system" => Holds::Nothing,
                _ => explore::holds(&type_name),
            };
            (name, holds, condition)
        });
        Ok(Search::new(text, columns))
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        introspect::relations(&self.browse().await?.client, path).await
    }

    async fn accounts(&self) -> Result<Accounts> {
        access::accounts(&self.browse().await?.client).await
    }
    async fn rights(&self, who: &Who) -> Result<Rights> {
        access::rights(&self.browse().await?.client, who).await
    }
    async fn plan_access(
        &self,
        change: &AccessChange,
        account: Option<&Account>,
    ) -> Result<Planned> {
        access::plan(change, account, self.connector.tls.is_some())
    }
    async fn change_access(&self, change: &AccessChange, account: Option<&Account>) -> Result<()> {
        finish(
            &mut *self.open().await?,
            &access::statement(change, account)?,
        )
        .await
    }
    async fn activity(&self) -> Result<rowdeo_core::activity::Activity> {
        activity::read(&self.browse().await?.client).await
    }
    async fn heaviest(&self) -> Result<rowdeo_core::activity::Heaviest> {
        activity::heaviest(&self.connector.connect().await?.client).await
    }
    fn plan_end(&self, id: &str, _end: End) -> Result<Planned> {
        Ok(activity::plan(id))
    }
    async fn end(&self, id: &str, _end: End) -> Result<()> {
        finish(&mut *self.open().await?, &activity::plan(id).sql).await
    }
    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [database] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        indexes::read(&self.browse().await?.client, database).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        introspect::overview(&self.browse().await?.client, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        let (database, table) = table_path(path)?;
        let sql = introspect::definition(&self.browse().await?.client, database, table).await?;
        // The server gives it on one line.
        Ok(sql.map(|sql| format!("{};\n", layout(&sql, DIALECT, false, "    "))))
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

    async fn act(&self, _path: &[String], _action: &Action, sql: &str) -> Result<()> {
        finish(&mut *self.open().await?, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let (database, table) = table_path(path)?;
        design::read(&self.browse().await?.client, database, table).await
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        let client = &self.browse().await?.client;
        design::plan(client, table_path(path)?, changes, create).await
    }

    async fn reshape(&self, _path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        carry_out(&mut *self.open().await?, work).await
    }

    async fn routines(&self, path: &[String]) -> Result<Vec<Node>> {
        match path {
            [] => routine::list(&self.browse().await?.client).await,
            _ => Err(Error::Unsupported(
                "functions belong to the whole server".into(),
            )),
        }
    }

    async fn routine(&self, path: &[String], _kind: NodeKind) -> Result<Routine> {
        routine::read(&self.browse().await?.client, routine::name(path)?).await
    }

    async fn call(&self, path: &[String], _kind: NodeKind) -> Result<String> {
        routine::call(&self.browse().await?.client, routine::name(path)?).await
    }

    async fn plan_routine(
        &self,
        path: &[String],
        kind: NodeKind,
        sql: &str,
        _known: &Routine,
    ) -> Result<Replacement> {
        routine::plan(path, kind, sql)
    }

    async fn replace(
        &self,
        path: &[String],
        _kind: NodeKind,
        _sql: &str,
        _known: &Routine,
        statements: &[String],
    ) -> Result<()> {
        routine::name(path)?;
        let mut execution = self.open().await?;
        for statement in statements {
            finish(&mut *execution, statement).await?;
        }
        Ok(())
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        let (database, table) = table_path(path)?;
        explore::filters(&self.browse().await?.client, database, table).await
    }

    /// No key, and `SELECT *` leaves out the columns that nobody can write.
    async fn target(&self, path: &[String]) -> Result<Target> {
        let (database, table) = table_path(path)?;
        Ok(Target {
            name: format!("{}.{}", quote(database), quote(table)),
            ..Target::default()
        })
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let (database, table) = table_path(path)?;
        let insert = !self.connector.config.read_only
            && introspect::accepts_rows(&self.browse().await?.client, database, table).await?;
        Ok(Editing {
            insert,
            ..Editing::default()
        })
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let connection = self.browse().await?;
        edit::preview(&self.connector, &connection, table_path(path)?, changes).await
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        edit::apply(&self.connector, table_path(path)?, changes).await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        let path = table_path(&table.path)?;
        let connection = self.connector.connect().await?;
        let connector = self.connector.clone();
        let (import, plan) = import::ClickHouseImport::new(connection, connector, table, path)?;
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
    format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
}

/// Opens connections with the user's settings.
#[derive(Clone)]
struct Connector {
    config: ConnectConfig,
    /// `None` for plaintext.
    tls: Option<(TlsConnector, ServerName<'static>)>,
}

impl Connector {
    fn new(config: ConnectConfig) -> Result<Self> {
        let tls = match config.tls {
            Tls::Verify => {
                let host = ServerName::try_from(config.host.clone())
                    .map_err(|_| Error::Connection("this host name is not valid".into()))?;
                Some((TlsConnector::from(Arc::new(tls_config()?)), host))
            }
            Tls::Disable => None,
        };
        Ok(Self { config, tls })
    }

    async fn connect(&self) -> Result<Connection> {
        timeout(CONNECT_TIMEOUT, self.open())
            .await
            .map_err(|_| Error::Connection("the server did not answer in time".into()))?
    }

    async fn open(&self) -> Result<Connection> {
        let options = ClientOptions {
            username: self.config.user.clone(),
            password: self.config.password.expose().to_owned(),
            default_database: self.config.database.clone().unwrap_or_default(),
            ..ClientOptions::default()
        };
        let address = (&*self.config.host, self.config.port);
        let (stream, socket) = open_socket(address).await.map_err(io_error)?;
        let client = match &self.tls {
            Some((tls, host)) => {
                let stream = tls.connect(host.clone(), stream).await.map_err(|error| {
                    Error::Connection(format!("error performing TLS handshake: {error}"))
                })?;
                let (read, write) = tokio::io::split(stream);
                Client::connect_stream(read, write, options).await
            }
            None => {
                let (read, write) = stream.into_split();
                Client::connect_stream(read, write, options).await
            }
        };
        let connection = Connection {
            client: client.map_err(error)?,
            socket: Arc::new(socket),
        };
        for setting in SESSION_SETTINGS {
            // A server too old or too strict for one of them is still usable.
            let set = read(&connection.client, &format!("SET {setting}")).await;
            if let Err(error @ Error::Connection(_)) = set {
                return Err(error);
            }
        }
        if self.config.read_only {
            // 2 would still let `INSERT INTO FUNCTION file(...)` and `url(...)` through. The
            // price of 1 is that no setting can change, not even in the SETTINGS of a query.
            read(&connection.client, "SET readonly = 1").await?;
        }
        Ok(connection)
    }
}

/// The stream, and a second handle on its socket to close it at any time.
async fn open_socket(address: (&str, u16)) -> std::io::Result<(TcpStream, Socket)> {
    let stream = TcpStream::connect(address).await?;
    stream.set_nodelay(true)?;
    let stream = stream.into_std()?;
    let socket = stream.try_clone()?;
    Ok((TcpStream::from_std(stream)?, socket))
}

struct Connection {
    client: Client,
    socket: Arc<Socket>,
}

impl Drop for Connection {
    /// The server stops the running query when its client is gone.
    fn drop(&mut self) {
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

/// Runs a short internal query to its end.
async fn read(client: &Client, sql: &str) -> Result<Vec<Block>> {
    let mut blocks = client.query_raw(sql).await.map_err(error)?;
    let mut all = vec![];
    while let Some(block) = blocks.next().await {
        all.push(block.map_err(error)?);
    }
    Ok(all)
}

/// Rights to write that `readonly` forgets: only their absence stops these statements.
const FORGOTTEN: [&str; 2] = ["BACKUP", "UNDROP TABLE"];

/// Reads the answer of `SHOW GRANTS`. Better a warning too many than one that is missing.
fn gap(grants: &[String]) -> Option<Gap> {
    let has = |right: &str| {
        let mut given = grants.iter().filter(|line| line.starts_with("GRANT "));
        given.any(|line| line.contains(right) || line.starts_with("GRANT ALL ON "))
    };
    let held: Vec<_> = FORGOTTEN.into_iter().filter(|right| has(right)).collect();
    if held.is_empty() {
        return None;
    }
    let names = held.join(" and ");
    Some(Gap {
        label: "partly read-only".into(),
        reason: format!(
            "This user may run {names}, and ClickHouse does not refuse that in a read-only session. To close the gap, connect with a user who does not have this right."
        ),
    })
}

fn unknown_gap() -> Gap {
    Gap {
        label: "unverified read-only".into(),
        reason: "ClickHouse accepts BACKUP and UNDROP TABLE in a read-only session from the users who have the right, and this server did not say whether this one has it.".into(),
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Connection(format!("error connecting to server: {error}"))
}

/// The server's code for what `readonly` forbids.
const READONLY: i32 = 164;

fn error(error: NativeclickError) -> Error {
    match error {
        // Without the stack trace of the server.
        NativeclickError::ServerException { code, message, .. } => {
            let message = message.strip_prefix("DB::Exception: ").unwrap_or(&message);
            Error::Server {
                code: Some(code.to_string()),
                line: number_after(message, "(line "),
                message: if code == READONLY {
                    format!("{READ_ONLY_REFUSAL}\n{message}")
                } else {
                    message.to_owned()
                },
            }
        }
        NativeclickError::ConnectionClosed
        | NativeclickError::Io(_)
        | NativeclickError::ProtocolError(_)
        | NativeclickError::Timeout => Error::Connection(error.to_string()),
        _ => Error::Unsupported(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_rights_that_readonly_forgets() {
        let held = |grant: &str| gap(&[grant.to_owned()]).map(|gap| gap.reason);
        assert_eq!(held("GRANT SELECT ON demo.* TO ada"), None);
        assert_eq!(held("REVOKE BACKUP ON demo.* FROM ada"), None);
        let one = held("GRANT SELECT, BACKUP ON demo.* TO ada").unwrap();
        assert!(one.starts_with("This user may run BACKUP, and"), "{one}");
        let all = held("GRANT ALL ON *.* TO ada WITH GRANT OPTION").unwrap();
        assert!(
            all.starts_with("This user may run BACKUP and UNDROP TABLE, and"),
            "{all}"
        );
    }
}
