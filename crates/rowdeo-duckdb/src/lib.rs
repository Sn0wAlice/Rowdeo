//! DuckDB driver: its databases, and the data files it reads.

mod action;
mod backup;
pub mod combine;
pub mod compare;
mod connection;
pub mod data;
mod design;
mod edit;
mod explore;
mod import;
mod indexes;
mod introspect;
mod plan;
mod reader;
mod routine;
mod scratch;
mod script;
mod sheets;
mod source;

use std::{path::Path, sync::Arc};

use rowdeo_core::{
    ALL_ROWS, Action, Actions, Address, Applied, Capabilities, Cell, Change, Changes,
    ConnectConfig, Container, Design, Dialect, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, Filters, Import, ImportPlan, ImportTable, Kind, Node, NodeKind, Place, Planned,
    Product, Relation, Result, Routine, Routines, Search, Session, Shape, Syntax, TableQuery,
    Target, Way, Work, async_trait,
    backup::{Contents, Copied, Copying, Place as Where},
    design::carry_out,
    diagram::Overview,
    finish,
    lex::parameter_names,
    search::Holds,
    split_statements,
};

use connection::Connection;
use source::{Format, Source};

const DATABASE: Capabilities = Capabilities {
    foreign_keys: true,
    databases: None,
    explain: true,
    measure: true,
    planning_runs: false,
    explore: true,
    search: true,
    builder: true,
    lists: true,
    import: true,
    listen: false,
    backup: true,
    restore: true,
    new_table: Some(Container::Schema),
    transactions: true,
    actions: action::ACTIONS,
    indexes: true,
    migrations: true,
    activity: false,
    access: None,
    structure: true,
    editor: design::EDITOR,
    diagram: Some(Container::Schema),
    routines: Some(Routines {
        within: Container::Schema,
        edit: false,
    }),
};

const DATA: Capabilities = Capabilities {
    foreign_keys: false,
    databases: None,
    import: false,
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
    ..DATABASE
};

const PRODUCTS: &[Product] = &[
    Product {
        id: "duckdb",
        name: "DuckDB",
        address: Address::File,
        read_only: true,
        hint: None,
        capabilities: DATABASE,
    },
    // DuckDB can keep a statement from every file but the one it reads, which COPY can then write
    // over. No setting tells reading from writing.
    Product {
        id: "csv",
        name: "CSV",
        address: Address::File,
        read_only: false,
        hint: Some("Or TSV, compressed with gzip or not. Rows cannot be edited."),
        capabilities: DATA,
    },
    Product {
        id: "parquet",
        name: "Parquet",
        address: Address::File,
        read_only: false,
        hint: Some("Rows cannot be edited."),
        capabilities: DATA,
    },
    // These ones are read by Rowdeo: DuckDB never has the file, so it can be kept from all of them.
    Product {
        id: "excel",
        name: "Excel",
        address: Address::File,
        read_only: true,
        hint: Some("One table for each sheet. Rows cannot be edited."),
        capabilities: DATA,
    },
    Product {
        id: "avro",
        name: "Avro",
        address: Address::File,
        read_only: true,
        hint: Some("Rows cannot be edited."),
        capabilities: DATA,
    },
    Product {
        id: "arrow",
        name: "Arrow",
        address: Address::File,
        read_only: true,
        hint: Some("Or Feather. Rows cannot be edited."),
        capabilities: DATA,
    },
];

pub struct DuckDbDriver;

#[async_trait]
impl Driver for DuckDbDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        split_statements(text, DIALECT)
    }

    fn dialect(&self) -> Dialect {
        DIALECT
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            // A name matches whatever its case, with or without quotes.
            folds_case: false,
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
        let system = type_name.strip_prefix("GEOMETRY")?;
        match system
            .strip_prefix("('")
            .and_then(|system| system.strip_suffix("')"))
        {
            Some(system) => Some(Place::from_wkt(value).map(|place| place.in_system(system))),
            // Not a list of them.
            None => system.is_empty().then(|| Place::from_wkt(value)),
        }
    }

    async fn connect(
        &self,
        product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let format = match product.id {
            "csv" => Some(Format::Csv),
            "parquet" => Some(Format::Parquet),
            "excel" => Some(Format::Excel),
            "avro" => Some(Format::Avro),
            "arrow" => Some(Format::Arrow),
            _ => None,
        };
        let file = config.file.unwrap_or_default();
        let source = Arc::new(Source::new(&file, config.read_only, format)?);
        let version = Connection::open(source.clone())?
            .query("SELECT version()", vec![])
            .await?;
        let version = version.first().and_then(|row| row[0].clone());
        let version = version.unwrap_or_default();
        let version = version.trim_start_matches('v');
        Ok(Arc::new(DuckDbSession {
            version: match format {
                None => format!("DuckDB {version}"),
                Some(_) => format!("{} (DuckDB {version})", product.name),
            },
            read_only: config.read_only,
            source,
        }))
    }
}

const DIALECT: Dialect = Dialect {
    backslash_escapes: false,
    backtick_quotes: false,
    bracket_quotes: false,
    dollar_quotes: true,
    nested_comments: true,
    hash_comments: false,
    spaced_dashes: false,
};

/// Holds no connection: an open file keeps other programs from using it.
struct DuckDbSession {
    source: Arc<Source>,
    version: String,
    read_only: bool,
}

impl DuckDbSession {
    fn connect(&self) -> Result<Connection> {
        Connection::open(self.source.clone())
    }

    async fn table(&self, connection: &Connection, path: &[String]) -> Result<introspect::Table> {
        let (schema, name) = match path {
            [name] if self.source.is_data() => ("main", name),
            [schema, name] if !self.source.is_data() => (&**schema, name),
            _ => return Err(Error::Unsupported("this is not a table".into())),
        };
        introspect::table(connection, &self.source, schema, name).await
    }
}

