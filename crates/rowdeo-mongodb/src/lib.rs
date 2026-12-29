//! MongoDB driver, with a client of its own. Documents become rows, and statements are written as
//! in the MongoDB shell.

mod access;
mod action;
mod activity;
mod address;
mod certificate;
mod client;
mod command;
mod connect;
mod describe;
mod design;
mod edit;
mod execution;
mod explore;
mod find;
mod import;
mod indexes;
mod keep;
mod lex;
mod parse;
mod scram;
mod value;
mod write;

use std::sync::Arc;

use bson::{Document, doc};
use rowdeo_core::{
    ALL_ROWS, Action, Address, Applied, Capabilities, Cell, Change, Changes, Column, ConnectConfig,
    Container, Databases, Design, Driver, Editing, Effect, Error, Execution, Exploration,
    ExploreQuery, Filters, Import, ImportPlan, ImportTable, Kind, Language, Node, NodeKind,
    Planned, Product, Relation, Result, Search, Session, Shape as Held, Syntax, TableQuery, Target,
    Work,
    access::{Account, Accounts, Change as AccessChange, Rights, Who},
    activity::End,
    async_trait,
    cluster::Pasted,
    diagram::Overview,
    filter::Test,
    keep::Kept,
    relations,
};
use tokio::sync::Mutex;

use crate::{
    client::{Catalog, Client, opened},
    connect::Connector,
    edit::Place,
    execution::{MongoExecution, Shape},
    import::MongoImport,
    value::{Table, quoted},
};

/// Documents read to know the fields of a collection.
const SAMPLE: usize = 100;

const fn product(id: &'static str, name: &'static str) -> Product {
    Product {
        id,
        name,
        address: Address::Server {
            port: 27017,
            tls_port: Some(27017),
            user: false,
        },
        read_only: true,
        hint: Some(
            "Paste a mongodb:// or mongodb+srv:// address as the host to fill in the fields. LDAP and Kerberos accounts cannot sign in.",
        ),
        capabilities: Capabilities {
            foreign_keys: false,
            databases: Some(Databases::Together),
            explain: false,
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
            transactions: false,
            actions: action::ACTIONS,
            indexes: true,
            migrations: false,
            activity: true,
            access: Some(access::ACCESS),
            structure: true,
            editor: design::EDITOR,
            diagram: Some(Container::Database),
            routines: None,
        },
    }
}

const PRODUCTS: &[Product] = &[
    product("mongodb", "MongoDB"),
    product("percona-mongodb", "Percona Server for MongoDB"),
];

pub struct MongoDriver;

#[async_trait]
impl Driver for MongoDriver {
    fn products(&self) -> &'static [Product] {
        PRODUCTS
    }

    fn schemes(&self) -> &'static [&'static str] {
        &["mongodb", "mongodb+srv"]
    }

    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        lex::split(text)
    }

    fn syntax(&self) -> Syntax {
        Syntax {
            language: Language::Mongodb,
            ..Syntax::default()
        }
    }

    fn others(&self) -> Option<&'static str> {
        Some(value::OTHERS)
    }

    fn kind(&self, type_name: &str) -> Kind {
        value::kind(type_name)
    }

    /// In standard SQL, though the interface offers none here. What matters is that it never fails:
    /// comparisons and imports ask for it to know that the grid shows the whole value.
    fn literal(&self, _type_name: &str, value: &Cell) -> Result<String> {
        Ok(match value {
            Some(text) => format!("'{}'", text.replace('\'', "''")),
            None => "NULL".into(),
        })
    }

    fn condition(&self, column: &str, type_name: &str, test: &Test) -> Option<Result<String>> {
        Some(find::condition(column, type_name, test))
    }

    fn effect(&self, statement: &str) -> Effect {
        write::effect(statement)
    }

    fn keep(&self, script: &str) -> Option<Kept> {
        Some(keep::keep(script))
    }

    fn service(&self) -> Option<&'static str> {
        Some("_mongodb._tcp")
    }

    fn address(&self, text: &str) -> Result<Pasted> {
        address::read(text)
    }

    async fn connect(
        &self,
        _product: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let connector = Arc::new(Connector::new(config)?);
        let mut client = connector.connect().await?;
        let build = client.catalog("admin", Catalog::Build).await?;
        let known = |name| build.first().and_then(|build| build.get_str(name).ok());
        let version = match (known("psmdbVersion"), known("version")) {
            (Some(version), _) => format!("Percona Server for MongoDB {version}"),
            (None, version) => format!("MongoDB {}", version.unwrap_or("of an unknown version")),
        };
        let major = known("version").and_then(|version| version.split('.').next()?.parse().ok());
        Ok(Arc::new(MongoSession {
            connector,
            major: major.unwrap_or(0),
            version,
            browsing: Mutex::new(client),
        }))
    }
}

