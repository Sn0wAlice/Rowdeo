//! The SQL that finds a text in a table.

use rowdeo_core::{Result, Search, search::Holds};

use crate::{Path, client::Client, explore::double_text, introspect, quote, script};

/// `1e+015` and `1e-010` as the grid shows them: `1e15` and `1e-10`.
fn short_exponent(sql: &str) -> String {
    format!("REPLACE(REPLACE(REPLACE({sql}, 'e+0', 'e'), 'e+', 'e'), 'e-0', 'e-')")
}

pub async fn plan(client: &mut Client, path: Path<'_>, text: &str) -> Result<Search> {
    let text_sql = script::text(text);
    let fields = introspect::fields(client, path).await?;
    let columns = fields.into_iter().map(|field| {
        let name = quote(&field.name);
        let as_text = |style: &str| format!("CONVERT(nvarchar(max), {name}{style})");
        let (holds, shown) = match &*field.base {
            _ if field.foreign => (Holds::Nothing, String::new()),
            "bit" | "binary" | "varbinary" | "image" | "timestamp" | "hierarchyid"
            | "geography" | "geometry" => (Holds::Nothing, String::new()),
            "tinyint" | "smallint" | "int" | "bigint" | "decimal" | "numeric" => {
                (Holds::Number, as_text(""))
            }
            // With four digits after the point.
            "money" | "smallmoney" => (Holds::Number, as_text(", 2")),
            "float" => (Holds::Number, short_exponent(&double_text(&name))),
            "real" => {
                // Its text has six digits, the one of a FLOAT has too many: one of them is in the
                // grid.
                let exact = double_text(&format!("CONVERT(float, {name})"));
                let both = format!("CONCAT(CONVERT(nvarchar(40), {name}), ' ', {exact})");
                (Holds::Number, short_exponent(&both))
            }
            "date" | "datetime" | "smalldatetime" | "datetime2" | "datetimeoffset" => {
                (Holds::Time, as_text(", 121"))
            }
            _ => (Holds::Text, as_text("")),
        };
        // The collation of the column could find `e` where there is `é`, or not find `a` in `A`.
        let condition =
            format!("CHARINDEX(LOWER({text_sql}), LOWER({shown}) COLLATE Latin1_General_BIN2) > 0");
        (field.name, holds, condition)
    });
    Ok(Search::new(text, columns))
}