#[async_trait]
impl Session for DuckDbSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        if self.source.is_data() {
            vec![]
        } else {
            vec!["main".into()]
        }
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let connection = self.connect()?;
        match path {
            [] => introspect::root(&connection, &self.source).await,
            [name] if self.source.is_data() => introspect::columns(&connection, "main", name).await,
            [schema] => introspect::relations(&connection, schema).await,
            [schema, name] => introspect::columns(&connection, schema, name).await,
            _ => Ok(vec![]),
        }
    }

    fn parameters(&self, statement: &str) -> Vec<String> {
        parameter_names(statement, DIALECT)
    }

    fn explain(&self, statement: &str, measure: bool) -> Vec<Way> {
        plan::ways(statement, measure)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        Ok(Box::new(self.connect()?))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let connection = self.connect()?;
        let table = self.table(&connection, &query.path).await?;
        let key: Vec<_> = table.key.iter().map(|name| quote(name)).collect();
        let mut statement = query.select(&table.name, &key.join(", "), quote);
        if table.shows_rowid && query.limit != ALL_ROWS {
            statement = statement.replacen('*', &format!("{}, *", introspect::ROWID), 1);
        }
        Ok((Box::new(connection), statement))
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let [schema, relation] = path else {
            return Err(Error::Unsupported("this is not a table".into()));
        };
        Ok(action::plan(schema, relation, kind, action))
    }

    async fn act(&self, _path: &[String], _action: &Action, sql: &str) -> Result<()> {
        finish(&mut self.connect()?, sql).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let sql = self.definition(path).await?.unwrap_or_default();
        design::read(&sql, path.first().map_or("main", String::as_str))
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        let [schema, relation] = path else {
            return Err(Error::Unsupported("this is not a table".into()));
        };
        design::plan(schema, relation, changes, create)
    }

    async fn reshape(&self, _path: &[String], _changes: &Changes, work: &Work) -> Result<Applied> {
        carry_out(&mut self.connect()?, work).await
    }

    async fn routines(&self, path: &[String]) -> Result<Vec<Node>> {
        let [schema] = path else {
            return Err(Error::Unsupported("this is not a schema".into()));
        };
        routine::list(&self.connect()?, schema).await
    }

    async fn routine(&self, path: &[String], _kind: NodeKind) -> Result<Routine> {
        routine::read(&self.connect()?, path).await
    }

    async fn call(&self, path: &[String], _kind: NodeKind) -> Result<String> {
        routine::call(&self.connect()?, path).await
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        Ok(explore::filters(&self.table(&self.connect()?, path).await?))
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let connection = self.connect()?;
        Ok(script::target(self.table(&connection, path).await?))
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let connection = self.connect()?;
        let table = self.table(&connection, &query.path).await?;
        Ok((Box::new(connection), explore::plan(&table, query)))
    }

    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        introspect::links(&self.connect()?, path).await
    }

    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [schema] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        indexes::read(&self.connect()?, schema).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        introspect::overview(&self.connect()?, path).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        // A data file has none: its tables are what Rowdeo made of it.
        let [schema, relation] = path else {
            return Ok(None);
        };
        introspect::definition(&self.connect()?, schema, relation).await
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        let table = self.table(&self.connect()?, path).await?;
        let text_sql = script::text_literal(text);
        let columns = table.columns.into_iter().map(|column| {
            let condition = format!(
                "contains(lower(CAST({} AS VARCHAR)), lower({text_sql}))",
                quote(&column.name)
            );
            let holds = match script::kind(&column.type_name) {
                Kind::Number | Kind::Float => Holds::Number,
                Kind::Date | Kind::Timestamp => Holds::Time,
                Kind::Boolean => Holds::Nothing,
                Kind::Text if column.type_name == "BLOB" => Holds::Nothing,
                Kind::Text => Holds::Text,
            };
            (column.name, holds, condition)
        });
        Ok(Search::new(text, columns))
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        if self.read_only {
            return Ok(Editing::default());
        }
        Ok(self.table(&self.connect()?, path).await?.editing())
    }

    async fn preview(&self, path: &[String], changes: &[Change]) -> Result<String> {
        edit::preview(&self.table(&self.connect()?, path).await?, changes)
    }

    async fn apply(&self, path: &[String], changes: &[Change]) -> Result<Applied> {
        let connection = self.connect()?;
        let table = self.table(&connection, path).await?;
        edit::apply(&connection, &table, changes).await
    }

    fn column_type(&self, shape: Shape) -> String {
        import::column_type(shape)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(bytes.iter().map(|byte| format!("\\x{byte:02X}")).collect())
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        let [schema, name] = &table.path[..] else {
            return Err(Error::Unsupported("this is not a table".into()));
        };
        let connection = self.connect()?;
        let known = match table.create {
            true => None,
            false => Some(self.table(&connection, &table.path).await?),
        };
        let (import, plan) = import::DuckDbImport::new(connection, table, (schema, name), known)?;
        Ok((Box::new(import), plan))
    }

    async fn contents(&self, _: &Where) -> Result<Contents> {
        let source = self.database()?;
        on_disk(move || backup::contents(&source)).await
    }

    async fn backup(&self, _: &Where, to: &Path, copying: Arc<Copying>) -> Result<Copied> {
        let (source, to) = (self.database()?, to.to_owned());
        on_disk(move || backup::copy(&source, &to, &copying)).await
    }
}

impl DuckDbSession {
    fn database(&self) -> Result<Arc<Source>> {
        match self.source.is_data() {
            true => Err(Error::Unsupported("this is not a database".into())),
            false => Ok(self.source.clone()),
        }
    }
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|_| Err(Error::Unsupported("The file could not be copied".into())))
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
