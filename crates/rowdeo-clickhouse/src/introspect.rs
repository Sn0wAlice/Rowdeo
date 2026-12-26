use nativeclick::{Client, QueryOptions, Value};
use rowdeo_core::{Node, NodeKind, Result};

use crate::read;

pub async fn databases(client: &Client) -> Result<Vec<Node>> {
    let sql = "SELECT name, '' FROM system.databases
        WHERE lower(name) != 'information_schema' ORDER BY name";
    nodes(client, sql, |_| (NodeKind::Database, None)).await
}

pub async fn tables(client: &Client, database: &str) -> Result<Vec<Node>> {
    let client = client.with_options(QueryOptions::new().param_string("database", database));
    // `.inner` tables hold the data of materialized views.
    let sql = "SELECT name, engine FROM system.tables
        WHERE database = {database:String} AND NOT is_temporary AND NOT startsWith(name, '.inner')
        ORDER BY name";
    nodes(&client, sql, |engine| match &*engine {
        "View" => (NodeKind::View, None),
        "MaterializedView" => (NodeKind::MaterializedView, None),
        _ => (NodeKind::Table, Some(engine)),
    })
    .await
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

/// The first two columns, both of type String.
pub async fn text_pairs(client: &Client, sql: &str) -> Result<Vec<(String, String)>> {
    let mut pairs = vec![];
    for block in read(client, sql).await? {
        let mut columns = block.column_data.into_values();
        if let (Some(first), Some(second)) = (columns.next(), columns.next()) {
            pairs.extend(
                first
                    .into_iter()
                    .map(text)
                    .zip(second.into_iter().map(text)),
            );
        }
    }
    Ok(pairs)
}

fn text(value: Value) -> String {
    match value {
        Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        other => other.to_string(),
    }
}