struct MongoSession {
    connector: Arc<Connector>,
    version: String,
    major: u32,
    /// Connection used by the tree view.
    browsing: Mutex<Client>,
}

impl MongoSession {
    async fn catalog(&self, database: &str, catalog: Catalog<'_>) -> Result<Vec<Document>> {
        let mut client = self.browsing.lock().await;
        if !client.is_usable() {
            *client = self.connector.connect().await?;
        }
        client.catalog(database, catalog).await
    }

    /// Without the views: one would only repeat its collection, and may be slow to read.
    async fn collections(&self, database: &str) -> Result<Vec<String>> {
        let found = self.catalog(database, Catalog::Collections(None)).await?;
        let names = found
            .iter()
            .filter(|one| matches!(one.get_str("type"), Ok("collection")))
            .filter_map(|one| one.get_str("name").ok())
            .filter(|name| !name.starts_with("system."));
        let mut names: Vec<_> = names.map(str::to_owned).collect();
        names.sort();
        Ok(names)
    }

    /// The first documents: nothing declares the fields of a collection.
    async fn sample(&self, database: &str, collection: &str) -> Result<Vec<Document>> {
        let command =
            doc! { "find": collection, "limit": SAMPLE as i32, "batchSize": SAMPLE as i32 };
        let mut client = self.browsing.lock().await;
        if !client.is_usable() {
            *client = self.connector.connect().await?;
        }
        let (mut cursor, mut documents) = opened(client.run(database, command).await?)?;
        while cursor.id != 0 {
            documents.extend(client.more(&mut cursor, SAMPLE as i32).await?);
        }
        Ok(documents)
    }

    /// The collection to change. The server refuses on a read-only connection too, but then nothing
    /// is even tried.
    async fn writable(&self, client: &mut Client, path: &[String]) -> Result<Place> {
        let place = match self.connector.config.read_only {
            true => None,
            false => Place::find(client, table_path(path)?).await?,
        };
        place.ok_or_else(|| {
            Error::Unsupported("The documents of this collection cannot be changed here.".into())
        })
    }

    async fn open_shape(
        &self,
        query: &TableQuery,
        shape: Shape,
    ) -> Result<(Box<dyn Execution>, String)> {
        let (database, collection) = table_path(&query.path)?;
        let is_page = query.limit != ALL_ROWS;
        // Views and time series have no index on `_id`: sorting by it would read them whole.
        let found = self.catalog(database, Catalog::Collections(Some(collection)));
        let has_key = is_page && {
            let found = found.await?;
            found
                .iter()
                .any(|one| matches!(one.get_str("type"), Ok("collection")))
        };
        let statement = select(collection, query, has_key)?;
        let client = self.connector.connect().await?;
        let execution = MongoExecution::new(client, database.to_owned(), shape);
        Ok((Box::new(execution), statement))
    }

    async fn columns(&self, path: &[String]) -> Result<Vec<Column>> {
        let (database, collection) = table_path(path)?;
        let documents = self.sample(database, collection).await?;
        Ok(Table::new(&documents, false).columns)
    }

    async fn fields(&self, database: &str, collection: &str) -> Result<Vec<Node>> {
        let documents = self.sample(database, collection).await?;
        let read = documents.len();
        let columns = Table::new(&documents, false).columns.into_iter();
        let nodes = columns.map(|column| {
            let has = |document: &&Document| document.contains_key(&column.name);
            let found = documents.iter().filter(has).count();
            let detail = match found == read {
                true => column.type_name,
                false => format!("{}, in {found} of the {read} read", column.type_name),
            };
            node(NodeKind::Column, column.name, Some(detail))
        });
        Ok(nodes.collect())
    }
}

#[async_trait]
impl Session for MongoSession {
    fn server_version(&self) -> String {
        self.version.clone()
    }

    fn location(&self) -> Vec<String> {
        vec![self.connector.database.clone()]
    }

