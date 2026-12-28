//! Functions written in SQL. They belong to the whole server, which knows no types for them.

use nativeclick::{Client, QueryOptions};
use rowdeo_core::{
    Error, Node, NodeKind, Replacement, Result, Routine,
    layout::layout,
    lex::{Kind, Token, tokens},
    routine::{Parameter, beginning, blank, header, stands_for, unquoted},
};

use crate::{DIALECT, introspect::text_pairs, quote};

pub fn name(path: &[String]) -> Result<&str> {
    match path {
        [name] => Ok(name),
        _ => Err(Error::Unsupported("this is not a function".into())),
    }
}

pub async fn list(client: &Client) -> Result<Vec<Node>> {
    let sql = "SELECT name, '' FROM system.functions
        WHERE origin = 'SQLUserDefined' ORDER BY name";
    let found = text_pairs(client, sql).await?.into_iter();
    let nodes = found.map(|(name, _)| Node {
        kind: NodeKind::Function,
        name,
        detail: None,
    });
    Ok(nodes.collect())
}

/// `CREATE FUNCTION f AS (a, b) -> a + b`, on one line.
async fn find(client: &Client, name: &str) -> Result<String> {
    let options = QueryOptions::new().param_string("name", name);
    let sql = "SELECT create_query, '' FROM system.functions
        WHERE origin = 'SQLUserDefined' AND name = {name:String}";
    let mut found = text_pairs(&client.with_options(options), sql).await?;
    let (sql, _) = found
        .pop()
        .ok_or_else(|| Error::Unsupported("It is not there any more: refresh the tree.".into()))?;
    Ok(sql)
}

pub async fn read(client: &Client, name: &str) -> Result<Routine> {
    let state = find(client, name).await?;
    let sql = beginning(&state, DIALECT, "CREATE OR REPLACE");
    Ok(Routine {
        sql: format!("{};\n", layout(&sql, DIALECT, false, "    ")),
        state,
    })
}

pub fn plan(path: &[String], kind: NodeKind, sql: &str) -> Result<Replacement> {
    let made = header(sql, DIALECT, path, kind, "CREATE")?;
    // `F` and `f` are two functions.
    if !stands_for(&made, name(path)?) {
        return Err(Error::Unsupported(
            "The text makes another function: ClickHouse tells upper case from lower case.".into(),
        ));
    }
    Ok(Replacement {
        statements: vec![sql.into()],
        notes: vec![
            "The old one stays if ClickHouse refuses the new one.",
            "Only this server changes. On a cluster, add ON CLUSTER after the name.",
        ],
    })
}

pub async fn call(client: &Client, name: &str) -> Result<String> {
    let sql = find(client, name).await?;
    let values = parameters(&sql).into_iter().map(|name| {
        blank(&Parameter {
            name,
            ..Parameter::default()
        })
    });
    let values: Vec<_> = values.collect();
    Ok(format!("SELECT {}({});\n", quote(name), values.join(", ")))
}

/// What stands between `AS` and `->`.
fn parameters(sql: &str) -> Vec<String> {
    let code = tokens(sql, DIALECT).filter(Token::is_code);
    code.skip_while(|token| !token.is(&["AS"]))
        .skip(1)
        .take_while(|token| !token.text.starts_with('-'))
        .filter(|token| matches!(token.kind, Kind::Word | Kind::Name))
        .map(|token| unquoted(&token))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_parameters() {
        for (sql, expected) in [
            (
                "CREATE FUNCTION f AS (x, `y z`) -> (x - `y z`)",
                vec!["x", "y z"],
            ),
            ("CREATE FUNCTION f AS x -> x", vec!["x"]),
            ("CREATE FUNCTION f AS () -> 1", vec![]),
        ] {
            assert_eq!(parameters(sql), expected, "{sql}");
        }
    }
}
