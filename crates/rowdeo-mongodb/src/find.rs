//! What finds documents from a column of the grid, or from a text: filters written as in the shell.

use rowdeo_core::{
    Column, Error, Filters, Result, Search,
    explore::Measure,
    filter::{Subject, Test},
    search::Holds,
};

use crate::{
    parse,
    value::{self, MIXED, NUMBER, OTHERS, quoted, shell},
};

/// Whether a filter can name this field: the server would look for `b` inside `a`, and refuses
/// the others.
pub fn is_plain(name: &str) -> bool {
    !(name.is_empty() || name.contains('.') || name.starts_with('$') || name == OTHERS)
}

pub fn filters(columns: Vec<Column>) -> Filters {
    let columns = columns.into_iter().filter(|column| is_plain(&column.name));
    let subjects = columns.map(|Column { name, type_name }| {
        let measure = match &*type_name {
            "date" => Measure::Time,
            "string" | "bool" | "objectId" | "uuid" | MIXED => Measure::Value,
            name if value::kind(name).is_number() => Measure::Number,
            _ => Measure::Other,
        };
        let equals = is_written(&type_name);
        let mut subject = Subject::new(name, measure, String::new(), type_name);
        subject.equals = equals;
        subject
    });
    Filters {
        subjects: subjects.collect(),
        day: Some(day),
        ..Filters::default()
    }
}

/// Midnight at the start of a day, counted from the one of the server, in UTC.
fn day(days: i32) -> String {
    let today = r#"{ $dateTrunc: { date: "$$NOW", unit: "day" } }"#;
    match days {
        0 => today.into(),
        _ => format!("{{ $dateAdd: {{ startDate: {today}, unit: \"day\", amount: {days} }} }}"),
    }
}

/// `{ status: "paid" }`: one object, for a column that shows values of this type.
pub fn condition(column: &str, type_name: &str, test: &Test) -> Result<String> {
    if !is_plain(column) {
        return Err(Error::Unsupported(format!(
            "MongoDB cannot filter by \"{column}\": the name of this field has a dot, starts with $, or is empty."
        )));
    }
    let name = key(column);
    let range = |from: Option<String>, to: Option<String>, last: &str| {
        let from = from.map(|from| format!("$gte: {from}"));
        let ends: Vec<_> = from
            .into_iter()
            .chain(to.map(|to| format!("{last}: {to}")))
            .collect();
        match ends.is_empty() {
            true => Err(Error::Unsupported(
                "this filter needs a start or an end".into(),
            )),
            false => Ok(format!("{{ {name}: {{ {} }} }}", ends.join(", "))),
        }
    };
    Ok(match test {
        Test::Equal { value } => match &written(type_name, value)?[..] {
            // An object could be read as operators, and a regular expression as a search.
            [value] if value.starts_with(['{', '[', '/']) => {
                format!("{{ {name}: {{ $eq: {value} }} }}")
            }
            [value] => format!("{{ {name}: {value} }}"),
            values => format!("{{ {name}: {{ $in: [{}] }} }}", values.join(", ")),
        },
        Test::Different { value } => match &written(type_name, value)?[..] {
            // `$ne` refuses regular expressions.
            [value] if value.starts_with(['{', '[', '/']) => {
                format!("{{ {name}: {{ $not: {{ $eq: {value} }} }} }}")
            }
            [value] => format!("{{ {name}: {{ $ne: {value} }} }}"),
            values => format!("{{ {name}: {{ $nin: [{}] }} }}", values.join(", ")),
        },
        Test::Between { from, to } => {
            let all = |end: &Option<String>| {
                let end = end.as_ref().map(|end| written(type_name, end));
                end.transpose()
            };
            let (from, to) = (all(from)?, all(to)?);
            // One of them may be written in two ways.
            let at = |ends: &Option<Vec<String>>, way: usize| {
                let ends = ends.as_ref()?;
                ends.get(way).or(ends.last()).cloned()
            };
            let ways = [&from, &to].map(|ends| ends.as_ref().map_or(0, Vec::len));
            let ways: Result<Vec<_>> = (0..ways[0].max(ways[1]).max(1))
                .map(|way| range(at(&from, way), at(&to, way), "$lte"))
                .collect();
            match &ways?[..] {
                [only] => only.clone(),
                ways => format!("{{ $or: [{}] }}", ways.join(", ")),
            }
        }
        Test::Period { from, before } => {
            let midnight = |day: &String| parse::build("ISODate", day).map(|day| shell(&day));
            range(
                from.as_ref().map(midnight).transpose()?,
                before.as_ref().map(midnight).transpose()?,
                "$lt",
            )?
        }
        Test::Days { from, before } => {
            let field = field(column);
            let (from, before) = (day(*from), day(*before));
            format!(
                "{{ $expr: {{ $and: [{{ $gte: [{field}, {from}] }}, {{ $lt: [{field}, {before}] }}] }} }}"
            )
        }
        Test::Null => is_null(&name),
        Test::Filled => format!("{{ $nor: [{}] }}", is_null(&name)),
        Test::Contains { .. } => {
            return Err(Error::Unsupported("this is for the search".into()));
        }
    })
}