    async fn introspect(&self, path: &[String]) -> Result<Vec<Node>> {
        let mut nodes = match path {
            [] => {
                let databases = self.catalog("admin", Catalog::Databases).await?;
                let names = databases
                    .iter()
                    .filter_map(|found| found.get_str("name").ok());
                let nodes = names.map(|name| node(NodeKind::Database, name.into(), None));
                nodes.collect::<Vec<_>>()
            }
            [database] => {
                let collections = self.catalog(database, Catalog::Collections(None)).await?;
                collections.iter().filter_map(collection).collect()
            }
            // In the order of the documents.
            [database, collection] => return self.fields(database, collection).await,
            _ => vec![],
        };
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(nodes)
    }

    async fn open(&self) -> Result<Box<dyn Execution>> {
        let client = self.connector.connect().await?;
        let database = self.connector.database.clone();
        Ok(Box::new(MongoExecution::new(client, database, Shape::Free)))
    }

    async fn open_table(&self, query: &TableQuery) -> Result<(Box<dyn Execution>, String)> {
        let shape = match query.limit {
            ALL_ROWS => Shape::Free,
            limit => Shape::Page(limit),
        };
        self.open_shape(query, shape).await
    }

    async fn open_count(
        &self,
        path: &[String],
        filter: &str,
    ) -> Result<(Box<dyn Execution>, String)> {
        let (database, collection) = table_path(path)?;
        let statement = count(collection, filter)?;
        let client = self.connector.connect().await?;
        let execution = MongoExecution::new(client, database.to_owned(), Shape::Free);
        Ok((Box::new(execution), statement))
    }

    /// Without the columns of the first page, those of this one could be others, in another order.
    async fn open_next(
        &self,
        query: &TableQuery,
        columns: &[Column],
    ) -> Result<(Box<dyn Execution>, String)> {
        self.open_shape(query, Shape::Next(columns.to_vec())).await
    }

    async fn explore(&self, query: &ExploreQuery) -> Result<(Box<dyn Execution>, Exploration)> {
        let client = self.connector.connect().await?;
        let (execution, exploration) =
            explore::explore(client, table_path(&query.path)?, query).await?;
        Ok((Box::new(execution), exploration))
    }

    async fn plan_action(
        &self,
        path: &[String],
        kind: NodeKind,
        action: &Action,
    ) -> Result<Planned> {
        let (_, collection) = table_path(path)?;
        Ok(action::plan(collection, kind, action))
    }

    async fn act(&self, path: &[String], action: &Action, _sql: &str) -> Result<()> {
        let mut client = self.connector.connect().await?;
        action::run(&mut client, table_path(path)?, action).await
    }

    async fn design(&self, path: &[String]) -> Result<Design> {
        let mut client = self.connector.connect().await?;
        design::read(&mut client, table_path(path)?).await
    }

    async fn plan_design(
        &self,
        path: &[String],
        _known: &Design,
        changes: &Changes,
        create: bool,
    ) -> Result<Work> {
        design::plan(table_path(path)?.1, changes, create)
    }

    async fn reshape(&self, path: &[String], changes: &Changes, work: &Work) -> Result<Applied> {
        let mut client = self.connector.connect().await?;
        design::run(&mut client, table_path(path)?, changes, work).await
    }

    async fn filters(&self, path: &[String]) -> Result<Filters> {
        Ok(find::filters(self.columns(path).await?))
    }

    async fn search(&self, path: &[String], text: &str) -> Result<Search> {
        Ok(find::search(text, self.columns(path).await?, self.major))
    }

    /// Only guesses: nothing is ever declared.
    async fn relations(&self, path: &[String]) -> Result<Vec<Relation>> {
        let (database, collection) = table_path(path)?;
        let found = self.collections(database).await?;
        let others = found.iter().map(|name| &**name);
        let others = others.filter(|name| *name != collection);
        let all: Vec<_> = [collection].into_iter().chain(others).collect();
        // The tree view does not wait for it.
        let mut client = self.connector.connect().await?;
        let identifiers = describe::identifiers(&mut client, database, &all).await?;
        Ok(relations::relations(path, &[], &identifiers))
    }

