//! Writes the changes of the table tab.

use rowdeo_core::{Applied, Cell, Change, Error, Result, Values, value_of};

use crate::{
    client::{Client, Reply},
    introspect::{self, Engine, Field},
    quote,
    value::{check, expression, is_zero, literal},
};

/// What must be known of a table to write to it.
pub struct Table {
    /// Its full name, in SQL.
    name: String,
    fields: Vec<Field>,
    key: Vec<String>,
    engine: Engine,
}

impl Table {
    pub async fn read(client: &mut Client, database: &str, table: &str) -> Result<Self> {
        let engine = match introspect::engine(client, database, table).await? {
            None => return Err(Error::Unsupported("only tables can be edited".into())),
            Some(Engine::StarRocks) => {
                return Err(Error::Unsupported(
                    "StarRocks only takes values inside the text of the SQL: to stay safe, Rowdeo does not edit its tables".into(),
                ));
            }
            Some(engine) => engine,
        };
        Ok(Self {
            name: format!("{}.{}", quote(database), quote(table)),
            fields: introspect::fields(client, database, table).await?,
            key: introspect::primary_key(client, database, table).await?,
            engine,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn engine(&self) -> Engine {
        self.engine
    }

    pub fn field(&self, name: &str) -> Result<&Field> {
        let found = self.fields.iter().find(|field| field.name == name);
        found.ok_or_else(|| Error::Unsupported(format!("there is no column \"{name}\"")))
    }

    fn check(&self, changes: &[Change]) -> Result<()> {
        for (index, change) in changes.iter().enumerate() {
            let (Change::Insert { values } | Change::Update { values, .. }) = change else {
                continue;
            };
            for (name, value) in values {
                let checked = self
                    .field(name)
                    .and_then(|field| check(self.engine, field, value));
                checked.map_err(|error| error.of_change(index, changes))?;
            }
        }
        Ok(())
    }

    /// The statement of a change. `place` writes a value, as a literal or as a parameter: what the
    /// user reviews and what runs come from the same code.
    fn statement(&self, change: &Change, mut place: impl FnMut(&Cell) -> String) -> Result<String> {
        let table = &self.name;
        Ok(match change {
            Change::Insert { values } => {
                let (mut names, mut expressions) = (vec![], vec![]);
                for (name, value) in values {
                    names.push(quote(name));
                    expressions.push(expression(self.field(name)?, value, &mut place));
                }
                let (names, expressions) = (names.join(", "), expressions.join(", "));
                format!("INSERT INTO {table} ({names}) VALUES ({expressions})")
            }
            Change::Update { row, values } => {
                let mut set = vec![];
                for (name, value) in values {
                    let value = expression(self.field(name)?, value, &mut place);
                    set.push(format!("{} = {value}", quote(name)));
                }
                let row = self.this_row(row, place)?;
                format!("UPDATE {table} SET {} WHERE {row}", set.join(", "))
            }
            Change::Delete { row } => {
                format!("DELETE FROM {table} WHERE {}", self.this_row(row, place)?)
            }
        })
    }

    fn this_row(&self, row: &Values, mut place: impl FnMut(&Cell) -> String) -> Result<String> {
        if self.key.is_empty() {
            return Err(Error::Unsupported(
                "without a primary key, a row cannot be told from the others".into(),
            ));
        }
        let mut conditions = vec![];
        for name in &self.key {
            conditions.push(self.condition(name, value_of(row, name)?, &mut place)?);
        }
        Ok(conditions.join(" AND "))
    }

    fn condition(
        &self,
        name: &str,
        value: &Cell,
        place: impl FnMut(&Cell) -> String,
    ) -> Result<String> {
        if value.is_none() {
            // Doris has such keys.
            return Ok(format!("{} IS NULL", quote(name)));
        }
        let value = expression(self.field(name)?, value, place);
        Ok(format!("{} = {value}", quote(name)))
    }

    /// The SQL of all the changes, once their values are checked.
    pub fn preview(&self, changes: &[Change]) -> Result<String> {
        self.check(changes)?;
        let mut script = String::new();
        for change in changes {
            script.push_str(&self.statement(change, literal)?);
            script.push_str(";\n");
        }
        Ok(if self.engine == Engine::Transactional {
            format!("START TRANSACTION;\n{script}COMMIT;\n")
        } else {
            script
        })
    }

    /// All the changes or none, where the table has transactions. Elsewhere, those before the
    /// first error stay.
    pub async fn apply(&self, client: &mut Client, changes: &[Change]) -> Result<Applied> {
        self.check(changes)?;
        self.be_strict(client, changes).await?;
        for (index, change) in changes.iter().enumerate() {
            if let Err(error) = self.apply_one(client, change).await {
                let error = match error {
                    Error::Connection(message) if self.engine != Engine::Transactional => {
                        lost(&message)
                    }
                    error => error.of_change(index, changes),
                };
                if self.engine == Engine::Transactional {
                    // Closing the connection undoes the changes.
                    return Err(error);
                }
                return Ok(Applied {
                    count: index,
                    error: Some(error),
                });
            }
        }
        if self.engine != Engine::Doris {
            let committed = client.run("COMMIT", &[]).await;
            committed.map_err(|error| match error {
                Error::Connection(message) => lost(&message),
                other => other,
            })?;
        }
        Ok(Applied {
            count: changes.len(),
            error: None,
        })
    }

    /// Otherwise the server cuts what is too long, and changes what is out of range or makes it
    /// NULL.
    pub async fn be_strict(&self, client: &mut Client, changes: &[Change]) -> Result<()> {
        let settings = match self.engine {
            Engine::Doris => &["enable_insert_strict = true", "enable_strict_cast = true"][..],
            _ => &[
                // The last one: a row whose key is 0 would get another key.
                "sql_mode = CONCAT(@@sql_mode, ',STRICT_ALL_TABLES,NO_AUTO_VALUE_ON_ZERO')",
                // Somebody else's lock must not leave the tab waiting for ever.
                "innodb_lock_wait_timeout = 10",
                "lock_wait_timeout = 10",
            ],
        };
        for setting in settings {
            let set = format!("SET SESSION {setting}");
            client.run(&set, &[]).await?;
        }
        if self.engine != Engine::Doris {
            self.expect_safe(client, changes).await?;
            client.run("START TRANSACTION", &[]).await?;
        }
        Ok(())
    }

    /// SingleStore accepts any mode, then ignores it.
    async fn expect_safe(&self, client: &mut Client, changes: &[Change]) -> Result<()> {
        // Only SingleStore has this one. Before 8.0, 300 becomes 127 in a TINYINT.
        let level = "SHOW VARIABLES LIKE 'data_conversion_compatibility_level'";
        let (rows, _) = client.run(level, &[]).await?;
        let level = rows.first().and_then(|row| row[1].as_deref());
        // A quote in a name and a bound value stop the whole server (10.10).
        let names = self.fields.iter().map(|field| &field.name);
        let mut names = names.chain([&self.name]);
        if level.is_some() && names.any(|name| name.contains(is_unsafe)) {
            return Err(Error::Unsupported(
                "SingleStore cannot safely write to a table with quotes or special characters in its name or in those of its columns.".into(),
            ));
        }
        if level.is_some_and(|level| !level.parse().is_ok_and(|level: f32| level >= 8.0)) {
            return Err(Error::Unsupported(
                "This server silently changes the values that do not fit. To edit its tables, set data_conversion_compatibility_level to 8.0 or more.".into(),
            ));
        }
        let (rows, _) = client.run("SELECT @@sql_mode", &[]).await?;
        let mode = rows.first().and_then(|row| row[0].as_deref());
        if mode.is_some_and(|mode| mode.contains("NO_AUTO_VALUE_ON_ZERO")) {
            return Ok(());
        }
        for (index, change) in changes.iter().enumerate() {
            let Change::Insert { values } = change else {
                continue;
            };
            for (name, value) in values {
                if self.field(name)?.counter && is_zero(value) {
                    let error =
                        format!("Column \"{name}\": the server would store the next number, not 0");
                    return Err(Error::Unsupported(error).of_change(index, changes));
                }
            }
        }
        Ok(())
    }

    async fn apply_one(&self, client: &mut Client, change: &Change) -> Result<()> {
        if let Change::Update { row, .. } | Change::Delete { row } = change {
            self.expect_unchanged(client, row).await?;
        }
        if let Change::Insert { values } = change
            && self.engine == Engine::Doris
        {
            self.expect_new(client, values).await?;
        }
        let mut values = vec![];
        let sql = self.statement(change, |value| parameter(&mut values, value))?;
        let (_, done) = client.run(&sql, &values).await?;
        match change {
            Change::Insert { .. } => Ok(()),
            _ if done.affected == 1 => Ok(()),
            _ => Err(changed_meanwhile()),
        }
    }

    /// INSERT replaces the row that has the same key, without a word.
    async fn expect_new(&self, client: &mut Client, row: &Values) -> Result<()> {
        let (mut values, mut conditions) = (vec![], vec![]);
        for field in self.fields.iter().filter(|field| field.unique) {
            let given = row.iter().find(|(name, _)| *name == field.name);
            let value = match given {
                Some((_, value)) => value,
                None if field.has_default => {
                    return Err(Error::Unsupported(format!(
                        "Column \"{}\": it is part of the key, give its value",
                        field.name
                    )));
                }
                None if field.nullable => &None,
                // The server counts, or refuses the row.
                None => return Ok(()),
            };
            let place = |value: &Cell| parameter(&mut values, value);
            conditions.push(self.condition(&field.name, value, place)?);
        }
        if conditions.is_empty() {
            return Ok(());
        }
        let conditions = conditions.join(" AND ");
        let sql = format!("SELECT 1 FROM {} WHERE {conditions} LIMIT 1", self.name);
        match read(client, &sql, &values).await?.1.is_empty() {
            true => Ok(()),
            false => Err(Error::Unsupported(
                "there is already a row with this key".into(),
            )),
        }
    }

    /// Reads the row again like the table tab did, and keeps the others from changing it. Doris has
    /// no such lock: a change made in the milliseconds that follow is lost.
    async fn expect_unchanged(&self, client: &mut Client, row: &Values) -> Result<()> {
        let mut values = vec![];
        let condition = self.this_row(row, |value| parameter(&mut values, value))?;
        let lock = if self.engine == Engine::Doris {
            ""
        } else {
            "FOR UPDATE"
        };
        let sql = format!("SELECT * FROM {} WHERE {condition} {lock}", self.name);
        let (columns, rows) = read(client, &sql, &values).await?;
        let [now] = &rows[..] else {
            return Err(changed_meanwhile());
        };
        let now: Values = columns.into_iter().zip(now.iter().cloned()).collect();
        for (name, value) in row {
            if value_of(&now, name)? != value {
                return Err(changed_meanwhile());
            }
        }
        Ok(())
    }
}

async fn read(
    client: &mut Client,
    sql: &str,
    values: &[Cell],
) -> Result<(Vec<String>, Vec<Vec<Cell>>)> {
    let Reply::Rows(columns) = client.start_with(sql, values).await? else {
        return Err(changed_meanwhile());
    };
    let mut rows = vec![];
    while let Ok(row) = client.next_row().await? {
        rows.push(row);
    }
    Ok((
        columns.iter().map(|column| column.name.clone()).collect(),
        rows,
    ))
}

fn parameter(values: &mut Vec<Cell>, value: &Cell) -> String {
    values.push(value.clone());
    "?".into()
}

fn is_unsafe(character: char) -> bool {
    character.is_ascii_punctuation() && !"_$.-`".contains(character)
}

fn changed_meanwhile() -> Error {
    Error::Unsupported(
        "This row was changed or deleted since it was loaded. Nothing was written: refresh to see it as it is now.".into(),
    )
}

fn lost(message: &str) -> Error {
    Error::Connection(format!(
        "The connection was lost while saving: refresh to see if the changes were written.\n{message}"
    ))
}
