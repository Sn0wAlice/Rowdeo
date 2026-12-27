//! Writes the rows of a file or of another table, in a single transaction.

use rowdeo_core::{
    Cell, Column, Error, Import, ImportPlan, ImportTable, Result, Shape, Target, async_trait,
};
use tokio_postgres::{Statement, types::ToSql};

use crate::{Connection, Connector, edit::Text, error, qualified, quote};

/// The protocol counts them on 16 bits.
const MAX_VALUES: usize = u16::MAX as usize;
const MAX_ROWS: usize = 1000;

pub fn column_type(shape: Shape) -> String {
    match shape {
        Shape::Integer => "bigint",
        Shape::Number(_) => "numeric",
        Shape::Decimal(digits, scale) => return format!("numeric({digits},{scale})"),
        Shape::Float => "double precision",
        Shape::Boolean => "boolean",
        Shape::Bytes => "bytea",
        Shape::Date => "date",
        Shape::Timestamp => "timestamp",
        Shape::Instant => "timestamptz",
        Shape::Text => "text",
    }
    .into()
}

/// The name that results have for a type the user wrote.
fn result_type(typed: &str) -> String {
    let typed = typed.trim().to_ascii_lowercase();
    let name = typed.split('(').next().unwrap_or_default().trim_end();
    match name {
        "smallint" => "int2",
        "integer" | "int" => "int4",
        "bigint" => "int8",
        "decimal" => "numeric",
        "real" => "float4",
        "double precision" | "float" => "float8",
        "boolean" => "bool",
        _ if typed.starts_with("timestamp") && typed.ends_with("with time zone") => "timestamptz",
        _ if typed.starts_with("timestamp") && typed.ends_with("without time zone") => "timestamp",
        name => name,
    }
    .into()
}

pub struct PostgresImport {
    connection: Connection,
    connector: Connector,
    database: String,
    /// The name of the table, as SQL.
    name: String,
    create: Option<String>,
    /// The table is there, outside of the transaction, and has not all its rows yet.
    unfinished: bool,
    /// Up to VALUES.
    insert: String,
    columns: usize,
    /// The last statement that was prepared, and its number of rows.
    prepared: Option<(usize, Statement)>,
}

impl PostgresImport {
    /// `target` is the table when it exists.
    pub fn new(
        connection: Connection,
        (connector, database): (Connector, String),
        table: &ImportTable,
        path: (&str, &str),
        target: Option<Target>,
    ) -> Result<(Self, ImportPlan)> {
        let (create, target, columns) = match target {
            Some(target) => (None, target, table.columns.clone()),
            None => {
                let target = Target {
                    name: qualified(path.0, path.1),
                    ..Target::default()
                };
                let definitions = table.definitions(quote)?;
                let create = format!("CREATE TABLE {} {definitions}", target.name);
                let columns = table.columns.iter().map(|column| Column {
                    name: column.name.clone(),
                    type_name: result_type(&column.type_name),
                });
                (Some(create), target, columns.collect())
            }
        };
        let names: Vec<_> = columns.iter().map(|column| quote(&column.name)).collect();
        let import = Self {
            connection,
            connector,
            database,
            name: target.name.clone(),
            create: create.clone(),
            unfinished: false,
            insert: format!(
                "INSERT INTO {} ({}) {} VALUES ",
                target.name,
                names.join(", "),
                target.before_values.as_deref().unwrap_or_default()
            ),
            columns: columns.len(),
            prepared: None,
        };
        let plan = ImportPlan {
            create,
            target,
            columns,
            all_or_nothing: true,
        };
        Ok((import, plan))
    }

    async fn statement(&mut self, rows: usize) -> Result<Statement> {
        if let Some((count, statement)) = &self.prepared
            && *count == rows
        {
            return Ok(statement.clone());
        }
        let rows_of_places: Vec<_> = (0..rows)
            .map(|row| {
                let places = (1..=self.columns).map(|n| format!("${}", row * self.columns + n));
                format!("({})", places.collect::<Vec<_>>().join(", "))
            })
            .collect();
        let sql = self.insert.clone() + &rows_of_places.join(", ");
        let statement = self.connection.client.prepare(&sql).await.map_err(error)?;
        self.prepared = Some((rows, statement.clone()));
        Ok(statement)
    }
}

#[async_trait]
impl Import for PostgresImport {
    async fn begin(&mut self) -> Result<()> {
        let client = &self.connection.client;
        // Somebody else's lock must not leave the import waiting for ever.
        let begin = "BEGIN; SET LOCAL lock_timeout = '10s'";
        let sql = match &self.create {
            Some(create) if self.connector.flavor.commits_tables => {
                client.batch_execute(create).await.map_err(error)?;
                self.unfinished = true;
                begin
            }
            Some(create) => &format!("{begin}; {create}"),
            None => begin,
        };
        client.batch_execute(sql).await.map_err(error)
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let size = (MAX_VALUES / self.columns).clamp(1, MAX_ROWS);
        for (index, rows) in rows.chunks(size).enumerate() {
            let place = |error: Error| error.of_rows(first + index * size, rows.len());
            let statement = self.statement(rows.len()).await.map_err(place)?;
            let values: Vec<_> = rows.iter().flatten().cloned().map(Text).collect();
            let values: Vec<_> = values.iter().map(|v| v as &(dyn ToSql + Sync)).collect();
            let written = self.connection.client.execute(&statement, &values).await;
            written.map_err(|failed| place(error(failed)))?;
        }
        Ok(())
    }

    async fn commit(&mut self) -> Result<()> {
        let committed = self.connection.client.batch_execute("COMMIT").await;
        committed.map_err(error)?;
        self.unfinished = false;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        // Closing the connection does it too, a little later. That is also what happens when it
        // is lost.
        self.connection.client.batch_execute("ROLLBACK").await.ok();
        if self.unfinished {
            // The connection may be what failed.
            let connection = self.connector.connect(Some(&self.database)).await?;
            let drop = format!("DROP TABLE {}", self.name);
            let dropped = connection.client.batch_execute(&drop).await;
            dropped.map_err(error)?;
            self.unfinished = false;
        }
        Ok(())
    }
}
