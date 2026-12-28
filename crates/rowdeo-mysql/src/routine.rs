//! Procedures and functions. MariaDB replaces them, MySQL only drops them and makes them again.

use std::hash::{DefaultHasher, Hash, Hasher};

use rowdeo_core::{
    Cell, Error, Node, NodeKind, Replacement, Result, Routine,
    routine::{Parameter, beginning, header, marks},
};

use crate::{DIALECT, client::Client, quote};

fn word(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Procedure => "PROCEDURE",
        _ => "FUNCTION",
    }
}

fn name((database, name): (&str, &str)) -> String {
    format!("{}.{}", quote(database), quote(name))
}

pub async fn list(client: &mut Client, database: &str) -> Result<Vec<Node>> {
    let sql = "SELECT ROUTINE_NAME, ROUTINE_TYPE, DTD_IDENTIFIER
        FROM information_schema.ROUTINES
        WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE IN ('PROCEDURE', 'FUNCTION')
        ORDER BY ROUTINE_NAME";
    let (rows, _) = client.run(sql, &[Some(database.into())]).await?;
    let nodes = rows.into_iter().map(|mut row| Node {
        kind: match row[1].as_deref() {
            Some("PROCEDURE") => NodeKind::Procedure,
            _ => NodeKind::Function,
        },
        name: row[0].take().unwrap_or_default(),
        detail: row[2].take().filter(|type_name| !type_name.is_empty()),
    });
    Ok(nodes.collect())
}

pub async fn read(
    client: &mut Client,
    product: &str,
    path: (&str, &str),
    kind: NodeKind,
) -> Result<Routine> {
    let sql = format!("SHOW CREATE {} {}", word(kind), name(path));
    let (mut rows, _) = client.run(&sql, &[]).await?;
    let row = rows.pop().unwrap_or_default();
    let [_, Some(mode), sql, _, Some(collation), ..] = &row[..] else {
        return Err(Error::Unsupported("It is not there any more.".into()));
    };
    let Some(sql) = sql else {
        return Err(Error::Unsupported(
            "The server does not show this text to your account. It takes the right SHOW_ROUTINE, or to be the DEFINER.".into(),
        ));
    };
    Ok(Routine {
        state: format!("{}\n{sql}", settings(mode, collation)),
        sql: match product {
            "mariadb" => beginning(sql, DIALECT, "CREATE OR REPLACE"),
            _ => sql.clone(),
        },
    })
}

/// The server keeps those of the session with a routine, and runs it with them.
fn settings(mode: &str, collation: &str) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    format!(
        "SET SESSION sql_mode = {}, collation_connection = {}",
        text(mode),
        text(collation)
    )
}

pub fn plan(
    product: &str,
    path: &[String],
    kind: NodeKind,
    sql: &str,
    known: &Routine,
) -> Result<Replacement> {
    let at = header(sql, DIALECT, path, kind, "CREATE")?;
    let settings = known.state.lines().next().unwrap_or_default().to_owned();
    if product == "mariadb" {
        return Ok(Replacement {
            statements: vec![settings, sql.into()],
            notes: vec![
                "The old one stays if MariaDB refuses the new one. The rights given on it stay too.",
            ],
        });
    }
    // The same for the same text: what runs is what was reviewed.
    let mut hash = DefaultHasher::new();
    sql.hash(&mut hash);
    let trial = quote(&format!("rowdeo_trial_{:016x}", hash.finish()));
    let (before, after) = (&sql[..at.at], &sql[at.end()..]);
    let word = word(kind);
    let database = path.first().map_or("", String::as_str);
    let drop = |name: &str| format!("DROP {word} {}.{name}", quote(database));
    Ok(Replacement {
        statements: vec![
            settings,
            format!("{before}{trial}{after}"),
            drop(&trial),
            drop(&quote(path.last().map_or("", String::as_str))),
            sql.into(),
        ],
        notes: vec![
            "This is not all or nothing. MySQL cannot replace it: the new text is tried under another name, then the old one is dropped and the new one made. A call in between fails.",
            "If the last step fails, Rowdeo puts the old one back.",
            "The rights that were given on this one alone are lost with it: give them again after.",
        ],
    })
}

pub async fn replace(
    client: &mut Client,
    product: &str,
    path: &[String],
    kind: NodeKind,
    known: &Routine,
    statements: &[String],
) -> Result<()> {
    client
        .run("SET SESSION lock_wait_timeout = 10", &[])
        .await?;
    let Some((last, before)) = statements.split_last() else {
        return Ok(());
    };
    for statement in before {
        client.run(statement, &[]).await?;
    }
    let Err(error) = client.run(last, &[]).await else {
        return Ok(());
    };
    if product == "mariadb" {
        return Err(error);
    }
    let back = client.run(&known.sql, &[]).await;
    let name = path.last().map_or("", String::as_str);
    let word = word(kind).to_lowercase();
    Err(match back {
        Ok(_) => error.and(&format!(
            "The old {word} {name} was dropped, and Rowdeo put it back. The rights given on it alone are lost."
        )),
        Err(other) => error.and(&format!(
            "The old {word} {name} was dropped, and Rowdeo could not put it back: {other}. Its text is still in the review: run it to have it again."
        )),
    })
}

pub async fn call(client: &mut Client, path: (&str, &str), kind: NodeKind) -> Result<String> {
    let sql = "SELECT PARAMETER_NAME, PARAMETER_MODE FROM information_schema.PARAMETERS
        WHERE SPECIFIC_SCHEMA = ? AND SPECIFIC_NAME = ? AND ROUTINE_TYPE = ?
            AND ORDINAL_POSITION > 0
        ORDER BY ORDINAL_POSITION";
    let values: [Cell; 3] = [path.0, path.1, word(kind)].map(|text| Some(text.into()));
    let (rows, _) = client.run(sql, &values).await?;
    let (parameters, modes): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .map(|mut row| {
            let parameter = Parameter {
                name: row[0].take().unwrap_or_default(),
                ..Parameter::default()
            };
            (parameter, row[1].take().unwrap_or_default())
        })
        .unzip();
    let all: Vec<_> = marks(&parameters).into_iter().zip(modes).collect();
    let values: Vec<_> = all
        .iter()
        .map(|(mark, mode)| match &**mode {
            "OUT" | "INOUT" => format!("@{}", quote(mark)),
            _ => format!(":{mark}"),
        })
        .collect();
    let (name, values) = (name(path), values.join(", "));
    if kind != NodeKind::Procedure {
        return Ok(format!("SELECT {name}({values});\n"));
    }
    let mut script = String::new();
    for (mark, _) in all.iter().filter(|(_, mode)| mode == "INOUT") {
        script += &format!("SET @{} = :{mark};\n", quote(mark));
    }
    script += &format!("CALL {name}({values});\n");
    let given = all.iter().filter(|(_, mode)| mode != "IN");
    let given: Vec<_> = given
        .map(|(mark, _)| format!("@{0} AS {0}", quote(mark)))
        .collect();
    if !given.is_empty() {
        script += &format!("SELECT {};\n", given.join(", "));
    }
    Ok(script)
}
