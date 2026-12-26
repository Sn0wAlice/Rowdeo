//! Rows as SQL text.

use rowdeo_core::{Cell, Kind, Result, Target, script::is_plain_number};
use tokio_postgres::Client;

use crate::{edit, error, introspect, products::Flavor, qualified};

pub fn kind(type_name: &str) -> Kind {
    match type_name {
        "int2" | "int4" | "int8" | "float4" | "float8" | "numeric" | "oid" => Kind::Number,
        "bool" => Kind::Boolean,
        _ => Kind::Text,
    }
}

pub fn literal(type_name: &str, value: &Cell) -> String {
    match value {
        // Without quotes, 0.1 is a `numeric`, which no `float4` is equal to.
        Some(text)
            if kind(type_name) == Kind::Number
                && !type_name.starts_with("float")
                && is_plain_number(text) =>
        {
            text.clone()
        }
        value => edit::literal(value),
    }
}

pub async fn target(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Target> {
    let mut target = Target {
        name: qualified(schema, relation),
        ..Target::default()
    };
    if !flavor.edits {
        // Nor does their catalog tell what follows.
        return Ok(target);
    }
    target.key = introspect::primary_key(client, flavor, schema, relation).await?;
    let sql = "SELECT a.attname::text, a.attidentity::text
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
            AND (a.attgenerated <> '' OR a.attidentity = 'a')";
    let rows = client.query(sql, &[&schema, &relation]).await;
    for row in rows.map_err(error)? {
        if row.get::<_, &str>(1) == "a" {
            // GENERATED ALWAYS AS IDENTITY: refused without these words.
            target.before_values = Some("OVERRIDING SYSTEM VALUE".into());
        } else {
            target.computed.push(row.get(0));
        }
    }
    Ok(target)
}
