//! Writes the rows of a file or of another table. CREATE TABLE ends a transaction, so a table made
//! for the import is dropped when it fails.

use std::sync::Arc;

use rowdeo_core::{
    Cell, Column, Error, Import, ImportPlan, ImportTable, Kind, Result, Shape, Target, async_trait,
};

use crate::{
    Connector,
    client::Client,
    edit::Table,
    introspect::{Engine, Field},
    quote, script,
    value::{check, expression, is_zero},
};

/// The protocol counts them on 16 bits.
const MAX_VALUES: usize = u16::MAX as usize;
const MAX_ROWS: usize = 1000;
/// The widest DECIMAL, and its longest end.
const MAX_DIGITS: (u32, u32) = (65, 30);

pub fn column_type(shape: Shape) -> String {
    match shape {
        Shape::Integer => "bigint",
        Shape::Decimal(digits, scale) if digits <= MAX_DIGITS.0 && scale <= MAX_DIGITS.1 => {
            return format!("decimal({digits},{scale})");
        }
        Shape::Number(scale) if scale <= MAX_DIGITS.1 => {
            return format!("decimal({},{scale})", MAX_DIGITS.0);
        }
        // No number is that wide: a text keeps all the digits.
        Shape::Decimal(..) | Shape::Number(_) | Shape::Text => "longtext",
        Shape::Float => "double",
        Shape::Boolean => "tinyint(1)",
        Shape::Bytes => "longblob",
        Shape::Date => "date",
        Shape::Timestamp | Shape::Instant => "datetime(6)",
    }
    .into()
}

pub struct MysqlImport {
    client: Client,
    connector: Arc<Connector>,
    database: String,
    table_name: String,
    create: Option<String>,
    /// The table was made, and is not finished.
    unfinished: bool,
    columns: Vec<Column>,
    /// Known once it exists.
    table: Option<Table>,
    /// The server takes 0 for the next number, whatever its settings.
    zero_counts: bool,
}

impl MysqlImport {
    /// `known` is the table when it exists, with its target.
    pub fn new(
        client: Client,
        connector: Arc<Connector>,
        table: &ImportTable,
        path: (&str, &str),
        known: Option<(Table, Target)>,
    ) -> Result<(Self, ImportPlan)> {
        let (database, table_name) = path;
        let mut columns = table.columns.clone();
        let (create, target, known) = match known {
            Some((known, target)) => (None, target, Some(known)),
            None => {
                let name = format!("{}.{}", quote(database), quote(table_name));
                let definitions = table.definitions(quote)?;
                let create = format!("CREATE TABLE {name} {definitions}\nCHARACTER SET utf8mb4");
                for column in &mut columns {
                    column.type_name = column.type_name.trim().to_ascii_lowercase();
                }
                let target = Target {
                    name,
                    ..Target::default()
                };
                (Some(create), target, None)
            }
        };
        let engine = known.as_ref().map(Table::engine);
        let import = Self {
            client,
            connector,
            database: database.to_owned(),
            table_name: table_name.to_owned(),
            create: create.clone(),
            unfinished: false,
            columns: columns.clone(),
            table: known,
            zero_counts: false,
        };
        let plan = ImportPlan {
            create,
            target,
            columns,
            all_or_nothing: engine.is_none_or(|engine| engine == Engine::Transactional),
        };
        Ok((import, plan))
    }

    async fn write_some(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let Some(table) = &self.table else {
            return Err(Error::Unsupported("the import has not begun".into()));
        };
        let mut fields = vec![];
        for column in &self.columns {
            fields.push(table.field(&column.name)?);
        }
        let mut values = Vec::with_capacity(rows.len() * fields.len());
        let mut lines = vec![];
        for (index, row) in rows.iter().enumerate() {
            let mut line = vec![];
            for (field, cell) in fields.iter().zip(row) {
                let place = |error: Error| error.of_rows(first + index, 1);
                if self.zero_counts && field.counter && is_zero(cell) {
                    let error = format!(
                        "Column \"{}\": the server would store the next number, not 0",
                        field.name
                    );
                    return Err(place(Error::Unsupported(error)));
                }
                let written = write_one(table.engine(), field, cell, &mut values);
                line.push(written.map_err(place)?);
            }
            lines.push(format!("({})", line.join(", ")));
        }
        let names: Vec<_> = fields.iter().map(|field| quote(&field.name)).collect();
        let sql = format!(
            "INSERT INTO {} ({}) VALUES {}",
            table.name(),
            names.join(", "),
            lines.join(", ")
        );
        let written = self.client.run(&sql, &values).await;
        written.map_err(|error| error.of_rows(first, rows.len()))?;
        Ok(())
    }
}

fn write_one(engine: Engine, field: &Field, cell: &Cell, values: &mut Vec<Cell>) -> Result<String> {
    let mut place = |value: &Cell| {
        values.push(value.clone());
        "?".to_owned()
    };
    if script::kind(&field.type_name) == Kind::Timestamp
        && let Some(time) = cell.as_deref().and_then(|text| text.strip_suffix("+00"))
    {
        let time = Some(time.to_owned());
        check(engine, field, &time)?;
        return Ok(script::in_utc(&field.type_name, &place(&time)));
    }
    check(engine, field, cell)?;
    Ok(expression(field, cell, place))
}

#[async_trait]
impl Import for MysqlImport {
    async fn begin(&mut self) -> Result<()> {
        if let Some(create) = &self.create {
            self.client.run(create, &[]).await?;
            self.unfinished = true;
            let table = Table::read(&mut self.client, &self.database, &self.table_name).await?;
            self.table = Some(table);
        }
        if let Some(table) = &self.table {
            table.be_strict(&mut self.client, &[]).await?;
        }
        let (rows, _) = self.client.run("SELECT @@sql_mode", &[]).await?;
        let mode = rows.first().and_then(|row| row[0].as_deref());
        self.zero_counts = !mode.is_some_and(|mode| mode.contains("NO_AUTO_VALUE_ON_ZERO"));
        Ok(())
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let size = (MAX_VALUES / self.columns.len()).clamp(1, MAX_ROWS);
        for (index, rows) in rows.chunks(size).enumerate() {
            self.write_some(rows, first + index * size).await?;
        }
        Ok(())
    }

    async fn commit(&mut self) -> Result<()> {
        self.client.run("COMMIT", &[]).await?;
        self.unfinished = false;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        // Closing the connection does it too, a little later.
        self.client.run("ROLLBACK", &[]).await.ok();
        if !self.unfinished {
            return Ok(());
        }
        // The connection may be what failed.
        let mut client = self.connector.connect(Some(&self.database)).await?;
        client
            .run("SET SESSION lock_wait_timeout = 10", &[])
            .await?;
        let drop = format!(
            "DROP TABLE {}.{}",
            quote(&self.database),
            quote(&self.table_name)
        );
        client.run(&drop, &[]).await?;
        self.unfinished = false;
        Ok(())
    }
}
