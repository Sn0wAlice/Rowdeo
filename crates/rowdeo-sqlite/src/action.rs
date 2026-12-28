//! Renames, empties and drops a table or a view.

use std::time::Duration;

use rowdeo_core::{Action, Actions, Error, NodeKind, Planned, Result, finish};
use rusqlite::types::Value;

use crate::{Connection, quote, value::text};

/// SQLite cannot rename a view.
pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View],
};

pub async fn plan(
    connection: &mut dyn Connection,
    relation: &str,
    kind: NodeKind,
    action: &Action,
) -> Result<Planned> {
    let table = quote(relation);
    if kind == NodeKind::Table && !matches!(action, Action::Rename { .. }) {
        keep_others(connection, relation).await?;
    }
    Ok(match action {
        Action::Rename { name } => Planned::new(
            format!("ALTER TABLE {table} RENAME TO {}", quote(name)),
            &[
                "Views, triggers and foreign keys follow. Queries that use the old name stop working.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("DELETE FROM {table}"),
            &[
                "DELETE triggers run, if it has some.",
                "SQLite refuses if rows of another table refer to it. The file keeps its size.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Its indexes and triggers go with it.",
                "Views that use it stop working, and SQLite does not check.",
                "SQLite refuses if rows of another table refer to it.",
            ],
        ),
        Action::Drop => Planned::new(
            format!("DROP VIEW {table}"),
            &["Other views that use it stop working, and SQLite does not check."],
        ),
    })
}

/// Dropping a table deletes its rows first, and a foreign key can then delete or change those of
/// another table.
async fn keep_others(connection: &mut dyn Connection, relation: &str) -> Result<()> {
    let described = connection.describes("s.name");
    let sql = format!(
        r#"SELECT DISTINCT s.name FROM pragma_table_list s
        JOIN pragma_foreign_key_list(s.name) f
        WHERE s.schema = 'main' AND s.type = 'table' AND {described}
            AND f."table" = ?1 COLLATE NOCASE AND s.name <> ?1 COLLATE NOCASE
            AND f.on_delete IN ('CASCADE', 'SET NULL', 'SET DEFAULT')
        ORDER BY 1"#
    );
    let rows = connection
        .query(&sql, vec![Value::Text(relation.into())])
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let names: Vec<_> = rows.iter().filter_map(|row| text(&row[0])).collect();
    Err(Error::Unsupported(format!(
        "This would also delete or change rows of {}, whose foreign keys say so (ON DELETE). Rowdeo does not do that: write the SQL yourself if it is what you want.",
        names.join(", ")
    )))
}

pub async fn run(connection: &mut dyn Connection, sql: &str) -> Result<()> {
    connection.wait_for_locks(Duration::from_secs(10)).await?;
    finish(connection, sql).await
}