    async fn accounts(&self) -> Result<Accounts> {
        access::accounts(&mut self.connector.connect().await?).await
    }
    async fn rights(&self, who: &Who) -> Result<Rights> {
        access::rights(&mut self.connector.connect().await?, who).await
    }
    async fn plan_access(
        &self,
        change: &AccessChange,
        _account: Option<&Account>,
    ) -> Result<Planned> {
        access::plan(change, self.connector.is_encrypted())
    }
    async fn change_access(&self, change: &AccessChange, _account: Option<&Account>) -> Result<()> {
        access::run(&mut self.connector.connect().await?, change).await
    }
    async fn activity(&self) -> Result<rowdeo_core::activity::Activity> {
        // The tree view does not wait for it.
        activity::read(&mut self.connector.connect().await?).await
    }
    async fn heaviest(&self) -> Result<rowdeo_core::activity::Heaviest> {
        activity::heaviest(&mut self.connector.connect().await?).await
    }
    fn plan_end(&self, id: &str, _end: End) -> Result<Planned> {
        Ok(activity::plan(id))
    }
    async fn end(&self, id: &str, _end: End) -> Result<()> {
        activity::end(&mut self.connector.connect().await?, id).await
    }
    async fn indexes(&self, path: &[String]) -> Result<rowdeo_core::indexes::Catalog> {
        let [database] = path else {
            return Err(Error::Unsupported("this holds no table".into()));
        };
        // The tree view does not wait for it.
        indexes::read(&mut self.connector.connect().await?, database).await
    }

    async fn overview(&self, path: &[String]) -> Result<Overview> {
        let [database] = path else {
            return Err(Error::Unsupported("this is not a database".into()));
        };
        let found = self.collections(database).await?;
        let all: Vec<_> = found.iter().map(|name| &**name).collect();
        let mut client = self.connector.connect().await?;
        describe::overview(&mut client, database, &all).await
    }

    async fn definition(&self, path: &[String]) -> Result<Option<String>> {
        let (database, collection) = table_path(path)?;
        let mut client = self.connector.connect().await?;
        describe::definition(&mut client, database, collection).await
    }

    async fn target(&self, path: &[String]) -> Result<Target> {
        let (database, collection) = table_path(path)?;
        Ok(Target {
            name: format!("{database}.{collection}"),
            key: vec!["_id".into()],
            ..Target::default()
        })
    }

    async fn editing(&self, path: &[String]) -> Result<Editing> {
        if self.connector.config.read_only {
            return Ok(Editing::default());
        }
        let mut client = self.connector.connect().await?;
        let place = Place::find(&mut client, table_path(path)?).await?;
        Ok(place.map(|place| place.editing()).unwrap_or_default())
    }

    fn column_type(&self, shape: Held) -> String {
        import::column_type(shape)
    }

    fn same_type(&self, source: Language, type_name: &str) -> Option<String> {
        import::same_type(source, type_name)
    }

    fn bytes(&self, bytes: &[u8]) -> Option<String> {
        Some(import::bytes(bytes))
    }

    async fn import(&self, table: &ImportTable) -> Result<(Box<dyn Import>, ImportPlan)> {
        if self.connector.config.read_only {
            return Err(Error::Unsupported("this connection is read-only".into()));
        }
        let client = self.connector.connect().await?;
        let path = table_path(&table.path)?;
        let (import, plan) = MongoImport::new(client, self.connector.clone(), table, path).await?;
        Ok((Box::new(import), plan))
    }

    async fn preview(&self, _path: &[String], _changes: &[Change]) -> Result<String> {
        Err(no_types())
    }

    async fn apply(&self, _path: &[String], _changes: &[Change]) -> Result<Applied> {
        Err(no_types())
    }

    async fn preview_shown(
        &self,
        path: &[String],
        columns: &[Column],
        changes: &[Change],
    ) -> Result<String> {
        let mut client = self.connector.connect().await?;
        let place = self.writable(&mut client, path).await?;
        edit::preview(&mut client, &place, columns, changes).await
    }

    async fn apply_shown(
        &self,
        path: &[String],
        columns: &[Column],
        changes: &[Change],
    ) -> Result<Applied> {
        let mut client = self.connector.connect().await?;
        let place = self.writable(&mut client, path).await?;
        edit::apply(&mut client, &place, columns, changes).await
    }
}

