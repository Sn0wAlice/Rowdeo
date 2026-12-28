//! Reads a table for the form, and writes the statements that change it.

use std::collections::HashMap;

use rowdeo_core::{
    Applied, Changes, Design, Editor, Error, Field, Part, PartKind, Result, Work, ddl,
    design::{carry_out, is_enclosed},
    finish,
    lex::{Kind, Token, tokens},
};

use crate::{
    DIALECT, Path,
    client::Client,
    definition,
    execution::SqlServerExecution,
    introspect::{text, yes},
    quote, split,
};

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
    automatic: true,
    automatic_later: false,
    create: PARTS,
    alter: PARTS,
    unique_index: true,
    descending: true,
    extras: false,
    methods: &[],
    rules: &["CASCADE", "SET NULL", "SET DEFAULT"],
    types: &[
        "int",
        "bigint",
        "nvarchar(255)",
        "nvarchar(max)",
        "bit",
        "decimal(12, 2)",
        "float",
        "date",
        "datetime2",
        "datetimeoffset",
        "uniqueidentifier",
        "varbinary(max)",
    ],
});

pub async fn read(client: &mut Client, path: Path<'_>) -> Result<Design> {
    let sql = definition::read(client, path).await?;
    let sql = sql.ok_or_else(|| Error::Unsupported("It is not there any more.".into()))?;
    let mut design = ddl::design(&split::statements(&sql), DIALECT, false)?;
    for part in &mut design.parts {
        if part.kind == PartKind::Foreign {
            part.to.insert(0, path.database.to_owned());
        }
    }
    Ok(design)
}

/// T-SQL needs nothing between two statements: `int DROP TABLE x` would be two of them.
fn check_type(name: &str) -> Result<()> {
    let code: Vec<_> = tokens(name, DIALECT).filter(Token::is_code).collect();
    let mut depth = 0;
    let mut before = "";
    for token in &code {
        let is_word = matches!(token.kind, Kind::Word | Kind::Name);
        let follows = matches!(before, "" | ".")
            || token.is(&["PRECISION", "VARYING", "CHAR", "CHARACTER", "COLLATE"])
            || before.eq_ignore_ascii_case("COLLATE");
        match token.text {
            "(" => depth += 1,
            ")" => depth -= 1,
            "." if depth == 0 => {}
            _ if depth > 0 || is_word && follows => {}
            _ => {
                return Err(Error::Unsupported(format!("This is not a type: {name}")));
            }
        }
        before = token.text;
    }
    match code.is_empty() {
        true => Err(Error::Unsupported("Every column needs a type.".into())),
        false => Ok(()),
    }
}

/// Between parentheses, where no other statement can begin.
fn enclosed(expression: &str) -> String {
    match is_enclosed(expression, DIALECT) {
        true => expression.to_owned(),
        false => format!("({expression})"),
    }
}

fn typed(field: &Field) -> String {
    let null = if field.nullable { "NULL" } else { "NOT NULL" };
    format!("{} {} {null}", quote(&field.name), field.type_name)
}

fn column(field: &Field) -> String {
    let mut sql = format!("{} {}", quote(&field.name), field.type_name);
    if field.automatic {
        sql.push_str(" IDENTITY(1, 1)");
    }
    sql.push_str(if field.nullable { " NULL" } else { " NOT NULL" });
    if let Some(value) = &field.default {
        sql.push_str(&format!(" DEFAULT {}", enclosed(value)));
    }
    sql
}

fn constraint(part: &Part, path: Path<'_>) -> Result<String> {
    if part.kind == PartKind::Foreign && part.to.first().is_none_or(|to| to != path.database) {
        return Err(Error::Unsupported(
            "A foreign key cannot leave its database.".into(),
        ));
    }
    Ok(part.constraint(quote, |to| {
        let names: Vec<_> = to[1..].iter().map(|name| quote(name)).collect();
        names.join(".")
    }))
}

fn index(part: &Part, table: &str) -> Result<String> {
    if part.name.is_empty() {
        return Err(Error::Unsupported(
            "SQL Server needs a name for every index.".into(),
        ));
    }
    let unique = if part.unique { "UNIQUE " } else { "" };
    let (name, columns) = (quote(&part.name), part.list(quote));
    Ok(format!(
        "CREATE {unique}INDEX {name} ON {table} ({columns})"
    ))
}

