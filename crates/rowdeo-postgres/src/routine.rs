//! Procedures and functions.

use rowdeo_core::{
    Error, Execution, Node, NodeKind, Replacement, Result, Routine, finish,
    routine::{Parameter, blank, described, header, marks},
};
use tokio_postgres::Client;

use crate::{Connector, DIALECT, error, execution::PostgresExecution, qualified};

/// Its name, then the types that tell it from its overloads.
const NAMED: &str = "p.proname || '(' || pg_catalog.oidvectortypes(p.proargtypes) || ')'";

pub async fn list(client: &Client, schema: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT {NAMED}, p.prokind = 'p', pg_catalog.pg_get_function_result(p.oid)
        FROM pg_catalog.pg_proc p
        JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
        WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') AND NOT EXISTS (
            SELECT FROM pg_catalog.pg_depend d
            WHERE d.classid = 'pg_catalog.pg_proc'::pg_catalog.regclass
                AND d.objid = p.oid AND d.deptype = 'e')
        ORDER BY 1"
    );
    let rows = client.query(&sql, &[&schema]).await.map_err(error)?;
    let nodes = rows.iter().map(|row| Node {
        kind: match row.get(1) {
            true => NodeKind::Procedure,
            false => NodeKind::Function,
        },
        name: row.get(0),
        detail: row.get(2),
    });
    Ok(nodes.collect())
}

struct Found {
    oid: u32,
    /// Without its types.
    name: String,
    sql: String,
}

async fn find(client: &Client, schema: &str, named: &str, kind: NodeKind) -> Result<Found> {
    let sql = format!(
        "SELECT p.oid, p.proname::text, pg_catalog.pg_get_functiondef(p.oid)
        FROM pg_catalog.pg_proc p
        JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
        WHERE n.nspname = $1 AND {NAMED} = $2 AND p.prokind IN ('f', 'p')
            AND (p.prokind = 'p') = $3"
    );
    let is_procedure = kind == NodeKind::Procedure;
    let found = client
        .query(&sql, &[&schema, &named, &is_procedure])
        .await
        .map_err(error)?;
    let row = found
        .first()
        .ok_or_else(|| Error::Unsupported("It is not there any more: refresh the tree.".into()))?;
    Ok(Found {
        oid: row.get(0),
        name: row.get(1),
        sql: row.get(2),
    })
}

pub async fn read(client: &Client, schema: &str, named: &str, kind: NodeKind) -> Result<Routine> {
    let sql = find(client, schema, named, kind).await?.sql;
    Ok(Routine {
        state: sql.clone(),
        sql,
    })
}

