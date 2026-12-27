//! Rows as SQL text.

use rowdeo_core::{Cell, Error, Kind, Result, Target, script::is_plain_number};

use crate::{client::Client, introspect, quote, value};

/// `bigint unsigned` is `bigint`.
fn name(type_name: &str) -> &str {
    type_name.split([' ', '(']).next().unwrap_or_default()
}

pub fn kind(type_name: &str) -> Kind {
    match name(type_name) {
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "year" => {
            Kind::Number
        }
        "float" | "double" => Kind::Float,
        "date" => Kind::Date,
        "datetime" | "timestamp" => Kind::Timestamp,
        _ => Kind::Text,
    }
}

pub fn literal(type_name: &str, cell: &Cell) -> Result<String> {
    let Some(text) = cell else {
        return Ok(value::literal(cell));
    };
    if kind(type_name) == Kind::Timestamp
        && let Some(time) = text.strip_suffix("+00")
    {
        // Only an import has them: the columns of MySQL are shown without an offset.
        return Ok(in_utc(type_name, &value::literal(&Some(time.into()))));
    }
    Ok(match name(type_name) {
        _ if kind(type_name).is_number() && is_plain_number(text) => text.clone(),
        // The grid shows them in base 16 and 2.
        "bit" => format!("CAST(CONV({}, 2, 10) AS UNSIGNED)", value::literal(cell)),
        "blob" | "binary" | "varbinary" | "geometry" | "vector" => {
            let digits = text.strip_prefix("0x").unwrap_or(text);
            format!("UNHEX({})", value::literal(&Some(digits.into())))
        }
        _ if has_raw_byte(text) => {
            return Err(Error::Unsupported(
                "this value has raw bytes (\\xNN), which cannot be written as text".into(),
            ));
        }
        _ => value::literal(cell),
    })
}

/// `time` is SQL for a time in UTC. A `timestamp` takes it in the time zone of the session, and a
/// `datetime` has none.
pub fn in_utc(type_name: &str, time: &str) -> String {
    match name(type_name) {
        "timestamp" => format!("CONVERT_TZ({time}, '+00:00', @@session.time_zone)"),
        _ => time.to_owned(),
    }
}

/// The grid shows a byte that is not UTF-8 as `\xNN`.
fn has_raw_byte(text: &str) -> bool {
    text.match_indices("\\x").any(|(at, _)| {
        let digits = text.as_bytes().get(at + 2..at + 4);
        digits
            .is_some_and(|d| matches!(d[0], b'8'..=b'9' | b'A'..=b'F') && d[1].is_ascii_hexdigit())
    })
}

pub async fn target(client: &mut Client, database: &str, table: &str) -> Result<Target> {
    let fields = introspect::fields(client, database, table).await?;
    // StarRocks turns an array whose text it cannot read back into NULL, without an error, and
    // Doris shows the quotes of the texts inside as they are.
    let is_nested = |field: &&introspect::Field| {
        let nested = ["array<", "map<", "struct<"];
        nested.iter().any(|name| field.type_name.starts_with(name))
    };
    Ok(Target {
        name: format!("{}.{}", quote(database), quote(table)),
        key: introspect::primary_key(client, database, table).await?,
        ambiguous: fields
            .iter()
            .filter(is_nested)
            .map(|field| field.name.clone())
            .collect(),
        computed: fields
            .into_iter()
            .filter(introspect::Field::is_computed)
            .map(|field| field.name)
            .collect(),
        ..Target::default()
    })
}
