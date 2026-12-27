//! Renames, empties and drops a table or a view.

use rowdeo_core::{Action, Actions, NodeKind, Planned};

use crate::quote;

pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table, NodeKind::View],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View],
};

pub fn plan(schema: &str, relation: &str, kind: NodeKind, action: &Action) -> Planned {
    const NOT_CHECKED: &str = "Views that use it stop working, and DuckDB does not check.";
    let table = format!("{}.{}", quote(schema), quote(relation));
    let what = match kind {
        NodeKind::View => "VIEW",
        _ => "TABLE",
    };
    match action {
        Action::Rename { name } => Planned::new(
            format!("ALTER {what} {table} RENAME TO {}", quote(name)),
            &[
                "Views that use the old name stop working, and DuckDB does not check.",
                "DuckDB refuses if an index or a foreign key depends on it.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("TRUNCATE {table}"),
            &["DuckDB refuses if rows of another table refer to it."],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Its indexes go with it.",
                NOT_CHECKED,
                "DuckDB refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop => Planned::new(format!("DROP VIEW {table}"), &[NOT_CHECKED]),
    }
}
