//! PostgreSQL, and the databases that speak its protocol.

mod access;
mod action;
mod activity;
mod backup;
mod definition;
mod design;
mod edit;
mod execution;
mod explore;
mod import;
mod indexes;
mod introspect;
mod listen;
mod plan;
mod products;
mod questdb;
mod routine;
mod script;
mod search;

use std::{collections::HashMap, error::Error as _, path::Path, sync::Arc, time::Duration};

use rowdeo_core::{
    ALL_ROWS, Action, Applied, Cell, Change, Changes, ConnectConfig, Design, Dialect, Driver,
    Editing, Error, Execution, Exploration, ExploreQuery, Field, Filters, Import, ImportPlan,
    ImportTable, Kind, Node, NodeKind, Place, Planned, Product, READ_ONLY_REFUSAL, Relation,
    Replacement, Result, Routine, Search, Session, Shape, Syntax, TableQuery, Target, Tls, Way,
    Work,
    access::{Account, Accounts, Change as AccessChange, Rights, Who},
    activity::End,
    async_trait,
    backup::{Contents, Copied, Copying, Place as Where},
    diagram::Overview,
    explore::Scope,
    import::hexadecimal,
    lex::parameter_names,
    split_statements, tls_config,
};
use tokio::{sync::Mutex, task::JoinHandle, time::timeout};
use tokio_postgres::{CancelToken, Client, Config, NoTls, SimpleQueryMessage, config::SslMode};
use tokio_postgres_rustls::MakeRustlsConnect;

use products::{Flavor, PRODUCTS, flavor};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const DIALECT: Dialect = Dialect {
    backslash_escapes: false,
    backtick_quotes: false,
    bracket_quotes: false,
    dollar_quotes: true,
    nested_comments: true,
    hash_comments: false,
    spaced_dashes: false,
};

pub struct PostgresDriver;

#[async_trait]
impl Driver for PostgresDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["postgres", "postgresql", "cockroachdb"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split_statements(text, DIALECT)
    }

    fn dialect(&self) -> Dialect {
        DIALECT
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            folds_case: true,
            ..Syntax::default()
        }
    }

    fn kind(&self, type_name: &str) -> Kind {
        script::kind(type_name)
    }

    fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
        Ok(script::literal(type_name, value))
    }

    fn place(&self, type_name: &str, value: &str) -> Option<Result<Place>> {
        // PostGIS and CockroachDB, then the types of PostgreSQL, which have no system.
        Some(match type_name.split('(').next()? {
            "geography" => Place::from_wkb(value).map(Place::on_globe),
            "geometry" => Place::from_wkb(value),
            "point" => Place::from_pair(value),
            "lseg" => Place::from_lines(value),
            // Between round brackets, it is closed.
            "path" if value.starts_with('[') => Place::from_lines(value),
            "path" | "polygon" => Place::from_rings(value),
            "box" => Place::from_box(value),
            _ => return None,
        })
    }

    fn numbered(&self, table: &str, field: &Field) -> Option<Field> {
        design::numbered(table, field)
    }

    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let connector = Connector::new(config, flavor(product))?;
        let connection = connector.connect(None).await?;
        let client = &connection.client;
        let one = async |sql: &str| -> Result<String> {
            let row = client.query_one(sql, &[]).await.map_err(error)?;
            row.try_get(0).map_err(error)
        };
        let database = one("SELECT current_database()::text").await?;
        // NULL when the search path leads nowhere.
        let schema = one("SELECT current_schema()::text").await.ok();
        let version = one(connector.flavor.version).await?;
        if connector.read_only {
            check_read_only(client, &connector.flavor, product).await?;
        }
        Ok(Arc::new(PostgresSession {
            connector,
            version: format!("{} {version}", product.name),
            location: [Some(database.clone()), schema]
                .into_iter()
                .flatten()
                .collect(),
            browsing: Mutex::new(HashMap::from([(database, Arc::new(connection))])),
            apart: Mutex::default(),
        }))
    }
}

/// The user may have picked the wrong product, and some of them accept `READ ONLY` only to ignore
/// it. So this tries what a statement could do to write.
async fn check_read_only(client: &Client, flavor: &Flavor, product: &Product) -> Result<()> {
    let begin = client.batch_execute(flavor.begin_read_only).await;
    begin.map_err(error)?;
    match client.batch_execute("SET TRANSACTION READ WRITE").await {
        Err(refused) if refused.as_db_error().is_some() => {
            client.batch_execute("ROLLBACK").await.map_err(error)
        }
        Err(lost) => Err(error(lost)),
        Ok(()) => Err(Error::Unsupported(format!(
            "This server does not enforce read-only as {} does. Check the type of the database, or turn read-only off to connect.",
            product.name
        ))),
    }
}

