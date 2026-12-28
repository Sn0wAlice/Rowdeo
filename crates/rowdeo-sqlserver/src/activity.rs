//! What the server does now, and how to end a session.

use std::collections::HashMap;

use rowdeo_core::{
    Cell, Error, Planned, Result,
    activity::{
        Activity, End, Figure, HEAVIEST, Heaviest, Heavy, Link, Lock, Replication, Running, Unit,
    },
};

use crate::{client::Client, introspect::text, quote};

/// A request is a statement that runs. The text of a batch is cut to that statement, in bytes of
/// two for each character.
const SESSIONS: &str = "SELECT CONVERT(varchar(20), s.session_id), CONVERT(varchar(30), s.login_time, 126),
        s.login_name, DB_NAME(COALESCE(r.database_id, s.database_id)), s.program_name,
        COALESCE(c.client_net_address, s.host_name),
        CASE WHEN r.session_id IS NOT NULL THEN 'running' WHEN s.open_transaction_count > 0 THEN 'open'
            ELSE 'idle' END,
        CONVERT(varchar(30), DATEDIFF_BIG(millisecond,
            COALESCE(r.start_time, s.last_request_end_time, s.login_time), SYSDATETIME()) / 1000.0),
        (SELECT CONVERT(varchar(30), DATEDIFF_BIG(millisecond, MIN(a.transaction_begin_time),
                SYSDATETIME()) / 1000.0)
            FROM sys.dm_tran_session_transactions t
            JOIN sys.dm_tran_active_transactions a ON a.transaction_id = t.transaction_id
            WHERE t.session_id = s.session_id AND t.is_user_transaction = 1),
        r.wait_type,
        CASE WHEN r.session_id IS NULL OR r.statement_start_offset IS NULL THEN x.text
            ELSE SUBSTRING(x.text, r.statement_start_offset / 2 + 1,
                (CASE r.statement_end_offset WHEN -1 THEN DATALENGTH(x.text)
                    ELSE r.statement_end_offset END - r.statement_start_offset) / 2 + 1) END
    FROM sys.dm_exec_sessions s
    LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id
    LEFT JOIN sys.dm_exec_connections c
        ON c.session_id = s.session_id AND c.parent_connection_id IS NULL
    OUTER APPLY sys.dm_exec_sql_text(COALESCE(r.sql_handle, c.most_recent_sql_handle)) x
    WHERE s.is_user_process = 1 AND s.session_id <> @@SPID
    ORDER BY s.session_id";

/// What a transaction changes in a table also locks its name. The page would wait for it, when it
/// is there to show who waits. The settings go back once the statement is over.
const HURRY: &str = "SET LOCK_TIMEOUT 1000; SET DEADLOCK_PRIORITY LOW;";

const NAME: &str = "CONCAT(DB_NAME(l.resource_database_id), '.',
                OBJECT_SCHEMA_NAME(CONVERT(int, l.resource_associated_entity_id), l.resource_database_id), '.',
                OBJECT_NAME(CONVERT(int, l.resource_associated_entity_id), l.resource_database_id))";

const NO_NAME: &str =
    "CONCAT('a table whose name is locked too, in ', DB_NAME(l.resource_database_id))";

/// A negative number is no session.
fn locks(name: &str) -> String {
    format!(
        "{HURRY} SELECT CONVERT(varchar(20), r.session_id),
        CASE WHEN r.blocking_session_id > 0 THEN CONVERT(varchar(20), r.blocking_session_id)
            WHEN r.blocking_session_id = -2 THEN 'a distributed transaction without a session'
            WHEN r.blocking_session_id = -3 THEN 'a transaction that the server is recovering'
            WHEN r.blocking_session_id < 0 THEN 'a session that the server cannot name' END,
        CASE l.resource_type WHEN 'OBJECT' THEN {name}
            ELSE CONCAT(LOWER(l.resource_type), ' in ', DB_NAME(l.resource_database_id)) END,
        l.request_mode
    FROM sys.dm_exec_requests r
    JOIN sys.dm_tran_locks l ON l.request_session_id = r.session_id
        AND l.request_status IN ('WAIT', 'CONVERT', 'LOW_PRIORITY_WAIT', 'LOW_PRIORITY_CONVERT')
    WHERE r.blocking_session_id <> 0
    ORDER BY r.session_id"
    )
}

