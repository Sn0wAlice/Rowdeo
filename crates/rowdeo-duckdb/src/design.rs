//! Reads a table for the form, and writes the statements that change it. DuckDB can add neither a
//! key nor a check to a table that exists, and drops none.

use rowdeo_core::{
    Changes, Design, Editor, Field, Part, PartKind, Result, Work, ddl, split_statements,
};

use crate::{DIALECT, quote};

pub const EDITOR: Option<Editor> = Some(Editor {
    columns: true,
    nullable: true,
    automatic: false,
    automatic_later: false,
    create: &[
        PartKind::Primary,
        PartKind::Unique,
        PartKind::Foreign,
        PartKind::Check,
        PartKind::Index,
    ],
    alter: &[PartKind::Index],
    unique_index: true,
    descending: false,
    extras: false,
    methods: &[],
    // It has none.
    rules: &[],
    types: &[
        "INTEGER",
        "BIGINT",
        "VARCHAR",
        "BOOLEAN",
        "DECIMAL(12, 2)",
        "DOUBLE",
        "DATE",
        "TIMESTAMP",
        "TIMESTAMP WITH TIME ZONE",
        "UUID",
        "JSON",
        "BLOB",
    ],
});

pub fn read(definition: &str, schema: &str) -> Result<Design> {
    let mut design = ddl::design(&split_statements(definition, DIALECT), DIALECT, false)?;
    for part in &mut design.parts {
        if part.to.len() == 1 {
            part.to.insert(0, schema.to_owned());
        }
        // The only one that the form could offer.
        part.method.clear();
    }
    Ok(design)
}

fn column(field: &Field) -> String {
    let mut sql = format!("{} {}", quote(&field.name), field.type_name);
    if let Some(value) = &field.default {
        sql.push_str(&format!(" DEFAULT ({value})"));
    }
    sql
}

fn index(part: &Part, table: &str) -> Result<String> {
    if part.name.is_empty() {
        return Err(rowdeo_core::Error::Unsupported(
            "DuckDB needs a name for every index.".into(),
        ));
    }
    let unique = if part.unique { "UNIQUE " } else { "" };
    let (name, columns) = (quote(&part.name), part.list(quote));
    Ok(format!(
        "CREATE {unique}INDEX {name} ON {table} ({columns})"
    ))
}

pub fn plan(schema: &str, relation: &str, changes: &Changes, create: bool) -> Result<Work> {
    let path = |path: &[String]| {
        let names: Vec<_> = path.iter().map(|name| quote(name)).collect();
        names.join(".")
    };
    let table = path(&[schema.to_owned(), relation.to_owned()]);
    let mut statements = vec![];
    if create {
        let lines = changes.added.iter().map(|field| {
            let null = if field.nullable { "" } else { " NOT NULL" };
            format!("{}{null}", column(field))
        });
        let parts = changes.parts.iter();
        let constraints = parts.filter(|part| part.kind != PartKind::Index);
        let constraints = constraints.map(|part| part.constraint(quote, path));
        let lines: Vec<_> = lines.chain(constraints).collect();
        let lines = lines.join(",\n    ");
        statements.push(format!("CREATE TABLE {table} (\n    {lines}\n)"));
    }
    let alter = |what: String| format!("ALTER TABLE {table} {what}");
    for part in &changes.dropped_parts {
        let index = path(&[schema.to_owned(), part.name.clone()]);
        statements.push(format!("DROP INDEX {index}"));
    }
    for field in &changes.dropped {
        statements.push(alter(format!("DROP COLUMN {}", quote(&field.name))));
    }
    for (old, new) in &changes.renamed {
        let (old, new) = (quote(old), quote(new));
        statements.push(alter(format!("RENAME COLUMN {old} TO {new}")));
    }
    let change =
        |field: &Field, what: &str| alter(format!("ALTER COLUMN {} {what}", quote(&field.name)));
    if !create {
        for field in &changes.added {
            statements.push(alter(format!("ADD COLUMN {}", column(field))));
            if !field.nullable {
                statements.push(change(field, "SET NOT NULL"));
            }
        }
    }
    for (old, new) in &changes.changed {
        if old.default.is_some() && old.default != new.default {
            statements.push(change(new, "DROP DEFAULT"));
        }
        if old.type_name != new.type_name {
            statements.push(change(new, &format!("SET DATA TYPE {}", new.type_name)));
        }
        if old.nullable != new.nullable {
            let verb = if new.nullable { "DROP" } else { "SET" };
            statements.push(change(new, &format!("{verb} NOT NULL")));
        }
        if let Some(value) = &new.default
            && old.default != new.default
        {
            statements.push(change(new, &format!("SET DEFAULT ({value})")));
        }
    }
    for part in changes
        .parts
        .iter()
        .filter(|part| part.kind == PartKind::Index)
    {
        statements.push(index(part, &table)?);
    }
    let mut work = Work::whole(statements, "BEGIN TRANSACTION");
    if !create {
        work.note("DuckDB refuses to change the columns of a table that has an index, or that a foreign key depends on.");
    }
    if !(changes.dropped.is_empty() && changes.renamed.is_empty()) {
        work.note("Views that use the old name of a column, or one that goes, stop working, and DuckDB does not check.");
    }
    Ok(work)
}
