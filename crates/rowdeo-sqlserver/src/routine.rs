//! Procedures and functions in T-SQL. Those in .NET have no text here.

use rowdeo_core::{
    Cell, Error, Node, NodeKind, Replacement, Result, Routine,
    routine::{Parameter, beginning, blank, described, header},
};

use crate::{
    DIALECT, Path,
    client::Client,
    introspect::{text, type_name, yes},
    quote, split,
};

fn types(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Procedure => "'P'",
        _ => "'FN', 'IF', 'TF'",
    }
}

pub async fn list(client: &mut Client, database: &str, schema: &str) -> Result<Vec<Node>> {
    let database = quote(database);
    let sql = format!(
        "SELECT o.name, IIF(o.type = 'P', 1, 0), IIF(o.type IN ('IF', 'TF'), 'table', t.name)
        FROM {database}.sys.objects o
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        LEFT JOIN {database}.sys.parameters p
            ON p.object_id = o.object_id AND p.parameter_id = 0
        LEFT JOIN {database}.sys.types t ON t.user_type_id = p.user_type_id
        WHERE s.name = @p1 AND o.type IN ('P', 'FN', 'IF', 'TF') AND o.is_ms_shipped = 0
        ORDER BY o.name"
    );
    let rows = client.run(&sql, &[Some(schema.into())]).await?;
    let nodes = rows.into_iter().map(|mut row| Node {
        kind: match yes(&row[1]) {
            true => NodeKind::Procedure,
            false => NodeKind::Function,
        },
        name: text(&mut row[0]),
        detail: row[2].take(),
    });
    Ok(nodes.collect())
}

struct Found {
    id: String,
    /// `None` when it is encrypted, or when the account may not see it.
    definition: Cell,
    nulls: bool,
    quotes: bool,
    is_scalar: bool,
}

async fn find(client: &mut Client, path: Path<'_>, kind: NodeKind) -> Result<Found> {
    let database = quote(path.database);
    let sql = format!(
        "SELECT o.object_id, m.definition, m.uses_ansi_nulls, m.uses_quoted_identifier,
            IIF(o.type = 'FN', 1, 0)
        FROM {database}.sys.objects o
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        LEFT JOIN {database}.sys.sql_modules m ON m.object_id = o.object_id
        WHERE s.name = @p1 AND o.name = @p2 AND o.type IN ({})",
        types(kind)
    );
    let mut row = client.run(&sql, &path.values()).await?.pop();
    let row = row
        .as_mut()
        .ok_or_else(|| Error::Unsupported("It is not there any more: refresh the tree.".into()))?;
    Ok(Found {
        id: text(&mut row[0]),
        definition: row[1].take(),
        nulls: yes(&row[2]),
        quotes: yes(&row[3]),
        is_scalar: yes(&row[4]),
    })
}

pub async fn read(client: &mut Client, path: Path<'_>, kind: NodeKind) -> Result<Routine> {
    let found = find(client, path, kind).await?;
    let definition = found.definition.ok_or_else(|| {
        Error::Unsupported(
            "The server does not show this text: it is encrypted, or your account has no right to see it (VIEW DEFINITION).".into(),
        )
    })?;
    let on = |on| if on { "ON" } else { "OFF" };
    Ok(Routine {
        sql: beginning(&definition, DIALECT, "ALTER"),
        state: format!(
            "SET ANSI_NULLS {}; SET QUOTED_IDENTIFIER {}\n{definition}",
            on(found.nulls),
            on(found.quotes)
        ),
    })
}

pub fn plan(path: &[String], kind: NodeKind, sql: &str, known: &Routine) -> Result<Replacement> {
    // `GO` is a word of the tools, and the server would take it for a name.
    let [sql] = split::statements(sql)[..] else {
        return Err(Error::Unsupported(
            "The text must hold one statement: this one is cut by GO, or has none.".into(),
        ));
    };
    header(sql, DIALECT, path, kind, "ALTER")?;
    let settings = known.state.lines().next().unwrap_or_default();
    Ok(Replacement {
        statements: [settings, "BEGIN TRANSACTION", sql, "COMMIT"]
            .map(Into::into)
            .into(),
        notes: vec![
            "It is all or nothing. Its permissions stay.",
            "The first line gives back the settings that the server keeps with it.",
        ],
    })
}

