//! What two tables or results have in common, and the changes that make one like the other. Each
//! database writes a value its own way: two values are the same when they mean the same.

use std::{
    borrow::Cow,
    hash::{BuildHasher, RandomState},
    sync::Arc,
};

use rowdeo_core::{
    Cell, Change, Column, Driver, Error, Kind, Result, Session, Values,
    import::{hexadecimal, is_bytes, read_bytes},
};
use rowdeo_duckdb::compare::{Comparison, Counts, Kind as Found, Row, Side};
use serde::{Deserialize, Serialize};

use crate::{dates, import::convert};

/// Changes written at once. Each one is a round trip or two, in one transaction.
const MAX_CHANGES: usize = 5000;
const MAX_BYTES: usize = 8 << 20;
/// Differences read at a time.
const PAGE: u64 = 500;

/// Two columns with the same data, by their index on each side.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Pair {
    left: usize,
    right: usize,
    /// Tells which rows are the same one.
    key: bool,
}

/// Where the rows of a side come from.
pub struct Source {
    pub driver: Arc<dyn Driver>,
    pub columns: Vec<Column>,
}

/// How to tell whether two values are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meaning {
    Number,
    Boolean,
    Time,
    Bytes,
    /// In any case.
    Uuid,
    /// To the last space.
    Text,
}

impl Meaning {
    /// One side is enough: a CSV file only has texts.
    pub fn of(columns: &[(&Column, Kind)]) -> Self {
        let any = |is: &dyn Fn(&str, Kind) -> bool| {
            columns.iter().any(|(column, kind)| {
                let type_name = column.type_name.to_ascii_lowercase();
                is(&type_name, *kind)
            })
        };
        if columns
            .iter()
            .all(|(column, _)| is_bytes(&column.type_name))
        {
            Self::Bytes
        } else if any(&|_, kind| kind == Kind::Boolean) {
            Self::Boolean
        } else if any(&|_, kind| kind.is_number()) {
            Self::Number
        } else if any(&|name, kind| {
            matches!(kind, Kind::Date | Kind::Timestamp) || name.contains("datetimeoffset")
        }) {
            Self::Time
        } else if any(&|name, _| name.contains("uuid") || name.contains("uniqueidentifier")) {
            Self::Uuid
        } else {
            Self::Text
        }
    }

    /// The same text for the values that mean the same. What cannot be read stays as it is.
    pub fn canonical<'a>(self, type_name: &str, text: &'a str) -> Cow<'a, str> {
        let read = match self {
            Self::Number => number(text),
            Self::Boolean => match &*text.to_ascii_lowercase() {
                "t" | "true" => number("1"),
                "f" | "false" => number("0"),
                _ => number(text),
            },
            Self::Time => moment(text),
            Self::Bytes => read_bytes(type_name, text).map(|bytes| hexadecimal(&bytes)),
            Self::Uuid => Some(text.to_ascii_lowercase()),
            Self::Text => None,
        };
        read.map_or(Cow::Borrowed(text), Cow::Owned)
    }
}

/// `1.50`, `1.5` and `15e-1` are one number, whatever its size.
fn number(text: &str) -> Option<String> {
    let text = text.trim();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    match &*digits.to_ascii_lowercase() {
        "nan" => return Some("nan".into()),
        "inf" | "infinity" => return Some(format!("{sign}inf")),
        _ => {}
    }
    let (digits, exponent) = match digits.split_once(['e', 'E']) {
        Some((digits, exponent)) => (digits, exponent.parse::<i64>().ok()?),
        None => (digits, 0),
    };
    let (whole, decimals) = digits.split_once('.').unwrap_or((digits, ""));
    let all = [whole, decimals].concat();
    if all.is_empty() || !all.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let significant = all.trim_start_matches('0').trim_end_matches('0');
    if significant.is_empty() {
        return Some("0".into());
    }
    let zeros = all.len() - all.trim_end_matches('0').len();
    let exponent = exponent
        .checked_sub(decimals.len().try_into().ok()?)?
        .checked_add(zeros.try_into().ok()?)?;
    Some(format!("{sign}{significant}e{exponent}"))
}

