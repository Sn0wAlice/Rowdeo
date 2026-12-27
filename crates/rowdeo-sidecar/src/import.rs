//! Rows on their way from a file or a table to the table of another database. Each one writes
//! booleans, bytes and times its own way: what a column gets means the same as what was read.

use std::sync::Arc;

use rowdeo_core::{
    Cell, Column, Driver, Error, Import, ImportPlan, ImportTable, Kind, Result, Session, Shape,
    import::{is_bytes, read_bytes},
    script,
};
use serde::Deserialize;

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
    empty_is_null: bool,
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
                bytes: is_bytes(&source_column.type_name) && is_bytes(&column.type_name),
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
                empty_is_null,
            },
        })
    }

    /// The SQL of the first rows, for the user to read.
    pub fn review(&self, driver: &dyn Driver, rows: &[Vec<Cell>]) -> Result<String> {
        let mut sql = String::new();
        if let Some(create) = &self.plan.create {
            sql.push_str(&format!("{create};\n\n"));
        }
        let shown = &rows[..rows.len().min(REVIEWED)];
        if shown.is_empty() {
            return Ok(sql + "-- There are no rows to write.\n");
        }
        let rows = self.converter.rows(shown, 1)?;
        let (target, columns) = (&self.plan.target, &self.plan.columns);
        sql.push_str(&script::insert(driver, target, columns, &rows)?);
        sql.push_str("-- The other rows are written the same way, with bound values.\n");
        Ok(sql)
    }

    pub async fn begin(&mut self) -> Result<()> {
        self.writer.begin().await
    }

    /// `first` is the number of the first row, from 1.
    pub async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let rows = self.converter.rows(rows, first)?;
        self.writer.write(&rows, first).await
    }

    pub async fn commit(&mut self) -> Result<()> {
        self.writer.commit().await
    }

    pub async fn undo(&mut self) -> Result<()> {
        self.writer.undo().await
    }
}

impl Converter {
    fn rows(&self, rows: &[Vec<Cell>], first: usize) -> Result<Vec<Vec<Cell>>> {
        let rows = rows.iter().enumerate().map(|(index, row)| {
            let cells = self.columns.iter().map(|way| {
                let cell = row.get(way.from).ok_or_else(|| {
                    Error::Unsupported("this row has fewer values than columns".into())
                })?;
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