pub async fn replace(
    client: &mut Client,
    path: Path<'_>,
    kind: NodeKind,
    statements: &[String],
) -> Result<()> {
    client.execute("SET LOCK_TIMEOUT 10000").await?;
    let Some((commit, before)) = statements.split_last() else {
        return Ok(());
    };
    let was = find(client, path, kind).await?;
    // After an error, the connection closes, and the transaction with it.
    for statement in before {
        client.execute(statement).await?;
    }
    // Without its schema, the name may be the one of another.
    let now = find(client, path, kind).await?;
    if now.id != was.id || now.definition == was.definition {
        client.execute("ROLLBACK").await?;
        return Err(Error::Unsupported(format!(
            "This text changes another one: write the name with its schema, {}. Nothing was done.",
            path.name()
        )));
    }
    client.execute(commit).await
}

pub async fn call(client: &mut Client, path: Path<'_>, kind: NodeKind) -> Result<String> {
    let found = find(client, path, kind).await?;
    let database = quote(path.database);
    let sql = format!(
        "SELECT p.name, COALESCE(b.name, t.name), p.max_length, p.precision, p.scale,
            p.is_output, t.is_table_type
        FROM {database}.sys.parameters p
        JOIN {database}.sys.types t ON t.user_type_id = p.user_type_id
        LEFT JOIN {database}.sys.types b
            ON b.user_type_id = t.system_type_id AND t.is_table_type = 0
        WHERE p.object_id = @p1 AND p.parameter_id > 0 ORDER BY p.parameter_id"
    );
    let rows = client.run(&sql, &[Some(found.id)]).await?;
    let (mut given, mut tables, mut declared, mut read) = (vec![], vec![], vec![], vec![]);
    for mut row in rows {
        let number = |cell: &Cell| cell.as_ref().and_then(|n| n.parse().ok()).unwrap_or(0);
        let sizes = [&row[2], &row[3], &row[4]].map(number);
        let (is_output, is_table) = (yes(&row[5]), yes(&row[6]));
        let parameter = Parameter {
            name: text(&mut row[0]),
            type_name: type_name(&text(&mut row[1]), sizes[0], sizes[1], sizes[2]),
        };
        let name = &parameter.name;
        if is_table && kind == NodeKind::Procedure {
            tables.push(parameter);
        } else if kind != NodeKind::Procedure {
            given.push(blank(&parameter));
        } else if is_output {
            // `@name`: what follows is all that a name may hold without brackets.
            given.push(format!("{name} = {name} OUTPUT"));
            declared.push(format!("{name} {}", parameter.type_name));
            read.push(format!("{name} AS {}", quote(name.trim_start_matches('@'))));
        } else {
            given.push(format!("{name} = {}", blank(&parameter)));
        }
    }
    let mut script = String::new();
    if !given.is_empty() && given.len() > declared.len() {
        script += match kind {
            NodeKind::Procedure => {
                "-- Write the values. Take out the parameters whose default value you want.\n"
            }
            _ => "-- Write the values, or DEFAULT where there is a default value.\n",
        };
    }
    if !tables.is_empty() {
        script += &format!("-- Left out, so empty: {}\n", described(&tables));
    }
    let name = format!("{database}.{}", path.name());
    if kind != NodeKind::Procedure {
        let from = if found.is_scalar { "" } else { "* FROM " };
        return Ok(format!(
            "{script}SELECT {from}{name}({});\n",
            given.join(", ")
        ));
    }
    if !declared.is_empty() {
        script += &format!("DECLARE {};\n", declared.join(", "));
    }
    let given = match &given[..] {
        [] => String::new(),
        given => format!(" {}", given.join(", ")),
    };
    script += &format!("EXEC {name}{given};\n");
    if !read.is_empty() {
        script += &format!("SELECT {};\n", read.join(", "));
    }
    Ok(script)
}