/// A day is its midnight, and a time without an offset is taken as UTC.
fn moment(text: &str) -> Option<String> {
    if let Some(day) = dates::date(text) {
        return Some(format!("{day} 00:00:00"));
    }
    let (time, rest) = text.split_at_checked("2024-02-29 12:34:56".len())?;
    let (fraction, offset) = match rest.strip_prefix('.') {
        Some(rest) => {
            let end = rest.find(|c: char| !c.is_ascii_digit());
            rest.split_at(end.unwrap_or(rest.len()))
        }
        None => ("", rest),
    };
    let at = dates::timestamp(&format!("{time}{}", offset.trim_start()))?.at;
    // Some servers have more digits than others.
    Some(match fraction.trim_end_matches('0') {
        "" => at.to_string(),
        fraction => format!("{at}.{fraction}"),
    })
}

/// Nobody can choose values that these take for the same.
#[derive(Default)]
pub struct Hasher([RandomState; 2]);

impl Hasher {
    pub fn hash(&self, values: &[Option<Cow<'_, str>>]) -> u128 {
        let [high, low] = self.0.each_ref().map(|hasher| hasher.hash_one(values));
        u128::from(high) << 64 | u128::from(low)
    }
}

/// The columns of a source are still those that the user saw.
pub fn same_columns(expected: &[Column], columns: &[Column]) -> Result<()> {
    let names = |columns: &[Column]| columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    if names(expected) != names(columns) {
        return Err(changed());
    }
    Ok(())
}

/// What a value of a row means. `None` is NULL.
pub fn meant<'a>(
    source: &Source,
    index: usize,
    meaning: Meaning,
    row: &'a [Cell],
) -> Result<Option<Cow<'a, str>>> {
    let (Some(cell), Some(column)) = (row.get(index), source.columns.get(index)) else {
        return Err(changed());
    };
    let Some(text) = cell else {
        return Ok(None);
    };
    // No number, day or boolean is empty: this is how a CSV file says NULL.
    if text.is_empty() && !matches!(meaning, Meaning::Text | Meaning::Bytes) {
        return Ok(None);
    }
    // The driver says when it does not show the whole value.
    let literal = source.driver.literal(&column.type_name, cell);
    literal.map_err(|error| {
        let name = &column.name;
        Error::Unsupported(format!(
            "Column \"{name}\": {error}. Leave this column out to compare the others."
        ))
    })?;
    Ok(Some(meaning.canonical(&column.type_name, text)))
}

