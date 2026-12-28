//! Renames, empties and drops a table or a view.

use rowdeo_core::{Action, Actions, Error, NodeKind, Planned, Result};

use crate::{Path, client::Client};

/// The server would rename a view, but keep the old name in its text: Microsoft advises against it.
pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View],
};

const LONGEST: usize = 128;

pub fn plan(path: Path<'_>, kind: NodeKind, action: &Action) -> Result<Planned> {
    const NOT_CHECKED: &str = "Views and procedures that use it stop working. The server only checks those WITH SCHEMABINDING.";
    let table = path.name();
    let text = |text: &str| format!("N'{}'", text.replace('\'', "''"));
    Ok(match action {
        Action::Rename { name } if name.encode_utf16().count() > LONGEST => {
            return Err(Error::Unsupported(format!(
                "SQL Server keeps {LONGEST} characters of a name at most: this one is too long."
            )));
        }
        // The new name is one name, whatever it holds: it takes no brackets.
        Action::Rename { name } => Planned::new(
            format!(
                "EXEC sys.sp_rename {}, {}, N'OBJECT'",
                text(&table),
                text(name)
            ),
            &[
                "Foreign keys follow. Views, procedures and queries that use the old name stop working.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("TRUNCATE TABLE {table}"),
            &[
                "Identity columns start again from their first number. DELETE triggers do not run.",
                "SQL Server refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Its indexes, triggers and permissions go with it.",
                NOT_CHECKED,
                "SQL Server refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop => Planned::new(
            format!("DROP VIEW {table}"),
            &["Its permissions go with it.", NOT_CHECKED],
        ),
    })
}

pub async fn run(client: &mut Client, sql: &str) -> Result<()> {
    // In a batch: `run` would only set it for its own statement.
    client.execute("SET LOCK_TIMEOUT 10000").await?;
    client.run(sql, &[]).await.map(drop)
}
