use std::collections::HashMap;

use nativeclick::{Client, QueryOptions, Value};
use rowdeo_core::{
    Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field, Overview},
    relations::{self, Identifier},
    size_text,
};

use crate::read;

pub async fn databases(client: &Client) -> Result<Vec<Node>> {
    let sql = "SELECT name, '' FROM system.databases
        WHERE lower(name) != 'information_schema' ORDER BY name";
    // Only what is stored here: asking every table would also ask the remote ones. An account
    // may not be allowed to read this.
    let sizes = "SELECT database, toString(sum(bytes_on_disk)) FROM system.parts
        WHERE active GROUP BY database";
    let sizes: HashMap<_, _> = text_pairs(client, sizes)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut databases = nodes(client, sql, |_| (NodeKind::Database, None)).await?;
    for node in &mut databases {
        let bytes = sizes.get(&node.name).and_then(|bytes| bytes.parse().ok());
        node.detail = size_text(None, bytes);
    }
    Ok(databases)
}

pub async fn tables(client: &Client, database: &str) -> Result<Vec<Node>> {
    let client = client.with_options(QueryOptions::new().param_string("database", database));
    // `.inner` tables hold the data of materialized views.
    let sql = "SELECT name,
            concat(engine, ' ', ifNull(toString(total_rows), '?'), ' ',
                ifNull(toString(total_bytes), '?'))
        FROM system.tables
        WHERE database = {database:String} AND NOT is_temporary AND NOT startsWith(name, '.inner')
        ORDER BY name";
    nodes(&client, sql, |text| {
        let mut words = text.split(' ');
        let engine = words.next().unwrap_or_default();
        let mut number = || words.next().and_then(|word| word.parse().ok());
        let size = size_text(number(), number());
        match engine {
            "View" => (NodeKind::View, None),
            "MaterializedView" => (NodeKind::MaterializedView, size),
            _ => (
                NodeKind::Table,
                Some(size.map_or(engine.to_owned(), |size| format!("{size}, {engine}"))),
            ),
        }
    })
    .await
}

/// The expression the table is sorted by, as SQL; empty when there is none.
pub async fn sorting_key(client: &Client, database: &str, table: &str) -> Result<String> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT sorting_key, '' FROM system.tables
        WHERE database = {database:String} AND name = {table:String}";
    let mut keys = text_pairs(&client.with_options(options), sql).await?;
    Ok(keys.pop().map(|(key, _)| key).unwrap_or_default())
}

/// The statement that makes a table or a view, where the server hides the passwords.
pub async fn definition(client: &Client, database: &str, table: &str) -> Result<Option<String>> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT create_table_query, '' FROM system.tables
        WHERE database = {database:String} AND name = {table:String}";
    let mut found = text_pairs(&client.with_options(options), sql).await?;
    Ok(found.pop().map(|(sql, _)| sql))
}

/// Neither a view, a dictionary nor a table of the server itself.
pub async fn accepts_rows(client: &Client, database: &str, table: &str) -> Result<bool> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT engine, '' FROM system.tables
        WHERE database = {database:String} AND name = {table:String}
            AND engine NOT LIKE '%View' AND engine != 'Dictionary' AND database != 'system'";
    let found = text_pairs(&client.with_options(options), sql).await?;
    Ok(!found.is_empty())
}

pub async fn columns(client: &Client, database: &str, table: &str) -> Result<Vec<Node>> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT name, type FROM system.columns
        WHERE database = {database:String} AND table = {table:String} ORDER BY position";
    nodes(&client.with_options(options), sql, |type_name| {
        (NodeKind::Column, Some(type_name))
    })
    .await
}

/// Names and types of the columns a query can read.
pub async fn readable_columns(
    client: &Client,
    database: &str,
    table: &str,
) -> Result<Vec<(String, String)>> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT name, type FROM system.columns
        WHERE database = {database:String} AND table = {table:String}
            AND default_kind != 'EPHEMERAL' ORDER BY position";
    text_pairs(&client.with_options(options), sql).await
}

