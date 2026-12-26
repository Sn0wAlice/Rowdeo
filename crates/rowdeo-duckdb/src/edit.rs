//! Writes the changes of the table tab.

use rowdeo_core::{
    Applied, Cell, Change, Error, Kind, Result, Values, script::is_plain_number, value_of,
};

use crate::{
    connection::Connection,
    introspect::Table,
    quote,
    script::{kind, literal},
};

/// The statement of a change. `value` writes a value for a column, as a literal or as a parameter:
/// what the user reviews and what runs come from the same code.
fn statement(
    table: &Table,
    change: &Change,
    mut value: impl FnMut(&str, &Cell) -> String,
) -> Result<String> {
    let name = &table.name;
    Ok(match change {
        Change::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {name} DEFAULT VALUES")
        }
        Change::Insert { values } => {
            let names: Vec<_> = values.iter().map(|(name, _)| quote(name)).collect();
            let values: Vec<_> = values
                .iter()
                .map(|(name, cell)| value(name, cell))
                .collect();
            let (names, values) = (names.join(", "), values.join(", "));
            format!("INSERT INTO {name} ({names}) VALUES ({values})")
        }
        Change::Update { row, values } => {
            let set: Vec<_> = values
                .iter()
                .map(|(name, cell)| format!("{} = {}", quote(name), value(name, cell)))
                .collect();
            let row = this_row(table, row, value)?;
            format!("UPDATE {name} SET {} WHERE {row}", set.join(", "))
        }
        Change::Delete { row } => {
            format!("DELETE FROM {name} WHERE {}", this_row(table, row, value)?)
        }
    })
}

fn this_row(
    table: &Table,
    row: &Values,
    mut value: impl FnMut(&str, &Cell) -> String,
) -> Result<String> {
    if table.key.is_empty() {
        return Err(Error::Unsupported(
            "without a primary key, a row cannot be told from the others".into(),
        ));
    }
    let conditions: Result<Vec<_>> = table
        .key
        .iter()
        .map(|name| {
            Ok(format!(
                "{} = {}",
                quote(name),
                value(name, value_of(row, name)?)
            ))
        })
        .collect();
    Ok(conditions?.join(" AND "))
}

pub fn preview(table: &Table, changes: &[Change]) -> Result<String> {
    let mut script = "BEGIN;\n".to_owned();
    for (index, change) in changes.iter().enumerate() {
        let sql = statement(table, change, |name, cell| {
            literal(table.type_of(name), cell)
        });
        script.push_str(&sql.map_err(|error| error.of_change(index, changes))?);
        script.push_str(";\n");
    }
    Ok(script + "COMMIT;\n")
}

/// All the changes, or none.
pub async fn apply(connection: &Connection, table: &Table, changes: &[Change]) -> Result<Applied> {
    connection.query("BEGIN", vec![]).await?;
    for (index, change) in changes.iter().enumerate() {
        // Dropping the connection rolls back.
        let applied = apply_one(connection, table, change).await;
        applied.map_err(|error| error.of_change(index, changes))?;
    }
    connection.query("COMMIT", vec![]).await?;
    Ok(Applied {
        count: changes.len(),
        error: None,
    })
}

async fn apply_one(connection: &Connection, table: &Table, change: &Change) -> Result<()> {
    let parameter = |params: &mut Vec<Cell>, name: &str, cell: &Cell| {
        params.push(cell.clone());
        format!("CAST(${} AS {})", params.len(), table.type_of(name))
    };
    if let Change::Update { row, .. } | Change::Delete { row } = change {
        let mut params = vec![];
        let mut conditions = this_row(table, row, |name, cell| parameter(&mut params, name, cell))?;
        for (name, cell) in row {
            // The text that the grid shows, whatever the type.
            params.push(cell.clone());
            conditions.push_str(&format!(
                " AND CAST({} AS VARCHAR) IS NOT DISTINCT FROM ${}",
                quote(name),
                params.len()
            ));
        }
        let sql = format!("SELECT '1' FROM {} WHERE {conditions}", table.name);
        expect_one(connection.query(&sql, params).await?.len())?;
    }
    if let Change::Insert { values } | Change::Update { values, .. } = change {
        check_values(connection, table, values).await?;
    }
    let mut params = vec![];
    let sql = statement(table, change, |name, cell| {
        parameter(&mut params, name, cell)
    })?;
    // Without RETURNING: with it, DuckDB writes the whole row again, and refuses to when
    // a foreign key points to that row.
    connection.query(&sql, params).await?;
    Ok(())
}