const COUNTERS: &str = "SELECT RTRIM(counter_name), CONVERT(varchar(30), SUM(cntr_value))
    FROM sys.dm_os_performance_counters
    WHERE RTRIM(counter_name) IN ('Batch Requests/sec', 'User Connections', 'Total Server Memory (KB)',
            'Target Server Memory (KB)', 'Page life expectancy')
            AND object_name NOT LIKE '%Buffer Node%'
        OR RTRIM(counter_name) IN ('Buffer cache hit ratio', 'Buffer cache hit ratio base')
        OR RTRIM(counter_name) IN ('Transactions/sec', 'Number of Deadlocks/sec')
            AND RTRIM(instance_name) = '_Total'
    GROUP BY RTRIM(counter_name)
    UNION ALL
    SELECT 'up', CONVERT(varchar(30), DATEDIFF_BIG(second, sqlserver_start_time, SYSDATETIME()))
    FROM sys.dm_os_sys_info";

/// The primary sees all the replicas of its groups, a secondary only itself.
const REPLICAS: &str = "SELECT CONCAT(g.name, ' › ', DB_NAME(d.database_id), ' on ', r.replica_server_name),
        CONCAT(LOWER(COALESCE(s.role_desc, 'unknown')), ', ',
            LOWER(REPLACE(COALESCE(d.synchronization_state_desc, 'not known'), '_', ' '))),
        CONVERT(varchar(20), d.secondary_lag_seconds),
        CONVERT(varchar(30), (d.log_send_queue_size + d.redo_queue_size) * 1024),
        CASE WHEN s.connected_state_desc = 'DISCONNECTED' THEN 'It is not connected.'
            WHEN d.is_suspended = 1
                THEN CONCAT('Its copy is suspended: ', LOWER(REPLACE(d.suspend_reason_desc, '_', ' ')))
            WHEN d.synchronization_health_desc = 'NOT_HEALTHY' THEN 'SQL Server says it is not healthy.' END
    FROM sys.availability_groups g
    JOIN sys.availability_replicas r ON r.group_id = g.group_id
    LEFT JOIN sys.dm_hadr_availability_replica_states s ON s.replica_id = r.replica_id
    LEFT JOIN sys.dm_hadr_database_replica_states d ON d.replica_id = r.replica_id
    ORDER BY 1";

async fn figures(client: &mut Client) -> Result<Vec<Figure>> {
    let rows = client.run(COUNTERS, &[]).await?.into_iter();
    let counters: HashMap<String, String> = rows
        .map(|mut row| (text(&mut row[0]), text(&mut row[1])))
        .collect();
    let value = |name: &str| counters.get(name).map(String::as_str);
    let read = |name, unit, key| Figure::read(name, unit, value(key));
    let number = |name| value(name).and_then(|text| text.parse::<f64>().ok());
    let hits = number("Buffer cache hit ratio").zip(number("Buffer cache hit ratio base"));
    let memory = number("Total Server Memory (KB)").map(|used| Figure {
        name: "Memory",
        value: used * 1024.0,
        limit: number("Target Server Memory (KB)").map(|limit| limit * 1024.0),
        unit: Unit::Bytes,
    });
    Ok([
        read("Connections", Unit::Count, "User Connections"),
        read("Batches", Unit::Total, "Batch Requests/sec"),
        read("Transactions", Unit::Total, "Transactions/sec"),
        hits.and_then(|(hits, all)| Figure::share("Pages found in memory", hits, all - hits)),
        read(
            "Life of a page in memory",
            Unit::Seconds,
            "Page life expectancy",
        ),
        read("Deadlocks", Unit::Total, "Number of Deadlocks/sec"),
        memory,
        read("Up for", Unit::Seconds, "up"),
    ]
    .into_iter()
    .flatten()
    .collect())
}

fn link(row: Vec<Cell>) -> Option<Link> {
    let [name, state, seconds, bytes, problem] = row.try_into().ok()?;
    let number = |cell: Cell| cell?.parse().ok();
    Some(Link {
        name: name.unwrap_or_default(),
        state,
        seconds: number(seconds),
        bytes: number(bytes),
        problem,
    })
}

async fn replication(client: &mut Client) -> Result<Replication> {
    let links = client.run(&format!("{HURRY} {REPLICAS}"), &[]).await?;
    let role = match links.is_empty() {
        true => "This server is in no availability group.",
        false => "This server is in an availability group. A secondary only knows about itself.",
    };
    Ok(Replication {
        role: role.into(),
        links: links.into_iter().filter_map(link).collect(),
    })
}