struct PostgresSession {
    connector: Connector,
    version: String,
    location: Vec<String>,
    /// Connections used by the tree view: PostgreSQL needs one per database.
    browsing: Mutex<HashMap<String, Arc<Connection>>>,
    /// For what must run in a transaction, one at a time, with its database.
    apart: Mutex<Option<(String, Connection)>>,
}

impl PostgresSession {
    async fn browse(&self, database: &str) -> Result<Arc<Connection>> {
        let mut browsing = self.browsing.lock().await;
        if let Some(connection) = browsing.get(database)
            && !connection.client.is_closed()
        {
            return Ok(connection.clone());
        }
        let connection = Arc::new(self.connector.connect(Some(database)).await?);
        browsing.insert(database.to_owned(), connection.clone());
        Ok(connection)
    }

    fn database<'a>(&'a self, place: &'a Where) -> &'a str {
        place.database.as_deref().unwrap_or(&self.location[0])
    }

    /// For the changes of the table tab.
    async fn key(&self, database: &str, schema: &str, relation: &str) -> Result<Vec<String>> {
        let flavor = &self.connector.flavor;
        if !flavor.edits {
            return Err(Error::Unsupported(
                "Tables of this database cannot be edited here: write the SQL instead.".into(),
            ));
        }
        let browsing = self.browse(database).await?;
        introspect::primary_key(&browsing.client, flavor, schema, relation).await
    }
}

