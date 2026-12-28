//! Writes the changes of the table tab.

use rowdeo_core::{Applied, Cell, Change, Error, Result, Values, value_of};
use rusqlite::types::Value;

use crate::{
    Connection,
    introspect::Table,
    value::{candidates, check_stored, literal, numbered, text, typed},
};

/// The row a change is about, with the type of each value.
pub type Found = Vec<(String, Value)>;

/// The statement of a change. `value` writes a value, as a literal or as a parameter: what the
/// user reviews and what runs come from the same code.
pub fn statement(
    table: &Table,
    change: &Change,
    found: &Found,
    mut value: impl FnMut(Value) -> String,
) -> Result<String> {
    let name = &table.name;
    let before = |column: &str| found.iter().find(|(name, _)| name == column).map(|f| &f.1);
    let mut set = |(column, cell): &(String, Cell)| -> Result<(String, String)> {
        let typed = typed(cell, table.affinity(column), before(column));
        let typed = typed.map_err(|error| in_column(error, column))?;
        Ok((table.column(column), value(typed)))
    };
    Ok(match change {
        Change::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {name} DEFAULT VALUES")
        }
        Change::Insert { values } => {
            let set: Vec<_> = values.iter().map(&mut set).collect::<Result<_>>()?;
            let (columns, values): (Vec<_>, Vec<_>) = set.into_iter().unzip();
            let (columns, values) = (columns.join(", "), values.join(", "));
            format!("INSERT INTO {name} ({columns}) VALUES ({values})")
        }
        Change::Update { values, .. } => {
            let set: Vec<_> = values.iter().map(&mut set).collect::<Result<_>>()?;
            let set: Vec<_> = set.iter().map(|(c, v)| format!("{c} = {v}")).collect();
            let row = this_row(table, found, value)?;
            format!("UPDATE {name} SET {} WHERE {row}", set.join(", "))
        }
        Change::Delete { .. } => {
            format!(
                "DELETE FROM {name} WHERE {}",
                this_row(table, found, value)?
            )
        }
    })
}

pub fn this_row(
    table: &Table,
    found: &Found,
    mut value: impl FnMut(Value) -> String,
) -> Result<String> {
    let key = found.iter().filter(|(name, _)| table.key.contains(name));
    let conditions: Vec<_> = key
        .map(|(name, key)| {
            let name = table.column(name);
            match key {
                Value::Null => format!("{name} IS NULL"),
                key => format!("{name} = {}", value(key.clone())),
            }
        })
        .collect();
    // Never a statement on every row.
    if conditions.is_empty() || conditions.len() != table.key.len() {
        return Err(no_key());
    }
    Ok(conditions.join(" AND "))
}

fn no_key() -> Error {
    Error::Unsupported("without a primary key, a row cannot be told from the others".into())
}

/// Reads again the row that was shown as `row`. `None` if it is not exactly the same any more, or
/// if another one looks the same (a key can be both 1 and '1').
async fn find(
    connection: &mut dyn Connection,
    table: &Table,
    row: &Values,
) -> Result<Option<Found>> {
    let (sql, params) = finding(table, row, numbered)?;
    Ok(the_same(connection.query(&sql, params).await?, row))
}

/// The statement that reads what may be this row, column by column.
pub fn finding(
    table: &Table,
    row: &Values,
    place: fn(usize, &Value) -> String,
) -> Result<(String, Vec<Value>)> {
    if table.key.is_empty() {
        return Err(no_key());
    }
    let mut params = vec![];
    let mut conditions = vec![];
    for name in &table.key {
        let column = table.column(name);
        conditions.push(match value_of(row, name)? {
            None => format!("{column} IS NULL"),
            Some(shown) => {
                let candidates = candidates(shown).into_iter();
                let places: Vec<_> = candidates
                    .map(|v| parameter(&mut params, v, place))
                    .collect();
                format!("{column} IN ({})", places.join(", "))
            }
        });
    }
    let columns: Vec<_> = row.iter().map(|(name, _)| table.column(name)).collect();
    let sql = format!(
        "SELECT {} FROM {} WHERE {}",
        columns.join(", "),
        table.name,
        conditions.join(" AND ")
    );
    Ok((sql, params))
}