/// There are no foreign keys: only names can suggest a link.
pub async fn relations(client: &Client, path: &[String]) -> Result<Vec<Relation>> {
    let (database, table) = crate::table_path(path)?;
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = r"SELECT table, concat(name, '\0', type) FROM system.columns
        WHERE database = {database:String} AND lower(name) LIKE '%id'
            AND default_kind != 'EPHEMERAL'
            AND (table = {table:String} OR table IN (SELECT name FROM system.tables
                WHERE database = {database:String} AND engine NOT LIKE '%View'
                    AND NOT is_temporary AND NOT startsWith(name, '.inner')))
        ORDER BY table, position";
    let found = text_pairs(&client.with_options(options), sql).await?;
    let identifiers = found.into_iter().filter_map(|(table, column)| {
        let (column, type_name) = column.split_once('\0')?;
        Some(Identifier {
            table,
            column: column.into(),
            type_name: type_name.into(),
        })
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(relations::relations(path, &[], &identifiers))
}

pub async fn overview(client: &Client, path: &[String]) -> Result<Overview> {
    let [database] = path else {
        return Err(Error::Unsupported("this is not a database".into()));
    };
    let client = client.with_options(QueryOptions::new().param_string("database", database));
    let sql = r"SELECT table, concat(name, '\0', type, '\0', toString(is_in_primary_key))
        FROM system.columns
        WHERE database = {database:String} AND table IN (SELECT name FROM system.tables
            WHERE database = {database:String} AND engine NOT LIKE '%View'
                AND NOT is_temporary AND NOT startsWith(name, '.inner'))
        ORDER BY table, position";
    let rows = text_pairs(&client, sql).await?.into_iter();
    let rows = rows.filter_map(|(table, column)| {
        let mut parts = column.split('\0').map(str::to_owned);
        let field = Field {
            name: parts.next()?,
            type_name: parts.next()?,
            key: parts.next()? == "1",
        };
        Some((table, field))
    });
    Ok(Overview {
        tables: diagram::tables(path, rows),
        ..Overview::default()
    })
}

/// What the server knows of a table without reading it.
pub struct Size {
    pub rows: Option<u64>,
    pub bytes: Option<u64>,
    /// It can pick rows at random.
    pub sampled: bool,
}

pub async fn size(client: &Client, database: &str, table: &str) -> Result<Size> {
    let options = QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table);
    let sql = "SELECT concat(ifNull(toString(total_rows), '?'), ' ',
            ifNull(toString(total_bytes), '?')), sampling_key FROM system.tables
        WHERE database = {database:String} AND name = {table:String}";
    let mut found = text_pairs(&client.with_options(options), sql).await?;
    let (numbers, key) = found.pop().unwrap_or_default();
    let mut numbers = numbers.split(' ').map(|number| number.parse().ok());
    Ok(Size {
        rows: numbers.next().flatten(),
        bytes: numbers.next().flatten(),
        sampled: !key.is_empty(),
    })
}

/// `sql` returns a name, then a text that tells the kind and the detail.
async fn nodes(
    client: &Client,
    sql: &str,
    describe: impl Fn(String) -> (NodeKind, Option<String>),
) -> Result<Vec<Node>> {
    let rows = text_pairs(client, sql).await?;
    let node = |(name, text)| {
        let (kind, detail) = describe(text);
        Node { kind, name, detail }
    };
    Ok(rows.into_iter().map(node).collect())
}

/// Rows whose columns are all of type String, each with a name of its own.
pub async fn rows(client: &Client, sql: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = vec![];
    for block in read(client, sql).await? {
        let start = rows.len();
        for column in block.column_data.into_values() {
            for (at, value) in column.into_iter().enumerate() {
                if rows.len() == start + at {
                    rows.push(vec![]);
                }
                rows[start + at].push(text(value));
            }
        }
    }
    Ok(rows)
}

/// The first two columns, both of type String.
pub async fn text_pairs(client: &Client, sql: &str) -> Result<Vec<(String, String)>> {
    let pairs = rows(client, sql).await?.into_iter().filter_map(|row| {
        let mut cells = row.into_iter();
        Some((cells.next()?, cells.next()?))
    });
    Ok(pairs.collect())
}

/// What the user may do, with all the roles that a session can take. One line per statement.
pub async fn grants(client: &Client) -> Result<Vec<String>> {
    let mut grants = vec![];
    for block in read(client, "SHOW GRANTS FINAL").await? {
        grants.extend(block.column_data.into_values().flatten().map(text));
    }
    Ok(grants)
}

fn text(value: Value) -> String {
    match value {
        Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        other => other.to_string(),
    }
}
