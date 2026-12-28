//! What the server does now, and how to end a session.

use rowdeo_core::{
    Cell, Error, Planned, Result,
    activity::{
        Activity, End, Figure, HEAVIEST, Heaviest, Heavy, Link, Lock, Replication, Running, Unit,
    },
};
use tokio_postgres::Client;

use crate::{error, quote};

/// Of all the databases. A worker that cleans a table can hold up the others. The kind of a session
/// is hidden from an account without rights.
const SESSIONS: &str =
    "SELECT a.pid::text, a.backend_start::text, a.usename::text, a.datname::text,
        CASE WHEN a.backend_type = 'autovacuum worker' THEN a.backend_type ELSE a.application_name END,
        coalesce(host(a.client_addr), CASE WHEN a.client_port = -1 THEN 'local socket' END),
        CASE WHEN a.state LIKE 'idle in transaction%' THEN 'open' WHEN a.state = 'idle' THEN 'idle'
            WHEN a.state IN ('active', 'fastpath function call') THEN 'running' END,
        extract(epoch FROM clock_timestamp()
            - CASE WHEN a.state = 'active' THEN a.query_start ELSE a.state_change END)::text,
        extract(epoch FROM clock_timestamp() - a.xact_start)::text,
        CASE WHEN a.state = 'active' THEN a.wait_event_type || ': ' || a.wait_event END,
        CASE WHEN a.state IS NOT NULL THEN a.query END
    FROM pg_catalog.pg_stat_activity a
    WHERE (a.backend_type IN ('client backend', 'autovacuum worker')
            OR a.backend_type IS NULL AND a.datid IS NOT NULL)
        AND a.pid <> pg_catalog.pg_backend_pid()
    ORDER BY a.pid";

/// A prepared transaction has no session, and its number is 0. The catalog of another database
/// cannot be read from here.
const LOCKS: &str = "SELECT l.pid::text,
        CASE b.pid WHEN 0 THEN 'a prepared transaction' ELSE b.pid::text END,
        CASE WHEN c.oid IS NOT NULL THEN n.nspname || '.' || c.relname
            WHEN l.relation IS NOT NULL THEN 'a table of ' || d.datname
            WHEN l.locktype IN ('transactionid', 'tuple') THEN 'a row that another transaction changed'
            WHEN l.locktype = 'advisory' THEN 'an advisory lock'
            ELSE l.locktype END,
        l.mode
    FROM pg_catalog.pg_locks l
    LEFT JOIN LATERAL (SELECT DISTINCT unnest(pg_catalog.pg_blocking_pids(l.pid))) b(pid) ON true
    LEFT JOIN pg_catalog.pg_database d ON d.oid = l.database
    LEFT JOIN pg_catalog.pg_class c
        ON c.oid = l.relation AND (l.database = 0 OR d.datname = current_database())
    LEFT JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE NOT l.granted
    ORDER BY l.pid, b.pid";

const FIGURES: &str = "SELECT
        sum(numbackends)::text,
        current_setting('max_connections'),
        extract(epoch FROM clock_timestamp() - pg_catalog.pg_postmaster_start_time())::text,
        sum(xact_commit)::text, sum(xact_rollback)::text, sum(blks_hit)::text, sum(blks_read)::text,
        sum(deadlocks)::text, sum(temp_bytes)::text
    FROM pg_catalog.pg_stat_database";

/// Those that read from this server. On a replica, what it received is the reference.
const REPLICAS: &str = "SELECT coalesce(nullif(application_name, ''), 'replica')
            || coalesce(' at ' || host(client_addr), ''),
        state || CASE WHEN sync_state = 'async' THEN '' ELSE ', ' || sync_state END,
        extract(epoch FROM replay_lag)::text,
        pg_catalog.pg_wal_lsn_diff(CASE WHEN pg_catalog.pg_is_in_recovery()
            THEN pg_catalog.pg_last_wal_receive_lsn() ELSE pg_catalog.pg_current_wal_lsn() END,
            coalesce(replay_lsn, flush_lsn))::text,
        NULL
    FROM pg_catalog.pg_stat_replication ORDER BY 1";

