//! Catalog queries behind the tree view: database > schema > tables and views > columns.

use rowdeo_core::{
    Editing, Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field, Overview},
    relations::{self, ForeignKey, Identifier},
    size_text,
};
use tokio_postgres::{Client, Row, types::ToSql};

use crate::{
    error,
    products::{Flavor, OVERVIEW, PRIMARY_KEY},
};

/// `sql` returns the name, the detail and the `relkind` (empty when `kind` is known), then
/// optionally the numbers of rows and bytes.
async fn nodes(
    client: &Client,
    kind: NodeKind,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Vec<Node>> {
    let rows = client.query(sql, params).await.map_err(error)?;
    let number = |row: &Row, i| -> Option<u64> {
        let value: Option<i64> = row.try_get(i).ok()?;
        value?.try_into().ok()
    };
    let nodes = rows.iter().map(|row| Node {
        kind: match row.get(2) {
            "v" => NodeKind::View,
            "m" => NodeKind::MaterializedView,
            _ => kind,
        },
        name: row.get(0),
        detail: row
            .get::<_, Option<String>>(1)
            .or_else(|| size_text(number(row, 3), number(row, 4))),
    });
    Ok(nodes.collect())
}

pub async fn databases(client: &Client, flavor: &Flavor) -> Result<Vec<Node>> {
    nodes(client, NodeKind::Database, flavor.databases, &[]).await
}

pub async fn schemas(client: &Client, flavor: &Flavor) -> Result<Vec<Node>> {
    nodes(client, NodeKind::Schema, flavor.schemas, &[]).await
}

pub async fn tables(client: &Client, flavor: &Flavor, schema: &str) -> Result<Vec<Node>> {
    nodes(client, NodeKind::Table, flavor.relations, &[&schema]).await
}

pub async fn columns(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Vec<Node>> {
    let params: &[&(dyn ToSql + Sync)] = &[&schema, &relation];
    let mut columns = nodes(client, NodeKind::Column, flavor.columns, params).await?;
    let hidden = names(client, flavor.hidden, schema, relation).await?;
    columns.retain(|column| !hidden.contains(&column.name));
    Ok(columns)
}

/// Runs a query of the flavor that lists columns of a table. Nothing when it has none.
pub async fn names(
    client: &Client,
    sql: Option<&str>,
    schema: &str,
    relation: &str,
) -> Result<Vec<String>> {
    let Some(sql) = sql else { return Ok(vec![]) };
    let rows = client.query(sql, &[&schema, &relation]).await;
    Ok(rows.map_err(error)?.iter().map(|row| row.get(0)).collect())
}

/// Names of its columns, in order; empty without a primary key.
pub async fn primary_key(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Vec<String>> {
    if !flavor.edits {
        return Ok(vec![]);
    }
    let mut key = names(client, Some(PRIMARY_KEY), schema, relation).await?;
    let hidden = names(client, flavor.hidden, schema, relation).await?;
    key.retain(|name| !hidden.contains(name));
    Ok(key)
}

/// Names of the columns that keep the rows in the same order from one page to the next. Empty when
/// only the storage does.
pub async fn order(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Vec<String>> {
    let key = primary_key(client, flavor, schema, relation).await?;
    if !key.is_empty() {
        return Ok(key);
    }
    names(client, flavor.order, schema, relation).await
}

/// Views are left out, even those the server could write through.
pub async fn editing(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Editing> {
    let key = primary_key(client, flavor, schema, relation).await?;
    // Generated and identity columns, and keys with a default.
    let sql = "SELECT a.attname::text
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
            AND (a.attgenerated <> '' OR a.attidentity <> '' OR a.atthasdef AND a.attname::text = ANY($3))
        ORDER BY a.attnum";
    let automatic = client.query(sql, &[&schema, &relation, &key]).await;
    let sql = "SELECT EXISTS (
        SELECT FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'f'))";
    let insert = client.query_one(sql, &[&schema, &relation]).await;
    let insert = insert.map_err(error)?.get(0);
    Ok(Editing {
        insert,
        key,
        automatic: automatic
            .map_err(error)?
            .iter()
            .map(|row| row.get(0))
            .collect(),
        all_or_nothing: insert,
        types: vec![],
    })
}

/// The declared links of a schema: from its tables, and to them.
async fn keys(
    client: &Client,
    flavor: &Flavor,
    database: &str,
    schema: &str,
) -> Result<Vec<ForeignKey>> {
    let Some(sql) = flavor.foreign_keys else {
        return Ok(vec![]);
    };
    // The name of the key, then the schema, the table and the column on each side.
    let rows = client.query(sql, &[&schema]).await.map_err(error)?;
    Ok(relations::foreign_keys(rows.iter().map(|row| {
        let table = |i| vec![database.to_owned(), row.get(i), row.get(i + 1)];
        let key = ForeignKey {
            from: table(1),
            columns: vec![row.get(3)],
            to: table(4),
            others: vec![row.get(6)],
        };
        (row.get(0), key)
    })))
}

pub async fn overview(client: &Client, flavor: &Flavor, path: &[String]) -> Result<Overview> {
    let [database, schema] = path else {
        return Err(Error::Unsupported("this is not a schema".into()));
    };
    let rows = client.query(OVERVIEW, &[&schema]).await.map_err(error)?;
    let rows = rows.iter().map(|row| {
        let field = Field {
            name: row.get(1),
            type_name: row.get(2),
            key: row.get(3),
        };
        (row.get(0), field)
    });
    Ok(Overview {
        tables: diagram::tables(path, rows),
        keys: keys(client, flavor, database, schema).await?,
        ..Overview::default()
    })
}

/// The links of the table at `path`: database, schema and name.
pub async fn relations(
    client: &Client,
    flavor: &Flavor,
    path: &[String; 3],
) -> Result<Vec<Relation>> {
    let [database, schema, relation] = path;
    let keys = keys(client, flavor, database, schema).await?;
    let params: &[&(dyn ToSql + Sync)] = &[&schema, &relation];
    let rows = client.query(flavor.identifiers, params).await;
    let rows = rows.map_err(error)?;
    let identifiers = rows.iter().map(|row| Identifier {
        table: row.get(0),
        column: row.get(1),
        type_name: row.get(2),
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(relations::relations(path, &keys, &identifiers))
}
