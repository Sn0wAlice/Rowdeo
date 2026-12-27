//! Writes the changes of the table tab.

use rowdeo_core::{Applied, Cell, Change, Error, Result, Values, value_of};
use tokio_postgres::{
    Transaction,
    types::{Format, IsNull, ToSql, Type, to_sql_checked},
};

use crate::{Connection, error, quote};

/// The statement of a change. `value` writes a value, as a literal or as a parameter: what the
/// user reviews and what runs come from the same code.
pub fn statement(
    table: &str,
    key: &[String],
    change: &Change,
    mut value: impl FnMut(&Cell) -> String,
) -> Result<String> {
    Ok(match change {
        Change::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {table} DEFAULT VALUES")
        }
        Change::Insert { values } => {
            let names: Vec<_> = values.iter().map(|(name, _)| quote(name)).collect();
            let values: Vec<_> = values.iter().map(|(_, cell)| value(cell)).collect();
            let (names, values) = (names.join(", "), values.join(", "));
            format!("INSERT INTO {table} ({names}) VALUES ({values})")
        }
        Change::Update { row, values } => {
            let set: Vec<_> = values
                .iter()
                .map(|(name, cell)| format!("{} = {}", quote(name), value(cell)))
                .collect();
            let row = this_row(key, row, value)?;
            format!("UPDATE {table} SET {} WHERE {row}", set.join(", "))
        }
        Change::Delete { row } => {
            format!("DELETE FROM {table} WHERE {}", this_row(key, row, value)?)
        }
    })
}

fn this_row(
    key: &[String],
    row: &Values,
    mut value: impl FnMut(&Cell) -> String,
) -> Result<String> {
    if key.is_empty() {
        return Err(Error::Unsupported(
            "without a primary key, a row cannot be told from the others".into(),
        ));
    }
    let conditions: Result<Vec<_>> = key
        .iter()
        .map(|name| Ok(format!("{} = {}", quote(name), value(value_of(row, name)?))))
        .collect();
    Ok(conditions?.join(" AND "))
}

/// For the review only. The server reads it like a parameter: both have no type of their own.
pub fn literal(value: &Cell) -> String {
    match value {
        Some(text) => format!("'{}'", text.replace('\'', "''")),
        None => "NULL".into(),
    }
}

/// All the changes, or none.
pub async fn apply(
    mut connection: Connection,
    table: &str,
    key: &[String],
    changes: &[Change],
) -> Result<Applied> {
    let transaction = connection.client.transaction().await.map_err(error)?;
    // Somebody else's lock must not leave the tab waiting for ever.
    let settings = transaction.batch_execute("SET LOCAL lock_timeout = '10s'");
    settings.await.map_err(error)?;
    for (index, change) in changes.iter().enumerate() {
        // Dropping the transaction rolls it back.
        let applied = apply_one(&transaction, table, key, change).await;
        applied.map_err(|error| error.of_change(index, changes))?;
    }
    transaction.commit().await.map_err(|failed| match error(failed) {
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

async fn apply_one(
    transaction: &Transaction<'_>,
    table: &str,
    key: &[String],
    change: &Change,
) -> Result<()> {
    if let Change::Update { row, .. } | Change::Delete { row } = change {
        // `concat` gives the text the grid shows, for every type, even those without equality.
        let mut params = vec![];
        let mut conditions = this_row(key, row, |value| parameter(&mut params, value))?;
        for (name, value) in row {
            let name = quote(name);
            conditions.push_str(&match value {
                Some(_) => {
                    let value = parameter(&mut params, value);
                    format!(" AND {name} IS DISTINCT FROM NULL AND concat({name}) = {value}")
                }
                None => format!(" AND {name} IS NOT DISTINCT FROM NULL"),
            });
        }
        let sql = format!("SELECT FROM {table} WHERE {conditions} FOR UPDATE");
        expect_one(run(transaction, &sql, &params).await?)?;
    }
    let mut params = vec![];
    let sql = statement(table, key, change, |value| parameter(&mut params, value))?;
    let count = run(transaction, &sql, &params).await?;
    match change {
        // A trigger or a rule may have put the row somewhere else.
        Change::Insert { .. } => Ok(()),
        _ => expect_one(count),
    }
}

fn expect_one(count: u64) -> Result<()> {
    if count == 1 {
        return Ok(());
    }
    Err(Error::Unsupported(
        "This row was changed or deleted since it was loaded. Nothing was written: refresh to see it as it is now.".into(),
    ))
}

fn parameter(params: &mut Vec<Text>, value: &Cell) -> String {
    params.push(Text(value.clone()));
    format!("${}", params.len())
}

async fn run(transaction: &Transaction<'_>, sql: &str, params: &[Text]) -> Result<u64> {
    let params: Vec<_> = params
        .iter()
        .map(|text| text as &(dyn ToSql + Sync))
        .collect();
    transaction.execute(sql, &params).await.map_err(error)
}

/// A value of any type, sent as text: the server reads it as the type of its column.
#[derive(Debug)]
pub struct Text(pub Cell);

impl ToSql for Text {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut bytes::BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        let Some(text) = &self.0 else {
            return Ok(IsNull::Yes);
        };
        out.extend_from_slice(text.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}
