//! Reads a table for the form, and writes the statements that change it. Nothing is a transaction
//! here, and a value that does not fit in a new type would become another one without an error:
//! the server is asked first.

use nativeclick::{Client, QueryOptions};
use rowdeo_core::{
    Changes, Design, Editor, Error, Field, Part, PartKind, Result, Work, ddl,
    design::Sorted,
    lex::{Token, tokens},
};

use crate::{
    DIALECT,
    introspect::{self, text_pairs},
    quote,
};

pub const EDITOR: Option<Editor> = Some(Editor {
    columns: true,
    // The type says it.
    nullable: false,
    automatic: false,
    automatic_later: false,
    // The key only sorts the table: the same one can come twice.
    create: &[PartKind::Primary, PartKind::Check, PartKind::Index],
    alter: &[PartKind::Check, PartKind::Index],
    unique_index: false,
    descending: false,
    extras: false,
    methods: &[
        "minmax",
        "set(100)",
        "bloom_filter",
        "ngrambf_v1(3, 1024, 2, 0)",
        "tokenbf_v1(1024, 2, 0)",
    ],
    rules: &[],
    types: &[
        "UInt64",
        "Int64",
        "UInt32",
        "Int32",
        "String",
        "LowCardinality(String)",
        "Nullable(String)",
        "Float64",
        "Decimal(12, 2)",
        "Date",
        "DateTime",
        "DateTime64(3)",
        "UUID",
        "Bool",
        "Array(String)",
    ],
});

fn options(database: &str, table: &str) -> QueryOptions {
    QueryOptions::new()
        .param_string("database", database)
        .param_string("table", table)
}

/// The server writes a name between backquotes with these escapes.
fn unescaped(name: &str) -> String {
    let mut chars = name.chars();
    let mut plain = String::new();
    while let Some(char) = chars.next() {
        plain.push(match char {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('b') => '\u{8}',
                Some('f') => '\u{c}',
                Some(other) => other,
                None => '\\',
            },
            char => char,
        });
    }
    plain
}

fn sorted(list: &str) -> Option<Vec<Sorted>> {
    let mut columns = ddl::sorted(list, DIALECT)?;
    for column in &mut columns {
        column.name = unescaped(&column.name);
    }
    Some(columns)
}

pub async fn read(client: &Client, database: &str, table: &str) -> Result<Design> {
    if !introspect::accepts_rows(client, database, table).await? {
        return Err(Error::Unsupported(
            "Rowdeo only changes ordinary tables.".into(),
        ));
    }
    let asking = client.with_options(options(database, table));
    let sql = r"SELECT name, concat(type, '\0', default_kind, '\0', default_expression, '\0',
            compression_codec, '\0', comment)
        FROM system.columns
        WHERE database = {database:String} AND table = {table:String} ORDER BY position";
    let columns = text_pairs(&asking, sql)
        .await?
        .into_iter()
        .map(|(name, rest)| {
            let rest: Vec<_> = rest.split('\0').collect();
            let part = |index: usize| rest.get(index).copied().unwrap_or_default();
            let (kind, value) = (part(1), part(2));
            let comment = match part(4) {
                "" => String::new(),
                text => format!(
                    "COMMENT '{}'",
                    text.replace('\\', "\\\\").replace('\'', "\\'")
                ),
            };
            let other = [part(3), &comment].join(" ").trim().to_owned();
            Field {
                name,
                type_name: part(0).to_owned(),
                nullable: true,
                default: (kind == "DEFAULT").then(|| value.to_owned()),
                automatic: false,
                computed: (!matches!(kind, "" | "DEFAULT")).then(|| format!("{kind} {value}")),
                other: (!other.is_empty()).then_some(other),
            }
        });
    let mut design = Design {
        columns: columns.collect(),
        parts: vec![],
    };

    let key = introspect::sorting_key(client, database, table).await?;
    if !key.is_empty() {
        let mut part = Part::new(PartKind::Primary);
        match sorted(&key) {
            Some(columns) => part.columns = columns,
            None => part.fixed = Some(format!("ORDER BY ({key})")),
        }
        design.parts.push(part);
    }

    let sql = introspect::definition(client, database, table).await?;
    let sql = sql.unwrap_or_default();
    for item in ddl::cut(&sql, DIALECT)
        .map(|made| made.items)
        .unwrap_or_default()
    {
        let code: Vec<_> = tokens(item, DIALECT).filter(Token::is_code).collect();
        let [word, name, kind, ..] = &*code else {
            continue;
        };
        if !word.is(&["CONSTRAINT"]) {
            continue;
        }
        let mut part = Part::new(PartKind::Check);
        part.name = unescaped(&ddl::plain(name.text));
        part.expression = item[kind.end()..].trim().to_owned();
        // The server believes an ASSUME without checking it.
        part.fixed = (!kind.is(&["CHECK"])).then(|| item.to_owned());
        design.parts.push(part);
    }

    let sql = r"SELECT name, concat(expr, '\0', type_full, '\0', toString(granularity))
        FROM system.data_skipping_indices
        WHERE database = {database:String} AND table = {table:String} ORDER BY name";
    for (name, rest) in text_pairs(&asking, sql).await? {
        let rest: Vec<_> = rest.split('\0').collect();
        let [expression, method, granularity] = &*rest else {
            continue;
        };
        let mut part = Part::new(PartKind::Index);
        part.method = match *granularity {
            "1" => (*method).to_owned(),
            granularity => format!("{method} GRANULARITY {granularity}"),
        };
        match sorted(expression) {
            Some(columns) => part.columns = columns,
            None => {
                part.fixed = Some(format!(
                    "INDEX {} ({expression}) TYPE {}",
                    quote(&name),
                    part.method
                ));
            }
        }
        part.name = name;
        design.parts.push(part);
    }
    Ok(design)
}

