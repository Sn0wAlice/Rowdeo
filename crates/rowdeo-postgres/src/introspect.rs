//! Catalog queries behind the tree view: database > schema > tables and views > columns.

use rowdeo_core::{Editing, Node, NodeKind, Result, size_text};
use tokio_postgres::{Client, Row, types::ToSql};

use crate::error;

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

pub async fn databases(client: &Client) -> Result<Vec<Node>> {
    let sql = "SELECT datname::text, NULL::text, '', NULL::int8, pg_catalog.pg_database_size(oid)
        FROM pg_catalog.pg_database
        WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT')
        ORDER BY datname";
    nodes(client, NodeKind::Database, sql, &[]).await
}

/// System schemas are left out.
pub async fn schemas(client: &Client) -> Result<Vec<Node>> {
    let sql = r"SELECT nspname::text, NULL::text, ''
        FROM pg_catalog.pg_namespace
        WHERE nspname NOT LIKE 'pg\_%' AND nspname <> 'information_schema'
        ORDER BY nspname";
    nodes(client, NodeKind::Schema, sql, &[]).await
}

/// Partitions are left out: their parent table shows their rows. The number of rows is the
/// server's estimate, unknown (-1) until its first ANALYZE.
pub async fn relations(client: &Client, schema: &str) -> Result<Vec<Node>> {
    let sql = "SELECT c.relname::text, NULL::text, c.relkind::text,
            CASE WHEN c.relkind IN ('r', 'p', 'm') THEN c.reltuples::int8 END,
            CASE WHEN c.relkind IN ('r', 'm') THEN pg_catalog.pg_total_relation_size(c.oid) END
        FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') AND NOT c.relispartition
        ORDER BY c.relname";
    nodes(client, NodeKind::Table, sql, &[&schema]).await
}

pub async fn columns(client: &Client, schema: &str, relation: &str) -> Result<Vec<Node>> {
    let sql = "SELECT a.attname::text,
            pg_catalog.format_type(a.atttypid, a.atttypmod)
                || CASE WHEN a.attnotnull THEN ' not null' ELSE '' END,
            ''
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
        ORDER BY a.attnum";
    nodes(client, NodeKind::Column, sql, &[&schema, &relation]).await
}

/// Names of its columns, in order; empty without a primary key.
pub async fn primary_key(client: &Client, schema: &str, relation: &str) -> Result<Vec<String>> {
    let sql = "SELECT a.attname::text
        FROM pg_catalog.pg_index i
        JOIN pg_catalog.pg_class c ON c.oid = i.indrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        CROSS JOIN unnest(i.indkey::int2[]) WITH ORDINALITY k (attnum, position)
        JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum
        WHERE i.indisprimary AND n.nspname = $1 AND c.relname = $2
        ORDER BY k.position";
    let rows = client.query(sql, &[&schema, &relation]).await;
    Ok(rows.map_err(error)?.iter().map(|row| row.get(0)).collect())
}

/// Views are left out, even those the server could write through.
pub async fn editing(client: &Client, schema: &str, relation: &str) -> Result<Editing> {
    let key = primary_key(client, schema, relation).await?;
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
    Ok(Editing {
        insert: insert.map_err(error)?.get(0),
        key,
        automatic: automatic
            .map_err(error)?
            .iter()
            .map(|row| row.get(0))
            .collect(),
    })
}
