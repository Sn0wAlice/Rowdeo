//! Values as ClickHouse itself prints them.

use std::fmt::Write;

use chrono::{DateTime, Days, NaiveDate};
use nativeclick::{Type, Value};
use rowdeo_core::Cell;

pub fn cell(value: &Value, type_: &Type) -> Cell {
    let mut out = String::new();
    match value {
        Value::Null => return None,
        Value::Dynamic(inner) => return cell(&inner.value, &inner.type_),
        _ => write(&mut out, value, type_, false),
    }
    Some(out)
}

/// `quoted` inside arrays, tuples and maps, where texts and dates are between quotes.
fn write(out: &mut String, value: &Value, type_: &Type, quoted: bool) {
    let type_ = match type_ {
        Type::Nullable(inner)
        | Type::LowCardinality(inner)
        | Type::SimpleAggregateFunction(_, inner) => return write(out, value, inner, quoted),
        other => other,
    };
    let mut quote = |text: &str| match quoted {
        true => write_quoted(out, text),
        false => out.push_str(text),
    };
    match (value, type_) {
        (Value::String(json), Type::Json(_)) => out.push_str(&bytes(json)),
        (Value::String(text), _) => quote(&bytes(text)),
        (Value::Enum8(id), Type::Enum8(names)) => quote(&enum_name(*id, names)),
        (Value::Enum16(id), Type::Enum16(names)) => quote(&enum_name(*id, names)),
        (Value::Uuid(id), _) => quote(&id.to_string()),
        (Value::Ipv4(ip), _) => quote(&ip.to_string()),
        (Value::Ipv6(ip), _) => quote(&ip.to_string()),
        (Value::Date(date), _) => quote(&day(i32::from(date.0))),
        (Value::Date32(date), _) => quote(&day(date.0)),
        (Value::DateTime(at), Type::DateTime(zone)) => {
            quote(&date_time(i64::from(at.1), 0, *zone));
        }
        (Value::DateTime64(at), Type::DateTime64(precision, zone)) => {
            quote(&date_time(at.ticks(), *precision, *zone));
        }
        (Value::Time(seconds), _) => quote(&time(i64::from(*seconds), 0)),
        (Value::Time64(precision, ticks), _) => quote(&time(*ticks, *precision)),
        (Value::Bool(value), _) => out.push_str(if *value { "true" } else { "false" }),
        (Value::Null, _) => out.push_str("NULL"),
        (Value::Dynamic(inner), _) => write(out, &inner.value, &inner.type_, quoted),

        (Value::Int8(n), _) => push(out, n),
        (Value::Int16(n), _) => push(out, n),
        (Value::Int32(n), _) => push(out, n),
        (Value::Int64(n), _) => push(out, n),
        (Value::Int128(n), _) => push(out, n),
        (Value::Int256(n), _) => out.push_str(&signed_256(n.0)),
        (Value::UInt8(n), _) => push(out, n),
        (Value::UInt16(n), _) => push(out, n),
        (Value::UInt32(n), _) => push(out, n),
        (Value::UInt64(n), _) => push(out, n),
        (Value::UInt128(n), _) => push(out, n),
        (Value::UInt256(n), _) => out.push_str(&unsigned_256(n.0)),
        (Value::Float32(n), _) => push_float(out, f64::from(*n), &n.to_string(), &format!("{n:e}")),
        (Value::Float64(n), _) => push_float(out, *n, &n.to_string(), &format!("{n:e}")),
        (Value::BFloat16(n), _) => {
            let n = f32::from(*n);
            push_float(out, f64::from(n), &n.to_string(), &format!("{n:e}"));
        }
        (Value::Decimal32(scale, n), _) => push_decimal(out, &n.to_string(), *scale),
        (Value::Decimal64(scale, n), _) => push_decimal(out, &n.to_string(), *scale),
        (Value::Decimal128(scale, n), _) => push_decimal(out, &n.to_string(), *scale),
        (Value::Decimal256(scale, n), _) => push_decimal(out, &signed_256(n.0), *scale),

        (Value::Array(items), Type::Array(item)) => {
            list(out, "[]", items, |out, value| write(out, value, item, true));
        }
        (Value::Tuple(items), Type::Tuple(types)) => {
            let items: Vec<_> = items.iter().zip(types).collect();
            list(out, "()", &items, |out, (value, type_)| {
                write(out, value, type_, true)
            });
        }
        (Value::Tuple(items), Type::NamedTuple(types)) => {
            let items: Vec<_> = items.iter().zip(types).collect();
            list(out, "()", &items, |out, (value, (_, type_))| {
                write(out, value, type_, true)
            });
        }
        (Value::Map(keys, values), Type::Map(key, item)) => {
            let entries: Vec<_> = keys.iter().zip(values).collect();
            list(out, "{}", &entries, |out, (k, v)| {
                write(out, k, key, true);
                out.push(':');
                write(out, v, item, true);
            });
        }
        (Value::Point(p), _) => point(out, p),
        (Value::Ring(ring), _) => list(out, "[]", &ring.0, point),
        (Value::Polygon(polygon), _) => {
            list(out, "[]", &polygon.0, |out, ring| {
                list(out, "[]", &ring.0, point)
            });
        }
        (Value::MultiPolygon(polygons), _) => list(out, "[]", &polygons.0, |out, polygon| {
            list(out, "[]", &polygon.0, |out, ring| {
                list(out, "[]", &ring.0, point)
            });
        }),
        // A value that does not match its type: the literal of the client library.
        (other, _) => push(out, other),
    }
}

