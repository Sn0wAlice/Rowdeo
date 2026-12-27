//! Joins two tables or results, or puts the rows of several ones together. Each database writes a
//! value its own way: here they are all written like DuckDB does.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use rowdeo_core::{
    Cell, Column, Error, Kind, Result,
    import::{is_bytes, read_bytes},
};
use rowdeo_duckdb::combine::{Keep, Plan, Row};
use serde::Deserialize;

use crate::{
    compare::{Hasher, Meaning, Source, changed, meant, same_columns},
    dates,
    import::convert,
};

/// The widest DECIMAL of DuckDB.
const DIGITS: u32 = 38;

/// Two columns with the same value in the rows that go together.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct On {
    left: usize,
    right: usize,
}

/// A column of a source, by its index.
#[derive(Debug, Clone, Deserialize)]
pub struct Picked {
    name: String,
    source: usize,
    column: usize,
}

/// A column with the values of all the sources. `from` has the index of the column of each one, or
/// null when it has none.
#[derive(Debug, Clone, Deserialize)]
pub struct Stacked {
    name: String,
    from: Vec<Option<usize>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum How {
    Join {
        keep: Keep,
        on: Vec<On>,
        columns: Vec<Picked>,
    },
    Stack {
        columns: Vec<Stacked>,
        /// Of the rows that are the same, only the first one stays.
        distinct: bool,
        /// Name of a column that says where each row comes from.
        origin: Option<String>,
    },
}

/// A column of the result.
struct Output {
    name: String,
    kind: Kind,
    bytes: bool,
    /// How to tell whether two of its values are the same, once written.
    meaning: Meaning,
    /// The most digits after the point, or 1 for a time that has a time zone.
    seen: AtomicU32,
    /// A number does not fit in 64 bits.
    wide: AtomicBool,
}

impl Output {
    /// `columns` are those that it takes its values from.
    fn new(name: String, columns: &[(&Column, Kind)]) -> Self {
        let all = |is: &dyn Fn(Kind) -> bool| columns.iter().all(|(_, kind)| is(*kind));
        let any = |wanted: Kind| columns.iter().any(|(_, kind)| *kind == wanted);
        let bytes = columns
            .iter()
            .all(|(column, _)| is_bytes(&column.type_name));
        let kind = if bytes {
            Kind::Text
        } else if all(&|kind| kind == Kind::Boolean) {
            Kind::Boolean
        } else if all(&|kind| kind.is_number() || kind == Kind::Boolean) {
            if any(Kind::Float) {
                Kind::Float
            } else {
                Kind::Number
            }
        } else if all(&|kind| kind == Kind::Date) {
            Kind::Date
        } else if all(&|kind| matches!(kind, Kind::Date | Kind::Timestamp)) {
            Kind::Timestamp
        } else {
            Kind::Text
        };
        let meaning = match Meaning::of(columns) {
            Meaning::Uuid => Meaning::Uuid,
            meaning if kind != Kind::Text => meaning,
            _ => Meaning::Text,
        };
        Self {
            name,
            kind,
            bytes,
            meaning,
            seen: AtomicU32::new(0),
            wide: AtomicBool::new(false),
        }
    }

    fn cell(&self, (column, read): (&Column, Kind), cell: &Cell) -> Cell {
        let text = cell.as_deref()?;
        if self.bytes {
            // What is not bytes stays as it is shown.
            let bytes = read_bytes(&column.type_name, text);
            return Some(bytes.map_or_else(|| text.to_owned(), |bytes| written(&bytes)));
        }
        // No number, day or boolean is empty: this is how a CSV file says NULL.
        if text.is_empty() && self.kind != Kind::Text {
            return None;
        }
        let text = match (read, self.kind) {
            (Kind::Date, Kind::Timestamp) if dates::date(text).is_some() => {
                format!("{text} 00:00:00")
            }
            _ => convert(read, self.kind, text),
        };
        let seen = match self.kind {
            Kind::Number => text.split_once('.').map_or(0, |(_, digits)| {
                u32::try_from(digits.len()).unwrap_or(DIGITS)
            }),
            Kind::Timestamp => u32::from(text.ends_with("+00")),
            _ => 0,
        };
        self.seen.fetch_max(seen, Relaxed);
        if self.kind == Kind::Number && text.parse::<i64>().is_err() {
            self.wide.store(true, Relaxed);
        }
        Some(text)
    }