/// The statement of a table tab. The filter is the text of the user, once it is known to be one
/// object and nothing more.
fn select(collection: &str, query: &TableQuery, has_key: bool) -> Result<String> {
    parse::filter(&query.filter)?;
    // The line break ends a comment.
    let filter = match query.filter.trim() {
        "" => String::new(),
        filter => format!("{filter}\n"),
    };
    let mut statement = format!("db.getCollection({}).find({filter})", quoted(collection));
    let mut order = vec![];
    if let Some(sort) = &query.sort {
        if sort.column == value::OTHERS {
            return Err(Error::Unsupported(
                "This column holds what the others do not have: it is not a field to sort by."
                    .into(),
            ));
        }
        if !find::is_plain(&sort.column) {
            return Err(Error::Unsupported(format!(
                "MongoDB cannot sort by \"{}\": the name of this field has a dot, starts with $, or is empty.",
                sort.column
            )));
        }
        let direction = if sort.descending { -1 } else { 1 };
        order.push(format!("{}: {direction}", quoted(&sort.column)));
    }
    if has_key && query.sort.as_ref().is_none_or(|sort| sort.column != "_id") {
        order.push("\"_id\": 1".into());
    }
    if !order.is_empty() {
        statement.push_str(&format!(".sort({{ {} }})", order.join(", ")));
    }
    if query.limit != ALL_ROWS {
        if query.offset > 0 {
            statement.push_str(&format!(".skip({})", query.offset));
        }
        statement.push_str(&format!(".limit({})", query.limit));
    }
    Ok(statement)
}

fn count(collection: &str, filter: &str) -> Result<String> {
    parse::filter(filter)?;
    // The line break ends a comment.
    let filter = match filter.trim() {
        "" => String::new(),
        filter => format!("{filter}\n"),
    };
    let collection = quoted(collection);
    Ok(format!(
        "db.getCollection({collection}).countDocuments({filter})"
    ))
}

fn collection(found: &Document) -> Option<Node> {
    let name = found.get_str("name").ok()?;
    // Where the server keeps views and time series.
    if name.starts_with("system.") {
        return None;
    }
    let (kind, detail) = match found.get_str("type").ok()? {
        "view" => (NodeKind::View, None),
        "timeseries" => (NodeKind::Table, Some("time series".into())),
        _ => (NodeKind::Table, None),
    };
    Some(node(kind, name.into(), detail))
}

fn node(kind: NodeKind, name: String, detail: Option<String>) -> Node {
    Node { kind, name, detail }
}

/// Database and collection.
fn table_path(path: &[String]) -> Result<(&str, &str)> {
    match path {
        [database, collection] => Ok((database, collection)),
        _ => Err(Error::Unsupported("this is not a collection".into())),
    }
}

fn no_types() -> Error {
    Error::Unsupported(
        "Rowdeo only changes the documents of MongoDB from their own tab, which knows their types"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use rowdeo_core::Sort;

    use super::*;

    #[test]
    fn selects_only_what_is_asked() {
        let sort = |column: &str| {
            Some(Sort {
                column: column.into(),
                descending: true,
            })
        };
        let mut query = TableQuery {
            path: vec![],
            filter: " ".into(),
            sort: None,
            limit: 10,
            offset: 0,
        };
        let text = |query: &TableQuery, has_key| select("a\"b", query, has_key).unwrap();
        assert_eq!(
            count("a\"b", "{ x: 1 } // note").unwrap(),
            "db.getCollection(\"a\\\"b\").countDocuments({ x: 1 } // note\n)"
        );
        assert!(count("a", "{}) x(").is_err());
        assert_eq!(
            text(&query, true),
            r#"db.getCollection("a\"b").find().sort({ "_id": 1 }).limit(10)"#
        );
        (query.filter, query.sort, query.offset) = ("{ x: 1 } // note".into(), sort("é"), 5);
        assert_eq!(
            text(&query, true),
            "db.getCollection(\"a\\\"b\").find({ x: 1 } // note\n).sort({ \"é\": -1, \"_id\": 1 }).skip(5).limit(10)"
        );
        (query.limit, query.sort) = (ALL_ROWS, sort("_id"));
        assert_eq!(
            text(&query, false),
            "db.getCollection(\"a\\\"b\").find({ x: 1 } // note\n).sort({ \"_id\": -1 })"
        );
        for column in ["a.b", "$a", "", value::OTHERS] {
            query.sort = sort(column);
            assert!(select("t", &query, false).is_err());
        }
        (query.sort, query.filter) = (None, "{}).sort({ a: 1 }".into());
        assert!(select("t", &query, false).is_err());
    }
}
