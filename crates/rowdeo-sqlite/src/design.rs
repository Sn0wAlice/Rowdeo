//! Reads a table for the form, and writes the statements that change it. `ALTER TABLE` does little
//! in SQLite: for the rest, the table is made again and its rows copied, as its documentation says
//! (<https://www.sqlite.org/lang_altertable.html#otheralter>), in one transaction.

use std::time::Duration;

use rowdeo_core::{
    Applied, Changes, Design, Editor, Error, Field, Part, PartKind, Result, Work,
    ddl::{self, Clause, Item},
    design::{names, operand, with_doubt},
    lex::{Kind, Token, tokens},
};
use rusqlite::types::Value;

use crate::{Connection, introspect, quote, split, value::text};

const PARTS: &[PartKind] = &[
    PartKind::Primary,
    PartKind::Unique,
    PartKind::Foreign,
    PartKind::Check,
    PartKind::Index,
];

pub const EDITOR: Option<Editor> = Some(Editor {
    columns: true,
    nullable: true,
    // An INTEGER primary key always is.
    automatic: false,
    automatic_later: false,
    create: PARTS,
    alter: PARTS,
    unique_index: true,
    descending: true,
    extras: false,
    methods: &[],
    rules: &["CASCADE", "SET NULL", "SET DEFAULT", "RESTRICT"],
    types: &["INTEGER", "TEXT", "REAL", "NUMERIC", "BLOB", "ANY"],
});

/// A bigger table is only said to have more.
const COUNTED: i64 = 1_000_000;

const FOREIGN_KEY_CHECK: &str = "PRAGMA foreign_key_check";

/// What SQLite keeps of a table: its own statement, then its indexes and its triggers.
struct Kept {
    table: String,
    /// Kind, name, statement.
    others: Vec<(String, String, String)>,
}

async fn kept(connection: &mut dyn Connection, relation: &str) -> Result<Kept> {
    let sql = "SELECT type, name, sql FROM sqlite_schema
        WHERE tbl_name = ?1 COLLATE NOCASE AND sql IS NOT NULL
        ORDER BY type <> 'table', type, name";
    let name = vec![Value::Text(relation.into())];
    let rows = connection.query(sql, name).await?;
    let mut rows = rows
        .iter()
        .map(|row| [0, 1, 2].map(|index| text(&row[index]).unwrap_or_default()));
    let [_, _, table] = rows
        .next()
        .ok_or_else(|| Error::Unsupported("It is not there any more.".into()))?;
    Ok(Kept {
        table,
        others: rows.map(|[kind, name, sql]| (kind, name, sql)).collect(),
    })
}

pub async fn read(connection: &mut dyn Connection, relation: &str) -> Result<Design> {
    let kept = kept(connection, relation).await?;
    let indexes = kept.others.iter().map(|(_, _, sql)| &**sql);
    let statements: Vec<_> = [&*kept.table].into_iter().chain(indexes).collect();
    let design = ddl::design(&statements, split::DIALECT, false)?;
    // What the text says must be what SQLite read in it.
    let table = introspect::table(connection, relation).await?;
    let read = design.columns.iter().map(|field| &field.name);
    if !read.eq(table.columns.iter().map(|column| &column.name)) {
        return Err(Error::Unsupported(
            "Rowdeo cannot read how this table was made, so it cannot change it.".into(),
        ));
    }
    Ok(design)
}

fn column(field: &Field) -> String {
    let mut sql = quote(&field.name);
    if !field.type_name.is_empty() {
        sql.push_str(&format!(" {}", field.type_name));
    }
    if !field.nullable {
        sql.push_str(" NOT NULL");
    }
    if let Some(value) = &field.default {
        sql.push_str(&format!(" DEFAULT {}", operand(value, split::DIALECT)));
    }
    sql
}

fn constraint(part: &Part) -> String {
    part.constraint(quote, |to| names(to, quote))
}

fn index(part: &Part, relation: &str) -> Result<String> {
    if part.name.is_empty() {
        return Err(Error::Unsupported(
            "SQLite needs a name for every index.".into(),
        ));
    }
    let unique = if part.unique { "UNIQUE " } else { "" };
    let (name, table, columns) = (quote(&part.name), quote(relation), part.list(quote));
    Ok(format!(
        "CREATE {unique}INDEX {name} ON {table} ({columns})"
    ))
}