pub fn the_same(mut rows: Vec<Vec<Value>>, row: &Values) -> Option<Found> {
    let same = |values: &Vec<Value>| {
        values
            .iter()
            .map(text)
            .eq(row.iter().map(|(_, v)| v.clone()))
    };
    rows.retain(same);
    let values = if rows.len() == 1 { rows.pop() } else { None };
    let names = row.iter().map(|(name, _)| name.clone());
    values.map(|values| names.zip(values).collect())
}

pub fn parameter(
    params: &mut Vec<Value>,
    value: Value,
    place: fn(usize, &Value) -> String,
) -> String {
    let text = place(params.len() + 1, &value);
    params.push(value);
    text
}

pub async fn preview(
    connection: &mut dyn Connection,
    table: &Table,
    changes: &[Change],
) -> Result<String> {
    let mut script = "BEGIN IMMEDIATE;\n".to_owned();
    for (index, change) in changes.iter().enumerate() {
        let found = match change {
            Change::Insert { .. } => vec![],
            Change::Update { row, .. } | Change::Delete { row } => {
                match find(connection, table, row).await? {
                    Some(found) => found,
                    // Changed meanwhile: `apply` will say so.
                    None => as_shown(table, row),
                }
            }
        };
        let sql = statement(table, change, &found, |value| literal(&value));
        script.push_str(&sql.map_err(|error| error.of_change(index, changes))?);
        script.push_str(";\n");
    }
    Ok(script + "COMMIT;\n")
}

/// For the review of a row that is not there any more.
pub fn as_shown(table: &Table, row: &Values) -> Found {
    let typed = |(name, cell): &(String, Cell)| {
        // A text the grid cannot write is shown as it is.
        let shown = cell.clone().map_or(Value::Null, Value::Text);
        let value = typed(cell, table.affinity(name), None);
        (name.clone(), value.unwrap_or(shown))
    };
    row.iter().map(typed).collect()
}

/// All the changes, or none.
pub async fn apply(
    connection: &mut dyn Connection,
    table: &Table,
    changes: &[Change],
) -> Result<Applied> {
    // Takes the lock now, so that nothing changes between the check of a row and its update.
    connection.query("BEGIN IMMEDIATE", vec![]).await?;
    let applied = apply_all(connection, table, changes).await;
    if applied.is_err() {
        // Closing the connection does it too, but a server may take a while to notice.
        connection.query("ROLLBACK", vec![]).await.ok();
    }
    applied
}

async fn apply_all(
    connection: &mut dyn Connection,
    table: &Table,
    changes: &[Change],
) -> Result<Applied> {
    for (index, change) in changes.iter().enumerate() {
        let applied = apply_one(connection, table, change).await;
        applied.map_err(|error| error.of_change(index, changes))?;
    }
    let committed = connection.query("COMMIT", vec![]).await;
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

async fn apply_one(connection: &mut dyn Connection, table: &Table, change: &Change) -> Result<()> {
    let found = match change {
        Change::Insert { .. } => vec![],
        Change::Update { row, .. } | Change::Delete { row } => find(connection, table, row)
            .await?
            .ok_or_else(row_changed)?,
    };
    let mut params = vec![];
    let mut sql = statement(table, change, &found, |v| {
        parameter(&mut params, v, numbered)
    })?;
    let values: &[_] = match change {
        Change::Insert { values } | Change::Update { values, .. } => values,
        Change::Delete { .. } => &[],
    };
    // They come first in the statement, in this order.
    let written = params[..values.len()].to_vec();
    let columns: Vec<_> = values.iter().map(|(name, _)| table.column(name)).collect();
    let returned = if columns.is_empty() {
        "1".into()
    } else {
        columns.join(", ")
    };
    sql.push_str(&format!(" RETURNING {returned}"));
    let stored = connection.query(&sql, params).await?;
    if stored.len() != 1 {
        return Err(row_changed());
    }
    for (((name, _), written), stored) in values.iter().zip(&written).zip(&stored[0]) {
        check_stored(written, stored).map_err(|error| in_column(error, name))?;
    }
    Ok(())
}

pub fn row_changed() -> Error {
    Error::Unsupported(
        "This row was changed or deleted since it was loaded. Nothing was written: refresh to see it as it is now.".into(),
    )
}

pub fn in_column(error: Error, name: &str) -> Error {
    match error {
        Error::Unsupported(message) => Error::Unsupported(format!("Column \"{name}\": {message}")),
        other => other,
    }
}