fn push(out: &mut String, value: &impl std::fmt::Display) {
    write!(out, "{value}").expect("writing to a String cannot fail");
}

fn list<T>(out: &mut String, ends: &str, items: &[T], mut item: impl FnMut(&mut String, &T)) {
    out.push_str(&ends[..1]);
    for (i, value) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        item(out, value);
    }
    out.push_str(&ends[1..]);
}

fn point(out: &mut String, point: &nativeclick::Point) {
    list(out, "()", &point.0, |out, n| {
        push_float(out, *n, &n.to_string(), &format!("{n:e}"));
    });
}

/// A String holds any bytes: those that are not UTF-8 are written `\xNN`.
fn bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        for byte in chunk.invalid() {
            write!(out, "\\x{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    out
}

fn write_quoted(out: &mut String, text: &str) {
    out.push('\'');
    for c in text.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c => out.push(c),
        }
    }
    out.push('\'');
}

fn enum_name<T: Copy + PartialEq + ToString>(id: T, names: &[(String, T)]) -> String {
    let found = names.iter().find(|(_, known)| *known == id);
    found.map_or_else(|| id.to_string(), |(name, _)| name.clone())
}

/// The shortest text that reads back as the same number, with an exponent when it is long.
fn push_float(out: &mut String, value: f64, plain: &str, exponent: &str) {
    let size = value.abs();
    out.push_str(if value.is_nan() {
        "nan"
    } else if value.is_finite() && size != 0.0 && !(1e-6..1e21).contains(&size) {
        exponent
    } else {
        plain
    });
}

/// Big-endian, in two's complement.
fn signed_256(mut bytes: [u8; 32]) -> String {
    if bytes[0] < 0x80 {
        return unsigned_256(bytes);
    }
    let mut carry = true;
    for byte in bytes.iter_mut().rev() {
        (*byte, carry) = (!*byte).overflowing_add(u8::from(carry));
    }
    format!("-{}", unsigned_256(bytes))
}

/// Big-endian. The client library only prints it in hexadecimal.
fn unsigned_256(mut bytes: [u8; 32]) -> String {
    const CHUNK: u64 = 10_u64.pow(16);
    let mut chunks = vec![];
    while chunks.is_empty() || bytes.iter().any(|byte| *byte != 0) {
        let mut rest = 0;
        for byte in &mut bytes {
            let value = rest * 256 + u64::from(*byte);
            *byte = (value / CHUNK) as u8;
            rest = value % CHUNK;
        }
        chunks.push(rest);
    }
    let mut out = chunks.pop().unwrap_or_default().to_string();
    for chunk in chunks.iter().rev() {
        push(&mut out, &format_args!("{chunk:016}"));
    }
    out
}