fn at(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

/// What to compare, and how.
pub struct Comparing {
    sources: [Source; 2],
    pairs: Vec<(Pair, Meaning)>,
    hasher: Hasher,
}

impl Comparing {
    pub fn new(sources: [Source; 2], pairs: Vec<Pair>) -> Result<Self> {
        if pairs.is_empty() {
            return Err(Error::Unsupported("choose at least one column".into()));
        }
        let pairs = pairs.into_iter().map(|pair| {
            let column = |side: Side| {
                let source = &sources[at(side)];
                let column = source.columns.get(pair.of(side)).ok_or_else(changed)?;
                Ok::<_, Error>((column, source.driver.kind(&column.type_name)))
            };
            let meaning = Meaning::of(&[column(Side::Left)?, column(Side::Right)?]);
            Ok((pair, meaning))
        });
        Ok(Self {
            pairs: pairs.collect::<Result<_>>()?,
            sources,
            hasher: Hasher::default(),
        })
    }

    fn has_key(&self) -> bool {
        self.pairs.iter().any(|(pair, _)| pair.key)
    }

    pub fn check(&self, side: Side, columns: &[Column]) -> Result<()> {
        same_columns(&self.sources[at(side)].columns, columns)
    }

    /// `None` is NULL.
    fn value<'a>(
        &self,
        side: Side,
        (pair, meaning): (Pair, Meaning),
        row: &'a [Cell],
    ) -> Result<Option<Cow<'a, str>>> {
        meant(&self.sources[at(side)], pair.of(side), meaning, row)
    }

    /// Without a key, all the values are one.
    pub fn row(&self, side: Side, cells: &[Cell]) -> Result<Row> {
        let (mut key, mut others) = (vec![], vec![]);
        let has_key = self.has_key();
        for &pair in &self.pairs {
            let value = self.value(side, pair, cells)?;
            if pair.0.key || !has_key {
                key.push(value);
            } else {
                others.push(value);
            }
        }
        Ok(Row {
            key: self.hasher.hash(&key),
            value: self.hasher.hash(&others),
            content: serde_json::to_string(cells).map_err(unreadable)?,
        })
    }

    /// Once both sides are read.
    pub fn find(&self, rows: &Comparison) -> Result<Counts> {
        if self.has_key() {
            for side in [Side::Left, Side::Right] {
                let Some(row) = rows.duplicate(side)? else {
                    continue;
                };
                let row = cells(&row)?;
                let key = self.pairs.iter().filter(|(pair, _)| pair.key);
                let key = key.map(|(pair, _)| {
                    let index = pair.of(side);
                    let name = &self.sources[at(side)].columns[index].name;
                    let value = row.get(index).cloned().flatten();
                    let value = value.unwrap_or_else(|| "NULL".into());
                    format!("{name} = {}", value.chars().take(100).collect::<String>())
                });
                return Err(Error::Unsupported(format!(
                    "Several rows on the {} have the same key: {}.\nChoose other key columns, or none to compare whole rows.",
                    if side == Side::Left { "left" } else { "right" },
                    key.collect::<Vec<_>>().join(", ")
                )));
            }
        }
        rows.find()
    }

    /// Of a row that changed, the pairs whose values are not the same.
    fn differences(&self, left: &[Cell], right: &[Cell]) -> Result<Vec<usize>> {
        let mut found = vec![];
        for (index, &pair) in self.pairs.iter().enumerate() {
            if self.value(Side::Left, pair, left)? != self.value(Side::Right, pair, right)? {
                found.push(index);
            }
        }
        Ok(found)
    }

    pub fn page(
        &self,
        rows: &Comparison,
        kind: Found,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<Difference>> {
        let page = rows.read(kind, offset, limit)?.into_iter();
        page.map(|(left, right)| {
            let left = left.as_deref().map(cells).transpose()?;
            let right = right.as_deref().map(cells).transpose()?;
            let changed = match (&left, &right) {
                (Some(left), Some(right)) => self.differences(left, right)?,
                _ => vec![],
            };
            Ok(Difference {
                left,
                right,
                changed,
            })
        })
        .collect()
    }

    /// The changes that make a table like the other side.
    pub async fn changes(
        self: &Arc<Self>,
        rows: &Arc<Comparison>,
        counts: &Counts,
        session: Arc<dyn Session>,
        wanted: &Wanted,
    ) -> Result<Changes> {
        let (to, from) = (wanted.to, wanted.to.other());
        let target = session.target(&wanted.path).await?;
        let columns = &self.sources[at(to)].columns;
        let has = |name: &String| columns.iter().any(|column| column.name == *name);
        let has_key = !target.key.is_empty() && target.key.iter().all(has);
        if (wanted.update || wanted.delete) && !has_key {
            return Err(Error::Unsupported(
                "This table has no primary key: rows can only be added to it.".into(),
            ));
        }
        let of = |side| match side {
            Side::Left => counts.only_left,
            Side::Right => counts.only_right,
        };
        // Deletions first: a new row may take a unique value of a deleted one.
        let parts = [
            (wanted.delete, Found::Only(to), of(to)),
            (wanted.update, Found::Changed, counts.changed),
            (wanted.insert, Found::Only(from), of(from)),
        ];
        let (this, rows) = (self.clone(), rows.clone());
        let work = move || {
            let mut changes = Changes::default();
            let mut bytes = 0;
            for (_, kind, count) in parts.into_iter().filter(|(asked, ..)| *asked) {
                let mut read = 0;
                while read < count && changes.list.len() < MAX_CHANGES && bytes < MAX_BYTES {
                    let page = this.page(&rows, kind, read, PAGE)?;
                    if page.is_empty() {
                        break;
                    }
                    for difference in page {
                        if changes.list.len() >= MAX_CHANGES || bytes >= MAX_BYTES {
                            break;
                        }
                        read += 1;
                        bytes += difference.size();
                        this.change(&*session, &target.computed, to, difference, &mut changes)?;
                    }
                }
                changes.remaining += count - read;
            }
            Ok(changes)
        };
        let done = tokio::task::spawn_blocking(work).await;
        done.unwrap_or_else(|_| Err(Error::Unsupported("the changes could not be made".into())))
    }

    fn change(
        &self,
        session: &dyn Session,
        computed: &[String],
        to: Side,
        difference: Difference,
        changes: &mut Changes,
    ) -> Result<()> {
        let Difference {
            left,
            right,
            changed,
        } = difference;
        let (old, new) = match to {
            Side::Left => (left, right),
            Side::Right => (right, left),
        };
        let columns = &self.sources[at(to)].columns;
        let named = |row: Vec<Cell>| -> Values {
            let names = columns.iter().map(|column| column.name.clone());
            names.zip(row).collect()
        };
        let values = |new: &[Cell], only: Option<&[usize]>| -> Result<Values> {
            let mut values = vec![];
            for (index, &pair) in self.pairs.iter().enumerate() {
                let name = &columns[pair.0.of(to)].name;
                if only.is_none_or(|only| only.contains(&index)) && !computed.contains(name) {
                    values.push((name.clone(), self.written(session, to, pair, new)?));
                }
            }
            Ok(values)
        };
        match (old, new) {
            (Some(old), Some(new)) => {
                let values = values(&new, Some(&changed))?;
                if values.is_empty() {
                    changes.computed += 1;
                } else {
                    changes.updates += 1;
                    let row = named(old);
                    changes.list.push(Change::Update { row, values });
                }
            }
            (Some(old), None) => {
                changes.deletes += 1;
                changes.list.push(Change::Delete { row: named(old) });
            }
            (None, Some(new)) => {
                changes.inserts += 1;
                let values = values(&new, None)?;
                changes.list.push(Change::Insert { values });
            }
            (None, None) => {}
        }
        Ok(())
    }

    /// A value of the other side, as the table on the side `to` takes it.
    fn written(
        &self,
        session: &dyn Session,
        to: Side,
        (pair, meaning): (Pair, Meaning),
        row: &[Cell],
    ) -> Result<Cell> {
        let from = to.other();
        // Checks it too.
        let Some(canonical) = self.value(from, (pair, meaning), row)? else {
            return Ok(None);
        };
        let (source, target) = (&self.sources[at(from)], &self.sources[at(to)]);
        let (read, write) = (
            &source.columns[pair.of(from)].type_name,
            &target.columns[pair.of(to)].type_name,
        );
        let text = row[pair.of(from)].clone().unwrap_or_default();
        if Arc::ptr_eq(&source.driver, &target.driver) && read == write {
            return Ok(Some(text));
        }
        let kind = target.driver.kind(write);
        Ok(Some(match meaning {
            Meaning::Bytes => {
                let bytes = read_bytes(read, &text).and_then(|bytes| session.bytes(&bytes));
                bytes.ok_or_else(|| {
                    let name = &target.columns[pair.of(to)].name;
                    Error::Unsupported(format!(
                        "Column \"{name}\": Rowdeo cannot write these bytes there"
                    ))
                })?
            }
            Meaning::Time if moment(&text).is_some() => match kind {
                _ if has_offset(write) => format!("{canonical}+00:00"),
                Kind::Timestamp => canonical.into_owned(),
                Kind::Date => match canonical.strip_suffix(" 00:00:00") {
                    Some(day) => day.to_owned(),
                    None => text,
                },
                _ => text,
            },
            _ => convert(source.driver.kind(read), kind, &text),
        }))
    }
}

