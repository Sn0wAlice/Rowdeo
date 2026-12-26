//! Writes values. Even in strict mode, the server silently rounds 1.5 to 2 in an INT, cuts the
//! spaces at the end of a CHAR and takes '1' for the first value of an ENUM. So each value is
//! checked first against the type of its column: what is stored must be what was typed.

use rowdeo_core::{Cell, Error, Result};
use serde_json::Value;

use crate::introspect::{Engine, Field};

/// For the review only.
pub fn literal(value: &Cell) -> String {
    match value {
        Some(text) => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''")),
        None => "NULL".into(),
    }
}

/// `place` writes the value itself, as a literal or as a parameter.
pub fn expression(field: &Field, value: &Cell, mut place: impl FnMut(&Cell) -> String) -> String {
    let Some(text) = value else {
        return place(value);
    };
    match &*parts(&field.type_name).0 {
        // The grid shows them in base 16 and 2.
        name if is_bytes(name) => {
            let digits = text.strip_prefix("0x").unwrap_or(text);
            format!("UNHEX({})", place(&Some(digits.into())))
        }
        "bit" => format!("CAST(CONV({}, 2, 10) AS UNSIGNED)", place(value)),
        _ => place(value),
    }
}

/// `decimal(12,2) unsigned` is `decimal` and `12,2`. SingleStore writes some names in capitals.
pub fn parts(type_name: &str) -> (String, &str) {
    let end = type_name.find(['(', ' ']).unwrap_or(type_name.len());
    let (name, rest) = type_name.split_at(end);
    let arguments = rest
        .strip_prefix('(')
        .and_then(|rest| rest.rsplit_once(')'));
    (
        name.to_lowercase(),
        arguments.map_or("", |(arguments, _)| arguments),
    )
}

fn is_bytes(name: &str) -> bool {
    name.ends_with("blob") || name.ends_with("binary")
}

pub fn is_zero(value: &Cell) -> bool {
    let number = value.as_deref().and_then(Number::parse);
    number.is_some_and(|number| number.digits.is_empty())
}

/// Refuses what the server would store differently. The server refuses the rest itself.
pub fn check(engine: Engine, field: &Field, value: &Cell) -> Result<()> {
    let problem = match value {
        // The BOOLEAN of Doris. In MySQL, 2 fits in it.
        Some(text) if engine == Engine::Doris && field.type_name == "tinyint(1)" => {
            (!matches!(&**text, "0" | "1")).then(|| "it is 0 or 1".into())
        }
        Some(text) => problem(&field.type_name, text),
        // Not always refused by the server: some columns take the current date instead.
        None if !field.nullable => Some("it cannot be NULL".into()),
        None => None,
    };
    match problem {
        Some(problem) => Err(Error::Unsupported(format!(
            "Column \"{}\": {problem}",
            field.name
        ))),
        None => Ok(()),
    }
}

