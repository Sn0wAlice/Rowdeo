//! Finds the rows that differ between two sources, in a DuckDB of its own: the order in which each
//! server sorts its rows does not matter, and what does not fit in memory goes to a folder.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use duckdb::{
    Config, Connection, InterruptHandle, appender_params_from_iter, params, types::Value,
};
use rowdeo_core::{Error, Result};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::{script::text_literal, source::NO_DOWNLOAD};

const MEMORY: &str = "256MB";
const DISK: &str = "10GB";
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
pub struct Comparison {
    connection: Mutex<Connection>,
    running: Arc<InterruptHandle>,
    stopped: AtomicBool,
    // After the connection, which has files open in it. Only this user can read it.
    _folder: TempDir,
}

impl Comparison {
    pub fn new() -> Result<Self> {
        let folder = tempfile::Builder::new()
            .prefix("rowdeo-compare-")
            .tempdir()
            .map_err(|error| Error::Unsupported(format!("No temporary folder: {error}")))?;
        let connection = open(&folder).map_err(explain)?;
        Ok(Self {
            running: connection.interrupt_handle(),
            connection: Mutex::new(connection),
            stopped: AtomicBool::new(false),
            _folder: folder,
        })
    }

    /// Ends what runs, and refuses the rest.
    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
        self.running.interrupt();
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>> {
        let connection = self.connection.lock();
        if self.stopped.load(Relaxed) {
            return Err(Error::Cancelled);
        }
        Ok(connection.unwrap_or_else(PoisonError::into_inner))
    }

    fn error(&self, error: duckdb::Error) -> Error {
        if self.stopped.load(Relaxed) {
            return Error::Cancelled;
        }
        explain(error)
    }

    /// The next rows of a side. `first` is the number of the first one.
    pub fn add(&self, side: Side, first: u64, rows: Vec<Row>) -> Result<()> {
        let connection = self.connection()?;
        let add = || {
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
        };
        add().map_err(|error| self.error(error))
    }

    /// A row whose key another one of the same side has too.
    pub fn duplicate(&self, side: Side) -> Result<Option<String>> {
        let table = side.table();
        let sql = format!(
            "SELECT content FROM {table} WHERE number IN (
                SELECT max(number) FROM {table} GROUP BY key HAVING count(*) > 1 LIMIT 1)"
        );
        let connection = self.connection()?;
        let read = || {
            let mut statement = connection.prepare(&sql)?;
            let mut rows = statement.query([])?;
            rows.next()?.map(|row| row.get(0)).transpose()
        };
        read().map_err(|error| self.error(error))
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
            // An interruption between two statements is forgotten.
            let connection = self.connection()?;
            let done = connection.execute_batch(sql);
            done.map_err(|error| self.error(error))?;
        }
        let connection = self.connection()?;
        let count = |sql: &str| connection.query_row(sql, [], |row| row.get::<_, u64>(0));
        let of = |kind: Kind| {
            count(&format!(
                "SELECT count(*) FROM found WHERE kind = {}",
                kind.number()
            ))
        };
        let read = || {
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
        };
        read().map_err(|error| self.error(error))
    }

    /// The differences of a kind, after the first `offset` ones. Fewer than `limit` when they are
    /// large: there are no others only when none comes back.
    pub fn read(&self, kind: Kind, offset: u64, limit: u64) -> Result<Vec<Pair>> {
        let connection = self.connection()?;
        let read = || {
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
        };
        read().map_err(|error| self.error(error))
    }
}

fn open(folder: &TempDir) -> duckdb::Result<Connection> {
    let mut config = Config::default();
    for (name, value) in NO_DOWNLOAD {
        config = config.with(name, value)?;
    }
    let connection = Connection::open_in_memory_with_flags(config)?;
    let place = text_literal(&folder.path().to_string_lossy());
    connection.execute_batch(&format!(
        "SET temp_directory = {place};
        SET max_temp_directory_size = '{DISK}';
        SET memory_limit = '{MEMORY}';
        SET threads = 2;
        SET preserve_insertion_order = false;
        SET allow_community_extensions = false;
        SET enable_external_access = false;
        SET lock_configuration = true;
        CREATE TABLE left_rows (number UBIGINT, key UHUGEINT, value UHUGEINT, content VARCHAR);
        CREATE TABLE right_rows (number UBIGINT, key UHUGEINT, value UHUGEINT, content VARCHAR);"
    ))?;
    Ok(connection)
}

fn explain(error: duckdb::Error) -> Error {
    let message = error.to_string();
    if message.contains("Out of Memory") || message.contains("max_temp_directory_size") {
        return Error::Unsupported(format!(
            "There is not enough room to compare these rows: Rowdeo uses up to {DISK} of temporary files.\n{message}"
        ));
    }
    Error::Unsupported(format!("The rows could not be compared: {message}"))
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
        let folder = comparison._folder.path().to_owned();
        assert!(folder.exists());
        comparison.stop();
        assert!(matches!(comparison.find(), Err(Error::Cancelled)));
        drop(comparison);
        assert!(!folder.exists());
    }
}
