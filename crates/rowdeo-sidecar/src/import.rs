//! Rows on their way from a file or a table to the table of another database. Each one writes
//! booleans, bytes and times its own way: what a column gets means the same as what was read.

use std::{collections::HashMap, fmt, sync::Arc};

use rowdeo_core::{
    Batch, Cell, Column, Driver, Error, Import, ImportPlan, ImportTable, Kind, Language, Left,
    Result, Session, Shape,
    import::{is_bytes, read_bytes},
    script,
};
use serde::{Deserialize, Deserializer, de};
use serde_json::value::RawValue;

use crate::dates;

/// Rows of the review: enough to see what is written.
const REVIEWED: usize = 5;
/// Values that tell what a column holds.
const MAX_SAMPLE: usize = 1000;

/// What to write, and where.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub table: ImportTable,
    /// For each column of the table, the index of its values in the source.
    pub from: Vec<usize>,
    /// An empty text is NULL, even where a text can go.
    pub empty_is_null: bool,
}

/// The types of a new table with the columns of the source.
pub fn types(
    source: &dyn Driver,
    target: &dyn Session,
    columns: &[Column],
    rows: &[Vec<Cell>],
) -> Vec<String> {
    let types = columns.iter().enumerate().map(|(index, column)| {
        let values: Vec<_> = rows
            .iter()
            .take(MAX_SAMPLE)
            .filter_map(|row| row.get(index)?.as_deref())
            .filter(|text| !text.is_empty())
            .collect();
        if let Some(same) = target.same_type(source.syntax().language, &column.type_name) {
            return same;
        }
        let kind = source.kind(&column.type_name);
        target.column_type(Shape::of(kind, &column.type_name, &values))
    });
    types.collect()
}

/// An import that is ready to write.
pub struct Importing {
    pub plan: ImportPlan,
    writer: Box<dyn Import>,
    converter: Converter,
}

struct Converter {
    source: Arc<dyn Driver>,
    target: Arc<dyn Session>,
    columns: Vec<Way>,
    others: Option<Others>,
    empty_is_null: bool,
}

/// The column of the source with the fields that have no other place. A field that has a column
/// also comes here when its value has another type: what the user chose for it holds here too.
struct Others {
    from: usize,
    name: &'static str,
    is_written: bool,
    /// The fields to rename, or to drop when there is no name. The rest stays as it is.
    chosen: HashMap<String, Option<String>>,
}

struct Way {
    from: usize,
    source: Column,
    read: Kind,
    write: Kind,
    /// Both hold bytes.
    bytes: bool,
}

impl Importing {
    /// Writes nothing yet. `columns` are those of the source.
    pub async fn new(
        source: Arc<dyn Driver>,
        columns: &[Column],
        driver: Arc<dyn Driver>,
        session: Arc<dyn Session>,
        destination: Destination,
    ) -> Result<Self> {
        let Destination {
            table,
            from,
            empty_is_null,
        } = destination;
        if from.is_empty() || from.len() != table.columns.len() {
            return Err(Error::Unsupported("choose at least one column".into()));
        }
        let others = Others::new(source.others(), columns, &table.columns, &from);
        let (writer, plan) = session.import(&table).await?;
        let mut ways = vec![];
        for (from, column) in from.into_iter().zip(&plan.columns) {
            let source_column = columns.get(from).ok_or_else(|| {
                Error::Unsupported("the columns of the source changed: open it again".into())
            })?;
            ways.push(Way {
                from,
                read: source.kind(&source_column.type_name),
                write: driver.kind(&column.type_name),
                bytes: is_bytes(&source_column.type_name)
                    && (is_bytes(&column.type_name) || column.type_name == "binData"),
                source: source_column.clone(),
            });
        }
        Ok(Self {
            plan,
            writer,
            converter: Converter {
                source,
                target: session,
                columns: ways,
                others,
                empty_is_null,
            },
        })
    }

    /// The SQL of the first rows, for the user to read.
    pub fn review(
        &mut self,
        driver: &dyn Driver,
        rows: &[Vec<Cell>],
        missing: &[(usize, usize)],
    ) -> Result<String> {
        let sql = self.statements(driver, rows, missing)?;
        let others = self.converter.others.as_ref();
        Ok(match others.filter(|others| others.is_written) {
            None => sql,
            Some(Others { name, .. }) => {
                let comment = match driver.syntax().language {
                    Language::Sql => "--",
                    Language::Mongodb => "//",
                };
                format!(
                    "{sql}{comment} {name} also brings the fields that this page never showed, whatever their names.\n"
                )
            }
        })
    }

    fn statements(
        &mut self,
        driver: &dyn Driver,
        rows: &[Vec<Cell>],
        missing: &[(usize, usize)],
    ) -> Result<String> {
        let mut sql = String::new();
        if let Some(create) = &self.plan.create {
            sql.push_str(&format!("{create};\n\n"));
        }
        let shown = &rows[..rows.len().min(REVIEWED)];
        let rows = self.converter.rows(shown, 1)?;
        self.leave_out(missing);
        if let Some(text) = self.writer.review(&rows) {
            return text;
        }
        if shown.is_empty() {
            return Ok(sql + "-- There are no rows to write.\n");
        }
        let (target, columns) = (&self.plan.target, &self.plan.columns);
        sql.push_str(&script::insert(driver, target, columns, &rows)?);
        sql.push_str("-- The other rows are written the same way, with bound values.\n");
        Ok(sql)
    }

