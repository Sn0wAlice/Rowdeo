//! Writes the statements that made a table or a view. SQL Server keeps the text of the views, and
//! only the parts of a table.

use std::fmt::Write;

use rowdeo_core::{Error, Result};

use crate::{
    Path,
    client::Client,
    introspect::{self, text, yes},
    quote,
};

const INTRODUCTION: &str = "-- Rowdeo wrote this from the catalog: columns, constraints, indexes.
-- Triggers, permissions, partitions and other options are not in it.
";

/// `None` when it is not there any more.
pub async fn read(client: &mut Client, path: Path<'_>) -> Result<Option<String>> {
    let database = quote(path.database);
    let object = format!(
        "(SELECT o.object_id FROM {database}.sys.objects o
            JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
            WHERE s.name = @p1 AND o.name = @p2)"
    );
    let sql = format!(
        "SELECT o.type, m.definition FROM {database}.sys.objects o
        LEFT JOIN {database}.sys.sql_modules m ON m.object_id = o.object_id
        WHERE o.object_id = {object}"
    );
    let mut found = client.run(&sql, &path.values()).await?;
    let Some(mut row) = found.pop() else {
        return Ok(None);
    };
    if text(&mut row[0]).trim() != "U" {
        let definition = row[1].take();
        return definition.map(Some).ok_or_else(|| {
            Error::Unsupported("The server does not show the definition of this view.".into())
        });
    }

    let mut lines = columns(client, path, &database, &object).await?;
    let (constraints, indexes) = indexes(client, path, &database, &object).await?;
    lines.extend(constraints);
    let sql = format!(
        "SELECT name, definition FROM {database}.sys.check_constraints
        WHERE parent_object_id = {object} ORDER BY name"
    );
    for mut row in client.run(&sql, &path.values()).await? {
        let name = quote(&text(&mut row[0]));
        lines.push(format!("CONSTRAINT {name} CHECK {}", text(&mut row[1])));
    }
    lines.extend(foreign_keys(client, path, &database, &object).await?);
    let mut sql = format!(
        "{INTRODUCTION}CREATE TABLE {} (\n    {}\n);\n",
        path.name(),
        lines.join(",\n    ")
    );
    for index in indexes {
        write!(sql, "\n{index};\n").ok();
    }
    Ok(Some(sql))
}

async fn columns(
    client: &mut Client,
    path: Path<'_>,
    database: &str,
    object: &str,
) -> Result<Vec<String>> {
    // An alias type is named with its schema.
    let sql = format!(
        "SELECT c.name, IIF(t.is_user_defined = 1, QUOTENAME(ts.name) + '.' + QUOTENAME(t.name), NULL),
            IIF(c.collation_name <> CONVERT(sysname, DATABASEPROPERTYEX(@p3, 'Collation')),
                c.collation_name, NULL),
            CONVERT(varchar(40), i.seed_value), CONVERT(varchar(40), i.increment_value),
            k.definition, k.is_persisted, d.name, d.definition, c.is_nullable, c.is_rowguidcol
        FROM {database}.sys.columns c
        JOIN {database}.sys.types t ON t.user_type_id = c.user_type_id
        JOIN {database}.sys.schemas ts ON ts.schema_id = t.schema_id
        LEFT JOIN {database}.sys.identity_columns i
            ON i.object_id = c.object_id AND i.column_id = c.column_id
        LEFT JOIN {database}.sys.computed_columns k
            ON k.object_id = c.object_id AND k.column_id = c.column_id
        LEFT JOIN {database}.sys.default_constraints d ON d.object_id = c.default_object_id
        WHERE c.object_id = {object} AND c.is_hidden = 0
        ORDER BY c.column_id"
    );
    let fields = introspect::fields(client, path).await?;
    let [schema, table] = path.values();
    let rows = client
        .run(&sql, &[schema, table, Some(path.database.into())])
        .await?;
    let lines = fields.into_iter().zip(rows).map(|(field, mut row)| {
        let mut line = quote(&text(&mut row[0]));
        if let Some(definition) = &row[5] {
            write!(line, " AS {definition}").ok();
            if yes(&row[6]) {
                line.push_str(" PERSISTED");
                if !yes(&row[9]) {
                    line.push_str(" NOT NULL");
                }
            }
            return line;
        }
        let type_name = row[1].take().unwrap_or(field.type_name);
        write!(line, " {type_name}").ok();
        if let Some(collation) = &row[2] {
            write!(line, " COLLATE {collation}").ok();
        }
        if let (Some(seed), Some(step)) = (&row[3], &row[4]) {
            write!(line, " IDENTITY({seed}, {step})").ok();
        }
        if yes(&row[10]) {
            line.push_str(" ROWGUIDCOL");
        }
        line.push_str(if yes(&row[9]) { " NULL" } else { " NOT NULL" });
        if let (Some(name), Some(value)) = (&row[7], &row[8]) {
            write!(line, " CONSTRAINT {} DEFAULT {value}", quote(name)).ok();
        }
        line
    });
    Ok(lines.collect())
}

