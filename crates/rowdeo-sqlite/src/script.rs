//! Rows as SQL text.

use rowdeo_core::{Cell, Kind, Result, Target};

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
    Ok(value::literal(&typed(cell, affinity(type_name), None)?))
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
