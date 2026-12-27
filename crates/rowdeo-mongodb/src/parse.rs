//! Reads statements written as in the MongoDB shell: a chain of calls on `db`, whose arguments are
//! values. It is not JavaScript: nothing is ever evaluated.

use std::str::FromStr;

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use bson::{
    Binary, Bson, DateTime, Decimal128, Document, Regex, Timestamp, oid::ObjectId,
    spec::BinarySubtype,
};
use chrono::NaiveDateTime;
use rowdeo_core::{Error, Result};

use crate::lex::{Kind, Token, tokens};

/// Deeper than any document of the server, and shallow enough for the stack.
const DEPTH: usize = 100;

/// `db.orders.find({})` is `orders`, then `find` with one argument.
#[derive(Debug, PartialEq)]
pub enum Step {
    Name(String),
    Call(Call),
}

#[derive(Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub arguments: Vec<Bson>,
    pub line: usize,
}

struct Parser<'a> {
    text: &'a str,
    tokens: Vec<Token<'a>>,
    next: usize,
    depth: usize,
}

/// What follows `db` in one statement.
pub fn statement(text: &str) -> Result<Vec<Step>> {
    let mut parser = Parser::new(text);
    if !parser.takes_word("db") {
        return Err(parser.error("a statement starts with db, such as db.orders.find()"));
    }
    let mut steps = vec![];
    while !parser.is_over() {
        if parser.takes("[") {
            let Bson::String(name) = parser.value()? else {
                return Err(parser.error("a name goes between quotes: db[\"orders\"]"));
            };
            parser.expect("]")?;
            steps.push(Step::Name(name));
            continue;
        }
        parser.expect(".")?;
        let line = parser.line();
        let name = parser.word("a name")?.to_owned();
        steps.push(if parser.takes("(") {
            let arguments = parser.list(")")?;
            Step::Call(Call {
                name,
                arguments,
                line,
            })
        } else {
            Step::Name(name)
        });
    }
    Ok(steps)
}

/// The filter of a table tab: one object, and nothing else.
pub fn filter(text: &str) -> Result<Document> {
    let mut parser = Parser::new(text);
    let filter = if parser.is_over() {
        return Ok(Document::new());
    } else if parser.peek().is_some_and(|token| token.is("{")) {
        parser.value()?
    } else {
        Bson::Null
    };
    match filter {
        Bson::Document(filter) if parser.is_over() => Ok(filter),
        _ => Err(parser.error("a filter is one object, such as { status: \"paid\" }")),
    }
}

/// One value, and nothing else.
pub fn value(text: &str) -> Result<Bson> {
    let mut parser = Parser::new(text);
    let value = parser.value()?;
    match parser.is_over() {
        true => Ok(value),
        false => Err(parser.error("one value is expected")),
    }
}

/// What `name(text)` stands for, such as `ObjectId("…")`.
pub fn build(name: &str, text: &str) -> Result<Bson> {
    construct(name, false, &[text.into()]).map_err(|why| Error::Unsupported(why.into()))
}

