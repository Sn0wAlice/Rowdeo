//! Rows written into a table from a file or another database, batch by batch.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{Cell, Column, Error, Kind, Result, Target, async_trait, script::is_plain_number};

/// Where new tables go in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Container {
    Connection,
    Database,
    Schema,
}

/// The table that gets the rows.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportTable {
    /// Names from the root, as in the tree view.
    pub path: Vec<String>,
    /// It does not exist yet.
    pub create: bool,
    /// The columns to write, in the order of the values. For a new table, the types are SQL that
    /// the user typed or accepted.
    pub columns: Vec<Column>,
}

impl ImportTable {
    /// `name type, …` for CREATE TABLE.
    pub fn definitions(&self, quote: impl Fn(&str) -> String) -> Result<String> {
        let columns: Result<Vec<_>> = self
            .columns
            .iter()
            .map(|Column { name, type_name }| {
                if name.trim().is_empty() || type_name.trim().is_empty() {
                    return Err(Error::Unsupported(
                        "every column needs a name and a type".into(),
                    ));
                }
                Ok(format!("    {} {type_name}", quote(name)))
            })
            .collect();
        Ok(format!("(\n{}\n)", columns?.join(",\n")))
    }
}

/// What an import will do, for the user to review.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    /// The statement that makes the table.
    pub create: Option<String>,
    pub target: Target,
    /// Those of `ImportTable`, with types that `Driver::kind` knows.
    pub columns: Vec<Column>,
    /// After an error, or when the user cancels, nothing stays.
    pub all_or_nothing: bool,
}

/// The rows that an import leaves behind after an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Left {
    pub rows: usize,
    /// There may be more otherwise: the answer of the server was lost.
    pub is_exact: bool,
}

/// An import on its own server connection. Nothing is written before `begin`.
#[async_trait]
pub trait Import: Send {
    /// Makes the table, if it is new. An error means that nothing was written.
    async fn begin(&mut self) -> Result<()>;
    /// Writes rows with bound values. A timestamp that ends with `+00` is in UTC, whatever the
    /// time zone of the server. `first` is the number of the first row, for the errors.
    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()>;
    /// The rows stay for good.
    async fn commit(&mut self) -> Result<()>;
    /// Takes back what can be, after an error or a cancellation.
    async fn undo(&mut self) -> Result<()>;
    /// What stays once `undo` is over. `None` when only the calls of `write` that worked are known.
    fn left(&self) -> Option<Left> {
        None
    }
    /// The cells of the next rows, by row and column, that are nothing at all rather than NULL.
    fn leave_out(&mut self, _cells: HashSet<(usize, usize)>) {}
    /// These rows as the user reviews them, for a database without SQL.
    fn review(&self, _rows: &[Vec<Cell>]) -> Option<Result<String>> {
        None
    }
}

/// What the values of a column need, whatever the database. The driver gives a type for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Of 64 bits, with a sign.
    Integer,
    /// Digits in all, and after the point.
    Decimal(u32, u32),
    /// A number of any size. This many digits after the point were seen.
    Number(u32),
    Float,
    Boolean,
    Date,
    Timestamp,
    /// In UTC.
    Instant,
    Bytes,
    Text,
}

impl Shape {
    /// From the type of a column of any database, and some of its values: SQLite puts anything
    /// anywhere.
    pub fn of(kind: Kind, type_name: &str, values: &[&str]) -> Self {
        if is_bytes(type_name) {
            return Self::Bytes;
        }
        let all = |is: fn(&str) -> bool| values.iter().all(|text| is(text));
        match kind {
            Kind::Number if all(is_plain_number) => {
                Self::number(&type_name.to_ascii_lowercase(), values)
            }
            // `NaN` and `inf` are floats too.
            Kind::Float if all(|text| text.parse::<f64>().is_ok()) => Self::Float,
            Kind::Number | Kind::Float if all(is_date) => Self::Date,
            Kind::Number | Kind::Float if all(is_timestamp) => Self::Timestamp,
            Kind::Number | Kind::Float | Kind::Text => Self::Text,
            Kind::Boolean => Self::Boolean,
            Kind::Date => Self::Date,
            Kind::Timestamp if values.iter().any(|text| has_offset(text)) => Self::Instant,
            Kind::Timestamp => Self::Timestamp,
        }
    }

    fn number(type_name: &str, values: &[&str]) -> Self {
        let has = |parts: &[&str]| parts.iter().any(|part| type_name.contains(part));
        if has(&["int256"]) {
            Self::Decimal(78, 0)
        } else if has(&["hugeint", "int128"]) {
            Self::Decimal(39, 0)
        } else if has(&["uint64", "ubigint", "bigint unsigned"]) {
            Self::Decimal(20, 0)
        } else if has(&["int", "year", "oid"]) {
            Self::Integer
        } else {
            let sizes = type_name.rsplit_once('(').map_or("", |(_, sizes)| sizes);
            let mut sizes = sizes
                .split([',', ')'])
                .map_while(|size| size.trim().parse().ok());
            let Some(digits) = sizes.next() else {
                let after = |text: &&str| text.split_once('.').map_or(0, |(_, end)| end.len());
                let seen = values.iter().map(after).max().unwrap_or(0);
                return Self::Number(seen.try_into().unwrap_or(u32::MAX));
            };
            Self::Decimal(digits, sizes.next().unwrap_or(0))
        }
    }
}