/// One that nobody reads makes the server keep its log for ever.
const SLOTS: &str = "SELECT 'Slot ' || slot_name, coalesce(wal_status, 'unknown'), NULL,
        pg_catalog.pg_wal_lsn_diff(CASE WHEN pg_catalog.pg_is_in_recovery()
            THEN pg_catalog.pg_last_wal_receive_lsn() ELSE pg_catalog.pg_current_wal_lsn() END,
            restart_lsn)::text,
        CASE WHEN wal_status = 'lost' THEN 'The server removed log that it needed: it cannot go on.'
            ELSE 'Nobody reads it, and the server keeps its log until then: the disk can fill up.' END
    FROM pg_catalog.pg_replication_slots
    WHERE NOT active AND (restart_lsn IS NOT NULL OR wal_status = 'lost') ORDER BY 1";

/// Where a replica reads from. All is replayed when it has nothing more: an old last transaction
/// then only says that nobody writes.
const SOURCE: &str = "SELECT 'From ' || coalesce(r.sender_host, 'another server'),
        coalesce(r.status, 'not connected'),
        CASE WHEN pg_catalog.pg_last_wal_receive_lsn() = pg_catalog.pg_last_wal_replay_lsn() THEN '0'
            ELSE extract(epoch FROM clock_timestamp()
                - pg_catalog.pg_last_xact_replay_timestamp())::text END,
        pg_catalog.pg_wal_lsn_diff(pg_catalog.pg_last_wal_receive_lsn(),
            pg_catalog.pg_last_wal_replay_lsn())::text,
        CASE WHEN r.pid IS NULL THEN 'It receives nothing now.' END
    FROM (SELECT) one LEFT JOIN pg_catalog.pg_stat_wal_receiver r ON true";

pub async fn rows(client: &Client, sql: &str) -> Result<Vec<Vec<Cell>>> {
    let rows = client.query(sql, &[]).await.map_err(error)?;
    let cells = rows.iter().map(|row| (0..row.len()).map(|at| row.get(at)));
    Ok(cells.map(Iterator::collect).collect())
}

fn link(row: Vec<Cell>) -> Option<Link> {
    let [name, state, seconds, bytes, problem] = row.try_into().ok()?;
    let number = |cell: Cell| cell?.parse().ok().map(|number: f64| number.max(0.0));
    Some(Link {
        name: name.unwrap_or_default(),
        state,
        seconds: number(seconds),
        bytes: number(bytes),
        problem,
    })
}

async fn replication(client: &Client) -> Result<Replication> {
    let replica: bool = client
        .query_one("SELECT pg_catalog.pg_is_in_recovery()", &[])
        .await
        .map_err(error)?
        .get(0);
    let mut links = vec![];
    if replica {
        links.extend(rows(client, SOURCE).await?.into_iter().filter_map(link));
    }
    let readers = rows(client, REPLICAS).await?;
    let role = match (replica, readers.len()) {
        (true, _) => "This server is a replica: it only reads.",
        (false, 0) => "No server reads the log of this one now.",
        (false, _) => "Other servers read the log of this one.",
    };
    links.extend(readers.into_iter().filter_map(link));
    links.extend(rows(client, SLOTS).await?.into_iter().filter_map(link));
    Ok(Replication {
        role: role.into(),
        links,
    })
}

async fn figures(client: &Client) -> Result<Vec<Figure>> {
    let row = rows(client, FIGURES).await?.pop().unwrap_or_default();
    let cell = |at: usize| row.get(at).and_then(Option::as_deref);
    let number = |at: usize| cell(at).and_then(|text| text.parse().ok()).unwrap_or(0.0);
    let connections = Figure::read("Connections", Unit::Count, cell(0));
    Ok([
        connections.map(|figure| figure.of(cell(1))),
        Figure::read("Transactions committed", Unit::Total, cell(3)),
        Figure::read("Transactions rolled back", Unit::Total, cell(4)),
        Figure::share("Blocks found in memory", number(5), number(6)),
        Figure::read("Deadlocks", Unit::Total, cell(7)),
        Figure::read("Temporary files", Unit::TotalBytes, cell(8)),
        Figure::read("Up for", Unit::Seconds, cell(2)),
    ]
    .into_iter()
    .flatten()
    .collect())
}

async fn sees_others(client: &Client) -> Result<bool> {
    let sees = "SELECT pg_catalog.pg_has_role('pg_read_all_stats', 'USAGE')";
    let sees = client.query_one(sees, &[]).await.map_err(error)?;
    Ok(sees.get(0))
}

