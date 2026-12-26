//! Rows as SQL text.

use rowdeo_core::{Cell, Error, Kind, Result, Target, script::is_plain_number};

use crate::{Path, client::Client, introspect};

pub fn kind(type_name: &str) -> Kind {
    match type_name {
        "bit" | "tinyint" | "smallint" | "int" | "bigint" | "decimal" | "numeric" | "money"
        | "smallmoney" => Kind::Number,
        "float" | "real" => Kind::Float,
        "date" => Kind::Date,
        // Not datetimeoffset: a file would lose the offset of each value.
        "datetime" | "smalldatetime" | "datetime2" => Kind::Timestamp,
        _ => Kind::Text,
    }
}

pub fn literal(type_name: &str, cell: &Cell) -> Result<String> {
    let Some(value) = cell else {
        return Ok("NULL".into());
    };
    Ok(match type_name {
        // Without an exponent, it would be a decimal.
        "float" | "real" if is_plain_number(value) && !value.contains('e') => format!("{value}e0"),
        _ if kind(type_name).is_number() && is_plain_number(value) => value.clone(),
        "binary" | "varbinary" | "image" | "timestamp" if is_binary(value) => value.clone(),
        "hierarchyid" | "geography" | "geometry" if is_binary(value) => {
            format!("CAST({value} AS {type_name})")
        }
        // Otherwise the language of the user can swap the month and the day.
        "datetime" | "smalldatetime" => text(&value.replacen(' ', "T", 1)),
        // The spaces between the elements are kept.
        "xml" => format!("CONVERT(xml, {}, 1)", text(value)),
        "sql_variant" => {
            return Err(Error::Unsupported(
                "each value of a sql_variant has a type of its own, which the grid does not show"
                    .into(),
            ));
        }
        _ => text(value),
    })
}

fn is_binary(value: &str) -> bool {
    let digits = value.strip_prefix("0x");
    digits.is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// In a text, the server leaves out a `\` and the line break that follows it.
pub fn text(value: &str) -> String {
    let quoted = format!("N'{}'", value.replace('\'', "''"));
    let cut = quoted
        .replace("\\\n", "\\' + N'\n")
        .replace("\\\r\n", "\\' + N'\r\n");
    match cut == quoted {
        true => quoted,
        // Without this type, what is over 4000 characters would be lost.
        false => format!("(CAST(N'' AS nvarchar(max)) + {cut})"),
    }
}

pub async fn target(client: &mut Client, path: Path<'_>) -> Result<Target> {
    let fields = introspect::fields(client, path).await?;
    let names = |keep: fn(&introspect::Field) -> bool| {
        let kept = fields.iter().filter(|field| keep(field));
        kept.map(|field| field.name.clone()).collect()
    };
    Ok(Target {
        name: path.name(),
        key: introspect::primary_key(client, path).await?,
        computed: names(|field| field.computed),
        ambiguous: names(|field| field.base == "sql_variant" || field.foreign),
        ..Target::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_texts_that_the_server_reads_back() {
        assert_eq!(text("it's \\ é"), "N'it''s \\ é'");
        assert_eq!(
            text("a\\\nb"),
            "(CAST(N'' AS nvarchar(max)) + N'a\\' + N'\nb')"
        );
        let literal = |type_name: &str, value: &str| literal(type_name, &Some(value.into()));
        assert_eq!(literal("float", "0.1").unwrap(), "0.1e0");
        assert_eq!(literal("real", "1e-10").unwrap(), "1e-10");
        assert_eq!(literal("varbinary", "0x; DROP").unwrap(), "N'0x; DROP'");
        assert!(literal("sql_variant", "1").is_err());
    }
}
