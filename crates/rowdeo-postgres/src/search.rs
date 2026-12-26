//! The SQL that finds a text in a table.

use rowdeo_core::{Result, Search, explore::Measure, search::Holds};
use tokio_postgres::Client;

use crate::{edit, explore, products::Flavor, quote};

pub async fn plan(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
    text: &str,
) -> Result<Search> {
    let columns = explore::columns(client, flavor, schema, relation).await?;
    let text_sql = edit::literal(&Some(text.to_owned()));
    let columns = columns.into_iter().map(|column| {
        let holds = match (&*column.base, column.explored.measure) {
            ("bytea" | "binary" | "blob" | "boolean" | "bool", _) => Holds::Nothing,
            // With its currency.
            ("money", _) => Holds::Text,
            (_, Measure::Number) => Holds::Number,
            (_, Measure::Time) => Holds::Time,
            _ => Holds::Text,
        };
        let name = column.explored.name;
        let condition = (flavor.contains)(&quote(&name), &text_sql);
        (name, holds, condition)
    });
    Ok(Search::new(text, columns))
}
