//! SQLite gives a type to each value, not to each column. These are the rules to show a value as
//! text, and to choose the type of a text the user typed.

use rowdeo_core::{Cell, Error, Result, Values, lex::bind};
use rusqlite::types::Value;

use crate::split::DIALECT;

/// What a column does to the values written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Affinity {
    Text,
    /// INTEGER, REAL or NUMERIC: what looks like a number becomes one.
    Number,
    /// Keeps values as they are.
    None,
}

impl Affinity {
    /// From https://sqlite.org/datatype3.html#determination_of_column_affinity
    pub fn of(declared: &str, strict: bool) -> Self {
        let declared = declared.to_ascii_uppercase();
        let has = |parts: &[&str]| parts.iter().any(|part| declared.contains(part));
        if has(&["INT"]) {
            Self::Number
        } else if has(&["CHAR", "CLOB", "TEXT"]) {
            Self::Text
        } else if declared.is_empty() || has(&["BLOB"]) || (strict && declared == "ANY") {
            Self::None
        } else {
            Self::Number
        }
    }
}

/// What the grid shows.
pub fn text(value: &Value) -> Cell {
    Some(match value {
        Value::Null => return None,
        Value::Integer(number) => number.to_string(),
        // The shortest text that reads back as the same number. SQLite's own drops digits.
        Value::Real(number) if number.is_finite() => format!("{number:?}"),
        // The JSON of libSQL has no infinity: it sends null for both, and SQLite has no NaN.
        Value::Real(number) if number.is_nan() => "±Infinity".into(),
        Value::Real(number) if *number > 0.0 => "Infinity".into(),
        Value::Real(_) => "-Infinity".into(),
        Value::Text(text) => text.clone(),
        Value::Blob(bytes) => blob_literal(bytes),
    })
}

/// SQL for the review: it shows the type of each value.
pub fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Real(number) if number.is_infinite() => {
            if *number > 0.0 { "9e999" } else { "-9e999" }.into()
        }
        Value::Text(text) => format!("'{}'", text.replace('\'', "''")),
        other => text(other).unwrap_or_default(),
    }
}

fn blob_literal(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2 + 3);
    text.push_str("X'");
    for byte in bytes {
        for digit in [byte >> 4, byte & 15] {
            text.push(char::from(b"0123456789ABCDEF"[usize::from(digit)]));
        }
    }
    text.push('\'');
    text
}

fn blob(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix(['X', 'x'])?;
    let digits = digits.strip_prefix('\'')?.strip_suffix('\'')?.as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (pairs, rest) = digits.as_chunks::<2>();
    let bytes = pairs.iter().map(|[high, low]| {
        let byte = digit(*high)? * 16 + digit(*low)?;
        u8::try_from(byte).ok()
    });
    rest.is_empty().then(|| bytes.collect())?
}

/// Only when no digit is lost.
fn number(typed: &str) -> Option<Value> {
    if let Ok(number) = typed.parse::<i64>()
        && number.to_string() == typed
    {
        return Some(Value::Integer(number));
    }
    let value = Value::Real(typed.parse().ok()?);
    (short(&text(&value)?) == short(typed)).then_some(value)
}

/// `1.50` and `2.0` as `1.5` and `2`: the same number.
fn short(number: &str) -> &str {
    if !number.contains('.') || number.contains(['e', 'E']) {
        return number;
    }
    number.trim_end_matches('0').trim_end_matches('.')
}

/// Every value the grid would show as `shown`.
pub fn candidates(shown: &str) -> Vec<Value> {
    let blob = blob(shown).map(Value::Blob);
    let values = [Some(Value::Text(shown.into())), number(shown), blob];
    values.into_iter().flatten().collect()
}

/// The value to write for what the user typed. Where the column does not decide, `before` does:
/// the value it replaces.
pub fn typed(typed: &Cell, affinity: Affinity, before: Option<&Value>) -> Result<Value> {
    let Some(typed) = typed else {
        return Ok(Value::Null);
    };
    // Shown in place of bytes that are not UTF-8.
    if typed.contains('\u{fffd}') {
        return Err(Error::Unsupported(
            "this text has bytes that are not UTF-8 (shown as \u{fffd}), which Rowdeo cannot write"
                .into(),
        ));
    }
    let as_text = || Value::Text(typed.clone());
    let as_blob = || blob(typed).map(Value::Blob);
    Ok(match (affinity, before) {
        (Affinity::None, Some(Value::Text(_))) => as_text(),
        (Affinity::None, _) | (Affinity::Number, Some(Value::Blob(_))) => {
            as_blob().or_else(|| number(typed)).unwrap_or_else(as_text)
        }
        (Affinity::Text, Some(Value::Blob(_))) => as_blob().unwrap_or_else(as_text),
        (Affinity::Text, _) => as_text(),
        (Affinity::Number, _) => number(typed).unwrap_or_else(as_text),
    })
}

