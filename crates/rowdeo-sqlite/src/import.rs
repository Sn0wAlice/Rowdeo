//! Writes the rows of a file or of another table, in a single transaction.

use std::time::Duration;

use rowdeo_core::{
    Cell, Column, Error, Import, ImportPlan, ImportTable, Result, Shape, Target, async_trait,
};

use crate::{
    Connection,
    edit::in_column,
    file::LOCK_TIMEOUT,
    introspect, quote, script,
    value::{Affinity, check_stored, typed},
};

/// SQLite's own limit on the values of a statement.
const MAX_VALUES: usize = 32_766;
const MAX_ROWS: usize = 500;

pub fn column_type(shape: Shape) -> String {
    match shape {
        Shape::Integer => "INTEGER",
        Shape::Decimal(..) | Shape::Number(_) => "NUMERIC",
        Shape::Float => "REAL",
        Shape::Boolean => "BOOLEAN",
        Shape::Bytes => "BLOB",
        Shape::Date => "DATE",
        Shape::Timestamp | Shape::Instant => "DATETIME",
        Shape::Text => "TEXT",
    }
    .into()
}

pub struct SqliteImport {
    connection: Box<dyn Connection>,
    create: Option<String>,
    name: String,
    /// Up to VALUES.
    insert: String,
    columns: Vec<(String, Affinity)>,
}

impl SqliteImport {
    pub async fn new(
        mut connection: Box<dyn Connection>,
        table: &ImportTable,
        name: &str,
    ) -> Result<(Self, ImportPlan)> {
        let (create, target) = if table.create {
            let definitions = table.definitions(quote)?;
            let target = Target {
                name: quote(name),
                ..Target::default()
            };
            let create = format!("CREATE TABLE {} {definitions}", target.name);
            (Some(create), target)
        } else {
            let known = introspect::table(&mut *connection, name).await?;
            (None, script::target(known))
        };
        let names: Vec<_> = table.columns.iter().map(|c| quote(&c.name)).collect();
        let import = Self {
            connection,
            create: create.clone(),
            name: name.to_owned(),
            insert: format!("INSERT INTO {} ({}) VALUES ", target.name, names.join(", ")),
            columns: table.columns.iter().map(untyped).collect(),
        };
        let plan = ImportPlan {
            create,
            target,
            columns: table.columns.clone(),
            all_or_nothing: true,
        };
        Ok((import, plan))
    }
}

fn untyped(column: &Column) -> (String, Affinity) {
    (column.name.clone(), Affinity::None)
}

#[async_trait]
impl Import for SqliteImport {
    async fn begin(&mut self) -> Result<()> {
        self.connection.query("BEGIN IMMEDIATE", vec![]).await?;
        if let Some(create) = &self.create {
            self.connection.query(create, vec![]).await?;
        }
        let table = introspect::table(&mut *self.connection, &self.name).await?;
        for (name, affinity) in &mut self.columns {
            *affinity = table.affinity(name);
        }
        // The rows may come from this very file. SQLite would wait for their reader each time it
        // wants to write a page before the end: without waiting, it keeps the page in memory.
        self.connection.wait_for_locks(Duration::ZERO).await
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let width = self.columns.len();
        let size = (MAX_VALUES / width).clamp(1, MAX_ROWS);
        let names: Vec<_> = self.columns.iter().map(|(name, _)| quote(name)).collect();
        for (index, rows) in rows.chunks(size).enumerate() {
            let first = first + index * size;
            let mut values = Vec::with_capacity(rows.len() * width);
            for (row, cells) in rows.iter().enumerate() {
                for ((name, affinity), cell) in self.columns.iter().zip(cells) {
                    let value = typed(cell, *affinity, None);
                    let place = |error| in_column(error, name).of_rows(first + row, 1);
                    values.push(value.map_err(place)?);
                }
            }
            let places = format!("({})", vec!["?"; width].join(", "));
            let sql = format!(
                "{}{} RETURNING {}",
                self.insert,
                vec![places; rows.len()].join(", "),
                names.join(", ")
            );
            let written = self.connection.query(&sql, values.clone()).await;
            // In the order they were given: SQLite does not promise it, but has no other way.
            let stored = written.map_err(|error| error.of_rows(first, rows.len()))?;
            if stored.len() != rows.len() {
                let error = Error::Unsupported("the table did not take every row".into());
                return Err(error.of_rows(first, rows.len()));
            }
            for (at, (written, stored)) in values.iter().zip(stored.iter().flatten()).enumerate() {
                check_stored(written, stored).map_err(|error| {
                    in_column(error, &self.columns[at % width].0).of_rows(first + at / width, 1)
                })?;
            }
        }
        Ok(())
    }

    async fn commit(&mut self) -> Result<()> {
        self.connection.wait_for_locks(LOCK_TIMEOUT).await?;
        self.connection.query("COMMIT", vec![]).await?;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        // Closing the connection does it too, but a server may take a while to notice.
        self.connection.query("ROLLBACK", vec![]).await.ok();
        Ok(())
    }
}
