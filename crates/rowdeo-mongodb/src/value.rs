//! Values as text, and documents as rows.

use bson::{Bson, DateTime, Document, spec::BinarySubtype};
use chrono::{Datelike, SecondsFormat};
use rowdeo_core::{Cell, Column, Kind};
use serde_json::Value as Json;

use crate::import::CUT;

/// What the first documents do not have, when there are more documents than those.
pub const OTHERS: &str = "(other fields)";
/// Of a column whose values do not all have the same type: they are written as JSON, which tells
/// `"1"` from `1`.
pub const MIXED: &str = "mixed";
/// Of a column with several types of numbers.
pub const NUMBER: &str = "number";

/// The name of the server for a type, except for the identifiers it keeps as binary values.
pub fn type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(binary) if is_uuid(binary) => "uuid",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::Undefined => "undefined",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

pub fn kind(type_name: &str) -> Kind {
    match type_name {
        "int" | "long" | "decimal" | NUMBER => Kind::Number,
        "double" => Kind::Float,
        "bool" => Kind::Boolean,
        "date" | CUT => Kind::Timestamp,
        _ => Kind::Text,
    }
}

fn is_number(type_name: &str) -> bool {
    kind(type_name).is_number()
}

fn is_uuid(binary: &bson::Binary) -> bool {
    binary.subtype == BinarySubtype::Uuid && binary.bytes.len() == 16
}

