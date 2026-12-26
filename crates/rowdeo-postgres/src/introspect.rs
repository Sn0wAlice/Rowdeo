//! Catalog queries behind the tree view: database > schema > tables and views > columns.

use rowdeo_core::{Node, NodeKind, Result};
use tokio_postgres::{Client, types::ToSql};

use crate::error;

/// `sql` returns the name, the detail and the `relkind` (empty when `kind` is known).
async fn nodes(
    client: &Client,
    kind: NodeKind,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Vec<Node>> {
    let rows = client.query(sql, params).await.map_err(error)?;
    let nodes = rows.iter().map(|row| Node {
        kind: match row.get(2) {
            "v" => NodeKind::View,
            "m" => NodeKind::MaterializedView,
            _ => kind,
        },
        name: row.get(0),
        detail: row.get(1),
    });
    Ok(nodes.collect())
}

pub async fn databases(client: &Client) -> Result<Vec<Node>> {
    let sql = "SELECT datname::text, NULL::text, ''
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

/// Partitions are left out: their parent table shows their rows.
pub async fn relations(client: &Client, schema: &str) -> Result<Vec<Node>> {
    let sql = "SELECT c.relname::text, NULL::text, c.relkind::text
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
