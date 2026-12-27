//! The filter of one column, as SQL for `TableQuery::filter`. The drivers say how each column is
//! compared, and the conditions are written here, with their names and their values.

use serde::{Deserialize, Serialize};

use crate::{Driver, Error, Kind, Result, Session, explore::Measure};

/// A column to filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub name: String,
    pub measure: Measure,
    /// `=` finds the rows that show a value.
    pub equals: bool,
    /// `Session::search` reads it.
    pub contains: bool,
    /// SQL of its value, to compare it.
    #[serde(skip)]
    expression: String,
    /// As the results name it, for `Driver::literal`.
    #[serde(skip)]
    type_name: String,
}

impl Subject {
    pub fn new(name: String, measure: Measure, expression: String, type_name: String) -> Self {
        Self {
            equals: matches!(measure, Measure::Number | Measure::Value),
            contains: false,
            name,
            measure,
            expression,
            type_name,
        }
    }
}

/// SQL of the values that show a text, in a column of a type.
pub type Written = fn(type_name: &str, shown: &str) -> Result<Vec<String>>;

/// What the columns of a table can be filtered by.
#[derive(Clone, Default)]
pub struct Filters {
    pub subjects: Vec<Subject>,
    /// SQL of the midnight that starts a day, counted from today: -1 is yesterday. The server
    /// reads its own clock each time, so that a saved filter stays true.
    pub day: Option<fn(i32) -> String>,
    /// Where several values of a column can show the same text. Without it, there is one: the literal
    /// of the driver.
    pub values: Option<Written>,
}

/// `today - 6`, where a number of days can be added to a date.
pub fn shifted(today: &str, days: i32) -> String {
    match days {
        0 => today.to_owned(),
        _ if days < 0 => format!("{today} - {}", days.unsigned_abs()),
        _ => format!("{today} + {days}"),
    }
}

/// What the rows must have in the column.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Test {
    Equal {
        value: String,
    },
    /// NULL is different too.
    Different {
        value: String,
    },
    /// As in the search: in any case, without wildcards.
    Contains {
        text: String,
    },
    /// Numbers, both ends included. One of them may be missing.
    Between {
        from: Option<String>,
        to: Option<String>,
    },
    /// Dates like `2024-02-29`: from the start of a day to the start of another one.
    Period {
        from: Option<String>,
        before: Option<String>,
    },
    /// The same, in days from today.
    Days {
        from: i32,
        before: i32,
    },
    Null,
    Filled,
}

/// The columns to filter, and whether days can be counted from today.
pub async fn describe(session: &dyn Session, path: &[String]) -> Result<(Vec<Subject>, bool)> {
    let mut filters = session.filters(path).await?;
    if filters.subjects.is_empty() {
        return Ok((vec![], false));
    }
    match session.search(path, "").await {
        Ok(search) => {
            for subject in &mut filters.subjects {
                subject.contains = !search.unread.contains(&subject.name);
            }
        }
        // Without a search, nothing is said to contain a text.
        Err(Error::Unsupported(_)) => {}
        Err(error) => return Err(error),
    }
    Ok((filters.subjects, filters.day.is_some()))
}

/// SQL that can go next to AND, or an object in the language of MongoDB.
pub async fn condition(
    driver: &dyn Driver,
    session: &dyn Session,
    path: &[String],
    column: &str,
    test: &Test,
) -> Result<String> {
    let refuse = |why: &str| Err(Error::Unsupported(why.into()));
    if let Test::Contains { text } = test {
        let search = session.search(path, text).await?;
        return match search.conditions.into_iter().find(|c| c.0 == column) {
            Some((_, condition)) => Ok(condition),
            None => refuse("no value of this column can contain this text"),
        };
    }
    let filters = session.filters(path).await?;
    let subject = filters.subjects.iter().find(|s| s.name == column);
    let Some(subject) = subject else {
        return refuse("this column cannot be filtered");
    };
    let Subject {
        expression,
        type_name,
        ..
    } = subject;
    if let Some(written) = driver.condition(column, type_name, test) {
        return written;
    }
    // What goes after the column, for a value and for the others.
    let equal = |value: &String, one: &str, several: &str| {
        let values = match filters.values {
            Some(values) => values(type_name, value)?,
            None => vec![driver.literal(type_name, &Some(value.clone()))?],
        };
        Ok::<_, Error>(match &values[..] {
            [value] => format!("{expression} {one} {value}"),
            values => format!("{expression} {several} ({})", values.join(", ")),
        })
    };
    let literal = |value: &String| driver.literal(type_name, &Some(value.clone()));
    let ends = |from: Option<String>, to: Option<String>, last: &str| {
        let from = from.map(|from| format!("{expression} >= {from}"));
        let to = to.map(|to| format!("{expression} {last} {to}"));
        let ends: Vec<_> = from.into_iter().chain(to).collect();
        match ends.is_empty() {
            true => refuse("this filter needs a start or an end"),
            false => Ok(ends.join(" AND ")),
        }
    };
    let midnight = |day: &String| {
        if !is_day(day) {
            return refuse("this is not a date like 2024-02-29");
        }
        literal(&match driver.kind(type_name) {
            Kind::Timestamp => format!("{day} 00:00:00"),
            _ => day.clone(),
        })
    };
    // An expression may be NULL where the value cannot be read: a date of SQLite. What is never
    // compared has one only when its NULL needs it.
    let name = match subject.measure {
        Measure::Other => expression.clone(),
        _ => driver.quote(column),
    };
    match test {
        Test::Equal { value } => equal(value, "=", "IN"),
        Test::Different { value } => Ok(format!(
            "({} OR {name} IS NULL)",
            equal(value, "<>", "NOT IN")?
        )),
        Test::Between { from, to } => ends(
            from.as_ref().map(literal).transpose()?,
            to.as_ref().map(literal).transpose()?,
            "<=",
        ),
        Test::Period { from, before } => ends(
            from.as_ref().map(midnight).transpose()?,
            before.as_ref().map(midnight).transpose()?,
            "<",
        ),
        Test::Days { from, before } => match filters.day {
            Some(day) => ends(Some(day(*from)), Some(day(*before)), "<"),
            None => refuse("this database does not count days from today"),
        },
        Test::Null => Ok(format!("{name} IS NULL")),
        Test::Filled => Ok(format!("{name} IS NOT NULL")),
        Test::Contains { .. } => unreachable!("answered above"),
    }
}

fn is_day(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_days_and_nothing_else() {
        assert!(is_day("2024-02-29"));
        for text in ["", "2024-2-29", "2024-02-29 ", "' OR 1=1--", "２024-02-2"] {
            assert!(!is_day(text), "{text}");
        }
    }

    #[test]
    fn counts_days_from_today() {
        let days = [-6, 0, 1].map(|days| shifted("today()", days));
        assert_eq!(days, ["today() - 6", "today()", "today() + 1"]);
    }
}