/// The type of the column says the rest.
pub fn text(value: &Bson) -> String {
    match value {
        Bson::String(text) => text.clone(),
        // Always with a dot or an exponent, unlike the other numbers.
        Bson::Double(number) => double(*number),
        Bson::Int32(number) => number.to_string(),
        Bson::Int64(number) => number.to_string(),
        Bson::Decimal128(number) => number.to_string(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::Binary(binary) if is_uuid(binary) => uuid(&binary.bytes),
        Bson::DateTime(date) => match calendar(*date) {
            Some(date) => date.format("%Y-%m-%d %H:%M:%S%.f+00").to_string(),
            None => json(value),
        },
        _ => json(value),
    }
}

fn double(number: f64) -> String {
    match number {
        f64::INFINITY => "Infinity".into(),
        f64::NEG_INFINITY => "-Infinity".into(),
        _ => format!("{number:?}"),
    }
}

/// `None` for the years that are not written with four digits.
fn calendar(date: DateTime) -> Option<chrono::DateTime<chrono::Utc>> {
    let date = chrono::DateTime::from_timestamp_millis(date.timestamp_millis())?;
    (0..=9999).contains(&date.year()).then_some(date)
}

fn uuid(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// Extended JSON, which says the type of each value: `7` is an int and `7.0` a double. The editor
/// reads it too.
pub fn json(value: &Bson) -> String {
    let of = |name: &str, text: &str| format!("{{\"{name}\":{}}}", quoted(text));
    match value {
        Bson::Double(number) if number.is_finite() => double(*number),
        Bson::Double(number) => of("$numberDouble", &double(*number)),
        Bson::String(text) => quoted(text),
        Bson::Array(values) => {
            let values: Vec<_> = values.iter().map(json).collect();
            format!("[{}]", values.join(","))
        }
        Bson::Document(document) => object(document),
        Bson::Boolean(value) => value.to_string(),
        Bson::Null => "null".into(),
        Bson::RegularExpression(regex) => format!(
            "{{\"$regularExpression\":{{\"pattern\":{},\"options\":{}}}}}",
            quoted(regex.pattern.as_str()),
            quoted(regex.options.as_str())
        ),
        Bson::JavaScriptCode(code) => of("$code", code),
        Bson::JavaScriptCodeWithScope(code) => format!(
            "{{\"$code\":{},\"$scope\":{}}}",
            quoted(&code.code),
            object(&code.scope)
        ),
        Bson::Int32(number) => number.to_string(),
        Bson::Int64(number) => of("$numberLong", &number.to_string()),
        Bson::Timestamp(at) => format!(
            "{{\"$timestamp\":{{\"t\":{},\"i\":{}}}}}",
            at.time, at.increment
        ),
        Bson::Binary(binary) if is_uuid(binary) => of("$uuid", &uuid(&binary.bytes)),
        Bson::Binary(binary) => format!(
            "{{\"$binary\":{{\"base64\":\"{}\",\"subType\":\"{:02x}\"}}}}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &binary.bytes),
            u8::from(binary.subtype)
        ),
        Bson::ObjectId(id) => of("$oid", &id.to_hex()),
        Bson::DateTime(date) => match calendar(*date) {
            Some(date) => of("$date", &date.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
            None => {
                let millis = date.timestamp_millis();
                format!("{{\"$date\":{{\"$numberLong\":\"{millis}\"}}}}")
            }
        },
        Bson::Symbol(text) => of("$symbol", text),
        Bson::Decimal128(number) => of("$numberDecimal", &number.to_string()),
        Bson::Undefined => "{\"$undefined\":true}".into(),
        Bson::MaxKey => "{\"$maxKey\":1}".into(),
        Bson::MinKey => "{\"$minKey\":1}".into(),
        Bson::DbPointer(_) => of("$dbPointer", &value.to_string()),
    }
}

/// As one writes it in the shell, for the values that have a short way.
pub fn shell(value: &Bson) -> String {
    let call = |name: &str, text: &str| format!("{name}({})", quoted(text));
    match value {
        Bson::Int64(number) => call("NumberLong", &number.to_string()),
        Bson::Double(number) => double(*number),
        Bson::Decimal128(number) => call("NumberDecimal", &number.to_string()),
        Bson::ObjectId(id) => call("ObjectId", &id.to_hex()),
        Bson::Binary(binary) if is_uuid(binary) => call("UUID", &uuid(&binary.bytes)),
        Bson::DateTime(date) => match calendar(*date) {
            Some(date) => call(
                "ISODate",
                &date.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            ),
            None => json(value),
        },
        _ => json(value),
    }
}

fn object(document: &Document) -> String {
    let fields = document
        .iter()
        .map(|(name, value)| format!("{}:{}", quoted(name), json(value)));
    format!("{{{}}}", fields.collect::<Vec<_>>().join(","))
}

pub fn quoted(text: &str) -> String {
    Json::from(text).to_string()
}

/// The columns of documents: their fields, in the order they are met, `_id` first.
#[derive(Debug, Default)]
pub struct Table {
    pub columns: Vec<Column>,
    /// More documents may come, with fields that nobody has seen yet.
    open: bool,
}

/// A document as the grid shows it.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The columns where the document has nothing, not even null. A value of another type than its
    /// column is not there either, but with the other fields.
    pub missing: Vec<usize>,
    /// Nothing of the document is left out.
    pub is_whole: bool,
}

impl Table {
    pub fn new(documents: &[Document], open: bool) -> Self {
        // ponytail: a search in a list for each field; use a map if documents with thousands of
        // different fields turn out to be slow.
        let mut found: Vec<(&str, &'static str)> = vec![];
        for (name, value) in documents.iter().flatten() {
            let type_name = type_name(value);
            match found.iter_mut().find(|(known, _)| known == name) {
                None if name == "_id" => found.insert(0, (name, type_name)),
                None => found.push((name, type_name)),
                Some((_, known)) => *known = common(known, type_name),
            }
        }
        let mut columns: Vec<_> = found
            .into_iter()
            .map(|(name, type_name)| Column {
                name: name.to_owned(),
                // Its values are still to come, and may be anything.
                type_name: if open && type_name == "null" {
                    MIXED
                } else {
                    type_name
                }
                .into(),
            })
            .collect();
        if open && !columns.is_empty() {
            columns.push(Column {
                name: OTHERS.into(),
                type_name: "object".into(),
            });
        }
        Self { columns, open }
    }

    /// The columns that a grid already has, for other documents.
    pub fn of(columns: &[Column]) -> Self {
        Self {
            columns: columns.to_vec(),
            open: columns.last().is_some_and(|column| column.name == OTHERS),
        }
    }

    pub fn row(&self, mut document: Document) -> Row {
        let is_open = self.open && !self.columns.is_empty();
        let fields = &self.columns[..self.columns.len() - usize::from(is_open)];
        let mut cells: Vec<Cell> = Vec::with_capacity(self.columns.len());
        let mut missing = vec![];
        for column in fields {
            let fits = document
                .get(&column.name)
                .is_some_and(|value| fits(value, &column.type_name));
            let value = fits.then(|| document.remove(&column.name)).flatten();
            if value.is_none() {
                missing.push(cells.len());
            }
            cells.push(match value {
                None | Some(Bson::Null) => None,
                Some(value) if column.type_name == MIXED => Some(json(&value)),
                Some(value) => Some(text(&value)),
            });
        }
        let is_whole = is_open || document.is_empty();
        if is_open {
            if document.is_empty() {
                missing.push(cells.len());
            }
            cells.push((!document.is_empty()).then(|| object(&document)));
        }
        Row {
            cells,
            missing,
            is_whole,
        }
    }
}

pub fn common<'a>(known: &'a str, new: &'a str) -> &'a str {
    match (known, new) {
        _ if known == new => known,
        (_, "null") => known,
        ("null", _) => new,
        _ if is_number(known) && is_number(new) => NUMBER,
        _ => MIXED,
    }
}

pub fn fits(value: &Bson, column: &str) -> bool {
    let type_name = type_name(value);
    type_name == column
        || matches!(value, Bson::Null)
        || column == MIXED
        || is_number(type_name) && is_number(column)
}

#[cfg(test)]
mod tests {
    use bson::doc;

    use super::*;

    fn table(documents: &[Document], open: bool) -> (Vec<String>, Table) {
        let table = Table::new(documents, open);
        let columns = table.columns.iter();
        let columns = columns.map(|column| format!("{} {}", column.name, column.type_name));
        (columns.collect(), table)
    }

    #[test]
    fn makes_columns_of_fields() {
        let documents = [
            doc! { "b": 1, "_id": 1, "n": null, "m": "1" },
            doc! { "_id": 2, "b": 2.0, "c": true, "m": 1 },
        ];
        let (columns, table) = table(&documents, false);
        assert_eq!(
            columns,
            ["_id int", "b number", "n null", "m mixed", "c bool"]
        );
        let cells = |row: usize| table.row(documents[row].clone()).cells;
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(cells(0), [some("1"), some("1"), None, some("\"1\""), None]);
        assert_eq!(
            cells(1),
            [some("2"), some("2.0"), None, some("1"), some("true")]
        );
        // `n` is null in the first one, and `c` is not there. The second one has no `n`.
        assert_eq!(table.row(documents[0].clone()).missing, [4]);
        assert_eq!(table.row(documents[1].clone()).missing, [2]);
    }

    #[test]
    fn loses_nothing_of_what_comes_later() {
        let (columns, table) = table(&[doc! { "_id": 1, "a": 1, "n": null }], true);
        assert_eq!(
            columns,
            ["_id int", "a int", "n mixed", "(other fields) object"]
        );
        let some = |text: &str| Some(text.to_owned());
        // A number stays in its column, a text would look like one.
        let later = doc! { "_id": 2, "a": 1.5, "n": "x", "z": { "y": 2_i64 } };
        assert_eq!(
            table.row(later).cells,
            [
                some("2"),
                some("1.5"),
                some("\"x\""),
                some(r#"{"z":{"y":{"$numberLong":"2"}}}"#)
            ]
        );
        let changed = doc! { "_id": 3, "a": "1" };
        let row = table.row(changed);
        assert_eq!(row.cells, [some("3"), None, None, some(r#"{"a":"1"}"#)]);
        assert_eq!((row.missing, row.is_whole), (vec![1, 2], true));
        let closed = Table::of(&table.columns[..3]);
        assert!(!closed.row(doc! { "_id": 2, "z": 1 }).is_whole);
        assert!(Table::new(&[], false).columns.is_empty());
    }
}