pub fn error_on(line: usize, message: impl Into<String>) -> Error {
    // The only error that says where the mistake is.
    Error::Server {
        code: None,
        message: message.into(),
        line: Some(line),
    }
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            tokens: tokens(text),
            next: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.next).copied()
    }

    fn is_over(&self) -> bool {
        self.next >= self.tokens.len()
    }

    /// Of the next token, from 1.
    fn line(&self) -> usize {
        let last = self.tokens.last().map(|token| token.at);
        let at = self.peek().map(|token| token.at).or(last).unwrap_or(0);
        self.text[..at].matches('\n').count() + 1
    }

    fn error(&self, message: &str) -> Error {
        let found = match self.peek() {
            Some(token) => format!("near {}", token.text.chars().take(40).collect::<String>()),
            None => "at the end".into(),
        };
        error_on(self.line(), format!("Cannot read this, {found}: {message}"))
    }

    fn takes(&mut self, symbol: &str) -> bool {
        let found = self.peek().is_some_and(|token| token.is(symbol));
        self.next += usize::from(found);
        found
    }

    fn takes_word(&mut self, word: &str) -> bool {
        let mut found = self.peek().into_iter();
        let found = found.any(|token| token.kind == Kind::Word && token.text == word);
        self.next += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<()> {
        if self.takes(symbol) {
            return Ok(());
        }
        Err(self.error(&format!("{symbol} is expected here")))
    }

    fn word(&mut self, what: &str) -> Result<&'a str> {
        match self.peek() {
            Some(token) if token.kind == Kind::Word => {
                self.next += 1;
                Ok(token.text)
            }
            _ => Err(self.error(&format!("{what} is expected here"))),
        }
    }

    /// Up to `end`. A comma may follow the last value.
    fn list(&mut self, end: &str) -> Result<Vec<Bson>> {
        let mut values = vec![];
        while !self.takes(end) {
            values.push(self.value()?);
            if !self.takes(",") {
                self.expect(end)?;
                break;
            }
        }
        Ok(values)
    }

    fn value(&mut self) -> Result<Bson> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(self.error("there are too many levels"));
        }
        let value = self.any_value();
        self.depth -= 1;
        value
    }

    fn any_value(&mut self) -> Result<Bson> {
        let Some(token) = self.peek() else {
            return Err(self.error("a value is expected here"));
        };
        // Errors name the first token of the value.
        let start = self.next;
        self.next += 1;
        let value = match token.kind {
            Kind::Text => unescape(token.text).map(Bson::String),
            Kind::Number => number(token.text),
            Kind::Regex => regex_literal(token.text),
            Kind::Symbol => match token.text {
                "[" => return self.list("]").map(Bson::Array),
                "{" => {
                    let object = self.object()?;
                    extended(object)
                }
                "-" | "+" => {
                    let sign = token.text;
                    match self.peek() {
                        Some(next) if next.kind == Kind::Number => {
                            self.next += 1;
                            number(&format!("{sign}{}", next.text))
                        }
                        Some(next) if next.text == "Infinity" => {
                            self.next += 1;
                            Ok(Bson::Double(match sign {
                                "-" => f64::NEG_INFINITY,
                                _ => f64::INFINITY,
                            }))
                        }
                        _ => Err("a number is expected after the sign"),
                    }
                }
                _ => Err("a value is expected here"),
            },
            Kind::Word => match token.text {
                "true" => Ok(Bson::Boolean(true)),
                "false" => Ok(Bson::Boolean(false)),
                "null" => Ok(Bson::Null),
                "NaN" => Ok(Bson::Double(f64::NAN)),
                "Infinity" => Ok(Bson::Double(f64::INFINITY)),
                "MinKey" | "MaxKey" => {
                    if self.takes("(") {
                        self.expect(")")?;
                    }
                    Ok(match token.text {
                        "MinKey" => Bson::MinKey,
                        _ => Bson::MaxKey,
                    })
                }
                word => {
                    let new = word == "new";
                    let name = if new { self.word("a type")? } else { word };
                    if self.takes("(") {
                        let arguments = self.list(")")?;
                        construct(name, new, &arguments)
                    } else {
                        Err(
                            "Rowdeo reads values, not JavaScript: it knows no variables. A text goes between quotes",
                        )
                    }
                }
            },
        };
        value.map_err(|message| {
            self.next = start;
            self.error(message)
        })
    }

    fn object(&mut self) -> Result<Document> {
        let mut object = Document::new();
        while !self.takes("}") {
            let key = match self.peek() {
                Some(token) if matches!(token.kind, Kind::Word | Kind::Number) => {
                    token.text.to_owned()
                }
                Some(token) if token.kind == Kind::Text => {
                    unescape(token.text).map_err(|message| self.error(message))?
                }
                _ => return Err(self.error("the name of a field, or }, is expected here")),
            };
            if object.contains_key(&key) {
                // JavaScript would silently forget the first one.
                return Err(self.error("this field is there twice: join the two with $and"));
            }
            self.next += 1;
            self.expect(":")?;
            object.insert(key, self.value()?);
            if !self.takes(",") {
                self.expect("}")?;
                break;
            }
        }
        Ok(object)
    }
}

type Read<T = Bson> = std::result::Result<T, &'static str>;

