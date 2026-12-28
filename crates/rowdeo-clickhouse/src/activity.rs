//! What the server does now, and how to stop a query. Its sessions are not listed, only what runs.

use std::collections::HashMap;

use nativeclick::Client;
use rowdeo_core::{
    Planned, Result,
    activity::{
        Activity, End, Figure, HEAVIEST, Heaviest, Heavy, Link, Replication, Running, Unit,
    },
};

use crate::{
    edit::literal,
    introspect::{rows, text_pairs},
};

const QUERIES: &str = "SELECT query_id, '' AS began, user, current_database, client_name,
        replaceOne(IPv6NumToString(address), '::ffff:', ''), 'running', toString(elapsed), '' AS open,
        if(is_cancelled, 'being stopped', ''), query
    FROM system.processes WHERE query_id != queryID() ORDER BY elapsed DESC";

const FIGURES: &str = "SELECT metric AS name, toString(value) FROM system.metrics
        WHERE metric IN ('Query', 'Merge', 'MemoryTracking', 'TCPConnection', 'HTTPConnection')
    UNION ALL SELECT concat('total ', event), toString(value) FROM system.events
        WHERE event IN ('Query', 'FailedQuery', 'InsertedRows', 'SelectedRows')
    UNION ALL SELECT name, value FROM system.server_settings
        WHERE name IN ('max_server_memory_usage', 'max_concurrent_queries')
    UNION ALL SELECT 'up', toString(uptime())";

/// The columns about the other replicas would ask Keeper about every table.
const REPLICAS: &str = "SELECT concat(database, '.', table),
        concat(replica_name, ', ', toString(queue_size), if(queue_size = 1, ' task', ' tasks'), ' in its queue'),
        toString(absolute_delay),
        multiIf(is_session_expired, 'It lost its session with Keeper.',
            is_readonly, 'It only reads: Keeper cannot be reached, or does not know this table.',
            last_queue_update_exception)
    FROM system.replicas ORDER BY is_readonly DESC, absolute_delay DESC, queue_size DESC, 1 LIMIT 200";

async fn figures(client: &Client) -> Result<Vec<Figure>> {
    let found: HashMap<_, _> = text_pairs(client, FIGURES).await?.into_iter().collect();
    let value = |name: &str| found.get(name).map(String::as_str);
    let read = |name, unit, key| Figure::read(name, unit, value(key));
    let number = |name| value(name).and_then(|text| text.parse::<f64>().ok());
    let connections = [number("TCPConnection"), number("HTTPConnection")];
    let queries = read("Queries now", Unit::Count, "Query");
    let memory = read("Memory", Unit::Bytes, "MemoryTracking");
    Ok([
        queries.map(|figure| figure.of(value("max_concurrent_queries"))),
        Some(Figure {
            name: "Connections",
            value: connections.into_iter().flatten().sum(),
            limit: None,
            unit: Unit::Count,
        }),
        memory.map(|figure| figure.of(value("max_server_memory_usage"))),
        read("Merges now", Unit::Count, "Merge"),
        read("Queries", Unit::Total, "total Query"),
        read("Failed queries", Unit::Total, "total FailedQuery"),
        read("Rows inserted", Unit::Total, "total InsertedRows"),
        read("Rows read", Unit::Total, "total SelectedRows"),
        read("Up for", Unit::Seconds, "up"),
    ]
    .into_iter()
    .flatten()
    .collect())
}

async fn replication(client: &Client) -> Result<Replication> {
    let links = rows(client, REPLICAS).await?.into_iter().filter_map(|row| {
        let [name, state, seconds, problem] = row.try_into().ok()?;
        Some(Link {
            name,
            state: Some(state),
            seconds: seconds.parse().ok(),
            bytes: None,
            problem: Some(problem).filter(|problem| !problem.is_empty()),
        })
    });
    let links: Vec<_> = links.collect();
    let role = match links.is_empty() {
        true => "No table of this server is replicated, or the account cannot see it.",
        false => "The replicated tables of this server, those that are late first.",
    };
    Ok(Replication {
        role: role.into(),
        links,
    })
}

/// A distributed query is only counted where it was asked. The date comes first in the order of the
/// table.
const LOG: &str = "SELECT any(normalizeQuery(query)), any(user), any(current_database),
        toString(count()), toString(sum(query_duration_ms) / 1000),
        toString(max(query_duration_ms) / 1000), toString(sum(read_rows)), toString(sum(result_rows))
    FROM system.query_log
    WHERE event_date >= toDate(now() - INTERVAL 1 DAY) AND event_time >= now() - INTERVAL 1 DAY
        AND type != 'QueryStart' AND is_initial_query
    GROUP BY normalized_query_hash ORDER BY sum(query_duration_ms) DESC LIMIT";

pub async fn heaviest(client: &Client) -> Result<Heaviest> {
    let mut found = Heaviest::default();
    let read = rows(client, &format!("{LOG} {HEAVIEST}")).await;
    let read = found.part("system.query_log", read)?.into_iter();
    found.statements = read
        .map(|row| Heavy::read(row.into_iter().map(Some).collect()))
        .collect();
    found.covers = "The last 24 hours, on the server that answers.".into();
    found.notes.push("ClickHouse writes them in system.query_log, a few seconds late, unless its log_queries setting is off.".into());
    Ok(found)
}

pub async fn read(client: &Client) -> Result<Activity> {
    let mut found = Activity::default();
    let queries = found.part("Queries", rows(client, QUERIES).await)?;
    let queries = queries.into_iter().map(|row| {
        let row = row.into_iter().map(Some).collect();
        Running::read(row, &[End::Statement])
    });
    found.sessions = queries.collect();
    found.figures = found.part("Figures", figures(client).await)?;
    let replication = replication(client).await.map(Some);
    found.replication = found.part("Replication", replication)?;
    found.notes.push(
        "ClickHouse lists the queries of the server that answers, not its idle sessions.".into(),
    );
    Ok(found)
}

pub fn plan(id: &str) -> Planned {
    let id = literal(&Some(id.into()));
    Planned::new(
        format!("KILL QUERY WHERE query_id = {id}"),
        &[
            "The query stops at its next check, which can take a moment. What an INSERT already wrote stays.",
        ],
    )
}
