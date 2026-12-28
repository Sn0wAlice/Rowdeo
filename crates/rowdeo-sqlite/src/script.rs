//! Rows as SQL text.

use rowdeo_core::{Cell, Error, Kind, Result, Target};
use rusqlite::types::Value;

use crate::{
    introspect::Table,
    value::{self, Affinity, typed},
};

/// `any` stands for a column declared without a type: it keeps values as they are.
fn affinity(type_name: &str) -> Affinity {
    match type_name {
        "any" => Affinity::None,
        declared => Affinity::of(declared, false),
    }
}

pub fn kind(type_name: &str) -> Kind {
    match affinity(type_name) {
        // Any other number of SQLite is a float.
        Affinity::Number if type_name.to_ascii_uppercase().contains("INT") => Kind::Number,
        Affinity::Number => Kind::Float,
        Affinity::Text | Affinity::None => Kind::Text,
    }
}

/// Where the column does not decide, what looks like a number or a blob is one.
pub fn literal(type_name: &str, cell: &Cell) -> Result<String> {
    // How `d1.rs` shows a number that its API rounded.
    let digits = cell.as_deref().and_then(|text| text.strip_prefix('≈'));
    let digits = digits.map(|text| text.strip_prefix('-').unwrap_or(text));
    if digits.is_some_and(|text| text.len() >= 16 && text.bytes().all(|b| b.is_ascii_digit())) {
        return Err(Error::Unsupported(
            "this number was rounded on the way: read it with CAST(… AS TEXT), or in the tab of its table"
                .into(),
        ));
    }
    Ok(value::literal(&typed(cell, affinity(type_name), None)?))
}

/// Every value that the grid shows as `shown`, and that a column of this type can hold.
pub fn values(type_name: &str, shown: &str) -> Result<Vec<String>> {
    let affinity = affinity(type_name);
    let mut values = vec![typed(&Some(shown.into()), affinity, None)?];
    for value in value::candidates(shown) {
        let possible = affinity == Affinity::None || matches!(value, Value::Blob(_));
        if possible && !values.contains(&value) {
            values.push(value);
        }
    }
    Ok(values.iter().map(value::literal).collect())
}

pub fn target(table: Table) -> Target {
    Target {
        name: table.name,
        key: table.key,
        computed: table.computed,
        rowid: table.rowid.map(str::to_owned),
        ..Target::default()
    }
}