/// Those whose Query Store keeps something, and that the account can open.
const STORES: &str = "SELECT name FROM sys.databases
    WHERE is_query_store_on = 1 AND state = 0 AND HAS_DBACCESS(name) = 1 ORDER BY name";

/// The same statement with other values has the same hash. Times are in microseconds.
fn stored(database: &str) -> String {
    let of = quote(database);
    format!(
        "{HURRY} SELECT TOP ({HEAVIEST}) CONVERT(nvarchar(max), MIN(CONVERT(nvarchar(4000), t.query_sql_text))),
            NULL, NULL, CONVERT(varchar(30), SUM(s.count_executions)),
            CONVERT(varchar(40), CONVERT(decimal(30, 6), SUM(s.avg_duration * s.count_executions) / 1e6)),
            CONVERT(varchar(40), CONVERT(decimal(30, 6), MAX(s.max_duration) / 1e6)),
            NULL, CONVERT(varchar(40), CONVERT(decimal(30, 0), SUM(s.avg_rowcount * s.count_executions)))
        FROM {of}.sys.query_store_runtime_stats s
        JOIN {of}.sys.query_store_runtime_stats_interval i
            ON i.runtime_stats_interval_id = s.runtime_stats_interval_id
        JOIN {of}.sys.query_store_plan p ON p.plan_id = s.plan_id
        JOIN {of}.sys.query_store_query q ON q.query_id = p.query_id
        JOIN {of}.sys.query_store_query_text t ON t.query_text_id = q.query_text_id
        WHERE i.end_time > DATEADD(day, -1, SYSDATETIMEOFFSET())
        GROUP BY q.query_hash
        ORDER BY SUM(s.avg_duration * s.count_executions) DESC"
    )
}

pub async fn heaviest(client: &mut Client) -> Result<Heaviest> {
    let mut found = Heaviest::default();
    let stores = client.run(STORES, &[]).await?;
    if stores.is_empty() {
        found.notes.push("SQL Server counts them in its Query Store, which is on in no database that this account can open. An administrator turns it on with ALTER DATABASE … SET QUERY_STORE = ON.".into());
        return Ok(found);
    }
    for mut row in stores {
        let database = text(&mut row[0]);
        let read = client.run(&stored(&database), &[]).await;
        let read = found.part(&database, read)?.into_iter();
        found.statements.extend(read.map(|row| Heavy {
            database: Some(database.clone()),
            ..Heavy::read(row)
        }));
    }
    found.keep_heaviest();
    found.covers = "About the last 24 hours, in the databases whose Query Store is on.".into();
    found.notes.push("Each text is one of those counted together, with its own values, cut after 4,000 characters.".into());
    Ok(found)
}

pub async fn read(client: &mut Client) -> Result<Activity> {
    let mut found = Activity::default();
    let sees = "SELECT CONVERT(varchar(1), HAS_PERMS_BY_NAME(NULL, NULL, 'VIEW SERVER STATE'))";
    let sees = client.run(sees, &[]).await?;
    if sees.first().and_then(|row| row.first()?.as_deref()) != Some("1") {
        found.notes.push("The account only sees its own session. It takes VIEW SERVER PERFORMANCE STATE, or VIEW SERVER STATE before SQL Server 2022, to see the others.".into());
    }
    let sessions = client.run(&format!("{HURRY} {SESSIONS}"), &[]).await;
    let sessions = found.part("Sessions", sessions)?.into_iter();
    // The server can only end the whole session.
    found.sessions = sessions
        .map(|row| Running::read(row, &[End::Session]))
        .collect();
    let locks = match client.run(&locks(NAME), &[]).await {
        Err(Error::Server { .. }) => client.run(&locks(NO_NAME), &[]).await,
        locks => locks,
    };
    let locks = locks.map(Lock::gather).map(Some);
    found.locks = found.part("Locks", locks)?;
    let figures = figures(client).await;
    found.figures = found.part("Figures", figures)?;
    let replication = replication(client).await.map(Some);
    found.replication = found.part("Replication", replication)?;
    Ok(found)
}

pub fn plan(id: &str) -> Result<Planned> {
    let id: u16 = id
        .parse()
        .map_err(|_| Error::Unsupported("this is not a session".into()))?;
    Ok(Planned::new(
        format!("KILL {id}"),
        &["The server undoes the open transaction first, which can take as long as it ran."],
    ))
}