/// `bytea`, `longblob`, `varbinary(8)`, `BLOB`: each database writes their values its own way.
pub fn is_bytes(type_name: &str) -> bool {
    let name = type_name.trim().to_ascii_lowercase();
    let name = name.split(['(', ' ']).next().unwrap_or_default();
    name == "bytea" || name.ends_with("blob") || name.ends_with("binary")
}

// ponytail: a BLOB of DuckDB that holds the text X'41' reads as one byte. Ask the source driver
// for its bytes if that ever happens.
/// The bytes of such a value, from what the grid shows. `None` when it is not one: a column of
/// SQLite holds anything.
pub fn read_bytes(type_name: &str, text: &str) -> Option<Vec<u8>> {
    let hexadecimal = |digits: &str| {
        let digit = |byte: u8| char::from(byte).to_digit(16);
        let (pairs, rest) = digits.as_bytes().as_chunks::<2>();
        let bytes = pairs
            .iter()
            .map(|[high, low]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok());
        rest.is_empty().then(|| bytes.collect())?
    };
    if type_name == "bytea" {
        return hexadecimal(text.strip_prefix("\\x")?);
    }
    if let Some(digits) = text
        .strip_prefix("X'")
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return hexadecimal(digits);
    }
    // MySQL has its types in small letters, and DuckDB in capitals.
    if !type_name.contains(|c: char| c.is_ascii_uppercase()) {
        return hexadecimal(text.strip_prefix("0x")?);
    }
    let mut parts = text.split("\\x");
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.extend::<Vec<u8>>(hexadecimal(part.get(..2)?)?);
        bytes.extend(part.get(2..)?.as_bytes());
    }
    Some(bytes)
}

/// `00FF10`
pub fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn is_timestamp(text: &str) -> bool {
    text.get(..10).is_some_and(is_date) && text[10..].starts_with([' ', 'T']) && !has_offset(text)
}

/// `2024-02-29 12:34:56+02`
fn has_offset(text: &str) -> bool {
    text.get(11..)
        .is_some_and(|time| time.contains(['+', '-', 'Z']))
}

impl Error {
    /// Says which rows of the source failed, from 1.
    pub fn of_rows(self, first: usize, count: usize) -> Self {
        let rows = match count {
            1 => format!("Row {first}"),
            _ => format!("Rows {first} to {}", first + count - 1),
        };
        match self {
            Self::Server {
                code,
                message,
                line,
            } => Self::Server {
                code,
                line,
                message: format!("{rows}: {message}"),
            },
            Self::Unsupported(message) => Self::Unsupported(format!("{rows}: {message}")),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_a_column_holds() {
        let shape = Shape::of;
        for (type_name, expected) in [
            ("int4", Shape::Integer),
            ("Nullable(Int64)", Shape::Integer),
            ("UInt64", Shape::Decimal(20, 0)),
            ("bigint unsigned", Shape::Decimal(20, 0)),
            ("HUGEINT", Shape::Decimal(39, 0)),
            ("Nullable(Decimal(9, 2))", Shape::Decimal(9, 2)),
            ("DECIMAL(18,3)", Shape::Decimal(18, 3)),
            ("numeric", Shape::Number(0)),
        ] {
            assert_eq!(shape(Kind::Number, type_name, &["1"]), expected);
        }
        let seen = &["1", "2.50"];
        assert_eq!(shape(Kind::Number, "numeric", seen), Shape::Number(2));
        // As SQLite declares a date.
        let date = &["2024-02-29"];
        assert_eq!(shape(Kind::Float, "DATETIME", date), Shape::Date);
        let time = &["2024-02-29 12:00:00"];
        assert_eq!(shape(Kind::Float, "DATETIME", time), Shape::Timestamp);
        assert_eq!(shape(Kind::Float, "REAL", &["1.5", "NaN"]), Shape::Float);
        assert_eq!(shape(Kind::Number, "INTEGER", &["1", "x"]), Shape::Text);
        assert_eq!(shape(Kind::Float, "REAL", &[]), Shape::Float);
        let instant = &["2024-02-29 12:00:00+02"];
        assert_eq!(
            shape(Kind::Timestamp, "timestamptz", instant),
            Shape::Instant
        );
    }

    #[test]
    fn reads_the_bytes_of_every_database() {
        for (type_name, text) in [
            ("bytea", r"\x4100ff"),
            ("varbinary(8)", "0x4100FF"),
            ("BLOB", "X'4100FF'"),
            ("BLOB", r"A\x00\xFF"),
        ] {
            assert!(is_bytes(type_name));
            let bytes = read_bytes(type_name, text);
            assert_eq!(bytes.as_deref(), Some(&[0x41, 0, 0xff][..]), "{text}");
        }
        assert_eq!(read_bytes("bytea", "41"), None);
        assert_eq!(read_bytes("blob", "0x4"), None);
        assert_eq!(read_bytes("BLOB", r"\xé"), None);
        assert_eq!(hexadecimal(&[0x41, 0, 0xff]), "4100FF");
        assert!(!is_bytes("Nullable(String)") && !is_bytes("text"));
    }

    #[test]
    fn defines_columns() {
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
        };
        let mut table = ImportTable {
            path: vec!["t".into()],
            create: true,
            columns: vec![column("a", "INT"), column("b", "TEXT")],
        };
        let quote = |name: &str| format!("<{name}>");
        assert_eq!(
            table.definitions(quote).unwrap(),
            "(\n    <a> INT,\n    <b> TEXT\n)"
        );
        table.columns.push(column(" ", "INT"));
        assert!(table.definitions(quote).is_err());
    }
}
