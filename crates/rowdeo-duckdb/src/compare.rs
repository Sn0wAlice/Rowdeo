//! Finds the rows that differ between two sources, in a DuckDB of its own: the order in which each
//! server sorts its rows does not matter, and what does not fit in memory goes to a folder.

use duckdb::{appender_params_from_iter, params, types::Value};
use rowdeo_core::Result;
use serde::{Deserialize, Serialize};

use crate::scratch::Scratch;

/// Bytes of the rows read at once, about.
const MAX_PAGE: usize = 8 << 20;

/// Two sources, called left and right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn table(self) -> &'static str {
        match self {
            Self::Left => "left_rows",
            Self::Right => "right_rows",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// A row of one side. Two rows with the same `key` are the same row, which changed when their
/// `value` is not the same.
pub struct Row {
    pub key: u128,
    pub value: u128,
    /// Given back as it is.
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Only there.
    Only(Side),
    Changed,
}

impl Kind {
    fn number(self) -> i32 {
        match self {
            Self::Only(Side::Left) => 0,
            Self::Only(Side::Right) => 1,
            Self::Changed => 2,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub only_left: u64,
    pub only_right: u64,
    pub changed: u64,
    pub same: u64,
}

/// The contents of a row on the left, then on the right.
pub type Pair = (Option<String>, Option<String>);

/// Its calls block. The rows go away with it.
pub struct Comparison(Scratch);

impl Comparison {
    pub fn new() -> Result<Self> {
        let columns = "number UBIGINT, key UHUGEINT, value UHUGEINT, content VARCHAR";
        let tables =
            format!("CREATE TABLE left_rows ({columns}); CREATE TABLE right_rows ({columns});");
        Scratch::new(&tables).map(Self)
    }

    /// Ends what runs, and refuses the rest.
    pub fn stop(&self) {
        self.0.stop();
    }

    /// The next rows of a side. `first` is the number of the first one.
    pub fn add(&self, side: Side, first: u64, rows: Vec<Row>) -> Result<()> {
        self.0.run(|connection| {
            let mut appender = connection.appender(side.table())?;
            for (number, row) in (first..).zip(rows) {
                appender.append_row(appender_params_from_iter([
                    Value::UBigInt(number),
                    Value::UHugeInt(row.key),
                    Value::UHugeInt(row.value),
                    Value::Text(row.content),
                ]))?;
            }
            appender.flush()
        })
    }

    /// A row whose key another one of the same side has too.
    pub fn duplicate(&self, side: Side) -> Result<Option<String>> {
        let table = side.table();
        let sql = format!(
            "SELECT content FROM {table} WHERE number IN (
                SELECT max(number) FROM {table} GROUP BY key HAVING count(*) > 1 LIMIT 1)"
        );
        self.0.run(|connection| {
            let mut statement = connection.prepare(&sql)?;
            let mut rows = statement.query([])?;
            rows.next()?.map(|row| row.get(0)).transpose()
        })
    }

    /// Compares all the rows. Several rows of a side with one key are matched one by one, in their
    /// order.
    pub fn find(&self) -> Result<Counts> {
        for sql in [
            // Without the contents, which are large.
            "CREATE TABLE matched AS
                SELECT l.number AS l, r.number AS r, l.value IS DISTINCT FROM r.value AS changed
                FROM (SELECT number, key, value,
                        row_number() OVER (PARTITION BY key ORDER BY number) AS nth
                    FROM left_rows) l
                FULL JOIN (SELECT number, key, value,
                        row_number() OVER (PARTITION BY key ORDER BY number) AS nth
                    FROM right_rows) r
                ON l.key = r.key AND l.nth = r.nth",
            "CREATE TABLE found AS
                SELECT l, r, kind, row_number() OVER (PARTITION BY kind ORDER BY coalesce(l, r)) AS place
                FROM (SELECT l, r, CASE WHEN r IS NULL THEN 0 WHEN l IS NULL THEN 1 ELSE 2 END AS kind
                    FROM matched WHERE changed OR l IS NULL OR r IS NULL)",
        ] {
            self.0.run(|connection| connection.execute_batch(sql))?;
        }
        self.0.run(|connection| {
            let count = |sql: &str| connection.query_row(sql, [], |row| row.get::<_, u64>(0));
            let of = |kind: Kind| {
                count(&format!(
                    "SELECT count(*) FROM found WHERE kind = {}",
                    kind.number()
                ))
            };
            let (only_left, only_right, changed) = (
                of(Kind::Only(Side::Left))?,
                of(Kind::Only(Side::Right))?,
                of(Kind::Changed)?,
            );
            let all = count("SELECT count(*) FROM matched")?;
            Ok(Counts {
                only_left,
                only_right,
                changed,
                same: all - only_left - only_right - changed,
            })
        })
    }

    /// The differences of a kind, after the first `offset` ones. Fewer than `limit` when they are
    /// large: there are no others only when none comes back.
    pub fn read(&self, kind: Kind, offset: u64, limit: u64) -> Result<Vec<Pair>> {
        self.0.run(|connection| {
            let mut statement = connection.prepare(
                "SELECT a.content, b.content FROM found
                LEFT JOIN left_rows a ON a.number = l
                LEFT JOIN right_rows b ON b.number = r
                WHERE kind = ? AND place > ? AND place <= ? ORDER BY place",
            )?;
            let mut rows =
                statement.query(params![kind.number(), offset, offset.saturating_add(limit)])?;
            let (mut pairs, mut bytes) = (vec![], 0);
            while bytes < MAX_PAGE
                && let Some(row) = rows.next()?
            {
                let pair: Pair = (row.get(0)?, row.get(1)?);
                bytes += [&pair.0, &pair.1]
                    .into_iter()
                    .flatten()
                    .map(String::len)
                    .sum::<usize>();
                pairs.push(pair);
            }
            Ok(pairs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[(u128, u128)]) -> Vec<Row> {
        let rows = rows.iter().map(|&(key, value)| Row {
            key,
            value,
            content: format!("{key}:{value}"),
        });
        rows.collect()
    }

    #[test]
    fn finds_what_differs_whatever_the_order() {
        let comparison = Comparison::new().unwrap();
        let (left, right) = (Side::Left, Side::Right);
        comparison.add(left, 1, rows(&[(1, 1), (2, 2)])).unwrap();
        comparison
            .add(left, 3, rows(&[(3, 3), (u128::MAX, 4)]))
            .unwrap();
        comparison
            .add(right, 1, rows(&[(u128::MAX, 4), (5, 5), (3, 0), (1, 1)]))
            .unwrap();
        assert_eq!(comparison.duplicate(left).unwrap(), None);
        let counts = Counts {
            only_left: 1,
            only_right: 1,
            changed: 1,
            same: 2,
        };
        assert_eq!(comparison.find().unwrap(), counts);
        let text = |text: &str| Some(text.to_owned());
        for (kind, expected) in [
            (Kind::Only(left), (text("2:2"), None)),
            (Kind::Only(right), (None, text("5:5"))),
            (Kind::Changed, (text("3:3"), text("3:0"))),
        ] {
            assert_eq!(comparison.read(kind, 0, 10).unwrap(), [expected]);
            assert!(comparison.read(kind, 1, 10).unwrap().is_empty());
        }
    }

    #[test]
    fn matches_equal_rows_one_by_one() {
        let comparison = Comparison::new().unwrap();
        let same = |count| rows(&vec![(7, 7); count]);
        comparison.add(Side::Left, 1, same(3)).unwrap();
        comparison.add(Side::Right, 1, same(1)).unwrap();
        assert_eq!(
            comparison.duplicate(Side::Left).unwrap().as_deref(),
            Some("7:7")
        );
        let counts = comparison.find().unwrap();
        assert_eq!((counts.only_left, counts.same), (2, 1));
    }

    #[test]
    fn leaves_nothing_behind() {
        let comparison = Comparison::new().unwrap();
        let folder = comparison.0._folder.path().to_owned();
        assert!(folder.exists());
        comparison.stop();
        assert!(matches!(
            comparison.find(),
            Err(rowdeo_core::Error::Cancelled)
        ));
        drop(comparison);
        assert!(!folder.exists());
    }
}