pub async fn call(client: &Client, schema: &str, named: &str, kind: NodeKind) -> Result<String> {
    let Found { oid, name, .. } = find(client, schema, named, kind).await?;
    let sql = "SELECT pronargdefaults::int4,
            prorettype IN ('pg_catalog.trigger'::pg_catalog.regtype,
                'pg_catalog.event_trigger'::pg_catalog.regtype),
            prorettype = 'pg_catalog.record'::pg_catalog.regtype AND proallargtypes IS NULL
        FROM pg_catalog.pg_proc WHERE oid = $1";
    let about = client.query_one(sql, &[&oid]).await.map_err(error)?;
    if about.get(1) {
        return Err(Error::Unsupported(
            "Only a trigger can run this function.".into(),
        ));
    }
    let sql = "SELECT COALESCE(a.name, ''), pg_catalog.format_type(a.type, NULL),
            COALESCE(a.mode::text, 'i'), t.typtype = 'p'
        FROM pg_catalog.pg_proc p,
            unnest(COALESCE(p.proallargtypes, p.proargtypes::oid[]), p.proargnames, p.proargmodes)
                WITH ORDINALITY AS a (type, name, mode, place)
            JOIN pg_catalog.pg_type t ON t.oid = a.type
        WHERE p.oid = $1 ORDER BY a.place";
    let rows = client.query(sql, &[&oid]).await.map_err(error)?;
    let all = rows.iter().map(|row| {
        let parameter = Parameter {
            name: row.get(0),
            type_name: row.get(1),
        };
        (parameter, (row.get::<_, String>(2), row.get::<_, bool>(3)))
    });
    // A procedure also takes a place for what it gives back.
    let takes = |mode: &str| match mode {
        "o" => kind == NodeKind::Procedure,
        "t" => false,
        _ => true,
    };
    let (parameters, modes): (Vec<_>, Vec<_>) = all.filter(|(_, (mode, _))| takes(mode)).unzip();
    let defaults = usize::try_from(about.get::<_, i32>(0)).unwrap_or(0);
    // Those with a default value come last, but for what a procedure gives back.
    let last = modes.iter().rev().take_while(|(mode, _)| mode != "o");
    let optional = last.count().min(defaults);
    let (required, optional) = parameters.split_at(parameters.len() - optional);
    let values = required.iter().zip(marks(required)).zip(&modes);
    let values = values.map(|((parameter, mark), (mode, any))| {
        let type_name = &parameter.type_name;
        match &**mode {
            "o" => "NULL".into(),
            // It takes several types: only the user knows which one.
            _ if *any => blank(parameter),
            "v" => format!("VARIADIC CAST(:{mark} AS {type_name})"),
            _ => format!("CAST(:{mark} AS {type_name})"),
        }
    });
    let values = values.collect::<Vec<_>>().join(", ");
    let routine = qualified(schema, &name);
    let note = match optional {
        [] => String::new(),
        left => format!(
            "-- Left out, with their default values: {}\n",
            described(left)
        ),
    };
    Ok(match kind {
        NodeKind::Procedure => format!("{note}CALL {routine}({values});\n"),
        _ if about.get(2) => format!("{note}SELECT {routine}({values});\n"),
        _ => format!("{note}SELECT * FROM {routine}({values});\n"),
    })
}

/// Where the name without its types starts to be something else.
fn bare(named: &str) -> &str {
    named.rfind('(').map_or(named, |end| &named[..end])
}

pub fn plan(schema: &str, named: &str, kind: NodeKind, sql: &str) -> Result<Replacement> {
    let path = [schema, bare(named)].map(str::to_owned);
    header(sql, DIALECT, &path, kind, "CREATE")?;
    Ok(Replacement {
        statements: vec!["BEGIN".into(), sql.into(), "COMMIT".into()],
        notes: vec![
            "It is all or nothing. Its owner and its privileges stay.",
            "PostgreSQL refuses another type of result. Other types of parameters would make another function: Rowdeo refuses them.",
        ],
    })
}

/// The server itself says which routine the text changed.
pub async fn replace(
    connector: &Connector,
    path: &[String; 3],
    kind: NodeKind,
    statements: &[String],
) -> Result<()> {
    let [database, schema, named] = path;
    let connection = connector.connect(Some(database)).await?;
    let oid = find(&connection.client, schema, named, kind).await?.oid;
    let mut execution = PostgresExecution::new(connection, connector.clone());
    finish(&mut execution, "SET lock_timeout = '10s'").await?;
    let Some((commit, before)) = statements.split_last() else {
        return Ok(());
    };
    // After an error, the connection closes, and the transaction with it.
    for statement in before {
        finish(&mut execution, statement).await?;
    }
    let changed = format!(
        "SELECT 1 FROM pg_catalog.pg_proc
        WHERE oid = {oid} AND xmin::text = (txid_current() % 4294967296)::text"
    );
    execution.start(&changed).await?;
    let mut found = false;
    loop {
        let batch = execution.next_batch(2).await?;
        found |= !batch.rows.is_empty();
        if batch.done {
            break;
        }
    }
    if !found {
        return Err(Error::Unsupported(
            "This text makes another routine: PostgreSQL tells them apart by their name and the types of their parameters. Nothing was done. To make another one, run the text from a new query.".into(),
        ));
    }
    finish(&mut execution, commit).await
}