fn unescape(text: &str) -> Read<String> {
    let quote = text.chars().next().unwrap_or_default();
    let inside = text[quote.len_utf8()..].strip_suffix(quote);
    let mut chars = inside.ok_or("this text is not closed")?.chars();
    let mut read = String::new();
    // Characters above 16 bits may be written in two halves.
    let mut units: Vec<u16> = vec![];
    loop {
        let char = chars.next();
        let escape = if char == Some('\\') {
            chars.next()
        } else {
            None
        };
        if escape == Some('u') && !chars.as_str().starts_with('{') {
            units.push(hex(&mut chars, 4)? as u16);
            continue;
        }
        if !units.is_empty() {
            let halves = String::from_utf16(&units).map_err(|_| "this is not a character")?;
            read.push_str(&halves);
            units.clear();
        }
        read.push(match (char, escape) {
            (None, _) => return Ok(read),
            (Some('\\'), None) => return Err("this text is not closed"),
            (Some('\\'), Some(escape)) => match escape {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'v' => '\u{b}',
                '0' => '\0',
                'x' => char::from(hex(&mut chars, 2)? as u8),
                'u' => {
                    let (digits, rest) = chars.as_str()[1..]
                        .split_once('}')
                        .ok_or("this is not a character")?;
                    let code = u32::from_str_radix(digits, 16).ok();
                    chars = rest.chars();
                    code.and_then(char::from_u32)
                        .ok_or("this is not a character")?
                }
                other => other,
            },
            (Some('$'), _) if quote == '`' && chars.as_str().starts_with('{') => {
                return Err("Rowdeo reads values, not JavaScript: ${…} is not replaced");
            }
            (Some(char), _) => char,
        });
    }
}

fn hex(chars: &mut std::str::Chars<'_>, length: usize) -> Read<u32> {
    let digits = chars.as_str().get(..length);
    let digits = digits.filter(|digits| digits.chars().all(|c| c.is_ascii_hexdigit()));
    let code = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
    *chars = chars.as_str().get(length..).unwrap_or_default().chars();
    code.ok_or("this is not a character")
}

/// As the server would store it: an int if it fits, then a long. The shell would round what is
/// larger than 2^53.
fn number(text: &str) -> Read {
    if let Ok(number) = text.parse::<i32>() {
        return Ok(Bson::Int32(number));
    }
    if let Ok(number) = text.parse::<i64>() {
        return Ok(Bson::Int64(number));
    }
    // Only digits, a dot and an exponent get here, but not `1_000` or `0x1F`.
    let plain = text
        .chars()
        .all(|c| c.is_ascii_digit() || ".eE+-".contains(c));
    let number = text.parse::<f64>().ok().filter(|_| plain);
    number.map(Bson::Double).ok_or("this is not a number")
}

fn regex_literal(text: &str) -> Read {
    let end = text.rfind('/').filter(|end| *end > 0);
    let end = end.ok_or("this regular expression is not closed")?;
    regex(&text[1..end].replace("\\/", "/"), &text[end + 1..])
}

fn regex(pattern: &str, options: &str) -> Read {
    let mut options: Vec<_> = options.chars().collect();
    options.sort_unstable();
    options.dedup();
    if options.iter().any(|option| !"imsux".contains(*option)) {
        return Err("a regular expression only has the options i, m, s, u and x");
    }
    let options: String = options.into_iter().collect();
    let odd = "a regular expression cannot hold a zero character";
    Ok(Bson::RegularExpression(Regex {
        pattern: pattern.try_into().map_err(|_| odd)?,
        options: options.try_into().map_err(|_| odd)?,
    }))
}

/// ISO 8601, and what the grid shows. Without a time zone, it is UTC.
fn date(text: &str) -> Read {
    let odd = "this is not a date: write it 2024-02-29T12:34:56Z";
    let text = text.trim();
    let day_only = if text.len() == 10 {
        format!("{text}T00:00:00")
    } else {
        text.replacen(' ', "T", 1)
    };
    let zoned = day_only.replacen('Z', "+00", 1);
    let with_zone = ["%Y-%m-%dT%H:%M:%S%.f%#z", "%Y-%m-%dT%H:%M%#z"]
        .iter()
        .find_map(|format| chrono::DateTime::parse_from_str(&zoned, format).ok())
        .map(|date| date.timestamp_millis());
    let without = || {
        ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"]
            .iter()
            .find_map(|format| NaiveDateTime::parse_from_str(&day_only, format).ok())
            .map(|date| date.and_utc().timestamp_millis())
    };
    let millis = with_zone.or_else(without).ok_or(odd)?;
    Ok(Bson::DateTime(DateTime::from_millis(millis)))
}