#[async_trait]
impl Session for PostgresSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        self.location.clone()
    }

    fn reach(&self, path: &[String]) -> Result<()> {
        match (path.first(), self.location.first()) {
            (Some(asked), Some(own)) if asked != own => Err(Error::Unsupported(format!(
                "This connection runs its queries in the database {own}, and PostgreSQL cannot read {asked} from there. Add a connection to {asked}."
            ))),
            _ => Ok(()),
        }
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let flavor = &self.connector.flavor;
        match path {
            [] => {
                // Any database will do: the list is the same from all of them.
                let known = self.browsing.lock().await.keys().next().cloned();
                let connection = self.browse(&known.unwrap_or_default()).await?;
                introspect::databases(&connection.client, flavor).await
            }
            [database, rest @ ..] => {
                let connection = self.browse(database).await?;
                match rest {
                    [] => introspect::schemas(&connection.client, flavor).await,
                    [schema] => introspect::tables(&connection.client, flavor, schema).await,
                    [schema, relation] => {
                        introspect::columns(&connection.client, flavor, schema, relation).await
                    }
                    _ => Ok(vec![]),
                }
            }
        }
    }

    fn parameters(&self, statement: &str) -> Vec<String> {
        match self.connector.flavor.parameters {
            true => parameter_names(statement, DIALECT),
            false => vec![],
        }
    }

    fn explain(&self, statement: &str, measure: bool) -> Vec<Way> {
        plan::ways(statement, measure)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        let connection = self.connector.connect(None).await?;
        Ok(Box::new(execution::PostgresExecution::new(
            connection,
            self.connector.clone(),
        )))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let [database, schema, relation] = table_path(&query.path)?;
        let browsing = self.browse(database).await?;
        let flavor = &self.connector.flavor;
        let order = introspect::order(&browsing.client, flavor, schema, relation).await?;
        let order: Vec<_> = order.iter().map(|name| quote(name)).collect();
        let table = qualified(schema, relation);
        let mut statement = query.select(&table, &order.join(", "), quote);
        if !flavor.offset && query.limit != ALL_ROWS {
            let (first, last) = (query.offset, query.offset + u64::from(query.limit));
            let written = format!(" LIMIT {} OFFSET {}", query.limit, query.offset);
            statement.truncate(statement.len() - written.len());
            statement.push_str(&format!(" LIMIT {first},{last}"));
        }
        let connection = self.connector.connect(Some(database)).await?;
        if let Some(settings) = flavor.storage_order
            && order.is_empty()
        {
            let set = connection.client.batch_execute(settings).await;
            set.map_err(error)?;
        }
        let execution = execution::PostgresExecution::new(connection, self.connector.clone());
        Ok((Box::new(execution), statement))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let [database, schema, relation] = table_path(&query.path)?;
        let browsing = self.browse(database).await?;
        let flavor = &self.connector.flavor;
        let exploration = explore::plan(&browsing.client, flavor, schema, relation, query).await?;
        let connection = self.connector.connect(Some(database)).await?;
        if let Some(settings) = flavor.storage_order
            && matches!(exploration.scope, Scope::First { .. })
        {
            // So that every statement reads the same first rows.
            let set = connection.client.batch_execute(settings).await;
            set.map_err(error)?;
        }
        let execution = execution::PostgresExecution::new(connection, self.connector.clone());
        Ok((Box::new(execution), exploration))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let [database, schema, relation] = table_path(path)?;
        let browsing = self.browse(database).await?;
        let flavor = &self.connector.flavor;
        search::plan(&browsing.client, flavor, schema, relation, text).await
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        let path = table_path(path)?;
        let browsing = self.browse(&path[0]).await?;
        introspect::relations(&browsing.client, &self.connector.flavor, path).await
    }

    async fn accounts(&self) -> Result<Accounts> {
        access::accounts(&self.browse(&self.location[0]).await?.client).await
    }
    async fn rights(&self, who: &Who) -> Result<Rights> {
        access::rights(&self.browse(&self.location[0]).await?.client, who).await
    }
    async fn plan_access(
        &self,
        change: &AccessChange,
        _account: Option<&Account>,
    ) -> Result<Planned> {
        let here = &self.location[0];
        access::check_password(&self.browse(here).await?.client, change).await?;
        access::plan(change, here)
    }
    async fn change_access(&self, change: &AccessChange, _account: Option<&Account>) -> Result<()> {
        let sql = access::statement(change)?;
        action::run(&self.connector, &self.location[0], &sql).await
    }
    async fn activity(&self) -> Result<rowdeo_core::activity::Activity> {
        activity::read(&self.browse(&self.location[0]).await?.client).await
    }
    async fn heaviest(&self) -> Result<rowdeo_core::activity::Heaviest> {
        let connection = self.connector.connect(Some(&self.location[0])).await?;
        activity::heaviest(&connection.client).await
    }
    fn plan_end(&self, id: &str, end: End) -> Result<Planned> {
        activity::plan(id, end)
    }
    async fn end(&self, id: &str, end: End) -> Result<()> {
        let connection = self.connector.connect(Some(&self.location[0])).await?;
        activity::end(&connection.client, id, end).await
    }
    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [database, schema] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        let browsing = self.browse(database).await?;
        indexes::read(&browsing.client, database, schema).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        let database = path.first().map_or("", |name| name);
        let browsing = self.browse(database).await?;
        introspect::overview(&browsing.client, &self.connector.flavor, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        let [database, schema, relation] = table_path(path)?;
        if !self.connector.flavor.definitions {
            return Ok(None);
        }
        let browsing = self.browse(database).await?;
        definition::read(&browsing.client, schema, relation).await
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let [_, schema, relation] = table_path(path)?;
        action::plan(schema, relation, kind, action)
    }

    async fn act(&self, path: &[String], _action: &Action, sql: &str) -> Result<()> {
        let [database, ..] = table_path(path)?;
        action::run(&self.connector, database, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let path = table_path(path)?;
        let browsing = self.browse(&path[0]).await?;
        design::read(&browsing.client, path).await
    }

    async fn full_design(&self, path: &[String]) -> Result<Design> {
        let path = table_path(path)?;
        let mut apart = self.apart.lock().await;
        // Out of its place meanwhile: after an error, or when nobody waits any more, it is dropped
        // with its transaction.
        let kept = apart.take();
        let kept = kept.filter(|(own, held)| *own == path[0] && !held.client.is_closed());
        let connection = match kept {
            Some((_, connection)) => connection,
            None => self.connector.connect(Some(&path[0])).await?,
        };
        let client = &connection.client;
        // For the transaction only: a pooler may lend this connection to others.
        let begin = "BEGIN TRANSACTION READ ONLY; SET LOCAL search_path = ''";
        client.batch_execute(begin).await.map_err(error)?;
        let design = design::read(client, path).await?;
        client.batch_execute("COMMIT").await.map_err(error)?;
        *apart = Some((path[0].clone(), connection));
        Ok(design)
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        design::plan(table_path(path)?, changes, create)
    }

    async fn reshape(&self, path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        let [database, ..] = table_path(path)?;
        design::run(&self.connector, database, work).await
    }

    async fn routines(&self, path: &[String]) -> Result<Vec<Node>> {
        let [database, schema] = path else {
            return Err(Error::Unsupported("this is not a schema".into()));
        };
        routine::list(&self.browse(database).await?.client, schema).await
    }

    async fn routine(&self, path: &[String], kind: NodeKind) -> Result<Routine> {
        let [database, schema, named] = table_path(path)?;
        routine::read(&self.browse(database).await?.client, schema, named, kind).await
    }

    async fn call(&self, path: &[String], kind: NodeKind) -> Result<String> {
        let [database, schema, named] = table_path(path)?;
        routine::call(&self.browse(database).await?.client, schema, named, kind).await
    }

    async fn plan_routine(
        &self,
        path: &[String],
        kind: NodeKind,
        sql: &str,
        _known: &Routine,
    ) -> Result<Replacement> {
        let [_, schema, named] = table_path(path)?;
        routine::plan(schema, named, kind, sql)
    }

    async fn replace(
        &self,
        path: &[String],
        kind: NodeKind,
        _sql: &str,
        _known: &Routine,
        statements: &[String],
    ) -> Result<()> {
        routine::replace(&self.connector, table_path(path)?, kind, statements).await
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        let [database, schema, relation] = table_path(path)?;
        let flavor = &self.connector.flavor;
        if flavor.day.is_none() {
            return Ok(Filters::default());
        }
        let browsing = self.browse(database).await?;
        let columns = explore::columns(&browsing.client, flavor, schema, relation).await?;
        Ok(Filters {
            subjects: columns.into_iter().map(explore::Column::subject).collect(),
            day: flavor.day,
            values: None,
        })
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let [database, schema, relation] = table_path(path)?;
        let browsing = self.browse(database).await?;
        script::target(&browsing.client, &self.connector.flavor, schema, relation).await
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let [database, schema, relation] = table_path(path)?;
        if self.connector.read_only || !self.connector.flavor.edits {
            return Ok(Editing::default());
        }
        let browsing = self.browse(database).await?;
        introspect::editing(&browsing.client, &self.connector.flavor, schema, relation).await
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let [database, schema, relation] = table_path(path)?;
        let key = self.key(database, schema, relation).await?;
        let table = qualified(schema, relation);
        let mut script = "BEGIN;\n".to_owned();
        for change in changes {
            script.push_str(&edit::statement(&table, &key, change, edit::literal)?);
            script.push_str(";\n");
        }
        Ok(script + "COMMIT;\n")
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        let [database, schema, relation] = table_path(path)?;
        let key = self.key(database, schema, relation).await?;
        let connection = self.connector.connect(Some(database)).await?;
        edit::apply(connection, &qualified(schema, relation), &key, changes).await
    }

    async fn listen(&self, path: &[String], channels: &[String]) -> Result<Box<dyn Execution>> {
        let [database] = path else {
            return Err(Error::Unsupported("this is not a database".into()));
        };
        let opened = listen::PostgresListening::open(&self.connector, database, channels).await?;
        Ok(Box::new(opened))
    }

    async fn contents(&self, place: &Where) -> Result<Contents> {
        let connection = self.browse(self.database(place)).await?;
        backup::contents(&self.connector, &connection.client, place.tools.as_deref()).await
    }

    async fn backup(&self, place: &Where, to: &Path, copying: Arc<Copying>) -> Result<Copied> {
        let database = self.database(place);
        let connection = self.browse(database).await?;
        let tools = place.tools.as_deref();
        backup::dump(
            &self.connector,
            &connection.client,
            database,
            tools,
            to,
            &copying,
        )
        .await
    }

    async fn archive(&self, place: &Where, file: &Path) -> Result<Contents> {
        let connection = self.browse(&self.location[0]).await?;
        let tools = place.tools.as_deref();
        backup::archive(&self.connector, &connection.client, tools, file).await
    }

    async fn restore(&self, place: &Where, file: &Path, copying: Arc<Copying>) -> Result<Copied> {
        let connection = self.connector.connect(None).await?;
        let (tools, name) = (place.tools.as_deref(), place.database.as_deref());
        let name = name.unwrap_or_default();
        backup::restore(
            &self.connector,
            &connection.client,
            tools,
            file,
            name,
            &copying,
        )
        .await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(format!("\\x{}", hexadecimal(bytes)))
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        let [database, schema, relation] = table_path(&table.path)?;
        let target = match table.create {
            true => None,
            false => Some(self.target(&table.path).await?),
        };
        let connection = self.connector.connect(Some(database)).await?;
        let to = (self.connector.clone(), database.clone());
        let path = (&**schema, &**relation);
        let (import, plan) = import::PostgresImport::new(connection, to, table, path, target)?;
        Ok((Box::new(import), plan))
    }
}