fn column(field: &Field) -> String {
    let default = field.default.as_ref();
    let default = default.map_or_else(String::new, |value| format!(" DEFAULT {value}"));
    format!("{} {}{default}", quote(&field.name), field.type_name)
}

fn part(part: &Part) -> Result<String> {
    if part.name.is_empty() {
        return Err(Error::Unsupported(
            "ClickHouse needs a name for every check and every index.".into(),
        ));
    }
    let name = quote(&part.name);
    Ok(match part.kind {
        PartKind::Index => {
            let columns = part.list(quote);
            format!("INDEX {name} ({columns}) TYPE {}", part.method)
        }
        _ => format!("CONSTRAINT {name} CHECK {}", part.expression),
    })
}

/// How many values of a column would become something else in its new type.
async fn unfit(client: &Client, table: &str, old: &str, new: &Field) -> Result<String> {
    let old = quote(old);
    // It only says how values are stored.
    let inner = new.type_name.strip_prefix("LowCardinality(");
    let type_name = inner
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(&new.type_name);
    let null = !type_name.starts_with("Nullable(");
    // As a text, where it cannot leave its place.
    let type_name = type_name.replace('\\', "\\\\").replace('\'', "\\'");
    let sql = format!(
        "SELECT toString(countIf(if(isNull({old}), {null}, isNull(accurateCastOrNull({old}, '{type_name}'))))), ''
        FROM {table}"
    );
    let counted = text_pairs(client, &sql).await.map_err(|error| match error {
        // Of arrays, maps…
        Error::Server { .. } => error.and(&format!(
            "So Rowdeo cannot check that the values of “{}” fit in {}, and ClickHouse would change the others without an error. Write the SQL yourself.",
            new.name, new.type_name
        )),
        other => other,
    })?;
    Ok(counted.into_iter().next().unwrap_or_default().0)
}

pub async fn plan(
    client: &Client,
    (database, name): (&str, &str),
    changes: &Changes,
    create: bool,
) -> Result<Work> {
    let table = format!("{}.{}", quote(database), quote(name));
    if create {
        let mut lines: Vec<_> = changes.added.iter().map(column).collect();
        let mut key = "tuple()".to_owned();
        for own in &changes.parts {
            match own.kind {
                PartKind::Primary => key = format!("({})", own.list(quote)),
                _ => lines.push(part(own)?),
            }
        }
        let lines = lines.join(",\n    ");
        let sql =
            format!("CREATE TABLE {table} (\n    {lines}\n)\nENGINE = MergeTree ORDER BY {key}");
        return Ok(Work::whole(vec![sql], ""));
    }

    let mut work = Work::default();
    let mut statements = vec![];
    let alter = |what: String| format!("ALTER TABLE {table} {what}");
    for part in &changes.dropped_parts {
        let what = if part.kind == PartKind::Index {
            "INDEX"
        } else {
            "CONSTRAINT"
        };
        statements.push(alter(format!("DROP {what} {}", quote(&part.name))));
    }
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
    for (old, new) in &changes.changed {
        let name = quote(&new.name);
        if old.default != new.default {
            work.lost.push(format!(
                "Rows written before “{}” existed were never given a value: they show its default, and will show the new one.",
                new.name
            ));
        }
        if old.default.is_some() && new.default.is_none() {
            statements.push(alter(format!("MODIFY COLUMN {name} REMOVE DEFAULT")));
        }
        if old.type_name != new.type_name {
            let renamed = changes
                .renamed
                .iter()
                .find(|(_, renamed)| *renamed == new.name);
            let was = renamed.map_or(&new.name, |(old, _)| old);
            match unfit(client, &table, was, new).await?.as_str() {
                "0" => {}
                "1" => {
                    return Err(Error::Unsupported(format!(
                        "One value of “{}” does not fit in {}: ClickHouse would write another one in its place, without an error.",
                        new.name, new.type_name
                    )));
                }
                count => {
                    return Err(Error::Unsupported(format!(
                        "{count} values of “{}” do not fit in {}: ClickHouse would write others in their place, without an error.",
                        new.name, new.type_name
                    )));
                }
            }
        }
        if old.type_name != new.type_name || new.default.is_some() {
            statements.push(alter(format!("MODIFY COLUMN {}", column(new))));
        }
    }
    for own in &changes.parts {
        statements.push(alter(format!("ADD {}", part(own)?)));
    }
    if changes
        .changed
        .iter()
        .any(|(old, new)| old.type_name != new.type_name)
    {
        work.note("Every value was checked and fits in the new type. One written meanwhile may not, and ClickHouse would change it without an error.");
    }
    if changes
        .parts
        .iter()
        .any(|part| part.kind == PartKind::Index)
    {
        work.note("A new index only covers the rows written from now on. MATERIALIZE INDEX covers the others.");
    }
    if changes
        .parts
        .iter()
        .any(|part| part.kind == PartKind::Check)
    {
        work.note("A new check is only for the rows written from now on.");
    }
    if !(changes.dropped.is_empty() && changes.renamed.is_empty()) {
        work.note("Views that use the old name of a column, or one that goes, stop working, and inserts fail with them if they are materialized. ClickHouse does not check.");
    }
    work.note("On a cluster, this acts on the server of this connection.");
    work.all_or_nothing = statements.len() == 1;
    work.statements = statements;
    Ok(work)
}