pub async fn plan(
    client: &mut Client,
    path: Path<'_>,
    changes: &Changes,
    create: bool,
) -> Result<Work> {
    let changed = changes.changed.iter().map(|(_, new)| new);
    for field in changes.added.iter().chain(changed) {
        check_type(&field.type_name)?;
    }
    let table = path.name();
    let mut statements = vec![];
    if create {
        let mut lines: Vec<_> = changes.added.iter().map(column).collect();
        for part in &changes.parts {
            if part.kind != PartKind::Index {
                lines.push(constraint(part, path)?);
            }
        }
        let lines = lines.join(",\n    ");
        statements.push(format!("CREATE TABLE {table} (\n    {lines}\n)"));
        for part in &changes.parts {
            if part.kind == PartKind::Index {
                statements.push(index(part, &table)?);
            }
        }
        return Ok(Work::whole(statements, "BEGIN TRANSACTION"));
    }

    let alter = |what: String| format!("ALTER TABLE {table} {what}");
    let columns = columns(client, path).await?;
    // Under their old name, for the columns that take a new one.
    let old_name = |new: &str| {
        let renamed = changes.renamed.iter().find(|(_, name)| name == new);
        renamed.map_or(new, |(old, _)| old).to_owned()
    };
    for part in &changes.dropped_parts {
        let name = quote(&part.name);
        statements.push(match part.kind {
            PartKind::Index => format!("DROP INDEX {name} ON {table}"),
            _ => alter(format!("DROP CONSTRAINT {name}")),
        });
    }
    for field in &changes.dropped {
        if let Some(name) = columns.get(&field.name).and_then(|c| c.default.as_ref()) {
            statements.push(alter(format!("DROP CONSTRAINT {}", quote(name))));
        }
        statements.push(alter(format!("DROP COLUMN {}", quote(&field.name))));
    }
    let text = |text: &str| format!("N'{}'", text.replace('\'', "''"));
    for (old, new) in &changes.renamed {
        let old = text(&format!("{table}.{}", quote(old)));
        let new = text(new);
        statements.push(format!("EXEC sys.sp_rename {old}, {new}, N'COLUMN'"));
    }
    for field in &changes.added {
        // As every other database does: the rows that are there get the default too.
        let values = match field.default.is_some() && field.nullable {
            true => " WITH VALUES",
            false => "",
        };
        statements.push(alter(format!("ADD {}{values}", column(field))));
    }
    for (old, new) in &changes.changed {
        let known = columns.get(&old_name(&new.name));
        let retyped = old.type_name != new.type_name || old.nullable != new.nullable;
        if retyped && let Some(special) = known.and_then(|column| column.special) {
            return Err(Error::Unsupported(format!(
                "“{}” is {special}: SQL Server would forget it. Write the SQL yourself.",
                new.name
            )));
        }
        // A default keeps SQL Server from changing the type.
        let name = known.and_then(|column| column.default.as_ref());
        let again = retyped || old.default != new.default;
        if again && let Some(name) = name {
            statements.push(alter(format!("DROP CONSTRAINT {}", quote(name))));
        }
        if retyped {
            statements.push(alter(format!("ALTER COLUMN {}", typed(new))));
        }
        if again && let Some(value) = &new.default {
            let name = name.map_or_else(String::new, |name| format!("CONSTRAINT {} ", quote(name)));
            let (value, column) = (enclosed(value), quote(&new.name));
            statements.push(alter(format!("ADD {name}DEFAULT {value} FOR {column}")));
        }
    }
    for part in &changes.parts {
        statements.push(match part.kind {
            PartKind::Index => index(part, &table)?,
            _ => alter(format!("ADD {}", constraint(part, path)?)),
        });
    }

    let mut work = Work::whole(statements, "BEGIN TRANSACTION");
    if !(changes.dropped.is_empty() && changes.renamed.is_empty()) {
        work.note("Views, procedures and queries that use the old name of a column, or one that goes, stop working. The server only checks those WITH SCHEMABINDING.");
    }
    if !changes.changed.is_empty() {
        work.note("SQL Server refuses to change the type of a column that a key, a check or an index uses: remove it first.");
    }
    if !changes.parts.is_empty() {
        work.note("The rows that are there must respect new keys and checks. The table is locked while the server reads them and makes the indexes.");
    }
    Ok(work)
}

struct Known {
    /// The name of its default, which is a constraint.
    default: Option<String>,
    /// What `ALTER COLUMN` would silently take away.
    special: Option<&'static str>,
}

async fn columns(client: &mut Client, path: Path<'_>) -> Result<HashMap<String, Known>> {
    let database = quote(path.database);
    let sql = format!(
        "SELECT c.name, d.name, c.is_sparse, c.is_masked,
            IIF(c.encryption_type IS NULL, 0, 1), c.is_rowguidcol
        FROM {database}.sys.columns c
        JOIN {database}.sys.objects o ON o.object_id = c.object_id
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        LEFT JOIN {database}.sys.default_constraints d ON d.object_id = c.default_object_id
        WHERE s.name = @p1 AND o.name = @p2"
    );
    let rows = client.run(&sql, &path.values()).await?;
    let columns = rows.into_iter().map(|mut row| {
        let special = ["sparse", "masked", "encrypted", "a ROWGUIDCOL"];
        let known = Known {
            default: row[1].take(),
            special: (0..4).find(|at| yes(&row[at + 2])).map(|at| special[at]),
        };
        (text(&mut row[0]), known)
    });
    Ok(columns.collect())
}

pub async fn run(client: Client, work: &Work) -> Result<Applied> {
    let mut execution = SqlServerExecution::new(client, false, false);
    finish(&mut execution, "SET LOCK_TIMEOUT 10000").await?;
    carry_out(&mut execution, work).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_only_a_type() {
        for good in [
            "int",
            "nvarchar(max) COLLATE Latin1_General_BIN2",
            "[dbo].[my type]",
            "double precision",
            "national character varying(10)",
            "decimal(12, 2)",
        ] {
            check_type(good).unwrap();
        }
        for bad in [
            "",
            "int DROP TABLE x",
            "int NULL",
            "int(1) EXEC p",
            "int PRIMARY KEY",
            "'x'",
        ] {
            check_type(bad).unwrap_err();
        }
    }
}
