//! Writes the rows of a file or of another table, in a single transaction.

use rowdeo_core::{
    Cell, Error, Import, ImportPlan, ImportTable, Result, Shape, Target, async_trait,
};

use crate::{
    connection::Connection,
    edit::{check_stored, in_column},
    introspect::Table,
    quote, script,
};

/// Digits after the point that leave enough before it, when the width is unknown.
const MAX_SCALE: u32 = 18;
/// The widest DECIMAL.
const MAX_DIGITS: u32 = 38;

/// All the rows are one value: DuckDB takes thousands of them at once that way, and each value is
/// read as the type of its column.
const ROWS: &str = r#"(SELECT unnest(from_json($1, '[["VARCHAR"]]')) AS r)"#;

pub fn column_type(shape: Shape) -> String {
    match shape {
        Shape::Integer => "BIGINT",
        Shape::Decimal(digits, scale) if digits <= MAX_DIGITS => {
            return format!("DECIMAL({digits},{scale})");
        }
        Shape::Number(scale) if scale <= MAX_SCALE => {
            return format!("DECIMAL({MAX_DIGITS},{scale})");
        }
        // No number is that wide: a text keeps all the digits.
        Shape::Decimal(..) | Shape::Number(_) | Shape::Text => "VARCHAR",
        Shape::Float => "DOUBLE",
        Shape::Boolean => "BOOLEAN",
        Shape::Bytes => "BLOB",
        Shape::Date => "DATE",
        Shape::Timestamp => "TIMESTAMP",
        Shape::Instant => "TIMESTAMPTZ",
    }
    .into()
}

pub struct DuckDbImport {
    connection: Connection,
    create: Option<String>,
    insert: String,
    /// Reads the values as they would be stored.
    check: String,
    /// Names and types.
    columns: Vec<(String, String)>,
}

impl DuckDbImport {
    /// `known` is the table when it exists.
    pub fn new(
        connection: Connection,
        table: &ImportTable,
        path: (&str, &str),
        known: Option<Table>,
    ) -> Result<(Self, ImportPlan)> {
        let mut columns = table.columns.clone();
        let (create, target) = match known {
            Some(known) => {
                for column in &mut columns {
                    column.type_name = known.type_of(&column.name).to_owned();
                }
                (None, script::target(known))
            }
            None => {
                let name = format!("{}.{}", quote(path.0), quote(path.1));
                let create = format!("CREATE TABLE {name} {}", table.definitions(quote)?);
                let target = Target {
                    name,
                    ..Target::default()
                };
                (Some(create), target)
            }
        };
        let names: Vec<_> = columns.iter().map(|column| quote(&column.name)).collect();
        let values = columns.iter().enumerate();
        let values: Vec<_> = values
            .map(|(index, column)| format!("CAST(r[{}] AS {})", index + 1, column.type_name))
            .collect();
        let texts: Vec<_> = values
            .iter()
            .map(|value| format!("CAST({value} AS VARCHAR)"))
            .collect();
        let import = Self {
            connection,
            create: create.clone(),
            insert: format!(
                "INSERT INTO {} ({}) SELECT {} FROM {ROWS}",
                target.name,
                names.join(", "),
                values.join(", ")
            ),
            check: format!("SELECT {} FROM {ROWS}", texts.join(", ")),
            columns: columns
                .iter()
                .map(|column| (column.name.clone(), column.type_name.clone()))
                .collect(),
        };
        let plan = ImportPlan {
            create,
            target,
            columns,
            all_or_nothing: true,
        };
        Ok((import, plan))
    }

    async fn write_all(&self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let place = |error: Error| error.of_rows(first, rows.len());
        let values = serde_json::to_string(rows)
            .map_err(|error| place(Error::Unsupported(error.to_string())))?;
        let stored = self
            .connection
            .query(&self.check, vec![Some(values.clone())]);
        let stored = stored.await.map_err(place)?;
        for (row, (written, stored)) in rows.iter().zip(&stored).enumerate() {
            let cells = self.columns.iter().zip(written.iter().zip(stored));
            for ((name, type_name), (written, stored)) in cells {
                check_stored(type_name, written, stored)
                    .map_err(|error| in_column(error, name).of_rows(first + row, 1))?;
            }
        }
        let written = self
            .connection
            .query(&self.insert, vec![Some(values)])
            .await;
        written.map_err(place)?;
        Ok(())
    }
}

#[async_trait]
impl Import for DuckDbImport {
    async fn begin(&mut self) -> Result<()> {
        self.connection.query("BEGIN", vec![]).await?;
        if let Some(create) = &self.create {
            self.connection.query(create, vec![]).await?;
        }
        Ok(())
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        self.write_all(rows, first).await
    }

    async fn commit(&mut self) -> Result<()> {
        self.connection.query("COMMIT", vec![]).await?;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        self.connection.query("ROLLBACK", vec![]).await.ok();
        Ok(())
    }
}