    fn leave_out(&mut self, missing: &[(usize, usize)]) {
        let ways = self.converter.columns.iter().enumerate();
        let cells = ways.flat_map(|(to, way)| {
            let mine = missing.iter().filter(|(_, from)| *from == way.from);
            mine.map(move |(row, _)| (*row, to))
        });
        self.writer.leave_out(cells.collect());
    }

    pub async fn begin(&mut self) -> Result<()> {
        self.writer.begin().await
    }

    /// `first` is the number of the first row, from 1.
    pub async fn write(&mut self, batch: &Batch, first: usize) -> Result<()> {
        if batch.rows.is_empty() {
            return Ok(());
        }
        let rows = self.converter.rows(&batch.rows, first)?;
        self.leave_out(&batch.missing);
        self.writer.write(&rows, first).await
    }

    pub async fn commit(&mut self) -> Result<()> {
        self.writer.commit().await
    }

    pub async fn undo(&mut self) -> Result<()> {
        self.writer.undo().await
    }

    pub fn left(&self) -> Option<Left> {
        self.writer.left()
    }
}

impl Others {
    /// `into` are the columns to write, and `from` where each one is in the source.
    fn new(
        name: Option<&'static str>,
        source: &[Column],
        into: &[Column],
        from: &[usize],
    ) -> Option<Self> {
        let name = name?;
        let (last, fields) = source.split_last()?;
        if last.name != name {
            return None;
        }
        let is_written = from.contains(&fields.len());
        let chosen = fields.iter().enumerate().filter_map(|(at, field)| {
            let pairs = from.iter().zip(into).filter(|(from, _)| **from == at);
            let names: Vec<_> = pairs.map(|(_, column)| &column.name).collect();
            // Without the last column, its value would be lost: that must be seen.
            let stays = is_written && names.contains(&&field.name);
            (!stays).then(|| {
                (
                    field.name.clone(),
                    names.first().map(|name| (*name).clone()),
                )
            })
        });
        Some(Self {
            from: fields.len(),
            name,
            is_written,
            chosen: chosen.collect(),
        })
    }

    /// What is left of the cell of this row.
    fn settle(&self, row: &[Cell]) -> Result<Cell> {
        let refuse = |why: String| Err(Error::Unsupported(why));
        let text = match row.get(self.from) {
            Some(Some(text)) => text,
            Some(None) => return Ok(None),
            None => return refuse("this row has fewer values than columns".into()),
        };
        if self.chosen.is_empty() {
            return Ok(Some(text.clone()));
        }
        // Never written as it is: it may hold what the user left out.
        let Ok(Fields(fields)) = serde_json::from_str(text) else {
            return refuse(format!("Rowdeo cannot read the fields of {}", self.name));
        };
        let mut kept: Vec<(String, &RawValue)> = vec![];
        for (field, value) in fields {
            let name = match self.chosen.get(&field) {
                Some(None) => continue,
                Some(Some(_)) if !self.is_written => {
                    return refuse(format!(
                        "Field \"{field}\" has a value of another type, which would be lost. Import {} too: it keeps such values",
                        self.name
                    ));
                }
                Some(Some(name)) => name.clone(),
                None => field,
            };
            if kept.iter().any(|(known, _)| *known == name) {
                return refuse(format!("two fields would be named \"{name}\""));
            }
            kept.push((name, value));
        }
        let fields: Vec<_> = kept
            .iter()
            .map(|(name, value)| format!("{}:{}", serde_json::json!(name), value.get()))
            .collect();
        Ok((!fields.is_empty()).then(|| format!("{{{}}}", fields.join(","))))
    }
}

/// The fields of a JSON object in their order, each value with its exact text.
struct Fields<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Fields<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut fields = vec![];
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(Fields(fields))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

impl Converter {
    fn rows(&self, rows: &[Vec<Cell>], first: usize) -> Result<Vec<Vec<Cell>>> {
        let rows = rows.iter().enumerate().map(|(index, row)| {
            let others = match &self.others {
                Some(others) => others
                    .settle(row)
                    .map_err(|e| e.of_rows(first + index, 1))?,
                None => None,
            };
            let cells = self.columns.iter().map(|way| {
                let cell = match &self.others {
                    Some(at) if at.from == way.from => &others,
                    _ => row.get(way.from).ok_or_else(|| {
                        Error::Unsupported("this row has fewer values than columns".into())
                    })?,
                };
                self.cell(way, cell).map_err(|error| {
                    Error::Unsupported(format!("Column \"{}\": {error}", way.source.name))
                })
            });
            let cells: Result<Vec<_>> = cells.collect();
            cells.map_err(|error| error.of_rows(first + index, 1))
        });
        rows.collect()
    }