/// Database, schema and table.
fn table_path(path: &[String]) -> Result<&[String; 3]> {
    path.try_into()
        .map_err(|_| Error::Unsupported("this is not a table".into()))
}

fn qualified(schema: &str, relation: &str) -> String {
    format!("{}.{}", quote(schema), quote(relation))
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Opens connections with the user's settings.
#[derive(Clone)]
struct Connector {
    config: Config,
    /// `None` for plaintext.
    tls: Option<MakeRustlsConnect>,
    read_only: bool,
    flavor: Flavor,
    /// Where the messages of `LISTEN` go.
    inbox: Option<Arc<listen::Inbox>>,
}

impl Connector {
    fn new(options: ConnectConfig, flavor: Flavor) -> Result<Self> {
        let mut config = Config::new();
        config
            .host(options.host)
            .port(options.port)
            .user(options.user)
            .password(options.password.expose())
            .application_name("Rowdeo");
        if let Some(database) = options.database {
            config.dbname(database);
        }
        let tls = match options.tls {
            Tls::Verify => {
                config.ssl_mode(SslMode::Require);
                Some(MakeRustlsConnect::new(tls_config()?))
            }
            Tls::Disable => {
                config.ssl_mode(SslMode::Disable);
                None
            }
        };
        Ok(Self {
            config,
            tls,
            read_only: options.read_only,
            flavor,
            inbox: None,
        })
    }

    /// To `database`, or to the one of the settings.
    async fn connect(&self, database: Option<&str>) -> Result<Connection> {
        let mut config = self.config.clone();
        if let Some(database) = database {
            config.dbname(database);
        }
        let connecting = async {
            let mut connection = match &self.tls {
                Some(tls) => {
                    let (client, io) = config.connect(tls.clone()).await?;
                    Connection {
                        client,
                        io: listen::drive(io, self.inbox.clone()),
                        kill: None,
                    }
                }
                None => {
                    let (client, io) = config.connect(NoTls).await?;
                    Connection {
                        client,
                        io: listen::drive(io, self.inbox.clone()),
                        kill: None,
                    }
                }
            };
            if self.flavor.kill {
                connection.kill = own_id(&connection.client).await?;
            }
            if self.read_only {
                connection
                    .client
                    .batch_execute("SET default_transaction_read_only = on")
                    .await?;
            }
            Ok(connection)
        };
        timeout(CONNECT_TIMEOUT, connecting)
            .await
            .map_err(|_| Error::Connection("the server did not answer in time".into()))?
            .map_err(error)
    }

    /// `kill` is the one of the connection to cancel.
    async fn cancel(&self, token: &CancelToken, kill: Option<&str>) -> Result<()> {
        if let Some(id) = kill {
            let connection = self.connect(None).await?;
            let sql = format!("KILL {}", edit::literal(&Some(id.to_owned())));
            return connection.client.batch_execute(&sql).await.map_err(error);
        }
        match &self.tls {
            Some(tls) => token.cancel_query(tls.clone()).await,
            None => token.cancel_query(NoTls).await,
        }
        .map_err(error)
    }
}

struct Connection {
    client: Client,
    io: JoinHandle<()>,
    /// What `KILL` takes to stop its statement, if the server wants that.
    kill: Option<String>,
}

impl Drop for Connection {
    /// Closes the socket now. Left alone, the task would first read the pending rows to the end.
    fn drop(&mut self) {
        self.io.abort();
    }
}

/// A server can be several nodes that number their connections alike. So this looks for the one
/// that is asking.
async fn own_id(client: &Client) -> Result<Option<String>, tokio_postgres::Error> {
    let row = client.query_one("SELECT pg_backend_pid()", &[]).await?;
    let end = format!(":{}", row.try_get::<_, i32>(0)?);
    let list = client.simple_query("SHOW PROCESSLIST").await?;
    Ok(list.iter().find_map(|message| {
        let SimpleQueryMessage::Row(row) = message else {
            return None;
        };
        let id = row.try_get("Id").ok()??;
        let asking = row.try_get("Info").ok()? == Some("SHOW PROCESSLIST");
        (asking && id.ends_with(&end)).then(|| id.to_owned())
    }))
}

fn error(error: tokio_postgres::Error) -> Error {
    if let Some(db) = error.as_db_error() {
        let mut message = db.message().to_owned();
        // H2 repeats the message there, or adds a Java stack trace.
        let detail = db.detail().filter(|detail| !detail.starts_with("org.h2."));
        for (label, text) in [("Detail", detail), ("Hint", db.hint())] {
            if let Some(text) = text {
                message.push_str(&format!("\n{label}: {text}"));
            }
        }
        if *db.code() == tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION {
            message = format!("{READ_ONLY_REFUSAL}\n{message}");
        }
        return Error::Server {
            code: Some(db.code().code().to_owned()),
            message,
            line: None,
        };
    }
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    Error::Connection(message)
}
