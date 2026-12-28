//! Macros. DuckDB does not say the default values of their parameters, so an edit would lose them:
//! Rowdeo only shows and calls them.

use rowdeo_core::{
    Error, Node, NodeKind, Result, Routine,
    routine::{Parameter, blank, described},
};

use crate::{connection::Connection, introspect::text, quote};

const MACROS: &str = "FROM duckdb_functions()
    WHERE database_name = current_database() AND NOT internal
        AND function_type IN ('macro', 'table_macro') AND schema_name = $1";

pub async fn list(connection: &Connection, schema: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT function_name, CASE WHEN bool_or(function_type = 'table_macro') THEN 'table' END
        {MACROS} GROUP BY function_name ORDER BY function_name"
    );
    let rows = connection.query(&sql, vec![Some(schema.into())]).await?;
    let nodes = rows.iter().map(|row| Node {
        kind: NodeKind::Function,
        name: text(&row[0]),
        detail: row[1].clone(),
    });
    Ok(nodes.collect())
}

struct Macro {
    is_table: bool,
    parameters: Vec<Parameter>,
    definition: String,
}

/// Several may share a name, with other numbers of parameters.
async fn find(connection: &Connection, path: &[String]) -> Result<(String, Vec<Macro>)> {
    let [schema, name] = path else {
        return Err(Error::Unsupported("this is not a macro".into()));
    };
    let sql = format!(
        "SELECT function_type, macro_definition, array_to_string(parameters, chr(0)),
            array_to_string(list_transform(parameter_types, lambda t: coalesce(t, '')), chr(0))
        {MACROS} AND function_name = $2 ORDER BY function_type, len(parameters)"
    );
    let values = vec![Some(schema.clone()), Some(name.clone())];
    let rows = connection.query(&sql, values).await?;
    if rows.is_empty() {
        return Err(Error::Unsupported(
            "It is not there any more: refresh the tree.".into(),
        ));
    }
    let macros = rows.iter().map(|row| {
        let (names, types) = (text(&row[2]), text(&row[3]));
        let mut types = types.split('\0');
        let names = names.split('\0').filter(|name| !name.is_empty());
        Macro {
            is_table: text(&row[0]) == "table_macro",
            parameters: names
                .map(|name| Parameter {
                    name: name.into(),
                    type_name: types.next().unwrap_or_default().into(),
                })
                .collect(),
            definition: text(&row[1]),
        }
    });
    let name = format!("{}.{}", quote(schema), quote(name));
    Ok((name, macros.collect()))
}

pub async fn read(connection: &Connection, path: &[String]) -> Result<Routine> {
    let (name, macros) = find(connection, path).await?;
    let mut sql = String::from(
        "-- Rowdeo wrote this from the catalog, which does not say the default values.\n",
    );
    for is_table in [false, true] {
        let same = macros.iter().filter(|found| found.is_table == is_table);
        let texts = same.map(|found| {
            let parameters = found.parameters.iter().map(|parameter| {
                let text = format!("{} {}", quote(&parameter.name), parameter.type_name);
                text.trim_end().to_owned()
            });
            let table = if is_table { "TABLE " } else { "" };
            let parameters = parameters.collect::<Vec<_>>().join(", ");
            format!("({parameters}) AS {table}{}", found.definition)
        });
        let texts: Vec<_> = texts.collect();
        if !texts.is_empty() {
            sql += &format!("CREATE MACRO {name}\n    {};\n", texts.join(",\n    "));
        }
    }
    Ok(Routine {
        state: sql.clone(),
        sql,
    })
}

pub async fn call(connection: &Connection, path: &[String]) -> Result<String> {
    let (name, macros) = find(connection, path).await?;
    let mut script = String::new();
    for (index, found) in macros.iter().enumerate() {
        let from = if found.is_table { "* FROM " } else { "" };
        if index == 0 {
            let values: Vec<_> = found.parameters.iter().map(blank).collect();
            script += &format!("SELECT {from}{name}({});\n", values.join(", "));
        } else {
            script += &format!("-- It also takes: ({})\n", described(&found.parameters));
        }
    }
    Ok(script)
}