    fn cell(&self, way: &Way, cell: &Cell) -> Result<Cell> {
        let Some(text) = cell else {
            return Ok(None);
        };
        if text.is_empty() && (self.empty_is_null || way.write != Kind::Text) {
            return Ok(None);
        }
        // The source says when it does not show the whole value.
        self.source.literal(&way.source.type_name, cell)?;
        if way.bytes {
            let bytes = read_bytes(&way.source.type_name, text).ok_or_else(|| {
                Error::Unsupported(format!("Rowdeo cannot read these bytes: {text}"))
            })?;
            let written = self.target.bytes(&bytes);
            let refused = || Error::Unsupported("Rowdeo cannot write bytes there".into());
            return written.ok_or_else(refused).map(Some);
        }
        Ok(Some(convert(way.read, way.write, text)))
    }
}

pub fn convert(read: Kind, write: Kind, text: &str) -> String {
    let boolean = match text.to_ascii_lowercase().as_str() {
        "true" | "t" | "1" => Some(true),
        "false" | "f" | "0" => Some(false),
        _ => None,
    };
    match (read, write, boolean) {
        (Kind::Boolean, Kind::Number | Kind::Float, Some(value)) => u8::from(value).to_string(),
        (Kind::Boolean, Kind::Text, Some(value)) | (_, Kind::Boolean, Some(value)) => {
            value.to_string()
        }
        (Kind::Timestamp, Kind::Timestamp, _) => match dates::timestamp(text) {
            // Its time zone is not that of the other server.
            Some(time) if time.has_offset => format!("{}+00", time.at),
            _ => text.to_owned(),
        },
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_the_choices_for_values_of_another_type() {
        let columns = |names: &[&str]| -> Vec<Column> {
            let columns = names.iter().map(|name| Column {
                name: (*name).into(),
                type_name: "string".into(),
            });
            columns.collect()
        };
        let source = columns(&["_id", "password", "age", "rest"]);
        let of = |into: &[&str], from: &[usize]| {
            Others::new(Some("rest"), &source, &columns(into), from).unwrap()
        };
        let row = |text: &str| vec![None, None, None, Some(text.to_owned())];
        let text = r#"{"password":{"a":[1,"x"]},"z":9007199254740993,"_id":1.50,"age":{"$numberDecimal":"0.10"}}"#;

        // Left out, and renamed.
        let others = of(&["_id", "years", "rest"], &[0, 2, 3]);
        let settled = others.settle(&row(text)).unwrap().unwrap();
        let expected = r#"{"z":9007199254740993,"_id":1.50,"years":{"$numberDecimal":"0.10"}}"#;
        assert_eq!(settled, expected);
        assert_eq!(others.settle(&row(r#"{"password":7}"#)).unwrap(), None);
        // Another way to write the same name.
        assert_eq!(others.settle(&row(r#"{"pass\u0077ord":7}"#)).unwrap(), None);
        for refused in [r#"{"age":1,"years":2}"#, "[1]", "{"] {
            assert!(others.settle(&row(refused)).is_err(), "{refused}");
        }
        // Two names that change places.
        let others = of(&["age", "_id", "password", "rest"], &[0, 2, 1, 3]);
        let swapped = others.settle(&row(r#"{"age":1,"_id":2}"#)).unwrap();
        assert_eq!(swapped.unwrap(), r#"{"_id":1,"age":2}"#);
        // Without the last column, a chosen field would be lost, and one left out is not missed.
        let others = of(&["_id", "years"], &[0, 2]);
        assert!(others.settle(&row(r#"{"age":1}"#)).is_err());
        assert!(others.settle(&row(r#"{"_id":1}"#)).is_err());
        assert!(others.settle(&row(r#"{"password":1,"z":2}"#)).is_ok());
        // A column of a table with nothing like it.
        assert!(Others::new(Some("other"), &source, &source, &[0, 1, 2, 3]).is_none());
        assert!(Others::new(None, &source, &source, &[0, 1, 2, 3]).is_none());
    }

    #[test]
    fn keeps_the_meaning_of_values() {
        use Kind::{Boolean, Date, Number, Text, Timestamp};
        for (read, write, text, expected) in [
            // PostgreSQL to MySQL, and back.
            (Boolean, Number, "t", "1"),
            (Number, Boolean, "0", "false"),
            (Boolean, Text, "f", "false"),
            (Boolean, Boolean, "TRUE", "true"),
            (Number, Boolean, "2", "2"),
            (Number, Text, "007", "007"),
            (Text, Number, "t", "t"),
            (
                Timestamp,
                Timestamp,
                "2024-02-29 12:00:00",
                "2024-02-29 12:00:00",
            ),
            (
                Timestamp,
                Timestamp,
                "2024-02-29 01:00:00.5+02",
                "2024-02-28 23:00:00.500+00",
            ),
            // As it is shown.
            (
                Timestamp,
                Text,
                "2024-02-29 12:00:00+02",
                "2024-02-29 12:00:00+02",
            ),
            (Timestamp, Timestamp, "infinity", "infinity"),
            (Date, Timestamp, "2024-02-29", "2024-02-29"),
        ] {
            assert_eq!(convert(read, write, text), expected, "{text}");
        }
    }
}
