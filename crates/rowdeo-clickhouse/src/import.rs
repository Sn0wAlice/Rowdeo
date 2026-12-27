//! Writes the rows of a file or of another table. ClickHouse has no transaction: only a table made
//! for the import can be taken back.

use nativeclick::QueryOptions;
use rowdeo_core::{
    Cell, Error, Import, ImportPlan, ImportTable, Kind, Result, Shape, Target, async_trait,
    script::{is_plain_number, same_number},
};

use crate::{
    Connection, Connector,
    edit::{check_writable, in_column, literal},
    introspect, quote, read, script,
};

/// All the rows are one parameter: the server converts each value to the type of its column.
const ROWS: &str =
    "(SELECT arrayJoin(JSONExtract({rows:String}, 'Array(Array(Nullable(String)))')) AS r)";

/// Digits after the point that leave enough before it, when the width is unknown.
const MAX_SCALE: u32 = 18;
/// The widest Decimal.
const MAX_DIGITS: u32 = 76;

pub fn column_type(shape: Shape) -> String {
    let name = match shape {
        Shape::Integer => "Int64",
        Shape::Decimal(digits, scale) if digits <= MAX_DIGITS => {
            return format!("Nullable(Decimal({digits}, {scale}))");
        }
        Shape::Number(scale) if scale <= MAX_SCALE => {
            return format!("Nullable(Decimal(38, {scale}))");
        }
        // No number is that wide: a text keeps all the digits.
        Shape::Decimal(..) | Shape::Number(_) | Shape::Bytes | Shape::Text => "String",
        Shape::Float => "Float64",
        Shape::Boolean => "Bool",
        Shape::Date => "Date32",
        // Without a time zone, the server would read them in its own.
        Shape::Timestamp | Shape::Instant => "DateTime64(6, 'UTC')",
    };
    format!("Nullable({name})")
}

pub struct ClickHouseImport {
    connection: Connection,
    connector: Connector,
    create: Option<String>,
    /// The table was made, and is not finished.
    unfinished: bool,
    table: String,
    /// Names and types.
    columns: Vec<(String, String)>,
}

impl ClickHouseImport {
    pub fn new(
        connection: Connection,
        connector: Connector,
        table: &ImportTable,
        path: (&str, &str),
    ) -> Result<(Self, ImportPlan)> {
        for column in &table.columns {
            check_writable(&column.type_name).map_err(|error| in_column(error, &column.name))?;
        }
        let name = format!("{}.{}", quote(path.0), quote(path.1));
        let create = if table.create {
            let definitions = table.definitions(quote)?;
            Some(format!(
                "CREATE TABLE {name} {definitions}\nENGINE = MergeTree ORDER BY tuple()"
            ))
        } else {
            None
        };
        let columns = table.columns.iter();
        let import = Self {
            connection,
            connector,
            create: create.clone(),
            unfinished: false,
            table: name.clone(),
            columns: columns
                .map(|column| (column.name.clone(), column.type_name.clone()))
                .collect(),
        };
        let plan = ImportPlan {
            all_or_nothing: create.is_some(),
            create,
            target: Target {
                name,
                ..Target::default()
            },
            columns: table.columns.clone(),
        };
        Ok((import, plan))
    }

    /// The server silently stores something else when a value does not fit: what comes back must
    /// be what was read.
    async fn check(
        &self,
        values: &[Value],
        rows: &[Vec<Cell>],
        json: &str,
        first: usize,
    ) -> Result<()> {
        let place = |error: Error| error.of_rows(first, rows.len());
        let texts: Vec<_> = values.iter().map(|value| value.text.as_str()).collect();
        // The second column only makes a pair.
        let sql = format!(
            "SELECT toJSONString([{}]), '' FROM {ROWS}",
            texts.join(", ")
        );
        let options = QueryOptions::new().param_string("rows", json);
        let client = self.connection.client.with_options(options);
        let stored = introspect::text_pairs(&client, &sql).await.map_err(place)?;
        if stored.len() != rows.len() {
            let error = Error::Unsupported("the server did not read every row".into());
            return Err(place(error));
        }
        for (row, (cells, (stored, _))) in rows.iter().zip(&stored).enumerate() {
            let stored: Vec<Cell> = serde_json::from_str(stored)
                .map_err(|error| place(Error::Unsupported(error.to_string())))?;
            for ((name, type_name), (cell, stored)) in
                self.columns.iter().zip(cells.iter().zip(&stored))
            {
                // What cannot be read may become NULL.
                let same = match (cell, stored) {
                    (Some(cell), Some(stored)) => is_same(script::kind(type_name), cell, stored),
                    (cell, stored) => cell == stored,
                };
                if !same {
                    let error = Error::Unsupported(format!(
                        "the server would store {}, not {}",
                        literal(stored),
                        literal(cell)
                    ));
                    return Err(in_column(error, name).of_rows(first + row, 1));
                }
            }
        }
        Ok(())
    }
}