fn oid(text: &str) -> Read {
    let id = ObjectId::parse_str(text).map_err(|_| "an ObjectId has 24 hexadecimal digits")?;
    Ok(Bson::ObjectId(id))
}

fn uuid(text: &str) -> Read {
    let digits: String = text.chars().filter(|char| *char != '-').collect();
    let bytes: Option<Vec<u8>> = (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok())
        .collect();
    let bytes = bytes.filter(|bytes| bytes.len() == 16);
    Ok(Bson::Binary(Binary {
        subtype: BinarySubtype::Uuid,
        bytes: bytes.ok_or("a UUID has 32 hexadecimal digits")?,
    }))
}

fn binary(subtype: u8, base64: &str) -> Read {
    Ok(Bson::Binary(Binary {
        subtype: subtype.into(),
        bytes: BASE64
            .decode(base64)
            .map_err(|_| "these bytes are not in base64")?,
    }))
}

fn decimal(text: &str) -> Read {
    let number = Decimal128::from_str(text).map_err(|_| "this is not a decimal number")?;
    Ok(Bson::Decimal128(number))
}

fn small(value: Option<&Bson>) -> Read<u32> {
    let number = match value {
        Some(Bson::Int32(number)) => u32::try_from(*number).ok(),
        Some(Bson::Int64(number)) => u32::try_from(*number).ok(),
        _ => None,
    };
    number.ok_or("a positive number is expected here")
}

/// `ObjectId("…")` and the like.
fn construct(name: &str, new: bool, arguments: &[Bson]) -> Read {
    match (name, arguments) {
        ("ObjectId", [Bson::String(id)]) => oid(id),
        ("ISODate", []) => Ok(Bson::DateTime(DateTime::now())),
        ("Date", []) if new => Ok(Bson::DateTime(DateTime::now())),
        ("ISODate", [Bson::String(text)]) => date(text),
        ("Date", [Bson::String(text)]) if new => date(text),
        ("Date", [Bson::Int32(millis)]) if new => {
            Ok(Bson::DateTime(DateTime::from_millis(i64::from(*millis))))
        }
        ("Date", [Bson::Int64(millis)]) if new => {
            Ok(Bson::DateTime(DateTime::from_millis(*millis)))
        }
        ("Date", _) => Err("write a date as ISODate(\"2024-02-29T12:34:56Z\")"),
        ("NumberInt" | "Int32", [value]) => match value {
            Bson::Int32(_) => Ok(value.clone()),
            Bson::String(text) => {
                let number = text
                    .trim()
                    .parse()
                    .map_err(|_| "this does not fit in an int");
                number.map(Bson::Int32)
            }
            _ => Err("this does not fit in an int"),
        },
        ("NumberLong" | "Long", [value]) => match value {
            Bson::Int32(number) => Ok(Bson::Int64(i64::from(*number))),
            Bson::Int64(_) => Ok(value.clone()),
            Bson::String(text) => {
                let number = text
                    .trim()
                    .parse()
                    .map_err(|_| "this does not fit in a long");
                number.map(Bson::Int64)
            }
            _ => Err("this does not fit in a long"),
        },
        ("Double", [value]) => match value {
            Bson::Int32(number) => Ok(Bson::Double(f64::from(*number))),
            Bson::Double(_) => Ok(value.clone()),
            Bson::String(text) => {
                let number = text.trim().parse().map_err(|_| "this is not a number");
                number.map(Bson::Double)
            }
            _ => Err("this is not a number"),
        },
        ("NumberDecimal" | "Decimal128", [value]) => match value {
            Bson::Int32(number) => decimal(&number.to_string()),
            Bson::Int64(number) => decimal(&number.to_string()),
            Bson::String(text) => decimal(text),
            _ => Err("write a decimal between quotes: NumberDecimal(\"1.10\")"),
        },
        ("UUID", [Bson::String(text)]) => uuid(text),
        ("BinData", [subtype, Bson::String(base64)]) => {
            let subtype = small(Some(subtype))?;
            binary(
                u8::try_from(subtype).map_err(|_| "this type of bytes does not exist")?,
                base64,
            )
        }
        ("Timestamp", [Bson::Document(at)]) => timestamp(at.get("t"), at.get("i")),
        ("Timestamp", [time, increment]) => timestamp(Some(time), Some(increment)),
        ("RegExp", [Bson::String(pattern)]) => regex(pattern, ""),
        ("RegExp", [Bson::String(pattern), Bson::String(options)]) => regex(pattern, options),
        (
            "ObjectId" | "ISODate" | "NumberInt" | "Int32" | "NumberLong" | "Long" | "Double"
            | "NumberDecimal" | "Decimal128" | "UUID" | "BinData" | "Timestamp" | "RegExp",
            _,
        ) => Err("this does not take these values"),
        _ => Err("Rowdeo reads values, not JavaScript: it does not know this function"),
    }
}