/// Where the extension is, if it is in this database, and what its version has: the times had
/// another name before 1.8, and the date is there since 1.9.
const EXTENSION: &str = "SELECT n.nspname::text,
        EXISTS (SELECT FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
            WHERE c.relnamespace = n.oid AND c.relname = 'pg_stat_statements'
                AND a.attname = 'total_exec_time'),
        EXISTS (SELECT FROM pg_catalog.pg_class c
            WHERE c.relnamespace = n.oid AND c.relname = 'pg_stat_statements_info')
    FROM pg_catalog.pg_extension e JOIN pg_catalog.pg_namespace n ON n.oid = e.extnamespace
    WHERE e.extname = 'pg_stat_statements'";

/// It counts all the databases, from any that has the extension.
pub async fn heaviest(client: &Client) -> Result<Heaviest> {
    let mut found = Heaviest::default();
    let extension = client.query_opt(EXTENSION, &[]).await.map_err(error)?;
    let Some(extension) = extension else {
        found.notes.push("PostgreSQL counts them with its extension pg_stat_statements, which is not in this database. An administrator adds it to shared_preload_libraries, restarts the server, then runs CREATE EXTENSION pg_stat_statements here.".into());
        return Ok(found);
    };
    let schema = quote(extension.get(0));
    let [times, dated] = [1, 2].map(|at| extension.get::<_, bool>(at));
    let prefix = if times { "exec_" } else { "" };
    let sql = format!(
        "SELECT s.query, u.rolname::text, d.datname::text, s.calls::text,
            (s.total_{prefix}time / 1000)::text, (s.max_{prefix}time / 1000)::text, NULL, s.rows::text
        FROM {schema}.pg_stat_statements s
        LEFT JOIN pg_catalog.pg_roles u ON u.oid = s.userid
        LEFT JOIN pg_catalog.pg_database d ON d.oid = s.dbid
        ORDER BY s.total_{prefix}time DESC LIMIT {HEAVIEST}"
    );
    let read = rows(client, &sql).await;
    let read = found.part("pg_stat_statements", read)?;
    found.statements = read.into_iter().map(Heavy::read).collect();
    let since = format!(
        "SELECT to_char(stats_reset AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
        FROM {schema}.pg_stat_statements_info"
    );
    let since = match dated && !found.statements.is_empty() {
        true => rows(client, &since)
            .await?
            .pop()
            .and_then(|mut row| row.pop()?),
        false => None,
    };
    found.covers = match since {
        Some(since) => format!("Since {since} UTC, when these counters last started again."),
        None => "Since these counters last started again: the server does not say when.".into(),
    };
    if !sees_others(client).await? {
        found.notes.push("The account only sees the text of its own statements. It takes the role pg_read_all_stats, or pg_monitor, to see the others.".into());
    }
    Ok(found)
}

pub async fn read(client: &Client) -> Result<Activity> {
    let mut found = Activity::default();
    let sessions = rows(client, SESSIONS).await?.into_iter();
    found.sessions = sessions
        .map(|row| Running::read(row, &[End::Statement, End::Session]))
        .collect();
    if !sees_others(client).await? {
        found.notes.push("The account only sees what its own sessions do. It takes the role pg_read_all_stats, or pg_monitor, to see the others.".into());
    }
    let locks = rows(client, LOCKS).await.map(Lock::gather).map(Some);
    found.locks = found.part("Locks", locks)?;
    found.figures = found.part("Figures", figures(client).await)?;
    let replication = replication(client).await.map(Some);
    found.replication = found.part("Replication", replication)?;
    Ok(found)
}

pub fn plan(id: &str, end: End) -> Result<Planned> {
    let id: i32 = id
        .parse()
        .map_err(|_| Error::Unsupported("this is not a session".into()))?;
    let (function, notes): (_, &[_]) = match end {
        End::Statement => (
            "pg_cancel_backend",
            &["What this statement changed is undone. If it is in a transaction, all of it fails."],
        ),
        End::Session => ("pg_terminate_backend", &[]),
    };
    Ok(Planned::new(format!("SELECT {function}({id})"), notes))
}

pub async fn end(client: &Client, id: &str, end: End) -> Result<()> {
    let sql = plan(id, end)?.sql;
    match client.query_one(&sql, &[]).await.map_err(error)?.get(0) {
        true => Ok(()),
        false => Err(Error::Unsupported("It was already gone.".into())),
    }
}