/// Whether the values of this type say how far they are from UTC.
fn has_offset(type_name: &str) -> bool {
    let name = type_name.to_ascii_lowercase();
    ["timestamptz", "with time zone", "datetimeoffset"]
        .iter()
        .any(|part| name.contains(part))
}

impl Pair {
    fn of(self, side: Side) -> usize {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }
}

/// A row as it is on each side.
#[derive(Debug, Serialize)]
pub struct Difference {
    left: Option<Vec<Cell>>,
    right: Option<Vec<Cell>>,
    /// The pairs that are not the same, when both sides have the row.
    changed: Vec<usize>,
}

impl Difference {
    fn size(&self) -> usize {
        let rows = [&self.left, &self.right].into_iter().flatten().flatten();
        rows.flatten().map(String::len).sum()
    }
}

/// Which table to make like the other side, and with which changes.
#[derive(Debug, Deserialize)]
pub struct Wanted {
    to: Side,
    /// Of the table on this side.
    pub path: Vec<String>,
    insert: bool,
    update: bool,
    delete: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Changes {
    #[serde(skip)]
    pub list: Vec<Change>,
    inserts: usize,
    updates: usize,
    deletes: usize,
    /// Rows that only differ where the server computes the values.
    computed: usize,
    /// Differences for another time.
    remaining: u64,
}

fn cells(row: &str) -> Result<Vec<Cell>> {
    serde_json::from_str(row).map_err(unreadable)
}

fn unreadable(error: serde_json::Error) -> Error {
    Error::Unsupported(format!("a row could not be kept: {error}"))
}

pub fn changed() -> Error {
    Error::Unsupported("The columns changed: open this page again.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_that_mean_the_same_are_equal() {
        use Meaning::{Boolean, Bytes, Number, Text, Time, Uuid};
        let read = |meaning: Meaning, type_name: &str, text: &str| {
            meaning.canonical(type_name, text).into_owned()
        };
        for (meaning, a, b) in [
            (Number, "1.50", "1.5"),
            (Number, "15e-1", "+01.5"),
            (Number, "100", "1E2"),
            (Number, "-0.00", "0"),
            (Number, "9007199254740993", "9007199254740993.0"),
            (Number, "NaN", "nan"),
            (Number, "-Infinity", "-inf"),
            (Boolean, "t", "1"),
            (Boolean, "FALSE", "0"),
            (Time, "2024-02-29", "2024-02-29 00:00:00.000"),
            (Time, "2024-02-29 12:00:00+02", "2024-02-29 10:00:00"),
            (
                Time,
                "2024-02-29 12:00:00.5000000 +05:30",
                "2024-02-29T06:30:00.5Z",
            ),
            (Uuid, "AB-c", "ab-C"),
        ] {
            assert_eq!(read(meaning, "", a), read(meaning, "", b), "{a} {b}");
        }
        for (meaning, a, b) in [
            // Where a float would lose the last digit.
            (Number, "9007199254740993", "9007199254740992"),
            (Number, "0.1", "0.10000000000000001"),
            (Number, "1", "-1"),
            (Number, "10", "1"),
            (Number, "1a", "1"),
            (Number, ".", "0"),
            (Boolean, "2", "1"),
            (
                Time,
                "2024-02-29 12:00:00.1234567",
                "2024-02-29 12:00:00.123456",
            ),
            (Time, "infinity", "-infinity"),
            (Time, "0044-03-15 00:00:00 BC", "0044-03-15 00:00:00"),
            (Text, "007", "7"),
            (Text, "a", "a "),
            (Text, "é", "e\u{301}"),
        ] {
            assert_ne!(read(meaning, "", a), read(meaning, "", b), "{a} {b}");
        }
        assert_eq!(
            read(Bytes, "bytea", r"\x00ff"),
            read(Bytes, "varbinary(9)", "0x00FF")
        );
    }

    #[test]
    fn one_typed_side_is_enough() {
        let column = |type_name: &str| Column {
            name: String::new(),
            type_name: type_name.into(),
        };
        for (left, right, expected) in [
            (
                ("varchar", Kind::Text),
                ("int4", Kind::Number),
                Meaning::Number,
            ),
            (
                ("tinyint", Kind::Number),
                ("bool", Kind::Boolean),
                Meaning::Boolean,
            ),
            (("date", Kind::Date), ("text", Kind::Text), Meaning::Time),
            (
                ("datetimeoffset", Kind::Text),
                ("text", Kind::Text),
                Meaning::Time,
            ),
            (("bytea", Kind::Text), ("blob", Kind::Text), Meaning::Bytes),
            (("bytea", Kind::Text), ("text", Kind::Text), Meaning::Text),
            (("UUID", Kind::Text), ("text", Kind::Text), Meaning::Uuid),
            (("text", Kind::Text), ("text", Kind::Text), Meaning::Text),
        ] {
            let meaning = Meaning::of(&[(&column(left.0), left.1), (&column(right.0), right.1)]);
            assert_eq!(meaning, expected, "{left:?} {right:?}");
        }
    }
}
