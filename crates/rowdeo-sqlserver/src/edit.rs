//! Writes the changes of the table tab.

use rowdeo_core::{Applied, Cell, Change, Error, Result, Values, value_of};

use crate::{
    Path,
    client::Client,
    introspect::{self, Field},
    quote, script,
};

/// What must be known of a table to write to it.
pub struct Table {
    /// Its full name, in SQL.
    name: String,
    fields: Vec<Field>,
    key: Vec<String>,
}

impl Table {
    pub async fn read(client: &mut Client, path: Path<'_>) -> Result<Self> {
        if !introspect::expect_table(client, path).await? {
            return Err(Error::Unsupported("only tables can be edited".into()));
        }
        Ok(Self {
            name: path.name(),
            fields: introspect::fields(client, path).await?,
            key: introspect::primary_key(client, path).await?,
        })
    }

    fn field(&self, name: &str) -> Result<&Field> {
        let found = self.fields.iter().find(|field| field.name == name);
        found.ok_or_else(|| Error::Unsupported(format!("there is no column \"{name}\"")))
    }

    /// The server silently cuts what is too long, rounds, and replaces the characters that a column
    /// cannot hold. So it says first what it would store.
    async fn check(&self, client: &mut Client, changes: &[Change]) -> Result<()> {
        for (index, change) in changes.iter().enumerate() {
            let (Change::Insert { values } | Change::Update { values, .. }) = change else {
                continue;
            };
            for (name, value) in values {
                let checked = check(client, self.field(name)?, value).await;
                checked.map_err(|error| error.of_change(index, changes))?;
            }
        }
        Ok(())
    }