fn push_decimal(out: &mut String, digits: &str, scale: usize) {
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", digits),
    };
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale);
    let fraction = fraction.trim_end_matches('0');
    let point = if fraction.is_empty() { "" } else { "." };
    push(out, &format_args!("{sign}{whole}{point}{fraction}"));
}

fn day(days: i32) -> String {
    let epoch = NaiveDate::default();
    let distance = Days::new(u64::from(days.unsigned_abs()));
    let date = match days {
        0.. => epoch.checked_add_days(distance),
        _ => epoch.checked_sub_days(distance),
    };
    date.map_or_else(|| days.to_string(), |date| date.to_string())
}

/// Seconds, and the fraction with its leading point.
fn split_ticks(ticks: i64, precision: usize) -> (i64, String) {
    if precision == 0 {
        return (ticks, String::new());
    }
    // The server allows at most 9 digits.
    let unit = 10_i64.pow(precision.min(18) as u32);
    let fraction = format!(".{:0>precision$}", ticks.rem_euclid(unit));
    (ticks.div_euclid(unit), fraction)
}

fn date_time(ticks: i64, precision: usize, zone: impl chrono::TimeZone) -> String {
    let (seconds, fraction) = split_ticks(ticks, precision);
    match DateTime::from_timestamp(seconds, 0) {
        Some(at) => {
            let at = at.with_timezone(&zone).naive_local();
            format!("{}{fraction}", at.format("%Y-%m-%d %H:%M:%S"))
        }
        None => format!("{seconds}{fraction}"),
    }
}

fn time(ticks: i64, precision: usize) -> String {
    let sign = if ticks < 0 { "-" } else { "" };
    let (seconds, fraction) = split_ticks(ticks.saturating_abs(), precision);
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}{fraction}")
}

/// Adds `zone` to the date types of `type_name` that have none.
pub fn with_time_zone(type_name: &str, zone: &str) -> String {
    let mut out = String::with_capacity(type_name.len());
    let mut rest = type_name;
    while let Some(first) = rest.chars().next() {
        // Names of enum values and of tuple elements stay as they are.
        let len = match first {
            '\'' | '`' => {
                let mut escaped = false;
                let end = rest[1..].find(|c| {
                    let ends = c == first && !escaped;
                    escaped = c == '\\' && !escaped;
                    ends
                });
                end.map_or(rest.len(), |end| end + 2)
            }
            c if c.is_alphanumeric() || c == '_' => rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len()),
            c => c.len_utf8(),
        };
        let (token, after) = rest.split_at(len);
        out.push_str(token);
        rest = after;
        match token {
            // Followed by a space, it is the name of a tuple element.
            "DateTime" if !after.starts_with(['(', ' ']) => {
                push(&mut out, &format_args!("('{zone}')"));
            }
            "DateTime64" => {
                if let Some((arguments, _)) = after.split_once(')')
                    && arguments.starts_with('(')
                    && !arguments.contains(',')
                {
                    push(&mut out, &format_args!("{arguments}, '{zone}'"));
                    rest = &after[arguments.len()..];
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_the_time_zone_where_it_is_missing() {
        for (type_name, expected) in [
            ("DateTime", "DateTime('Asia/Tokyo')"),
            ("DateTime('UTC')", "DateTime('UTC')"),
            (
                "Array(Nullable(DateTime64(3)))",
                "Array(Nullable(DateTime64(3, 'Asia/Tokyo')))",
            ),
            ("DateTime64(3, 'UTC')", "DateTime64(3, 'UTC')"),
            (
                "Enum8('DateTime' = 1, 'a\\'DateTime' = 2)",
                "Enum8('DateTime' = 1, 'a\\'DateTime' = 2)",
            ),
            (
                "Tuple(DateTime DateTime, b Date)",
                "Tuple(DateTime DateTime('Asia/Tokyo'), b Date)",
            ),
        ] {
            assert_eq!(with_time_zone(type_name, "Asia/Tokyo"), expected);
        }
    }
}