    fn column(&self) -> Column {
        let seen = self.seen.load(Relaxed);
        let type_name = match self.kind {
            _ if self.bytes => "BLOB".into(),
            Kind::Number if !self.wide.load(Relaxed) => "BIGINT".into(),
            Kind::Number => format!("DECIMAL({DIGITS},{})", seen.min(DIGITS)),
            Kind::Float => "DOUBLE".into(),
            Kind::Boolean => "BOOLEAN".into(),
            Kind::Date => "DATE".into(),
            Kind::Timestamp if seen > 0 => "TIMESTAMP WITH TIME ZONE".into(),
            Kind::Timestamp => "TIMESTAMP".into(),
            Kind::Text => "VARCHAR".into(),
        };
        Column {
            name: self.name.clone(),
            type_name,
        }
    }
}

fn written(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("\\x{byte:02X}")).collect()
}

/// What to combine, and how.
pub struct Combining {
    sources: Vec<Source>,
    names: Vec<String>,
    outputs: Vec<Output>,
    /// For each source, the outputs that it fills, and from which column.
    from: Vec<Vec<(usize, Option<usize>)>>,
    /// For each source of a join, the columns that must be the same as those of the other one.
    keys: Vec<Vec<(usize, Meaning)>>,
    /// The first output only says where the row comes from.
    origin: bool,
    plan: Plan,
    hasher: Hasher,
}

impl Combining {
    /// `names` are those of the sources, for the user.
    pub fn new(sources: Vec<Source>, names: Vec<String>, how: How) -> Result<Self> {
        if sources.len() < 2 {
            return Err(Error::Unsupported("choose at least two sources".into()));
        }
        let column = |source: usize, index: usize| {
            let source = sources.get(source).ok_or_else(changed)?;
            let column = source.columns.get(index).ok_or_else(changed)?;
            Ok::<_, Error>((column, source.driver.kind(&column.type_name)))
        };
        let mut outputs = vec![];
        let mut from: Vec<_> = sources.iter().map(|_| vec![]).collect();
        let mut keys: Vec<_> = sources.iter().map(|_| vec![]).collect();
        let mut has_origin = false;
        let plan = match how {
            How::Join { keep, on, columns } => {
                if sources.len() != 2 {
                    return Err(Error::Unsupported("a join takes two sources".into()));
                }
                if on.is_empty() {
                    return Err(Error::Unsupported(
                        "choose at least one column that both sources share".into(),
                    ));
                }
                for On { left, right } in on {
                    let meaning = Meaning::of(&[column(0, left)?, column(1, right)?]);
                    keys[0].push((left, meaning));
                    keys[1].push((right, meaning));
                }
                // In the order in which the engine gives them.
                let mut columns = columns;
                columns.sort_by_key(|picked| picked.source);
                for picked in columns {
                    let own = column(picked.source, picked.column)?;
                    from[picked.source].push((outputs.len(), Some(picked.column)));
                    outputs.push(Output::new(picked.name, &[own]));
                }
                Plan::Join(keep)
            }
            How::Stack {
                columns,
                distinct,
                origin,
            } => {
                if let Some(name) = origin.filter(|_| !columns.is_empty()) {
                    has_origin = true;
                    from.iter_mut().for_each(|own| own.push((0, None)));
                    outputs.push(Output::new(name, &[]));
                    outputs[0].bytes = false;
                }
                for stacked in columns {
                    if stacked.from.len() != sources.len() {
                        return Err(changed());
                    }
                    let mut own = vec![];
                    for (source, index) in stacked.from.iter().enumerate() {
                        from[source].push((outputs.len(), *index));
                        if let Some(index) = index {
                            own.push(column(source, *index)?);
                        }
                    }
                    if own.is_empty() {
                        return Err(changed());
                    }
                    outputs.push(Output::new(stacked.name, &own));
                }
                Plan::Stack { distinct }
            }
        };
        if outputs.is_empty() {
            return Err(Error::Unsupported("choose at least one column".into()));
        }
        Ok(Self {
            sources,
            names,
            outputs,
            from,
            keys,
            origin: has_origin,
            plan,
            hasher: Hasher::default(),
        })
    }

