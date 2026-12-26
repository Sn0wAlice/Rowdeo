//! PostgreSQL driver.

mod edit;
mod execution;
mod explore;
mod introspect;

use std::{collections::HashMap, error::Error as _, sync::Arc, time::Duration};

use rowdeo_core::{
    Address, Applied, Capabilities, Change, ConnectConfig, Dialect, Driver, Editing, Error,
    Execution, Exploration, ExploreQuery, Node, Product, READ_ONLY_REFUSAL, Result, Session,
    TableQuery, Tls, async_trait, explore::Scope, split_statements, tls_config,
};
use tokio::{sync::Mutex, task::JoinHandle, time::timeout};
use tokio_postgres::{CancelToken, Client, Config, NoTls, config::SslMode};
use tokio_postgres_rustls::MakeRustlsConnect;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Without them, a scan may start in the middle of the table, or be shared between processes.
const STORAGE_ORDER: &str =
    "SET synchronize_seqscans = off; SET max_parallel_workers_per_gather = 0";

const PRODUCTS: &[Product] = &[Product {
    id: "postgres",
    name: "PostgreSQL",
    address: Address::Server {
        port: 5432,
        tls_port: Some(5432),
        user: true,
    },
    read_only: true,
    hint: None,
    capabilities: Capabilities {
        foreign_keys: true,
        explain: true,
        locks: true,
        replication: true,
        explore: true,
    },
}];

const DIALECT: Dialect = Dialect {
    backslash_escapes: false,
    backtick_quotes: false,
    nested_comments: true,
    hash_comments: false,
};

pub struct PostgresDriver;

#[async_trait]
impl Driver for PostgresDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split_statements(text, DIALECT)
    }

    async fn connect(
        &self,
        _product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let connector = Connector::new(config)?;
        let connection = connector.connect(None).await?;
        let row = connection
            .client
            .query_one(
                "SELECT current_database()::text, current_setting('server_version')",
                &[],
            )
            .await
            .map_err(error)?;
        Ok(Arc::new(PostgresSession {
            connector,
            version: format!("PostgreSQL {}", row.get::<_, String>(1)),
            browsing: Mutex::new(HashMap::from([(row.get(0), Arc::new(connection))])),
        }))
    }
}

struct PostgresSession {
    connector: Connector,
    version: String,
    /// Connections used by the tree view: PostgreSQL needs one per database.
    browsing: Mutex<HashMap<String, Arc<Connection>>>,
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
}

#[async_trait]
impl Session for PostgresSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        match path {
            [] => {
                // Any database will do: the list is the same from all of them.
                let known = self.browsing.lock().await.keys().next().cloned();
                let connection = self.browse(&known.unwrap_or_default()).await?;
                introspect::databases(&connection.client).await
            }
            [database, rest @ ..] => {
                let connection = self.browse(database).await?;
                match rest {
                    [] => introspect::schemas(&connection.client).await,
                    [schema] => introspect::relations(&connection.client, schema).await,
                    [schema, relation] => {
                        introspect::columns(&connection.client, schema, relation).await
                    }
                    _ => Ok(vec![]),
                }
            }
        }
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
        let key = introspect::primary_key(&browsing.client, schema, relation).await?;
        let key: Vec<_> = key.iter().map(|name| quote(name)).collect();
        let table = qualified(schema, relation);
        let statement = query.select(&table, &key.join(", "), quote);
        let connection = self.connector.connect(Some(database)).await?;
        if key.is_empty() {
            // Then only the order of the storage makes the pages follow each other.
            let set = connection.client.batch_execute(STORAGE_ORDER).await;
            set.map_err(error)?;
        }
        let execution = execution::PostgresExecution::new(connection, self.connector.clone());
        Ok((Box::new(execution), statement))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let [database, schema, relation] = table_path(&query.path)?;
        let browsing = self.browse(database).await?;
        let exploration = explore::plan(&browsing.client, schema, relation, query).await?;
        let connection = self.connector.connect(Some(database)).await?;
        if matches!(exploration.scope, Scope::First { .. }) {
            // So that every statement reads the same first rows.
            let set = connection.client.batch_execute(STORAGE_ORDER).await;
            set.map_err(error)?;
        }
        let execution = execution::PostgresExecution::new(connection, self.connector.clone());
        Ok((Box::new(execution), exploration))
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        let [database, schema, relation] = table_path(path)?;
        if self.connector.read_only {
            return Ok(Editing::default());
        }
        let browsing = self.browse(database).await?;
        introspect::editing(&browsing.client, schema, relation).await
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        let [database, schema, relation] = table_path(path)?;
        let browsing = self.browse(database).await?;
        let key = introspect::primary_key(&browsing.client, schema, relation).await?;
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
        let browsing = self.browse(database).await?;
        let key = introspect::primary_key(&browsing.client, schema, relation).await?;
        let connection = self.connector.connect(Some(database)).await?;
        edit::apply(connection, &qualified(schema, relation), &key, changes).await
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
}

impl Connector {
    fn new(options: ConnectConfig) -> Result<Self> {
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
        })
    }

    /// To `database`, or to the one of the settings.
    async fn connect(&self, database: Option<&str>) -> Result<Connection> {
        let mut config = self.config.clone();
        if let Some(database) = database {
            config.dbname(database);
        }
        let connecting = async {
            let connection = match &self.tls {
                Some(tls) => {
                    let (client, io) = config.connect(tls.clone()).await?;
                    Connection {
                        client,
                        io: tokio::spawn(async { drop(io.await) }),
                    }
                }
                None => {
                    let (client, io) = config.connect(NoTls).await?;
                    Connection {
                        client,
                        io: tokio::spawn(async { drop(io.await) }),
                    }
                }
            };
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

    async fn cancel(&self, token: &CancelToken) -> Result<()> {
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
}

impl Drop for Connection {
    /// Closes the socket now. Left alone, the task would first read the pending rows to the end.
    fn drop(&mut self) {
        self.io.abort();
    }
}

fn error(error: tokio_postgres::Error) -> Error {
    if let Some(db) = error.as_db_error() {
        let mut message = db.message().to_owned();
        for (label, text) in [("Detail", db.detail()), ("Hint", db.hint())] {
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