fn timestamp(time: Option<&Bson>, increment: Option<&Bson>) -> Read {
    Ok(Bson::Timestamp(Timestamp {
        time: small(time)?,
        increment: small(increment)?,
    }))
}

/// Extended JSON: an object that stands for one value, such as `{ "$oid": "…" }`.
fn extended(object: Document) -> Read {
    let mut fields = object.iter();
    let (Some((name, value)), None) = (fields.next(), fields.next()) else {
        return Ok(Bson::Document(object));
    };
    match (&**name, value) {
        ("$oid", Bson::String(text)) => oid(text),
        ("$uuid", Bson::String(text)) => uuid(text),
        ("$date", Bson::String(text)) => date(text),
        ("$date", Bson::Int64(millis)) => Ok(Bson::DateTime(DateTime::from_millis(*millis))),
        ("$numberInt", Bson::String(_)) => {
            construct("NumberInt", false, std::slice::from_ref(value))
        }
        ("$numberLong", Bson::String(_)) => {
            construct("NumberLong", false, std::slice::from_ref(value))
        }
        ("$numberDouble", Bson::String(_)) => {
            construct("Double", false, std::slice::from_ref(value))
        }
        ("$numberDecimal", Bson::String(text)) => decimal(text),
        ("$binary", Bson::Document(parts)) => {
            let subtype = parts.get_str("subType").unwrap_or_default();
            let subtype = u8::from_str_radix(subtype, 16);
            binary(
                subtype.map_err(|_| "this type of bytes does not exist")?,
                parts.get_str("base64").map_err(|_| "there are no bytes")?,
            )
        }
        ("$regularExpression", Bson::Document(parts)) => regex(
            parts
                .get_str("pattern")
                .map_err(|_| "there is no pattern")?,
            parts.get_str("options").unwrap_or_default(),
        ),
        ("$timestamp", Bson::Document(at)) => timestamp(at.get("t"), at.get("i")),
        ("$minKey", Bson::Int32(1)) => Ok(Bson::MinKey),
        ("$maxKey", Bson::Int32(1)) => Ok(Bson::MaxKey),
        _ => Ok(Bson::Document(object)),
    }
}

#[cfg(test)]
mod tests {
    use bson::doc;

    use super::*;
    use crate::value::json;

    fn value(text: &str) -> Result<Bson> {
        filter(&format!("{{ v: {text} }}")).map(|mut found| found.remove("v").unwrap())
    }

    #[test]
    fn reads_a_chain_of_calls() {
        let steps = statement("db.a[\"b.c\"].find({ x: 1, }, [])\n  .limit(5)").unwrap();
        let call = |name: &str, arguments, line| {
            Step::Call(Call {
                name: name.into(),
                arguments,
                line,
            })
        };
        assert_eq!(
            steps,
            [
                Step::Name("a".into()),
                Step::Name("b.c".into()),
                call("find", vec![doc! { "x": 1 }.into(), Bson::Array(vec![])], 1),
                call("limit", vec![5.into()], 2),
            ]
        );
    }