    pub fn plan(&self) -> Plan {
        self.plan
    }

    /// How many columns each source gives.
    pub fn widths(&self) -> Vec<usize> {
        self.from.iter().map(Vec::len).collect()
    }

    /// The columns of a source are still those that the user saw.
    pub fn check(&self, source: usize, columns: &[Column]) -> Result<()> {
        same_columns(&self.sources[source].columns, columns)
    }

    pub fn row(&self, source: usize, cells: &[Cell]) -> Result<Row> {
        let own = &self.sources[source];
        let mut given = vec![];
        for &(output, index) in &self.from[source] {
            let Some(index) = index else {
                let is_origin = self.origin && output == 0;
                given.push(is_origin.then(|| self.names[source].clone()));
                continue;
            };
            let cell = cells.get(index).ok_or_else(changed)?;
            let column = own.columns.get(index).ok_or_else(changed)?;
            let kind = own.driver.kind(&column.type_name);
            given.push(self.outputs[output].cell((column, kind), cell));
        }
        let key = match self.plan {
            Plan::Join(_) => {
                let keys = self.keys[source].iter();
                let values = keys.map(|&(index, meaning)| meant(own, index, meaning, cells));
                let values: Vec<_> = values.collect::<Result<_>>()?;
                // NULL is like nothing, not even NULL.
                let known = values.iter().all(Option::is_some);
                known.then(|| self.hasher.hash(&values))
            }
            Plan::Stack { distinct: true } => {
                let skipped = usize::from(self.origin);
                let mut values = vec![];
                for (&(output, index), cell) in self.from[source].iter().zip(&given).skip(skipped) {
                    if let Some(index) = index {
                        // The driver says when it does not show the whole value.
                        meant(own, index, Meaning::Text, cells)?;
                    }
                    let meaning = self.outputs[output].meaning;
                    values.push(cell.as_deref().map(|text| meaning.canonical("", text)));
                }
                Some(self.hasher.hash(&values))
            }
            Plan::Stack { distinct: false } => None,
        };
        Ok(Row { key, cells: given })
    }