/// Missing, or `null`. A list that holds a `null` is not.
fn is_null(name: &str) -> String {
    format!("{{ {name}: {{ $eq: null, $not: {{ $type: \"array\" }} }} }}")
}

fn is_written(type_name: &str) -> bool {
    value::kind(type_name).is_number()
        || matches!(
            type_name,
            "string"
                | "bool"
                | "date"
                | "objectId"
                | "uuid"
                | "array"
                | "object"
                | "binData"
                | "timestamp"
                | "regex"
                | "null"
                | MIXED
        )
}

/// The values that a column of this type shows as `text`. Several when two different numbers look
/// the same: the double `3.1` is not the decimal `3.1`.
fn written(type_name: &str, text: &str) -> Result<Vec<String>> {
    let refuse = |why: &str| Err(Error::Unsupported(why.into()));
    let value = match type_name {
        _ if !is_written(type_name) => {
            return refuse("Rowdeo cannot compare values of this type");
        }
        "string" => text.into(),
        "bool" => match text {
            "true" => true.into(),
            "false" => false.into(),
            _ => return refuse("write true or false"),
        },
        "objectId" => parse::build("ObjectId", text)?,
        "uuid" => parse::build("UUID", text)?,
        "decimal" => parse::build("NumberDecimal", text.trim())?,
        // The grid writes the dates that no calendar has as JSON.
        "date" => match parse::value(text) {
            Ok(date @ bson::Bson::DateTime(_)) => date,
            _ => parse::build("ISODate", text)?,
        },
        name if value::kind(name).is_number() => {
            let number = parse::value(text).ok();
            let Some(number) = number.filter(|n| value::kind(value::type_name(n)).is_number())
            else {
                return refuse("this is not a number");
            };
            let mut ways = vec![shell(&number)];
            if name == NUMBER && matches!(number, bson::Bson::Double(_)) {
                let decimal = parse::build("NumberDecimal", text.trim()).ok();
                ways.extend(decimal.map(|decimal| shell(&decimal)));
            }
            return Ok(ways);
        }
        // Shown as JSON. In a list, one can look for a text without its quotes.
        "array" | "null" | MIXED => parse::value(text).unwrap_or_else(|_| text.into()),
        _ => parse::value(text)?,
    };
    Ok(vec![shell(&value)])
}

/// A name in an object, with quotes when it needs them.
pub fn key(name: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    match name.chars().all(is_word) && !name.starts_with(|c: char| c.is_ascii_digit()) {
        true => name.into(),
        false => quoted(name),
    }
}

/// The value of a field, in an expression.
fn field(name: &str) -> String {
    quoted(&format!("${name}"))
}