    #[test]
    fn reads_values_with_their_type() {
        for (text, expected) in [
            ("5", "5"),
            ("-5", "-5"),
            ("5.0", "5.0"),
            ("1e3", "1000.0"),
            ("-0.0", "-0.0"),
            ("9007199254740993", r#"{"$numberLong":"9007199254740993"}"#),
            (
                "-9223372036854775808",
                r#"{"$numberLong":"-9223372036854775808"}"#,
            ),
            ("NumberLong('7')", r#"{"$numberLong":"7"}"#),
            ("NumberDecimal(\"1.10\")", r#"{"$numberDecimal":"1.10"}"#),
            ("-Infinity", r#"{"$numberDouble":"-Infinity"}"#),
            (
                r#"'a\'\n\u00e9\ud83e\udd80\u{1F980}\x41"'"#,
                r#""a'\né🦀🦀A\"""#,
            ),
            ("`a\nb`", r#""a\nb""#),
            (
                "/a\\/b[/]/mi",
                r#"{"$regularExpression":{"pattern":"a/b[/]","options":"im"}}"#,
            ),
            (
                "ObjectId('65a000000000000000000001')",
                r#"{"$oid":"65a000000000000000000001"}"#,
            ),
            (
                "ISODate('2024-02-29')",
                r#"{"$date":"2024-02-29T00:00:00Z"}"#,
            ),
            (
                "new Date('2024-02-29T12:34:56.123+02:00')",
                r#"{"$date":"2024-02-29T10:34:56.123Z"}"#,
            ),
            (
                "ISODate('2024-02-29 12:34:56+00')",
                r#"{"$date":"2024-02-29T12:34:56Z"}"#,
            ),
            ("[1, [true, null], {},]", "[1,[true,null],{}]"),
            ("{ $gt: 1, 'a.b': 2, 3: 4 }", r#"{"$gt":1,"a.b":2,"3":4}"#),
        ] {
            assert_eq!(json(&value(text).unwrap()), expected, "{text}");
        }
    }

    /// What the grid shows can be pasted into a query.
    #[test]
    fn reads_what_it_writes() {
        for text in [
            r#"{"$oid":"65a000000000000000000001"}"#,
            r#"{"$uuid":"00112233-4455-6677-8899-aabbccddeeff"}"#,
            r#"{"$date":"1950-01-01T00:00:00.001Z"}"#,
            r#"{"$date":{"$numberLong":"8640000000000000"}}"#,
            r#"{"$binary":{"base64":"AP8=","subType":"80"}}"#,
            r#"{"$timestamp":{"t":4294967295,"i":6}}"#,
            r#"{"$regularExpression":{"pattern":"^a\"b","options":"i"}}"#,
            r#"{"$numberDouble":"NaN"}"#,
            r#"{"$numberDecimal":"9.999999999999999999999999999999999E+6144"}"#,
            r#"{"$minKey":1}"#,
            r#"{"$maxKey":1}"#,
            r#"[1,2.0,{"$numberLong":"3"},"\u0000é",{"a":{"b.c":null}}]"#,
        ] {
            assert_eq!(json(&value(text).unwrap()), text);
        }
    }

    #[test]
    fn refuses_what_it_does_not_understand() {
        for text in [
            "x",
            "1 + 1",
            "'a",
            "/a",
            "/a/g",
            "{ a }",
            "{ a: 1, a: 2 }",
            "[1",
            "f(1)",
            "new Date(2024, 1, 1)",
            "Date()",
            "() => 1",
            "0x1F",
            "1_0",
            "`${a}`",
            "'\\ud83e'",
            "'\\u12'",
            "ObjectId('x')",
            "UUID('é')",
            "NumberInt(3000000000)",
            "- 'a'",
            "",
            "{ $oid: 'x' }",
            "NumberDecimal('1,5')",
            "ISODate('29/02/2024')",
            "'\\u{110000}'",
        ] {
            assert!(value(text).is_err(), "{text}");
        }
        assert!(value(&"[".repeat(100_000)).is_err());
        assert!(value(&"{a:".repeat(100_000)).is_err());
        for text in [
            "",
            "find()",
            "db.a.find(",
            "db.a find()",
            "db..a",
            "db[1]",
            "db.a.find())",
        ] {
            assert!(statement(text).is_err(), "{text}");
        }
        for text in ["[]", "{} {}", "a = 1", "{a: 1}).sort({b: 1}"] {
            assert!(filter(text).is_err(), "{text}");
        }
        assert_eq!(filter(" // all").unwrap(), doc! {});
        let Err(Error::Server { line, message, .. }) = statement("db.a.find({\n  a: b\n})") else {
            panic!("no error");
        };
        assert_eq!(line, Some(2), "{message}");
    }
}