/// The keys, then the other indexes.
async fn indexes(
    client: &mut Client,
    path: Path<'_>,
    database: &str,
    object: &str,
) -> Result<(Vec<String>, Vec<String>)> {
    let sql = format!(
        "SELECT i.name, i.is_primary_key, i.is_unique_constraint, i.is_unique, i.type_desc,
            i.filter_definition, c.name, k.is_descending_key, k.is_included_column
        FROM {database}.sys.indexes i
        JOIN {database}.sys.index_columns k
            ON k.object_id = i.object_id AND k.index_id = i.index_id
        JOIN {database}.sys.columns c ON c.object_id = k.object_id AND c.column_id = k.column_id
        WHERE i.object_id = {object} AND i.type IN (1, 2)
            AND (k.key_ordinal > 0 OR k.is_included_column = 1)
        ORDER BY i.is_primary_key DESC, i.is_unique_constraint DESC, i.name,
            k.is_included_column, k.key_ordinal, k.index_column_id"
    );
    let rows = client.run(&sql, &path.values()).await?;
    let (mut constraints, mut others) = (vec![], vec![]);
    for index in rows.chunk_by(|a, b| a[0] == b[0]) {
        let list = |included: bool| {
            let columns = index.iter().filter(|row| yes(&row[8]) == included);
            let columns = columns.map(|row| {
                let name = quote(row[6].as_deref().unwrap_or_default());
                format!("{name}{}", if yes(&row[7]) { " DESC" } else { "" })
            });
            columns.collect::<Vec<_>>().join(", ")
        };
        let first = &index[0];
        let name = quote(first[0].as_deref().unwrap_or_default());
        let kind = first[4].as_deref().unwrap_or_default();
        let columns = list(false);
        if yes(&first[1]) || yes(&first[2]) {
            let key = if yes(&first[1]) {
                "PRIMARY KEY"
            } else {
                "UNIQUE"
            };
            constraints.push(format!("CONSTRAINT {name} {key} {kind} ({columns})"));
            continue;
        }
        let unique = if yes(&first[3]) { "UNIQUE " } else { "" };
        let mut sql = format!(
            "CREATE {unique}{kind} INDEX {name} ON {} ({columns})",
            path.name()
        );
        if index.iter().any(|row| yes(&row[8])) {
            write!(sql, " INCLUDE ({})", list(true)).ok();
        }
        if let Some(filter) = &first[5] {
            write!(sql, " WHERE {filter}").ok();
        }
        others.push(sql);
    }
    Ok((constraints, others))
}

async fn foreign_keys(
    client: &mut Client,
    path: Path<'_>,
    database: &str,
    object: &str,
) -> Result<Vec<String>> {
    let sql = format!(
        "SELECT f.name, s.name, t.name, REPLACE(f.delete_referential_action_desc, '_', ' '),
            REPLACE(f.update_referential_action_desc, '_', ' '), c.name, r.name
        FROM {database}.sys.foreign_keys f
        JOIN {database}.sys.objects t ON t.object_id = f.referenced_object_id
        JOIN {database}.sys.schemas s ON s.schema_id = t.schema_id
        JOIN {database}.sys.foreign_key_columns k ON k.constraint_object_id = f.object_id
        JOIN {database}.sys.columns c
            ON c.object_id = k.parent_object_id AND c.column_id = k.parent_column_id
        JOIN {database}.sys.columns r
            ON r.object_id = k.referenced_object_id AND r.column_id = k.referenced_column_id
        WHERE f.parent_object_id = {object}
        ORDER BY f.name, k.constraint_column_id"
    );
    let rows = client.run(&sql, &path.values()).await?;
    let keys = rows.chunk_by(|a, b| a[0] == b[0]).map(|key| {
        let name =
            |row: &[Option<String>], index: usize| quote(row[index].as_deref().unwrap_or_default());
        let list = |index| {
            let names = key.iter().map(|row| name(row, index));
            names.collect::<Vec<_>>().join(", ")
        };
        let first = &key[0];
        let mut line = format!(
            "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}.{} ({})",
            name(first, 0),
            list(5),
            name(first, 1),
            name(first, 2),
            list(6)
        );
        for (event, action) in [("DELETE", &first[3]), ("UPDATE", &first[4])] {
            if let Some(action) = action.as_deref().filter(|action| *action != "NO ACTION") {
                write!(line, " ON {event} {action}").ok();
            }
        }
        line
    });
    Ok(keys.collect())
}
