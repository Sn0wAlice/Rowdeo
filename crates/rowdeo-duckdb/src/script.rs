//! Rows as SQL text.

use rowdeo_core::{Cell, Kind, Target, script::is_plain_number};

use crate::introspect::{ROWID, Table};

pub fn kind(type_name: &str) -> Kind {
    match type_name {
        "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT"
        | "UINTEGER" | "UBIGINT" | "UHUGEINT" | "BIGNUM" => Kind::Number,
        "FLOAT" | "DOUBLE" => Kind::Float,
        "BOOLEAN" => Kind::Boolean,
        "DATE" => Kind::Date,
        _ if type_name.starts_with("TIMESTAMP") && !type_name.ends_with(']') => Kind::Timestamp,
        _ if type_name.starts_with("DECIMAL(") && !type_name.ends_with(']') => Kind::Number,
        _ => Kind::Text,
    }
}

pub fn text_literal(text: &str) -> String {
    let quoted = format!("'{}'", text.replace('\'', "''"));
    if !text.contains('\0') {
        return quoted;
    }
    // A statement ends at this character.
    format!("({})", quoted.replace('\0', "' || chr(0) || '"))
}

/// DuckDB reads a text between quotes as the type of the column it goes in.
pub fn literal(type_name: &str, value: &Cell) -> String {
    match value {
        None => "NULL".into(),
        // Without quotes, 0.1 is a DECIMAL, and long numbers lose digits on their way to a BIGNUM.
        Some(text)
            if kind(type_name) == Kind::Number
                && !matches!(type_name, "BIGNUM" | "UHUGEINT")
                && is_plain_number(text) =>
        {
            text.clone()
        }
        Some(text) => text_literal(text),
    }
}

pub fn target(table: Table) -> Target {
    let ambiguous = |type_name: &str| {
        ["UNION(", "VARIANT", "GEOMETRY"]
            .iter()
            .any(|part| type_name.contains(part))
    };
    let columns = table.columns.iter();
    Target {
        ambiguous: columns
            .filter(|column| ambiguous(&column.type_name))
            .map(|column| column.name.clone())
            .collect(),
        name: table.name,
        computed: table.computed,
        // DuckDB may give the number of a deleted row to another one: it is no key to write down.
        rowid: table.shows_rowid.then(|| ROWID.to_owned()),
        key: if table.shows_rowid { vec![] } else { table.key },
        before_values: None,
    }
}
