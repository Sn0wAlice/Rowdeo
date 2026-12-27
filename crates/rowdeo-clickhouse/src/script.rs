//! Rows as SQL text.

use rowdeo_core::{Cell, Error, Kind, Result, script::is_plain_integer};

use crate::edit;

fn name(type_name: &str) -> &str {
    let mut name = type_name;
    for around in ["LowCardinality(", "Nullable("] {
        name = name.strip_prefix(around).unwrap_or(name);
    }
    name.split(['(', ')']).next().unwrap_or_default()
}

pub fn kind(type_name: &str) -> Kind {
    let name = name(type_name);
    match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "Int" | "UInt" | "Decimal" => Kind::Number,
        "Float" | "BFloat" => Kind::Float,
        "Date" => Kind::Date,
        "DateTime" => Kind::Timestamp,
        "Bool" => Kind::Boolean,
        _ => Kind::Text,
    }
}

pub fn literal(type_name: &str, value: &Cell) -> Result<String> {
    let Some(text) = value else {
        return Ok(edit::literal(value));
    };
    if edit::has_raw_byte(text) {
        return Err(Error::Unsupported(
            "this value has raw bytes (\\xNN), which cannot be written as text".into(),
        ));
    }
    if kind(type_name) == Kind::Timestamp && text.ends_with("+00") {
        // Only an import has them: the columns of ClickHouse are shown without an offset.
        let time = edit::literal(&Some(text.trim_end_matches("+00").into()));
        return Ok(format!("toDateTime64({time}, 6, 'UTC')"));
    }
    // Without quotes, the server reads the other numbers as Float64, and rounds them.
    let short = matches!(
        name(type_name),
        "Int8" | "Int16" | "Int32" | "Int64" | "UInt8" | "UInt16" | "UInt32" | "UInt64"
    );
    Ok(if short && is_plain_integer(text) {
        text.clone()
    } else {
        edit::literal(value)
    })
}