fn problem(type_name: &str, text: &str) -> Option<String> {
    let (name, arguments) = parts(type_name);
    let name = &*name;
    let mut sizes = arguments.split(',').map(|size| size.trim().parse().ok());
    let size: usize = sizes.next().flatten().unwrap_or(0);
    let scale: Option<usize> = sizes.next().flatten();
    let expected = |right: bool, what: &str| {
        (!right).then(|| format!("{} is not {what}", literal(&Some(text.into()))))
    };
    match name {
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "largeint" => expected(
            Number::parse(text).is_some_and(|number| number.decimals() == 0),
            "a whole number",
        ),
        "decimal" | "float" | "double" => {
            let Some(number) = Number::parse(text) else {
                return expected(false, "a number");
            };
            let scale = scale.or((name == "decimal").then_some(0));
            if let Some(scale) = scale.filter(|scale| number.decimals() > *scale) {
                return Some(format!("the server would round {text} to {scale} decimals"));
            }
            let stored = match name {
                "decimal" => return None,
                "float" => format!("{:?}", text.parse::<f32>().ok()?),
                _ => format!("{:?}", text.parse::<f64>().ok()?),
            };
            (Number::parse(&stored) != Some(number))
                .then(|| format!("the server would store {stored}, not {text}"))
        }
        "year" => expected(is_like(text, "0000"), "a year of four digits"),
        "date" => expected(is_like(text, "0000-00-00"), "a date like 2024-02-29"),
        "datetime" | "timestamp" => {
            let (date, time) = text.split_once([' ', 'T']).unwrap_or((text, "00:00"));
            let right = is_like(date, "0000-00-00") && is_time(time, size);
            let what = format!("a date like 2024-02-29 12:34:56, with {size} decimals at most");
            expected(right, &what)
        }
        "time" => {
            let what = format!("a time like 12:34:56, with {size} decimals at most");
            // Up to 838 hours.
            let time = text.strip_prefix('-').unwrap_or(text);
            let long = time.starts_with(|c: char| c.is_ascii_digit()) && is_time(&time[1..], size);
            expected(long || is_time(time, size), &what)
        }
        "char" | "varchar" if text.chars().count() > size => {
            Some(format!("it holds {size} characters at most"))
        }
        "char" if text.ends_with(' ') => {
            Some("the server would remove the spaces at the end".into())
        }
        "enum" => expected(
            members(arguments).iter().any(|member| member == text),
            "one of its values",
        ),
        "set" => {
            let members = members(arguments);
            let mut left = members.iter();
            let right = text.is_empty()
                || text
                    .split(',')
                    .all(|part| left.any(|member| member == part));
            expected(right, "a list of its values, in their order")
        }
        "bit" => {
            let digits = text.bytes().all(|byte| matches!(byte, b'0' | b'1'));
            let what = format!("made of {size} zeros and ones at most");
            expected(digits && (1..=size).contains(&text.len()), &what)
        }
        name if is_bytes(name) => {
            let digits = text.strip_prefix("0x").filter(|digits| {
                digits.len() % 2 == 0 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
            let Some(digits) = digits else {
                return expected(false, "bytes like 0x00FF10");
            };
            (name == "binary" && digits.len() != size * 2)
                .then(|| format!("it holds exactly {size} bytes"))
        }
        "json" => json_problem(text),
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "string" => None,
        // MariaDB, then Doris. They only have one meaning, however they are written.
        "uuid" | "inet4" | "inet6" | "ipv4" | "ipv6" => None,
        _ => Some(format!("Rowdeo cannot write the type {type_name} yet")),
    }
}

/// `text` has digits where `pattern` has zeros, and is the same elsewhere.
fn is_like(text: &str, pattern: &str) -> bool {
    let like = |(byte, pattern): (u8, u8)| match pattern {
        b'0' => byte.is_ascii_digit(),
        _ => byte == pattern,
    };
    text.len() == pattern.len() && text.bytes().zip(pattern.bytes()).all(like)
}

fn is_time(text: &str, decimals: usize) -> bool {
    let (time, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let digits = !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit());
    let exact = fraction.trim_end_matches('0').len() <= decimals;
    digits && exact && (is_like(time, "00:00:00") || is_like(time, "00:00") && time == text)
}

/// `'a','it''s'` is `a` and `it's`. SingleStore writes `\'` and `\\`.
fn members(arguments: &str) -> Vec<String> {
    let inner = arguments
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''));
    let members = inner.map(|inner| inner.split("','"));
    let members = members.into_iter().flatten();
    let plain = |member: &str| {
        let member = member.replace("''", "'").replace(r"\'", "'");
        member.replace(r"\\", r"\")
    };
    members.map(plain).collect()
}

/// A number without the ways to write it: 1.50, 15e-1 and +01.5 are the same.
#[derive(Debug, PartialEq, Eq)]
struct Number {
    negative: bool,
    /// Neither starts nor ends with a zero.
    digits: String,
    /// Power of ten of the last digit.
    exponent: i64,
}

impl Number {
    fn parse(text: &str) -> Option<Self> {
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?.into()),
            None => (text, 0),
        };
        let negative = mantissa.starts_with('-');
        let mantissa = mantissa.strip_prefix(['-', '+']).unwrap_or(mantissa);
        let (whole, decimals) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let all = [whole, decimals].concat();
        if all.is_empty() || !all.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let digits = all.trim_end_matches('0');
        if digits.trim_start_matches('0').is_empty() {
            return Some(Self {
                negative: false,
                digits: String::new(),
                exponent: 0,
            });
        }
        let removed = all.len() - digits.len();
        Some(Self {
            negative,
            digits: digits.trim_start_matches('0').to_owned(),
            exponent: exponent - i64::try_from(decimals.len()).ok()?
                + i64::try_from(removed).ok()?,
        })
    }

    fn decimals(&self) -> usize {
        usize::try_from(-self.exponent).unwrap_or(0)
    }
}

