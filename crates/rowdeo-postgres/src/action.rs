//! Renames, empties and drops a table or a view.

use rowdeo_core::{Action, Actions, Error, NodeKind, Planned, Result, finish};

use crate::{Connector, execution::PostgresExecution, qualified, quote};

/// For the products whose tests run `check_actions`.
pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table, NodeKind::View, NodeKind::MaterializedView],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View, NodeKind::MaterializedView],
};

/// The server cuts longer names and only says so in a notice.
const LONGEST: usize = 63;

pub fn plan(schema: &str, relation: &str, kind: NodeKind, action: &Action) -> Result<Planned> {
    let table = qualified(schema, relation);
    let what = match kind {
        NodeKind::View => "VIEW",
        NodeKind::MaterializedView => "MATERIALIZED VIEW",
        _ => "TABLE",
    };
    Ok(match action {
        Action::Rename { name } if name.len() > LONGEST => {
            return Err(Error::Unsupported(format!(
                "PostgreSQL keeps {LONGEST} bytes of a name at most: this one is too long."
            )));
        }
        Action::Rename { name } => Planned::new(
            format!("ALTER {what} {table} RENAME TO {}", quote(name)),
            &[
                "Views and foreign keys follow. Functions and queries that use the old name stop working.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("TRUNCATE TABLE {table}"),
            &[
                "The rows of its partitions, and of the tables that inherit from it, go too. DELETE triggers do not run.",
                "Identity columns go on from their last number.",
                "PostgreSQL refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Its partitions, indexes, triggers and privileges go with it.",
                "PostgreSQL refuses if a view or a foreign key depends on it.",
            ],
        ),
        Action::Drop => Planned::new(
            format!("DROP {what} {table}"),
            &[
                "Its privileges go with it.",
                "PostgreSQL refuses if another view depends on it.",
            ],
        ),
    })
}

pub async fn run(connector: &Connector, database: &str, sql: &str) -> Result<()> {
    let connection = connector.connect(Some(database)).await?;
    let mut execution = PostgresExecution::new(connection, connector.clone());
    finish(&mut execution, "SET lock_timeout = '10s'").await?;
    finish(&mut execution, sql).await
}