/// What the columns would hold is what was typed.
async fn check_values(connection: &Connection, table: &Table, values: &Values) -> Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let casts: Vec<_> = (1..)
        .zip(values)
        .map(|(n, (name, _))| format!("CAST(CAST(${n} AS {}) AS VARCHAR)", table.type_of(name)))
        .collect();
    let params = values.iter().map(|(_, cell)| cell.clone()).collect();
    let sql = format!("SELECT {}", casts.join(", "));
    let stored = connection.query(&sql, params).await?;
    for ((name, typed), stored) in values.iter().zip(&stored[0]) {
        check_stored(table.type_of(name), typed, stored).map_err(|error| match error {
            Error::Unsupported(message) => {
                Error::Unsupported(format!("Column \"{name}\": {message}"))
            }
            other => other,
        })?;
    }
    Ok(())
}

fn expect_one(count: usize) -> Result<()> {
    if count == 1 {
        return Ok(());
    }
    Err(Error::Unsupported(
        "This row was changed or deleted since it was loaded. Nothing was written: refresh to see it as it is now.".into(),
    ))
}

/// DuckDB rounds a number that has too many digits for its column, and cuts the end of a time.
fn check_stored(type_name: &str, typed: &Cell, stored: &Cell) -> Result<()> {
    let (Some(typed), Some(stored)) = (typed, stored) else {
        return Ok(());
    };
    let trimmed = typed.trim();
    let same = if kind(type_name) == Kind::Number && is_plain_number(trimmed) {
        same_number(trimmed, stored)
    } else if type_name.starts_with("TIME") || type_name == "DATE" {
        // `12:00:00.1234567` is stored as `12:00:00.123456`.
        let lost = trimmed.strip_prefix(&**stored).unwrap_or_default();
        !lost.contains(|c: char| matches!(c, '1'..='9'))
    } else {
        true
    };
    if same {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "the database would store {stored}, not {trimmed}"
    )))
}

fn same_number(typed: &str, stored: &str) -> bool {
    if digits(typed) == digits(stored) {
        return true;
    }
    // With an exponent on either side, the same number has many forms.
    let has_exponent = typed.contains(['e', 'E']) || stored.contains(['e', 'E']);
    has_exponent && typed.parse::<f64>().ok() == stored.parse::<f64>().ok()
}

/// `1.50` and `-0.0` as `1.5` and `0`.
fn digits(number: &str) -> &str {
    let short = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    };
    if short == "-0" { "0" } else { short }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_what_would_be_lost() {
        let check = |type_name: &str, typed: &str, stored: &str| {
            check_stored(type_name, &Some(typed.into()), &Some(stored.into())).is_ok()
        };
        assert!(check("INTEGER", "2", "2"));
        assert!(check("INTEGER", "2.0", "2"));
        assert!(!check("INTEGER", "1.9", "2"));
        assert!(check("DECIMAL(9,2)", "1.5", "1.50"));
        assert!(!check("DECIMAL(9,2)", "1.005", "1.01"));
        assert!(check("DOUBLE", "1e3", "1000.0"));
        assert!(!check("FLOAT", "16777217", "16777216.0"));
        assert!(!check("DOUBLE", "9007199254740993", "9007199254740992.0"));
        assert!(!check("TIME", "12:00:00.1234567", "12:00:00.123456"));
        assert!(check("TIME", "12:00:00.0000000", "12:00:00"));
        assert!(!check("DATE", "2024-01-01 12:00", "2024-01-01"));
        assert!(check("VARCHAR", "1.9", "anything"));
    }
}