/// The filter reads every field of the first level, even those that `columns` misses: they are
/// those of the first documents. `major` is the version of the server.
pub fn search(text: &str, columns: Vec<Column>, major: u32) -> Search {
    let is_empty = columns.is_empty();
    let conditions = columns.into_iter().map(|Column { name, type_name }| {
        let holds = match is_read(&type_name, major) {
            true => Holds::Text,
            false => Holds::Nothing,
        };
        let condition = match &*type_name {
            // The only one that an index may help.
            "string" => format!(
                "{{ {}: {{ $regex: {}, $options: \"i\" }} }}",
                key(&name),
                quoted(&escaped(text))
            ),
            _ => format!("{{ $expr: {} }}", shows(&field(&name), text, major)),
        };
        (name, holds, condition)
    });
    let mut search = Search::new(text, conditions);
    search.conditions.retain(|(name, _)| is_plain(name));
    search.filter = (!is_empty).then(|| {
        let any = shows("\"$$this.v\"", text, major);
        format!(
            "{{ $expr: {{ $anyElementTrue: [{{ $map: {{ input: {{ $objectToArray: \"$$ROOT\" }}, in: {any} }} }}] }} }}"
        )
    });
    search
}

/// Whether the server can write these values as text.
fn is_read(type_name: &str, major: u32) -> bool {
    match type_name {
        "binData" | "uuid" => major >= 8,
        "array" | "object" | "timestamp" | "regex" | "minKey" | "maxKey" => major >= 9,
        "javascript" | "javascriptWithScope" | "symbol" | "dbPointer" | "undefined" => false,
        _ => true,
    }
}

/// An expression: whether a value holds `text`, in any case, once written as text.
fn shows(value: &str, text: &str, major: u32) -> String {
    // Since MongoDB 8, bytes need a format, and their format is an unknown option before.
    let format = if major >= 8 { ", format: \"auto\"" } else { "" };
    // A date without a text makes the whole query fail, whatever `onError` says.
    let safe = format!(
        "{{ $cond: [{{ $and: [{{ $eq: [{{ $type: {value} }}, \"date\"] }}, {{ $or: [{{ $lt: [{value}, ISODate(\"0001-01-01\")] }}, {{ $gt: [{value}, ISODate(\"9999-12-31T23:59:59.999Z\")] }}] }}] }}, null, {value}] }}"
    );
    let shown = format!(
        "{{ $regexMatch: {{ input: {{ $convert: {{ input: {safe}, to: \"string\"{format}, onError: \"\", onNull: \"\" }} }}, regex: {}, options: \"i\" }} }}",
        quoted(&pattern(text))
    );
    // The server writes the double `7.0` as `7`, and `1e300` as `1e+300`.
    let number = parse::value(text).ok();
    match number.filter(|number| matches!(number, bson::Bson::Double(_))) {
        Some(number) => format!(
            "{{ $or: [{shown}, {{ $eq: [{value}, {}] }}] }}",
            shell(&number)
        ),
        None => shown,
    }
}

/// The text itself: nothing in it is special in a regular expression. It never starts with `$`,
/// which would name a field.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char in text.chars() {
        if r"\^$.|?*+()[]{}".contains(char) {
            escaped.push('\\');
        }
        escaped.push(char);
    }
    escaped
}

