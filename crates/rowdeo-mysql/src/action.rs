//! Renames, empties and drops a table or a view. Each of these statements commits by itself.

use rowdeo_core::{Action, Actions, NodeKind, Planned, Result};

use crate::{client::Client, quote};

/// For the products whose tests run `check_actions`.
pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table, NodeKind::View],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View],
};

pub fn plan(database: &str, table: &str, kind: NodeKind, action: &Action) -> Planned {
    const NOT_CHECKED: &str =
        "Views, triggers and routines that use it stop working, and the server does not check.";
    let place = quote(database);
    let table = format!("{place}.{}", quote(table));
    match action {
        Action::Rename { name } => Planned::new(
            format!("RENAME TABLE {table} TO {place}.{}", quote(name)),
            &[
                "Foreign keys follow. Views and routines that use the old name stop working, and the server does not check.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("TRUNCATE TABLE {table}"),
            &[
                "Automatic numbers start again from 1. DELETE triggers do not run.",
                "The server refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("DROP TABLE {table}"),
            &[
                "Its indexes and triggers go with it.",
                NOT_CHECKED,
                "The server refuses if a foreign key of another table refers to it.",
            ],
        ),
        Action::Drop => Planned::new(format!("DROP VIEW {table}"), &[NOT_CHECKED]),
    }
}

pub async fn run(client: &mut Client, sql: &str) -> Result<()> {
    client
        .run("SET SESSION lock_wait_timeout = 10", &[])
        .await?;
    client.run(sql, &[]).await.map(drop)
}

/// The next automatic number is in the statement of a table, and changes with its rows.
pub fn without_counter(definition: &str) -> String {
    const COUNTER: &str = " AUTO_INCREMENT=";
    // The options are on the last line that starts with `)`. A default or a comment before it
    // may hold the same words.
    let options = definition.rfind("\n) ").unwrap_or(definition.len());
    let (body, options) = definition.split_at(options);
    match options.split_once(COUNTER) {
        // A comment of the table comes after it.
        Some((before, after)) if !before.contains('\'') => {
            let after = after.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{body}{before}{after}")
        }
        _ => definition.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_the_counter_only() {
        let made = |options: &str| {
            format!(
                "CREATE TABLE `t` (\n  `a` int COMMENT ' AUTO_INCREMENT=3'\n) ENGINE=InnoDB{options}"
            )
        };
        let after = " DEFAULT CHARSET=utf8mb4 COMMENT=' AUTO_INCREMENT=5'";
        assert_eq!(
            without_counter(&made(&format!(" AUTO_INCREMENT=12{after}"))),
            made(after)
        );
        assert_eq!(without_counter(&made(after)), made(after));
        assert_eq!(without_counter("CREATE VIEW v"), "CREATE VIEW v");
    }
}