/// The server keeps the last of two members with the same name, and rounds long numbers.
fn json_problem(text: &str) -> Option<String> {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => return Some(format!("this is not valid JSON: {error}")),
    };
    let (mut members, mut at) = (0, 0);
    let bytes = text.as_bytes();
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'-' | b'0'..=b'9' => {
                let end =
                    |byte: &u8| !matches!(byte, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E');
                let length = bytes[at..].iter().position(end);
                let end = length.map_or(bytes.len(), |length| at + length);
                let number = &text[at..end];
                let whole = number.parse::<i64>().is_ok() || number.parse::<u64>().is_ok();
                let stored = format!("{:?}", number.parse::<f64>().ok()?);
                if !whole && Number::parse(&stored) != Number::parse(number) {
                    return Some(format!("the server would store {stored}, not {number}"));
                }
                at = end;
            }
            byte => {
                members += usize::from(byte == b':');
                at += 1;
            }
        }
    }
    (count_members(&value) != members).then(|| "two members have the same name".into())
}

fn count_members(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(count_members).sum(),
        Value::Object(members) => {
            members.len() + members.values().map(count_members).sum::<usize>()
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_what_is_stored_as_typed() {
        for (type_name, right, wrong) in [
            (
                "int",
                &["0", "-12", "+7", "1e3", "2.0"][..],
                &["", "1.5", "x", "0x1", "1 "][..],
            ),
            (
                "decimal(5,2) unsigned",
                &["1.5", "1.500", "123.45"],
                &["1.005", "", ".", "1,5"],
            ),
            (
                "float",
                &["0.1", "16777216", "1.5e-10"],
                &["16777217", "0.123456789", "nan", "1e99"],
            ),
            (
                "double",
                &["0.1", "1e100", "-0"],
                &["0.12345678901234567890", "inf"],
            ),
            ("double(5,1)", &["0.1"], &["0.15"]),
            ("year", &["2024"], &["24", "0"]),
            (
                "date",
                &["2024-02-29", "0000-00-00"],
                &["2024-2-9", "20240229", "2024-02-29 00:00:00"],
            ),
            (
                "datetime",
                &["2024-02-29", "2024-02-29 12:34", "2024-02-29T12:34:56.0"],
                &[
                    "2024-02-29 12:34:56.5",
                    "2024-02-29 12",
                    "2024-02-29 12:34:56+02:00",
                    "2024-02-29 12:34.5",
                ],
            ),
            (
                "timestamp(3)",
                &["2024-02-29 12:34:56.123"],
                &["2024-02-29 12:34:56.1234", "2024-02-29 12:34:56."],
            ),
            (
                "time",
                &["12:34", "-838:59:59"],
                &["12", "1234:00:00", "12:34:56.7", ""],
            ),
            ("varchar(3)", &["é🦀b", "a  "], &["a   "]),
            ("char(3)", &["ab", ""], &["ab ", "abcd"]),
            (
                "enum('a','it''s','1,2')",
                &["a", "it's", "1,2"],
                &["1", "A", ""],
            ),
            (r"ENUM('it\'s','a\\b')", &["it's", r"a\b"], &[r"it\'s"]),
            (
                "set('a','b','c')",
                &["", "a,c", "b"],
                &["c,a", "a,a", "d", "a,"],
            ),
            ("bit(3)", &["1", "101"], &["", "2", "1011"]),
            ("binary(2)", &["0x00ff"], &["0x00", "00ff", "ab"]),
            ("longblob", &["0x", "0xFF"], &["0xF", "0xGG", "text"]),
            (
                "json",
                &[
                    r#"{"a": [1.10, "x\":1"], "b": 18446744073709551615}"#,
                    "null",
                ],
                &[
                    "{",
                    "123456789012345678901",
                    r#"{"a": 1, "a": 1}"#,
                    "0.12345678901234567890",
                ],
            ),
            ("geometry", &[], &["0x00"]),
        ] {
            for text in right {
                assert_eq!(problem(type_name, text), None, "{type_name} {text}");
            }
            for text in wrong {
                assert!(problem(type_name, text).is_some(), "{type_name} {text}");
            }
        }
    }

    #[test]
    fn literals_cannot_be_escaped() {
        let hostile = Some(r"\'; --".into());
        assert_eq!(literal(&hostile), r"'\\''; --'");
        assert_eq!(literal(&None), "NULL");
    }
}