/// Also finds a date as the grid writes it: the server puts a T and a Z in it, and always
/// milliseconds.
fn pattern(text: &str) -> String {
    let escaped = escaped(text);
    let is_date = text.contains(['-', ':'])
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || " -:.+".contains(c));
    if !is_date {
        return escaped;
    }
    let date = escaped.replace(' ', "T").replace("\\+00", "(\\.000)?Z");
    match date == escaped {
        true => escaped,
        false => format!("{escaped}|{date}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn equal(type_name: &str, value: &str) -> Result<String> {
        let value = value.into();
        condition("v", type_name, &Test::Equal { value })
    }

    #[test]
    fn writes_values_with_their_type() {
        for (type_name, value, expected) in [
            ("string", "7", r#"{ v: "7" }"#),
            ("string", "a\"}, {", r#"{ v: "a\"}, {" }"#),
            ("int", "7", "{ v: 7 }"),
            (
                "long",
                "9007199254740993",
                r#"{ v: NumberLong("9007199254740993") }"#,
            ),
            ("double", "7.0", "{ v: 7.0 }"),
            ("double", "NaN", "{ v: NaN }"),
            ("decimal", "1.10", r#"{ v: NumberDecimal("1.10") }"#),
            ("number", "7", "{ v: 7 }"),
            (
                "number",
                "3.10",
                r#"{ v: { $in: [3.1, NumberDecimal("3.10")] } }"#,
            ),
            ("bool", "true", "{ v: true }"),
            (
                "date",
                "2024-02-29 12:34:56.123+00",
                r#"{ v: ISODate("2024-02-29T12:34:56.123Z") }"#,
            ),
            (
                "objectId",
                "65a000000000000000000001",
                r#"{ v: ObjectId("65a000000000000000000001") }"#,
            ),
            ("mixed", "\"1\"", r#"{ v: "1" }"#),
            ("mixed", "1", "{ v: 1 }"),
            ("array", "red", r#"{ v: "red" }"#),
            ("array", "[1,2.0]", "{ v: { $eq: [1,2.0] } }"),
            ("object", r#"{"$gt":1}"#, r#"{ v: { $eq: {"$gt":1} } }"#),
        ] {
            let found = equal(type_name, value).unwrap();
            assert_eq!(found, expected);
            parse::filter(&found).unwrap();
        }
        for (type_name, value) in [
            ("int", "a"),
            ("int", "'1'"),
            ("bool", "1"),
            ("date", "x"),
            ("objectId", "1"),
            ("object", "a"),
            ("symbol", "a"),
        ] {
            assert!(equal(type_name, value).is_err(), "{type_name} {value}");
        }
    }

    #[test]
    fn writes_the_other_tests() {
        let (some, none) = (|text: &str| Some(text.to_owned()), None);
        for (test, expected) in [
            (
                Test::Different { value: "1".into() },
                r#"{ "é b": { $ne: 1 } }"#,
            ),
            (
                Test::Between {
                    from: some("1"),
                    to: some("2"),
                },
                r#"{ "é b": { $gte: 1, $lte: 2 } }"#,
            ),
            (
                Test::Between {
                    from: some("0.5"),
                    to: none,
                },
                r#"{ $or: [{ "é b": { $gte: 0.5 } }, { "é b": { $gte: NumberDecimal("0.5") } }] }"#,
            ),
            (
                Test::Period {
                    from: some("2024-02-29"),
                    before: some("2024-03-01"),
                },
                r#"{ "é b": { $gte: ISODate("2024-02-29T00:00:00Z"), $lt: ISODate("2024-03-01T00:00:00Z") } }"#,
            ),
            (
                Test::Null,
                r#"{ "é b": { $eq: null, $not: { $type: "array" } } }"#,
            ),
        ] {
            let found = condition("é b", NUMBER, &test).unwrap();
            assert_eq!(found, expected);
            parse::filter(&found).unwrap();
        }
        for name in ["a.b", "$a", "", OTHERS] {
            assert!(condition(name, "int", &Test::Null).is_err());
        }
        let nothing = Test::Between {
            from: None,
            to: None,
        };
        assert!(condition("a", "int", &nothing).is_err());
    }

    #[test]
    fn searches_a_text_as_it_is() {
        assert_eq!(escaped("$a.b (1+1)"), r"\$a\.b \(1\+1\)");
        assert_eq!(pattern("a-b"), "a-b");
        assert_eq!(pattern("2024-02-29"), "2024-02-29");
        assert_eq!(
            pattern("2024-02-29 12:34:56+00"),
            r"2024-02-29 12:34:56\+00|2024-02-29T12:34:56(\.000)?Z"
        );
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
        };
        let columns = || {
            vec![
                column("a", "string"),
                column("b.c", "int"),
                column("d", "object"),
                column("e", "uuid"),
            ]
        };
        for (major, unread) in [(7, &["d", "e"][..]), (8, &["d"]), (9, &[])] {
            let search = search("$x\"", columns(), major);
            assert_eq!(search.unread, unread);
            assert_eq!(search.columns.len(), 4);
            assert_eq!(
                search.conditions[0].1,
                r#"{ a: { $regex: "\\$x\"", $options: "i" } }"#
            );
            assert!(search.conditions.iter().all(|(name, _)| name != "b.c"));
            for text in search.conditions.iter().map(|c| &c.1).chain(&search.filter) {
                parse::filter(text).unwrap();
            }
        }
        assert_eq!(search("a", vec![], 9).filter, None);
    }
}
