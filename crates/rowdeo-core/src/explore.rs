//! The dashboard of a table: what to read is decided here and in the drivers, all of it in SQL that
//! runs like any other query.

use serde::{Deserialize, Serialize};

/// The table to explore, and which of its rows.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExploreQuery {
    /// Names from the root, as in the tree view.
    pub path: Vec<String>,
    /// What the user typed after WHERE.
    pub filter: String,
    /// Read every row, however many there are.
    pub whole: bool,
}

impl ExploreQuery {
    /// The condition of the rows, to put after the name of the table.
    pub fn condition(&self) -> String {
        if self.filter.trim().is_empty() {
            return String::new();
        }
        // The line break ends a comment.
        format!(" WHERE ({}\n)", self.filter)
    }

    /// Comes before a condition on one value, to keep only the rows that also match the filter.
    // ponytail: on one line, so a comment at the end of the filter hides the new condition. The
    // server then reports the open parenthesis. Remove comments here if anybody meets that.
    pub fn narrow(&self) -> String {
        match self.filter.trim() {
            "" => String::new(),
            filter => format!("({filter}) AND "),
        }
    }
}

/// What the numbers cover. The user always sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Scope {
    /// Every row.
    Whole,
    /// About `rows` rows picked at random, before the filter.
    Sample { rows: u64 },
    /// The first `rows` rows that match the filter: they may not look like the others.
    First { rows: u64 },
    /// The rows that match the filter among the first `rows` ones: there may be others further.
    Among { rows: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Measure {
    Number,
    Time,
    /// Compared, but not measured: texts, booleans, enums...
    Value,
    /// Only NULL is looked for: documents, arrays, binary data...
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Explored {
    pub name: String,
    pub type_name: String,
    pub measure: Measure,
}

/// The statements are one per column, in the same order, then at most one for the whole table.
/// Each returns five columns, `part`, `value`, `upper`, `count` and `filter`. Parts can be missing,
/// and come in any order, but bins and values are in the order to show them:
///
/// | part | value | upper | count | filter |
/// |---|---|---|---|---|
/// | `rows`, `filled`, `distinct` | | | rows read, not NULL, different values | |
/// | `min`, `max`, `mean` | the value | | | |
/// | `bin` | lower bound | upper bound, not included | rows | its rows |
/// | `value` | a frequent value, cut at `LONGEST` | | rows | its rows |
/// | `type` | `null`, `missing` or a type | | rows, where a column has several types | its rows |
/// | `empty` | | | rows with an empty text, list or object | its rows |
/// | `correlation` | a column | another one | from -1 to 1 | |
///
/// `filter` is SQL for `TableQuery::filter`. It is NULL when no condition would find the rows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exploration {
    pub scope: Scope,
    /// Rows of the table without the filter, as the server estimates them.
    pub total: Option<u64>,
    pub columns: Vec<Explored>,
    #[serde(skip)]
    pub statements: Vec<String>,
}

/// At most one more than this.
pub const BINS: u32 = 30;
/// How many frequent values.
pub const VALUES: u32 = 10;
/// Characters of a frequent value.
pub const LONGEST: u32 = 200;
/// Widths of the bins of dates: seconds up to a week, then months.
pub const SECONDS: [u32; 15] = [
    1,
    5,
    15,
    30,
    60,
    300,
    900,
    1800,
    3600,
    10_800,
    21_600,
    43_200,
    DAY,
    2 * DAY,
    WEEK,
];
pub const MONTHS: [u32; 9] = [1, 3, 12, 60, 120, 600, 1200, 6000, 12_000];
pub const DAY: u32 = 86_400;
pub const WEEK: u32 = 7 * DAY;
/// Weeks start on Monday, and 1970-01-01 was a Thursday.
pub const MONDAY: u32 = 3 * DAY;

/// SQL for the first of `steps` that cuts `span` in `BINS` or less, NULL if none does. `unit` is
/// what a step of 1 is worth in `span`.
pub fn step(span: &str, steps: &[u32], unit: u32) -> String {
    let cases = steps.iter().map(|step| {
        let longest = u64::from(*step) * u64::from(unit) * u64::from(BINS);
        format!(" WHEN {span} <= {longest} THEN {step}")
    });
    format!("CASE{} END", cases.collect::<String>())
}

/// Two by two, columns whose correlation could mean something: identifiers are numbers that
/// measure nothing. Indexes in `columns`.
pub fn pairs(columns: &[Explored]) -> Vec<(usize, usize)> {
    const MOST: usize = 8;
    let measures = columns.iter().enumerate().filter(|(_, column)| {
        let name = &column.name;
        let identifier = name.eq_ignore_ascii_case("id")
            || ["_id", "_ID", "Id", "ID"]
                .iter()
                .any(|end| name.ends_with(end));
        column.measure == Measure::Number && !identifier
    });
    let measures: Vec<_> = measures.map(|(index, _)| index).take(MOST).collect();
    let pair = |(i, a): (usize, &usize)| measures[i + 1..].iter().map(|b| (*a, *b)).collect();
    measures
        .iter()
        .enumerate()
        .flat_map::<Vec<_>, _>(pair)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrows_the_filter_of_the_user() {
        let mut query = ExploreQuery {
            path: vec![],
            filter: " ".into(),
            whole: false,
        };
        assert_eq!((query.condition(), query.narrow()), Default::default());
        query.filter = "a = 1 OR b = 2".into();
        assert_eq!(query.condition(), " WHERE (a = 1 OR b = 2\n)");
        assert_eq!(query.narrow(), "(a = 1 OR b = 2) AND ");
    }

    #[test]
    fn steps_grow_with_the_span() {
        assert_eq!(
            step("s", &[1, 5], 2),
            "CASE WHEN s <= 60 THEN 1 WHEN s <= 300 THEN 5 END"
        );
    }

    #[test]
    fn pairs_only_what_measures_something() {
        let column = |name: &str, measure| Explored {
            name: name.into(),
            type_name: String::new(),
            measure,
        };
        let columns = [
            column("id", Measure::Number),
            column("price", Measure::Number),
            column("customer_id", Measure::Number),
            column("name", Measure::Value),
            column("paid", Measure::Number),
            column("tax", Measure::Number),
        ];
        assert_eq!(pairs(&columns), [(1, 4), (1, 5), (4, 5)]);
        assert_eq!(pairs(&columns[..3]), []);
    }
}