/// What a statement takes for its `:name`. A column turns a text into its own type, but nothing does
/// in `count(*) > :n`: there, no number is above a text. So a number that reads back as it was
/// typed is one. `place` is what stands for the nth value in the statement.
pub fn bound(
    statement: &str,
    values: &Values,
    place: fn(usize, &Value) -> String,
) -> Result<(String, Vec<Value>)> {
    let (_, cells) = bind(statement, DIALECT, values, false, |n| format!("?{n}"))?;
    let typed = cells.into_iter().map(|cell| match cell {
        None => Value::Null,
        Some(typed) => number(&typed)
            .filter(|number| text(number).as_deref() == Some(&*typed))
            .unwrap_or(Value::Text(typed)),
    });
    let bound: Vec<_> = typed.collect();
    let (sql, _) = bind(statement, DIALECT, values, false, |n| {
        place(n, &bound[n - 1])
    })?;
    Ok((sql, bound))
}

/// For the protocols that carry the type of each value.
pub fn numbered(n: usize, _: &Value) -> String {
    format!("?{n}")
}

/// A column may turn a value into another: `007` into 7, or a long integer into a rounded real.
pub fn check_stored(written: &Value, stored: &Value) -> Result<()> {
    let same = written == stored
        || matches!(stored, Value::Integer(_) | Value::Real(_))
            && !matches!(written, Value::Blob(_))
            && text(written).as_deref().map(short) == text(stored).as_deref().map(short);
    if same {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "the database would store {}, not {}",
        literal(stored),
        literal(written)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_affinity_rules() {
        for (declared, expected) in [
            ("BIGINT", Affinity::Number),
            ("CHARINT", Affinity::Number),
            ("varchar(8)", Affinity::Text),
            ("", Affinity::None),
            ("blob", Affinity::None),
            ("DOUBLE", Affinity::Number),
            ("DATETIME", Affinity::Number),
            ("ANY", Affinity::Number),
        ] {
            assert_eq!(Affinity::of(declared, false), expected, "{declared}");
        }
        assert_eq!(Affinity::of("ANY", true), Affinity::None);
    }

    #[test]
    fn numbers_keep_their_digits() {
        for (typed, expected) in [
            ("9223372036854775807", Some(Value::Integer(i64::MAX))),
            ("0.30000000000000004", Some(Value::Real(0.1 + 0.2))),
            ("1.50", Some(Value::Real(1.5))),
            ("1e100", Some(Value::Real(1e100))),
            ("-Infinity", Some(Value::Real(f64::NEG_INFINITY))),
            ("007", None),
            ("9223372036854775808", None),
            ("0.12345678901234567890", None),
            ("NaN", None),
            ("", None),
        ] {
            assert_eq!(number(typed), expected, "{typed}");
        }
    }

    #[test]
    fn a_number_is_bound_as_one_only_when_nothing_is_lost() {
        let typed = ["5", "1.5", "007", "1.50", "x"];
        let values = typed.map(|text| (format!("p{text}").replace('.', "_"), Some(text.into())));
        let sql = "select :p5, :p1_5, :p007, :p1_50, :px, :p5";
        let (sql, values) = bound(sql, &values.into(), numbered).unwrap();
        assert_eq!(sql, "select ?1, ?2, ?3, ?4, ?5, ?1");
        let text = |text: &str| Value::Text(text.into());
        let numbers = [Value::Integer(5), Value::Real(1.5)];
        assert_eq!(values[..2], numbers);
        assert_eq!(values[2..], [text("007"), text("1.50"), text("x")]);
    }

    #[test]
    fn blobs_read_back() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(blob(&blob_literal(&bytes)), Some(bytes));
        assert_eq!(blob("x'0aF'"), None);
        assert_eq!(blob("X'0g'"), None);
        assert_eq!(blob("X'"), None);
        assert_eq!(blob("X''"), Some(vec![]));
    }

    #[test]
    fn the_replaced_value_decides_when_the_column_does_not() {
        let typed = |text: &str, affinity, before: Option<Value>| {
            super::typed(&Some(text.into()), affinity, before.as_ref()).unwrap()
        };
        let text = |text: &str| Value::Text(text.into());
        use Affinity::*;
        assert_eq!(typed("5", None, Some(Value::Integer(1))), Value::Integer(5));
        assert_eq!(typed("5", None, Some(text("1"))), text("5"));
        assert_eq!(typed("X'00'", None, Some(text("1"))), text("X'00'"));
        assert_eq!(
            typed("X'00'", Text, Some(Value::Blob(vec![1]))),
            Value::Blob(vec![0])
        );
        assert_eq!(typed("5", Text, Option::None), text("5"));
        assert_eq!(typed("5", Number, Option::None), Value::Integer(5));
        assert!(super::typed(&Some("a\u{fffd}".into()), Text, Option::None).is_err());
    }
}
