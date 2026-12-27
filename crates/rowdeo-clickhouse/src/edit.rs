//! Writes the rows added in the table tab. Updating and deleting are left out: nothing in
//! ClickHouse tells a row from its duplicates.

use nativeclick::QueryOptions;
use rowdeo_core::{Applied, Cell, Change, Error, Result, Values};

use crate::{Connection, introspect, quote, read};

fn inserted(change: &Change) -> Result<&Values> {
    match change {
        Change::Insert { values } => Ok(values),
        _ => Err(Error::Unsupported(
            "ClickHouse rows have no unique key: they can only be added".into(),
        )),
    }
}

/// `value` writes a value, as a literal or as a parameter: what the user reviews and what runs
/// come from the same code.
fn statement(table: &str, values: &Values, mut value: impl FnMut(&Cell) -> String) -> String {
    let names: Vec<_> = values.iter().map(|(name, _)| quote(name)).collect();
    let values: Vec<_> = values.iter().map(|(_, cell)| value(cell)).collect();
    // Not VALUES: its rows would have to be sent as typed blocks. Here the server converts them.
    format!(
        "INSERT INTO {table} ({}) SELECT {}",
        names.join(", "),
        values.join(", ")
    )
}

/// For the review, and for what no parameter can hold.
pub fn literal(value: &Cell) -> String {
    match value {
        Some(text) => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
        None => "NULL".into(),
    }
}

/// Binds the values, in the order they are written.
struct Parameters(QueryOptions, usize);

impl Parameters {
    fn new() -> Self {
        Self(QueryOptions::new(), 0)
    }

    fn add(&mut self, value: &Cell) -> String {
        let Some(text) = value else {
            return "NULL".into();
        };
        let name = format!("value{}", self.1);
        self.1 += 1;
        self.0 = std::mem::take(&mut self.0).param_string(&*name, text);
        format!("{{{name}:String}}")
    }
}

/// The SQL of all the changes, once their values are checked.
pub async fn preview(
    connection: &Connection,
    path: (&str, &str),
    changes: &[Change],
) -> Result<String> {
    check(connection, path, changes).await?;
    let table = format!("{}.{}", quote(path.0), quote(path.1));
    let mut script = String::new();
    for change in changes {
        script.push_str(&statement(&table, inserted(change)?, literal));
        script.push_str(";\n");
    }
    Ok(script)
}

/// There is no transaction: the rows written before an error stay.
pub async fn apply(
    connection: &Connection,
    path: (&str, &str),
    changes: &[Change],
) -> Result<Applied> {
    check(connection, path, changes).await?;
    let table = format!("{}.{}", quote(path.0), quote(path.1));
    for (index, change) in changes.iter().enumerate() {
        let mut parameters = Parameters::new();
        let sql = statement(&table, inserted(change)?, |value| parameters.add(value));
        let client = connection.client.with_options(parameters.0);
        if let Err(error) = read(&client, &sql).await {
            let error = match error {
                Error::Connection(message) => Error::Connection(format!(
                    "The connection was lost while saving: refresh to see which rows were written.\n{message}"
                )),
                other => other.of_change(index, changes),
            };
            return Ok(Applied {
                count: index,
                error: Some(error),
            });
        }
    }
    Ok(Applied {
        count: changes.len(),
        error: None,
    })
}

/// ClickHouse silently stores something else when a value does not fit: 300 becomes 44 in a
/// UInt8, and an impossible date 1970-01-01. So the server converts every value first, and what
/// comes back must be what was typed.
async fn check(connection: &Connection, path: (&str, &str), changes: &[Change]) -> Result<()> {
    let columns = introspect::columns(&connection.client, path.0, path.1).await?;
    for (index, change) in changes.iter().enumerate() {
        let values = inserted(change)?;
        if values.is_empty() {
            let error = Error::Unsupported("fill in at least one column".into());
            return Err(error.of_change(index, changes));
        }
        for (name, value) in values {
            let column = columns.iter().find(|column| column.name == *name);
            let Some(type_name) = column.and_then(|column| column.detail.as_deref()) else {
                let error = Error::Unsupported(format!("there is no column \"{name}\""));
                return Err(error.of_change(index, changes));
            };
            let checked = check_value(connection, type_name, value).await;
            checked.map_err(|error| in_column(error, name).of_change(index, changes))?;
        }
    }
    Ok(())
}

pub fn check_writable(type_name: &str) -> Result<()> {
    // The text of the first two does not tell which type is inside, and the server does not
    // convert a text to a Map.
    let unwritable = ["Dynamic", "Variant(", "Map("];
    if unwritable.iter().any(|part| type_name.contains(part)) {
        return Err(Error::Unsupported(format!(
            "Rowdeo cannot write the type {type_name} yet"
        )));
    }
    Ok(())
}

async fn check_value(connection: &Connection, type_name: &str, value: &Cell) -> Result<()> {
    check_writable(type_name)?;
    if value.as_deref().is_some_and(has_raw_byte) {
        return Err(Error::Unsupported(
            "this value has raw bytes (\\xNN), which Rowdeo cannot write".into(),
        ));
    }
    let mut parameters = Parameters::new();
    let sql = format!(
        "SELECT ifNull(toString(CAST({} AS {type_name})), ''), ''",
        parameters.add(value)
    );
    let client = connection.client.with_options(parameters.0);
    let stored = introspect::text_pairs(&client, &sql).await?.pop();
    let stored = stored.map(|(text, _)| text).unwrap_or_default();
    match value {
        Some(typed) if *typed != stored => Err(Error::Unsupported(format!(
            "the server would store {}, not {}",
            literal(&Some(stored)),
            literal(value)
        ))),
        _ => Ok(()),
    }
}

/// The grid shows a byte that is not UTF-8 as `\xNN`: writing this text would change the value.
pub fn has_raw_byte(text: &str) -> bool {
    text.match_indices("\\x").any(|(at, _)| {
        let digits = text.as_bytes().get(at + 2..at + 4);
        digits
            .is_some_and(|d| matches!(d[0], b'8'..=b'9' | b'A'..=b'F') && d[1].is_ascii_hexdigit())
    })
}

pub fn in_column(error: Error, name: &str) -> Error {
    match error {
        Error::Server {
            code,
            message,
            line,
        } => Error::Server {
            code,
            line,
            message: format!("Column \"{name}\": {message}"),
        },
        Error::Unsupported(message) => Error::Unsupported(format!("Column \"{name}\": {message}")),
        other => other,
    }
}
