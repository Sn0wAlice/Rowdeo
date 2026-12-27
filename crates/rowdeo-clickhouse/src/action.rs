//! Renames, empties and drops a table or a view.

use rowdeo_core::{Action, Actions, NodeKind, Planned};

use crate::quote;

pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table, NodeKind::View, NodeKind::MaterializedView],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View, NodeKind::MaterializedView],
};

pub fn plan(database: &str, table: &str, kind: NodeKind, action: &Action) -> Planned {
    const CLUSTER: &str = "On a cluster, this acts on the server of this connection.";
    let place = quote(database);
    let table = format!("{place}.{}", quote(table));
    match action {
        Action::Rename { name } => Planned::new(
            format!("RENAME TABLE {table} TO {place}.{}", quote(name)),
            &[
                "Views that use the old name stop working. Materialized ones that read it get no new rows, without an error, and those that fill it make inserts fail.",
                "ClickHouse does not check any of this.",
                CLUSTER,
            ],
        ),
        Action::Empty => Planned::new(
            format!("TRUNCATE TABLE {table}"),
            &[
                "Materialized views keep the rows they made from it.",
                "On a replicated table, the rows go from every replica.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Views that use it stop working, and materialized ones that fill it make inserts fail. ClickHouse does not check.",
                CLUSTER,
            ],
        ),
        Action::Drop if kind == NodeKind::MaterializedView => Planned::new(
            format!("DROP VIEW {table}"),
            &[
                "The rows it keeps go with it, unless it writes them in a table of its own choice (TO).",
                CLUSTER,
            ],
        ),
        Action::Drop => Planned::new(
            format!("DROP VIEW {table}"),
            &[
                "Other views that use it stop working, and ClickHouse does not check.",
                CLUSTER,
            ],
        ),
    }
}