/// Whether `ALTER TABLE … ADD COLUMN` takes it: SQLite wants a value that never changes for the
/// rows that are there.
fn can_add(field: &Field) -> bool {
    let Some(value) = &field.default else {
        return field.nullable;
    };
    let code: Vec<_> = tokens(value, split::DIALECT)
        .filter(Token::is_code)
        .collect();
    let is_plain = |token: &Token<'_>| matches!(token.kind, Kind::Number | Kind::Text);
    match &*code {
        [value] => is_plain(value),
        [_, value] => value.kind == Kind::Number,
        _ => false,
    }
}

pub async fn plan(
    connection: &mut dyn Connection,
    relation: &str,
    known: &Design,
    changes: &Changes,
    create: bool,
    is_server: bool,
) -> Result<Work> {
    let table = quote(relation);
    let (indexes, constraints): (Vec<_>, Vec<_>) = changes
        .parts
        .iter()
        .partition(|part| part.kind == PartKind::Index);
    let mut statements = vec![];
    if create {
        let lines = changes.added.iter().map(column);
        let lines = lines.chain(constraints.iter().map(|part| constraint(part)));
        let lines = lines.collect::<Vec<_>>().join(",\n    ");
        statements.push(format!("CREATE TABLE {table} (\n    {lines}\n)"));
        for part in indexes {
            statements.push(index(part, relation)?);
        }
        return Ok(Work::whole(statements, "BEGIN IMMEDIATE"));
    }

    let mut dropped = changes.dropped_parts.iter();
    let is_simple = changes.changed.is_empty()
        && constraints.is_empty()
        && dropped.all(|part| part.kind == PartKind::Index)
        && changes.added.iter().all(can_add);
    let drops = changes.dropped_parts.iter();
    let drops = drops.filter(|part| part.kind == PartKind::Index);
    if !is_simple {
        if !changes.renamed.is_empty() {
            return Err(Error::Unsupported(
                "SQLite makes the table again for these changes, and cannot rename a column meanwhile. Apply the new names first, on their own.".into(),
            ));
        }
        return rebuild(connection, relation, known, changes, is_server).await;
    }

    statements.extend(drops.map(|part| format!("DROP INDEX {}", quote(&part.name))));
    let alter = |what: String| format!("ALTER TABLE {table} {what}");
    for field in &changes.dropped {
        statements.push(alter(format!("DROP COLUMN {}", quote(&field.name))));
    }
    for (old, new) in &changes.renamed {
        let (old, new) = (quote(old), quote(new));
        statements.push(alter(format!("RENAME COLUMN {old} TO {new}")));
    }
    for field in &changes.added {
        statements.push(alter(format!("ADD COLUMN {}", column(field))));
    }
    for part in indexes {
        statements.push(index(part, relation)?);
    }
    let mut work = Work::whole(statements, "BEGIN IMMEDIATE");
    if !changes.dropped.is_empty() {
        work.note("SQLite refuses if a view, a trigger, a check or a generated column uses a dropped column. It writes every row again.");
    }
    if !changes.renamed.is_empty() {
        work.note("Views, triggers and foreign keys follow a renamed column. Queries that use its old name stop working.");
    }
    Ok(work)
}

/// A line of the new table, or `None` when it goes.
fn line(text: &str, changes: &Changes, dropped: &mut Vec<Part>) -> Option<String> {
    let mut goes = |part: &Part| {
        let found = dropped.iter().position(|dropped| dropped == part);
        found.map(|at| dropped.remove(at)).is_some()
    };
    match ddl::item(text, split::DIALECT)? {
        Item::Table(Clause::Part(part, _)) => (!goes(&part)).then(|| text.to_owned()),
        Item::Table(_) => Some(text.to_owned()),
        Item::Column(made) => {
            let name = &made.name;
            let stays: Vec<_> = made
                .clauses
                .iter()
                .filter(|clause| match clause {
                    Clause::Part(part, _) => !goes(&ddl::beside(part, name)),
                    _ => true,
                })
                .collect();
            if changes.dropped.iter().any(|field| field.name == *name) {
                return None;
            }
            let changed = changes.changed.iter().find(|(_, new)| new.name == *name);
            if changed.is_none() && stays.len() == made.clauses.len() {
                return Some(text.to_owned());
            }
            let old = made.field();
            let now = changed.map_or(&old, |(_, new)| new);
            // The comment that ends the line before is read with this one.
            let first = tokens(text, split::DIALECT).find(Token::is_code);
            let mut sql = text[..first.map_or(0, |token| token.at)].to_owned();
            sql.push_str(&quote(name));
            if !now.type_name.is_empty() {
                sql.push_str(&format!(" {}", now.type_name));
            }
            let mut refuses_null = false;
            for clause in stays {
                let text = match clause {
                    Clause::NotNull(text) if !now.nullable => {
                        refuses_null = true;
                        text
                    }
                    Clause::Part(_, text) | Clause::Computed(text) | Clause::Other(text) => text,
                    // Written below.
                    _ => continue,
                };
                sql.push_str(&format!(" {text}"));
            }
            if !now.nullable && !refuses_null {
                sql.push_str(" NOT NULL");
            }
            if let Some(value) = &now.default {
                sql.push_str(&format!(" DEFAULT {}", operand(value, split::DIALECT)));
            }
            Some(sql)
        }
    }
}