/// How a column reads its value, and shows what it would store.
struct Value {
    value: String,
    text: String,
}

impl Value {
    fn new(index: usize, type_name: &str, rows: &[Vec<Cell>]) -> Self {
        let text = format!("r[{}]", index + 1);
        let mut cells = rows.iter().filter_map(|row| row[index].as_deref());
        let in_utc = script::kind(type_name) == Kind::Timestamp
            && cells.next().is_some_and(|cell| cell.ends_with("+00"));
        if !in_utc {
            let value = format!("CAST({text} AS {type_name})");
            return Self {
                text: format!("toString({value})"),
                value,
            };
        }
        let time = format!("toDateTime64(replaceOne({text}, '+00', ''), 6, 'UTC')");
        let value = format!("CAST({time} AS {type_name})");
        Self {
            text: format!("concat(toString(toTimeZone({value}, 'UTC')), '+00')"),
            value,
        }
    }
}

fn is_same(kind: Kind, cell: &str, stored: &str) -> bool {
    if cell == stored {
        return true;
    }
    match kind {
        Kind::Number | Kind::Float if is_plain_number(cell) => same_number(cell, stored),
        // `Infinity` is stored as `inf`.
        Kind::Float => match (cell.parse::<f64>(), stored.parse::<f64>()) {
            (Ok(cell), Ok(stored)) => !cell.is_finite() && cell.to_string() == stored.to_string(),
            _ => false,
        },
        // `12:00:00.5` is stored as `12:00:00.500`.
        Kind::Timestamp => short(cell) == short(stored),
        _ => false,
    }
}

fn short(time: &str) -> &str {
    let time = time.strip_suffix("+00").unwrap_or(time);
    match time.contains('.') {
        true => time.trim_end_matches('0').trim_end_matches('.'),
        false => time,
    }
}

#[async_trait]
impl Import for ClickHouseImport {
    async fn begin(&mut self) -> Result<()> {
        if let Some(create) = &self.create {
            read(&self.connection.client, create).await?;
            self.unfinished = true;
        }
        Ok(())
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let place = |error: Error| error.of_rows(first, rows.len());
        let json = serde_json::to_string(rows)
            .map_err(|error| place(Error::Unsupported(error.to_string())))?;
        let columns = self.columns.iter().enumerate();
        let values: Vec<_> = columns
            .map(|(index, (_, type_name))| Value::new(index, type_name, rows))
            .collect();
        self.check(&values, rows, &json, first).await?;
        let names: Vec<_> = self.columns.iter().map(|(name, _)| quote(name)).collect();
        let values: Vec<_> = values.into_iter().map(|value| value.value).collect();
        // A replicated table would skip a batch that is the same as another.
        let sql = format!(
            "INSERT INTO {} ({}) SETTINGS insert_deduplicate = 0 SELECT {} FROM {ROWS}",
            self.table,
            names.join(", "),
            values.join(", ")
        );
        let options = QueryOptions::new().param_string("rows", &json);
        let client = self.connection.client.with_options(options);
        read(&client, &sql).await.map_err(place)?;
        Ok(())
    }

    async fn commit(&mut self) -> Result<()> {
        self.unfinished = false;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        if !self.unfinished {
            return Ok(());
        }
        // The connection may be what failed.
        let connection = self.connector.connect().await?;
        read(&connection.client, &format!("DROP TABLE {}", self.table)).await?;
        self.unfinished = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_what_the_server_would_change() {
        assert!(is_same(Kind::Number, "1.50", "1.5"));
        assert!(!is_same(Kind::Number, "300", "44"));
        assert!(!is_same(Kind::Number, "007", "7"));
        let (cell, stored) = ("2024-02-29 12:00:00.5", "2024-02-29 12:00:00.500000");
        assert!(is_same(Kind::Timestamp, cell, stored));
        let (cell, stored) = ("2024-02-29 12:00:00+00", "2024-02-29 12:00:00.000+00");
        assert!(is_same(Kind::Timestamp, cell, stored));
        let (cell, stored) = ("2024-02-29 12:00:10", "2024-02-29 12:00:01");
        assert!(!is_same(Kind::Timestamp, cell, stored));
        assert!(is_same(Kind::Float, "-Infinity", "-inf"));
        assert!(is_same(Kind::Float, "NaN", "nan"));
        assert!(!is_same(Kind::Float, "Infinity", "-inf"));
        assert!(!is_same(Kind::Text, "1.50", "1.5"));
    }
}
