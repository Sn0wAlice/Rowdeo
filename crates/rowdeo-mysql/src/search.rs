//! The SQL that finds a text in a table.

use rowdeo_core::{Result, Search, search::Holds};

use crate::{
    client::Client,
    introspect, quote,
    value::{literal, parts},
};

pub async fn plan(client: &mut Client, database: &str, table: &str, text: &str) -> Result<Search> {
    let text_sql = literal(&Some(text.to_owned()));
    let fields = introspect::fields(client, database, table).await?;
    let columns = fields.into_iter().map(|field| {
        let holds = match &*parts(&field.type_name).0 {
            "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "year"
            | "decimal" | "float" | "double" => Holds::Number,
            "date" | "datetime" | "timestamp" => Holds::Time,
            "bit" | "boolean" | "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob"
            | "longblob" | "vector" | "geometry" | "point" | "linestring" | "polygon"
            | "multipoint" | "multilinestring" | "multipolygon" | "geomcollection"
            | "geometrycollection" => Holds::Nothing,
            _ => Holds::Text,
        };
        let name = quote(&field.name);
        let shown = match &*parts(&field.type_name).0 {
            // Its text has six digits, the one of a DOUBLE has too many: one of them is in the grid.
            "float" => format!("CONCAT({name}, ' ', {name} + 0e0)"),
            _ => name,
        };
        // The collation of the column could find `e` where there is `é`, or not find `a` in `A`.
        let condition = format!(
            "LOCATE(LOWER({text_sql}), LOWER(CONVERT({shown} USING utf8mb4)) COLLATE utf8mb4_bin) > 0"
        );
        (field.name, holds, condition)
    });
    Ok(Search::new(text, columns))
}