async fn rebuild(
    connection: &mut dyn Connection,
    relation: &str,
    known: &Design,
    changes: &Changes,
    is_server: bool,
) -> Result<Work> {
    let kept = kept(connection, relation).await?;
    let unknown = || {
        Error::Unsupported(
            "Rowdeo cannot read how this table was made, so it cannot change it.".into(),
        )
    };
    let made = ddl::cut(&kept.table, split::DIALECT).ok_or_else(unknown)?;
    let mut dropped = changes.dropped_parts.clone();
    let mut lines: Vec<String> = vec![];
    // Columns come before the rest.
    let mut last_column = 0;
    for text in made.items {
        let is_column = matches!(ddl::item(text, split::DIALECT), Some(Item::Column(_)));
        if let Some(line) = line(text, changes, &mut dropped) {
            lines.push(line);
            if is_column {
                last_column = lines.len();
            }
        }
    }
    let added: Vec<_> = changes.added.iter().map(column).collect();
    lines.splice(last_column..last_column, added);
    let constraints = changes.parts.iter();
    let constraints = constraints.filter(|part| part.kind != PartKind::Index);
    lines.extend(constraints.map(constraint));
    // A comment up to the end of the line would hide the comma.
    let lines: Vec<_> = lines
        .iter()
        .map(|line| {
            let last = tokens(line, split::DIALECT).last();
            let hides = last.is_some_and(|token| token.text.starts_with("--"));
            format!("{line}{}", if hides { "\n    " } else { "" })
        })
        .collect();

    let mut name = format!("rowdeo_new_{relation}");
    let taken = "SELECT 1 FROM sqlite_schema WHERE name = ?1 COLLATE NOCASE";
    while !connection
        .query(taken, vec![Value::Text(name.clone())])
        .await?
        .is_empty()
    {
        name.push('_');
    }
    let (table, new) = (quote(relation), quote(&name));
    let create = format!(
        "CREATE TABLE {new} (\n    {}\n{}",
        lines.join(",\n    "),
        made.tail.trim_end_matches(';')
    );

    let is_kept = |field: &&Field| {
        field.computed.is_none() && !changes.dropped.iter().any(|gone| gone.name == field.name)
    };
    let columns = known.columns.iter().filter(is_kept);
    let mut columns: Vec<_> = columns.map(|field| quote(&field.name)).collect();
    let read = introspect::table(connection, relation).await?;
    let has_key = changes
        .parts
        .iter()
        .any(|part| part.kind == PartKind::Primary);
    if let Some(rowid) = read.rowid.filter(|_| !has_key) {
        // Without a key, what refers to a row may only have its number.
        columns.insert(0, rowid.to_owned());
    }
    let columns = columns.join(", ");

    let mut statements = vec![
        // Dropping the old table would otherwise delete the rows that refer to its own.
        "PRAGMA foreign_keys = OFF".to_owned(),
        "BEGIN IMMEDIATE".into(),
        create.clone(),
        format!("INSERT INTO {new} ({columns}) SELECT {columns} FROM {table}"),
    ];
    if !is_server {
        // Or renaming the new one would fail on the views that use the table.
        statements.insert(1, "PRAGMA legacy_alter_table = ON".into());
    }
    let numbers = tokens(&create, split::DIALECT);
    if numbers
        .into_iter()
        .any(|token| token.is(&["AUTOINCREMENT"]))
    {
        // The numbers of deleted rows are never used again.
        let text = |name: &str| format!("'{}'", name.replace('\'', "''"));
        let (old, new) = (text(relation), text(&name));
        statements.push(format!("DELETE FROM sqlite_sequence WHERE name = {new}"));
        statements.push(format!(
            "INSERT INTO sqlite_sequence (name, seq) SELECT {new}, seq FROM sqlite_sequence WHERE name = {old}"
        ));
    }
    statements.push(format!("DROP TABLE {table}"));
    statements.push(format!("ALTER TABLE {new} RENAME TO {table}"));
    let mut triggers = 0;
    for (kind, name, sql) in &kept.others {
        let is_index = kind == "index";
        let goes = dropped
            .iter()
            .any(|part| part.kind == PartKind::Index && part.name == *name);
        if is_index && goes {
            continue;
        }
        triggers += usize::from(!is_index);
        statements.push(sql.trim().trim_end_matches(';').to_owned());
    }
    for part in changes
        .parts
        .iter()
        .filter(|part| part.kind == PartKind::Index)
    {
        statements.push(index(part, relation)?);
    }
    statements.push(FOREIGN_KEY_CHECK.into());
    statements.push("COMMIT".into());

    let sql = format!(
        "SELECT count(*) FROM (SELECT 1 FROM {table} LIMIT {})",
        COUNTED + 1
    );
    let rows = match connection
        .query(&sql, vec![])
        .await?
        .first()
        .map(|row| &row[0])
    {
        Some(Value::Integer(1)) => "its only row".into(),
        Some(Value::Integer(rows)) if *rows <= COUNTED => format!("its {rows} rows"),
        _ => "its rows, more than a million".into(),
    };
    let mut work = Work {
        statements,
        all_or_nothing: true,
        ..Work::default()
    };
    work.note(format!(
        "SQLite cannot do this in place: the table is made again, and {rows} copied. On a big table this takes long, nobody else can write in the file meanwhile, and it needs as much free space on the disk."
    ));
    if is_server {
        work.note(
            "libSQL refuses if a view uses the table: drop the view first, then make it again.",
        );
    }
    if triggers > 0 {
        work.note("Its triggers are made again as they were. SQLite does not check that they still fit the table.");
    }
    if !changes.dropped.is_empty() {
        work.note("Views that use a dropped column stop working, and SQLite does not check.");
    }
    if changes
        .changed
        .iter()
        .any(|(old, new)| old.type_name != new.type_name)
    {
        work.lost.push("With a new type, SQLite may store a value in another way: in a column of numbers, the text 007 becomes 7.".into());
    }
    Ok(work)
}