    /// Those of the result, once all the rows are read.
    pub fn columns(&self) -> Vec<Column> {
        self.outputs.iter().map(Output::column).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn source(columns: &[(&str, &str)]) -> Source {
        let columns = columns.iter().map(|(name, type_name)| Column {
            name: (*name).into(),
            type_name: (*type_name).into(),
        });
        Source {
            driver: Arc::new(rowdeo_duckdb::DuckDbDriver),
            columns: columns.collect(),
        }
    }

    fn cells(texts: &[&str]) -> Vec<Cell> {
        let cell = |text: &&str| (*text != "NULL").then(|| (*text).to_owned());
        texts.iter().map(cell).collect()
    }

    fn combining(sources: Vec<Source>, how: serde_json::Value) -> Result<Combining> {
        let names = ["a", "b", "c"].map(str::to_owned).into();
        Combining::new(sources, names, serde_json::from_value(how).unwrap())
    }

    #[test]
    fn matches_the_values_that_mean_the_same() {
        let left = source(&[("id", "DECIMAL(9,2)"), ("day", "TIMESTAMP")]);
        let right = source(&[("ref", "VARCHAR"), ("at", "DATE"), ("x", "BLOB")]);
        let how = serde_json::json!({ "type": "join", "keep": "matched",
            "on": [{ "left": 0, "right": 0 }, { "left": 1, "right": 1 }],
            "columns": [{ "name": "x", "source": 1, "column": 2 }, { "name": "id", "source": 0, "column": 0 }] });
        let join = combining(vec![left, right], how).unwrap();
        let left = |texts: &[&str]| join.row(0, &cells(texts)).unwrap();
        let right = |texts: &[&str]| join.row(1, &cells(texts)).unwrap();
        let one = left(&["1.50", "2024-02-29 00:00:00"]);
        assert_eq!(one.cells, cells(&["1.50"]));
        let same = right(&["1.5", "2024-02-29", "a\\x00"]);
        assert_eq!(same.cells, cells(&["\\x61\\x00"]));
        assert!(one.key.is_some() && one.key == same.key);
        assert_ne!(one.key, right(&["1.5", "2024-03-01", "NULL"]).key);
        // NULL, or nothing where a number should be.
        assert_eq!(left(&["NULL", "2024-02-29 00:00:00"]).key, None);
        assert_eq!(right(&["", "2024-02-29", "NULL"]).key, None);
        let names: Vec<_> = join
            .columns()
            .into_iter()
            .map(|c| (c.name, c.type_name))
            .collect();
        let expected = [("id", "DECIMAL(38,2)"), ("x", "BLOB")];
        assert_eq!(
            names,
            expected.map(|(name, kind)| (name.into(), kind.into()))
        );
    }

    #[test]
    fn gives_one_type_to_the_columns_that_go_together() {
        let sources = || {
            vec![
                source(&[
                    ("n", "BIGINT"),
                    ("b", "BOOLEAN"),
                    ("t", "DATE"),
                    ("m", "BIGINT"),
                ]),
                source(&[
                    ("n", "DOUBLE"),
                    ("b", "TINYINT"),
                    ("t", "TIMESTAMP WITH TIME ZONE"),
                    ("m", "VARCHAR"),
                ]),
            ]
        };
        let column = |name: &str, at: usize| serde_json::json!({ "name": name, "from": [at, at] });
        let how = serde_json::json!({ "type": "stack", "distinct": true, "origin": "source",
            "columns": [column("n", 0), column("b", 1), column("t", 2), column("m", 3),
                { "name": "alone", "from": [null, 3] }] });
        let stack = combining(sources(), how).unwrap();
        let left = stack
            .row(0, &cells(&["1", "true", "2024-02-29", "007"]))
            .unwrap();
        assert_eq!(
            left.cells,
            cells(&["a", "1", "1", "2024-02-29 00:00:00", "007", "NULL"])
        );
        let right = cells(&["1.0", "1", "2024-02-29 01:00:00+01", "007"]);
        let right = stack.row(1, &right).unwrap();
        assert_eq!(
            right.cells,
            cells(&["b", "1.0", "1", "2024-02-29 00:00:00+00", "007", "007"])
        );
        let types: Vec<_> = stack
            .columns()
            .into_iter()
            .map(|column| column.type_name)
            .collect();
        let expected = [
            "VARCHAR",
            "DOUBLE",
            "BIGINT",
            "TIMESTAMP WITH TIME ZONE",
            "VARCHAR",
            "VARCHAR",
        ];
        assert_eq!(types, expected);
        // The same but for the last column, then all the same.
        assert_ne!(left.key, right.key);
        let how = serde_json::json!({ "type": "stack", "distinct": true, "origin": null,
            "columns": [column("n", 0), column("b", 1), column("t", 2), column("m", 3)] });
        let stack = combining(sources(), how).unwrap();
        let left = stack
            .row(0, &cells(&["1", "true", "2024-02-29", "007"]))
            .unwrap();
        let right = cells(&["1.0", "1", "2024-02-29 01:00:00+01", "007"]);
        assert_eq!(left.key, stack.row(1, &right).unwrap().key);
    }

    #[test]
    fn refuses_what_makes_no_sense() {
        let two = || vec![source(&[("a", "BIGINT")]), source(&[("a", "BIGINT")])];
        let columns = serde_json::json!([{ "name": "a", "source": 0, "column": 0 }]);
        for (sources, on, columns) in [
            (two(), serde_json::json!([]), columns.clone()),
            (
                two(),
                serde_json::json!([{ "left": 0, "right": 0 }]),
                serde_json::json!([]),
            ),
            (
                two(),
                serde_json::json!([{ "left": 0, "right": 7 }]),
                columns.clone(),
            ),
            (
                two()[..0].iter().map(|_| source(&[])).collect(),
                serde_json::json!([]),
                columns,
            ),
        ] {
            let how =
                serde_json::json!({ "type": "join", "keep": "all", "on": on, "columns": columns });
            assert!(combining(sources, how).is_err());
        }
    }
}
