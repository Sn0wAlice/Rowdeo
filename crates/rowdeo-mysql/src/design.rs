//! Reads a table for the form, and writes the statement that changes it: a single one, since each
//! commits by itself.

use rowdeo_core::{
    Changes, Design, Editor, Error, Field, Part, PartKind, Result, Work, ddl,
    design::{names, operand},
    lex::{Kind, Token, tokens},
};

use crate::{DIALECT, client::Client, quote, split};

const PARTS: &[PartKind] = &[
    PartKind::Primary,
    PartKind::Unique,
    PartKind::Foreign,
    PartKind::Check,
    PartKind::Index,
];

/// For the products whose tests run `check_design`.
pub const EDITOR: Option<Editor> = Some(Editor {
    columns: true,
    nullable: true,
    automatic: true,
    automatic_later: true,
    create: PARTS,
    alter: PARTS,
    // It is the same as a unique key.
    unique_index: false,
    descending: true,
    extras: true,
    methods: &[],
    rules: &["CASCADE", "SET NULL", "RESTRICT"],
    types: &[
        "int",
        "bigint",
        "varchar(255)",
        "text",
        "boolean",
        "decimal(12, 2)",
        "double",
        "date",
        "datetime",
        "timestamp",
        "json",
        "blob",
    ],
});

pub fn read(definition: &str, database: &str) -> Result<Design> {
    // A check next to a column belongs to it (MariaDB).
    let mut design = ddl::design(&split::statements(definition), DIALECT, true)?;
    for part in &mut design.parts {
        if part.to.len() == 1 {
            part.to.insert(0, database.to_owned());
        }
    }
    Ok(design)
}

/// MySQL wants parentheses around an expression, but not around a value nor the current time.
fn default(value: &str) -> String {
    let code: Vec<_> = tokens(value, DIALECT).filter(Token::is_code).collect();
    let is_value = match &*code {
        // `CURRENT_TIMESTAMP(3)`
        [now, ..] if now.is(&["CURRENT_TIMESTAMP", "NOW", "LOCALTIME", "LOCALTIMESTAMP"]) => true,
        // `b'101'`
        [word, text] => word.kind == Kind::Word && text.kind == Kind::Text,
        _ => false,
    };
    match is_value {
        true => value.to_owned(),
        false => operand(value, DIALECT),
    }
}

fn column(field: &Field, was: Option<&Field>) -> String {
    let mut sql = format!("{} {}", quote(&field.name), field.type_name);
    sql.push_str(if field.nullable { " NULL" } else { " NOT NULL" });
    if let Some(value) = &field.default {
        // What the server wrote is right as it is.
        let is_same = was.is_some_and(|was| was.default.as_ref() == Some(value));
        let value = if is_same {
            value.clone()
        } else {
            default(value)
        };
        sql.push_str(&format!(" DEFAULT {value}"));
    }
    if field.automatic {
        sql.push_str(" AUTO_INCREMENT");
    }
    if let Some(other) = &field.other {
        sql.push_str(&format!(" {other}"));
    }
    sql
}

fn part(part: &Part) -> String {
    if part.kind != PartKind::Index {
        return part.constraint(quote, |to| {
            to.iter()
                .map(|name| quote(name))
                .collect::<Vec<_>>()
                .join(".")
        });
    }
    let name = match &*part.name {
        "" => String::new(),
        name => format!("{} ", quote(name)),
    };
    format!("INDEX {name}({})", part.list(quote))
}

pub fn plan(database: &str, table: &str, changes: &Changes, create: bool) -> Result<Work> {
    let table = names(&[database.to_owned(), table.to_owned()], quote).replacen(", ", ".", 1);
    if create {
        let lines = changes.added.iter().map(|field| column(field, None));
        let lines: Vec<_> = lines.chain(changes.parts.iter().map(part)).collect();
        let lines = lines.join(",\n    ");
        let sql = format!("CREATE TABLE {table} (\n    {lines}\n) CHARACTER SET utf8mb4");
        return Ok(Work::whole(vec![sql], ""));
    }
    let mut first = vec![];
    let mut clauses = vec![];
    for dropped in &changes.dropped_parts {
        let name = quote(&dropped.name);
        let clause = match dropped.kind {
            PartKind::Primary => "DROP PRIMARY KEY".into(),
            PartKind::Unique | PartKind::Index => format!("DROP INDEX {name}"),
            PartKind::Check => format!("DROP CONSTRAINT {name}"),
            PartKind::Foreign => format!("DROP FOREIGN KEY {name}"),
        };
        let is_again = dropped.kind == PartKind::Foreign
            && changes.parts.iter().any(|part| part.name == dropped.name);
        // The server does not take the same name again in one statement.
        if is_again { &mut first } else { &mut clauses }.push(clause);
    }
    for field in &changes.dropped {
        clauses.push(format!("DROP COLUMN {}", quote(&field.name)));
    }
    for (old, new) in &changes.renamed {
        let is_changed = changes.changed.iter().any(|(_, field)| field.name == *new);
        if !is_changed {
            clauses.push(format!("RENAME COLUMN {} TO {}", quote(old), quote(new)));
        }
    }
    for (old, new) in &changes.changed {
        let renamed = changes.renamed.iter().find(|(_, name)| *name == new.name);
        let was = renamed.map_or(&new.name, |(old, _)| old);
        let column = column(new, Some(old));
        clauses.push(format!("CHANGE COLUMN {} {column}", quote(was)));
    }
    for field in &changes.added {
        clauses.push(format!("ADD COLUMN {}", column(field, None)));
    }
    clauses.extend(changes.parts.iter().map(|new| format!("ADD {}", part(new))));
    let statements = [first, clauses]
        .into_iter()
        .filter(|clauses| !clauses.is_empty());
    let statements: Vec<_> = statements
        .map(|clauses| format!("ALTER TABLE {table}\n    {}", clauses.join(",\n    ")))
        .collect();
    let mut work = Work {
        all_or_nothing: statements.len() == 1,
        statements,
        ..Work::default()
    };
    if !(changes.dropped.is_empty() && changes.renamed.is_empty()) {
        work.note("Views, triggers and routines that use the old name of a column, or one that goes, stop working. The server does not check.");
    }
    work.note("On a big table this may take long: the server may copy it all, and hold back those who write meanwhile.");
    if !changes.parts.is_empty() {
        work.note("The rows that are there must respect new keys and checks.");
    }
    Ok(work)
}

pub async fn run(client: &mut Client, work: &Work) -> Result<(usize, Option<Error>)> {
    client
        .run(
            // Otherwise a value that does not fit may be cut without an error.
            "SET SESSION lock_wait_timeout = 10,
                sql_mode = CONCAT(@@sql_mode, ',STRICT_ALL_TABLES')",
            &[],
        )
        .await?;
    for (index, statement) in work.statements.iter().enumerate() {
        if let Err(error) = client.run(statement, &[]).await {
            return Ok((index, Some(error)));
        }
    }
    Ok((work.statements.len(), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encloses_only_what_needs_it() {
        for same in [
            "1",
            "-1.5",
            "'x'",
            "b'101'",
            "NOW(3)",
            "CURRENT_TIMESTAMP",
            "(uuid())",
        ] {
            assert_eq!(default(same), same);
        }
        assert_eq!(default("uuid()"), "(uuid())");
    }
}