/// The rows that refer to nothing, before a table is made again.
async fn before(connection: &mut dyn Connection) -> Result<usize> {
    // A server could ignore what it was asked, and then delete the rows of other tables.
    let keys = connection.query("PRAGMA foreign_keys", vec![]).await?;
    if keys != [[Value::Integer(0)]] {
        return Err(Error::Unsupported(
            "The server keeps its foreign keys on: making the table again could delete rows of other tables. Nothing was done.".into(),
        ));
    }
    Ok(connection.query(FOREIGN_KEY_CHECK, vec![]).await?.len())
}

pub async fn run(connection: &mut dyn Connection, work: &Work) -> Result<Applied> {
    connection.wait_for_locks(Duration::from_secs(10)).await?;
    let mut broken = 0;
    let checks = work.statements.iter().any(|sql| sql == FOREIGN_KEY_CHECK);
    for statement in &work.statements {
        let done = connection.query(statement, vec![]).await;
        let done = match done {
            // Some rows may have referred to nothing before.
            Ok(rows) if statement == FOREIGN_KEY_CHECK && rows.len() > broken => {
                Err(Error::Unsupported(
                    "Rows of this table, or of another one, would refer to rows that are not there. Nothing was done.".into(),
                ))
            }
            Ok(_) if checks && statement.starts_with("BEGIN") => before(connection)
                .await
                .map(|already| broken = already),
            other => other.map(drop),
        };
        if let Err(error) = done {
            connection.query("ROLLBACK", vec![]).await.ok();
            return Ok(Applied {
                count: 0,
                error: Some(with_doubt(error)),
            });
        }
    }
    Ok(Applied {
        count: work.statements.len(),
        error: None,
    })
}