    /// The statement of a change. `place` writes a value, as a literal or as a parameter: what the
    /// user reviews and what runs come from the same code.
    fn statement(&self, change: &Change, mut place: impl FnMut(&str) -> String) -> Result<String> {
        let table = &self.name;
        Ok(match change {
            Change::Insert { values } if values.is_empty() => {
                format!("INSERT INTO {table} DEFAULT VALUES")
            }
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

    fn this_row(&self, row: &Values, mut place: impl FnMut(&str) -> String) -> Result<String> {
        if self.key.is_empty() {
            return Err(Error::Unsupported(
                "without a primary key, a row cannot be told from the others".into(),
            ));
        }
        let mut conditions = vec![];
        for name in &self.key {
            let value = expression(self.field(name)?, value_of(row, name)?, &mut place);
            conditions.push(format!("{} = {value}", quote(name)));
        }
        Ok(conditions.join(" AND "))
    }

    /// The SQL of all the changes, once their values are checked.
    pub async fn preview(&self, client: &mut Client, changes: &[Change]) -> Result<String> {
        self.check(client, changes).await?;
        let mut script = String::from("SET XACT_ABORT ON;\nBEGIN TRANSACTION;\n");
        for change in changes {
            script.push_str(&self.statement(change, script::text)?);
            script.push_str(";\n");
        }
        script.push_str("COMMIT;\n");
        Ok(script)
    }

    /// All the changes or none.
    pub async fn apply(&self, client: &mut Client, changes: &[Change]) -> Result<Applied> {
        self.check(client, changes).await?;
        // Somebody else's lock must not leave the tab waiting for ever.
        client
            .execute("SET XACT_ABORT ON; SET LOCK_TIMEOUT 10000; BEGIN TRANSACTION;")
            .await?;
        for (index, change) in changes.iter().enumerate() {
            // Closing the connection undoes the changes.
            let applied = self.apply_one(client, change).await;
            applied.map_err(|error| error.of_change(index, changes))?;
        }
        let committed = client.execute("COMMIT").await;
        committed.map_err(|error| match error {
            Error::Connection(message) => Error::Connection(format!(
                "The connection was lost while saving: refresh to see if the changes were written.\n{message}"
            )),
            other => other,
        })?;
        Ok(Applied {
            count: changes.len(),
            error: None,
        })
    }

    async fn apply_one(&self, client: &mut Client, change: &Change) -> Result<()> {
        if let Change::Update { row, .. } | Change::Delete { row } = change {
            self.expect_unchanged(client, row).await?;
        }
        let mut values = vec![];
        let sql = self.statement(change, |value| parameter(&mut values, value))?;
        // Not the count that comes with the answer: triggers add theirs to it.
        let sql = format!("{sql}; SELECT @@ROWCOUNT");
        let rows = client.run(&sql, &values).await?;
        match rows.first().and_then(|row| row[0].as_deref()) {
            Some("1") => Ok(()),
            _ => Err(changed_meanwhile()),
        }
    }

    /// Reads the row again like the table tab did, and keeps the others from changing it.
    async fn expect_unchanged(&self, client: &mut Client, row: &Values) -> Result<()> {
        let mut values = vec![];
        let condition = self.this_row(row, |value| parameter(&mut values, value))?;
        let sql = format!(
            "SELECT * FROM {} WITH (UPDLOCK) WHERE {condition}",
            self.name
        );
        let (columns, rows) = client.read(&sql, &values).await?;
        let [now] = &rows[..] else {
            return Err(changed_meanwhile());
        };
        let names = columns.iter().map(|column| column.name.clone());
        let now: Values = names.zip(now.iter().cloned()).collect();
        for (name, value) in row {
            if value_of(&now, name)? != value {
                return Err(changed_meanwhile());
            }
        }
        Ok(())
    }
}

/// Every value travels as text, and the server makes one of the type of the column out of it.
fn expression(field: &Field, value: &Cell, mut place: impl FnMut(&str) -> String) -> String {
    let Some(value) = value else {
        return "NULL".into();
    };
    let value = place(value);
    let type_name = &field.type_name;
    match &*field.base {
        "date" | "datetime" | "smalldatetime" | "datetime2" | "datetimeoffset" | "time" => {
            format!("CONVERT({type_name}, {value}, 121)")
        }
        "binary" | "varbinary" | "xml" => format!("CONVERT({type_name}, {value}, 1)"),
        "image" => format!("CONVERT(varbinary(max), {value}, 1)"),
        "hierarchyid" | "geography" | "geometry" => {
            format!("CONVERT({type_name}, CONVERT(varbinary(max), {value}, 1))")
        }
        "char" | "varchar" | "text" => {
            let type_name = match &*field.base {
                "text" => "varchar(max)",
                _ => type_name,
            };
            // The characters it can hold depend on the collation.
            let collation = field.collation.as_deref().unwrap_or("DATABASE_DEFAULT");
            format!("CONVERT({type_name}, {value} COLLATE {collation})")
        }
        "ntext" => format!("CONVERT(nvarchar(max), {value})"),
        _ => format!("CONVERT({type_name}, {value})"),
    }
}

async fn check(client: &mut Client, field: &Field, value: &Cell) -> Result<()> {
    let refuse = |why: &str| {
        Err(Error::Unsupported(format!(
            "Column \"{}\": {why}",
            field.name
        )))
    };
    let mut values = vec![];
    let sql = expression(field, value, |value| parameter(&mut values, value));
    let Some(value) = value else {
        return Ok(());
    };
    if field.base == "sql_variant" || field.foreign {
        return refuse("Rowdeo cannot edit values of this type");
    }
    let stored = client.run(&format!("SELECT {sql}"), &values).await;
    let stored = stored.map_err(|error| match error {
        Error::Server {
            code,
            message,
            line,
        } => Error::Server {
            code,
            line,
            message: format!("Column \"{}\": {message}", field.name),
        },
        other => other,
    })?;
    let stored = stored.into_iter().flatten().flatten().next();
    let Some(stored) = stored else {
        return refuse("the server cannot read this value");
    };
    if is_same(&field.base, value, &stored) {
        return Ok(());
    }
    const LONGEST: usize = 100;
    let mut shown: String = stored.chars().take(LONGEST).collect();
    if shown.len() < stored.len() {
        shown.push('…');
    }
    refuse(&format!(
        "a {} cannot hold this value. The server would store \"{shown}\"",
        field.type_name
    ))
}

/// Whether the server would store what the user typed, however it writes it.
fn is_same(base: &str, typed: &str, stored: &str) -> bool {
    match base {
        "nvarchar" | "varchar" | "ntext" | "text" => typed == stored,
        "nchar" | "char" => typed.trim_end_matches(' ') == stored.trim_end_matches(' '),
        "binary" => {
            let digits = |text: &str| text.trim_end_matches('0').to_ascii_uppercase();
            // Zeros fill it.
            typed.len() <= stored.len() && digits(typed) == digits(stored)
        }
        "varbinary" | "image" | "hierarchyid" | "geography" | "geometry" | "uniqueidentifier" => {
            typed.trim().eq_ignore_ascii_case(stored)
        }
        // Written in another way, but whole: the server refuses what it cannot read.
        "xml" | "json" | "vector" => true,
        "float" => typed.trim().parse::<f64>().ok() == stored.parse().ok(),
        "real" => typed.trim().parse::<f32>().ok() == stored.parse().ok(),
        "bit" => match &*typed.trim().to_ascii_lowercase() {
            "true" => stored == "1",
            "false" => stored == "0",
            typed => typed == stored,
        },
        "date" | "datetime" | "smalldatetime" | "datetime2" | "time" => is_same_time(typed, stored),
        "datetimeoffset" => {
            let split = |text: &'_ str| {
                let (time, offset) = text.trim().split_at_checked(text.trim().len() - 6)?;
                offset.starts_with(['+', '-']).then(|| {
                    let time = time.trim_end().to_owned();
                    (time, offset.to_owned())
                })
            };
            match (typed.trim().len() > 6).then(|| (split(typed), split(stored))) {
                Some((Some((typed, a)), Some((stored, b)))) => {
                    a == b && is_same_time(&typed, &stored)
                }
                _ => false,
            }
        }
        _ => number(typed) == number(stored),
    }
}

/// What is left out, or said in vain, is zero.
fn is_same_time(typed: &str, stored: &str) -> bool {
    let typed = typed.trim().replacen(['T', 't'], " ", 1);
    let (long, short) = match typed.len() > stored.len() {
        true => (&*typed, stored),
        false => (stored, &*typed),
    };
    let rest = long.strip_prefix(short);
    rest.is_some_and(|rest| rest.chars().all(|c| "0:. ".contains(c)))
}

/// Without the zeros that change nothing.
fn number(text: &str) -> String {
    let text = text.trim();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, decimals) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && decimals.is_empty() {
        return String::new();
    }
    let (whole, decimals) = (
        whole.trim_start_matches('0'),
        decimals.trim_end_matches('0'),
    );
    match (whole, decimals) {
        ("", "") => "0".into(),
        _ => format!("{sign}{whole}.{decimals}"),
    }
}

fn parameter(values: &mut Vec<Cell>, value: &str) -> String {
    values.push(Some(value.into()));
    format!("@p{}", values.len())
}

fn changed_meanwhile() -> Error {
    Error::Unsupported(
        "This row was changed or deleted since it was loaded. Nothing was written: refresh to see it as it is now.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_when_the_server_would_store_something_else() {
        for (base, typed, stored) in [
            ("int", "+007", "7"),
            ("decimal", "1.5", "1.5000"),
            ("money", "-0", "0.0000"),
            ("float", "1.50", "1.5"),
            ("real", "0.1", "0.1"),
            ("bit", "True", "1"),
            ("char", "ab", "ab   "),
            ("binary", "0x00ff", "0x00FF00"),
            ("datetime", "2024-02-29T12:30", "2024-02-29 12:30:00.000"),
            ("date", "2024-02-29 00:00:00", "2024-02-29"),
            ("time", "10:00", "10:00:00.000"),
            (
                "datetimeoffset",
                "2024-02-29 12:30+05:30",
                "2024-02-29 12:30:00.000 +05:30",
            ),
        ] {
            assert!(is_same(base, typed, stored), "{base} {typed}");
        }
        for (base, typed, stored) in [
            ("int", "", "0"),
            ("decimal", "1.239", "1.24"),
            ("money", "1,5", "15.0000"),
            ("real", "16777217.5", "16777216"),
            ("bit", "2", "1"),
            ("varchar", "abc", "ab"),
            ("varchar", "é🦀", "é??"),
            ("nvarchar", "ab ", "ab"),
            ("binary", "0x00FF1122", "0x00FF11"),
            ("datetime", "", "1900-01-01 00:00:00.000"),
            (
                "datetime",
                "2024-02-29 12:30:00.995",
                "2024-02-29 12:30:00.997",
            ),
            ("date", "2024-02-29 12:30", "2024-02-29"),
            ("datetimeoffset", "", "1900-01-01 00:00:00.000 +00:00"),
            (
                "datetimeoffset",
                "2024-02-29",
                "2024-02-29 00:00:00.000 +00:00",
            ),
        ] {
            assert!(!is_same(base, typed, stored), "{base} {typed}");
        }
    }
}
