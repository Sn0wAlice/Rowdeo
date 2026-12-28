//! What the server does now, and how to end a session. MySQL and MariaDB do not call things the
//! same.

use std::collections::HashMap;

use rowdeo_core::{
    Cell, Error, Planned, Result,
    activity::{
        Activity, End, Figure, HEAVIEST, Heaviest, Heavy, Link, Lock, Replication, Running, Unit,
    },
};

use crate::client::{Client, Reply};

/// The threads of the server itself are left out, and replicas are shown apart. InnoDB writes its
/// dates in the time zone of the system.
const SESSIONS: &str = "SELECT p.ID, '', p.USER, p.DB, NULL, p.HOST,
        CASE WHEN p.COMMAND <> 'Sleep' THEN 'running'
            WHEN {open} THEN 'open' ELSE 'idle' END,
        p.TIME, {since},
        CASE WHEN {locked} THEN 'a row lock' WHEN p.STATE LIKE 'Waiting%' THEN p.STATE END,
        p.INFO
    FROM {list} p {trx}
    WHERE p.ID <> CONNECTION_ID() AND p.COMMAND <> 'Daemon' AND p.COMMAND NOT LIKE 'Binlog Dump%'
        AND p.USER NOT IN ('system user', 'event_scheduler')
    ORDER BY p.ID";

/// Its list does not hold up the server, unlike the other. Empty while it is off, and missing from
/// old versions and from MariaDB.
const LISTS: [&str; 2] = [
    "performance_schema.processlist",
    "information_schema.PROCESSLIST",
];

/// A row, then a table. For a table, all who hold something that is in the way: two light locks go
/// together, and one that waits for the whole table stops those that come after.
const LOCKS: &str = "SELECT r.trx_mysql_thread_id, b.trx_mysql_thread_id,
        CONCAT(l.OBJECT_SCHEMA, '.', l.OBJECT_NAME), l.LOCK_MODE
    FROM performance_schema.data_lock_waits w
    JOIN information_schema.INNODB_TRX r ON r.trx_id = w.REQUESTING_ENGINE_TRANSACTION_ID
    JOIN information_schema.INNODB_TRX b ON b.trx_id = w.BLOCKING_ENGINE_TRANSACTION_ID
    LEFT JOIN performance_schema.data_locks l
        ON l.ENGINE = w.ENGINE AND l.ENGINE_LOCK_ID = w.REQUESTING_ENGINE_LOCK_ID
    UNION
    SELECT tw.PROCESSLIST_ID, th.PROCESSLIST_ID, CONCAT(w.OBJECT_SCHEMA, '.', w.OBJECT_NAME), w.LOCK_TYPE
    FROM performance_schema.metadata_locks w
    JOIN performance_schema.metadata_locks h ON h.OBJECT_TYPE = w.OBJECT_TYPE
        AND h.OBJECT_SCHEMA = w.OBJECT_SCHEMA AND h.OBJECT_NAME = w.OBJECT_NAME
        AND h.OWNER_THREAD_ID <> w.OWNER_THREAD_ID
    JOIN performance_schema.threads tw ON tw.THREAD_ID = w.OWNER_THREAD_ID
    JOIN performance_schema.threads th ON th.THREAD_ID = h.OWNER_THREAD_ID
    WHERE w.LOCK_STATUS = 'PENDING' AND w.OBJECT_TYPE = 'TABLE'
        AND NOT (w.LOCK_TYPE LIKE 'SHARED%' AND h.LOCK_TYPE IN
            ('SHARED', 'SHARED_HIGH_PRIO', 'SHARED_READ', 'SHARED_WRITE', 'SHARED_UPGRADABLE'))
        AND (h.LOCK_STATUS = 'GRANTED'
            OR (h.LOCK_TYPE = 'EXCLUSIVE' AND w.LOCK_TYPE <> 'EXCLUSIVE'))
    ORDER BY 1, 2";

const MARIADB_LOCKS: &str = "SELECT r.trx_mysql_thread_id, b.trx_mysql_thread_id,
        REPLACE(l.lock_table, '`', ''), l.lock_mode
    FROM information_schema.INNODB_LOCK_WAITS w
    JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id
    JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id
    LEFT JOIN information_schema.INNODB_LOCKS l ON l.lock_id = w.requested_lock_id
    ORDER BY 1, 2";

pub async fn rows(client: &mut Client, sql: &str) -> Result<Vec<Vec<Cell>>> {
    Ok(client.run(sql, &[]).await?.0)
}

/// Each row by the names of its columns, which change between versions.
pub async fn named(client: &mut Client, sql: &str) -> Result<Vec<HashMap<String, String>>> {
    let Reply::Rows(columns) = client.start_text(sql).await? else {
        return Ok(vec![]);
    };
    let mut rows = vec![];
    while let Ok(row) = client.next_row().await? {
        let names = columns.iter().map(|column| column.name.clone());
        let cells = names
            .zip(row)
            .filter_map(|(name, cell)| Some((name, cell?)));
        rows.push(cells.collect());
    }
    Ok(rows)
}

async fn sessions(client: &mut Client, list: &str, trx: bool) -> Result<Vec<Running>> {
    let words = if trx {
        [
            "t.trx_id IS NOT NULL",
            "TIMESTAMPDIFF(SECOND, t.trx_started, CONVERT_TZ(UTC_TIMESTAMP(), '+00:00', 'SYSTEM'))",
            "t.trx_state = 'LOCK WAIT'",
            "LEFT JOIN information_schema.INNODB_TRX t ON t.trx_mysql_thread_id = p.ID",
        ]
    } else {
        ["FALSE", "NULL", "FALSE", ""]
    };
    let mut sql = SESSIONS.replace("{list}", list);
    for (hole, words) in ["{open}", "{since}", "{locked}", "{trx}"].iter().zip(words) {
        sql = sql.replace(hole, words);
    }
    let rows = rows(client, &sql).await?.into_iter();
    Ok(rows
        .map(|row| Running::read(row, &[End::Statement, End::Session]))
        .collect())
}

async fn list(client: &mut Client, mariadb: bool) -> Result<&'static str> {
    let sql = format!("SELECT 1 FROM {} LIMIT 1", LISTS[0]);
    if mariadb {
        return Ok(LISTS[1]);
    }
    match rows(client, &sql).await {
        Ok(rows) if !rows.is_empty() => Ok(LISTS[0]),
        Ok(_) | Err(Error::Server { .. }) => Ok(LISTS[1]),
        Err(error) => Err(error),
    }
}

async fn figures(client: &mut Client) -> Result<Vec<Figure>> {
    let status = rows(client, "SHOW GLOBAL STATUS").await?.into_iter();
    let status: HashMap<String, String> = status
        .filter_map(|mut row| Some((row.first_mut()?.take()?, row.get_mut(1)?.take()?)))
        .collect();
    let limit = rows(client, "SELECT @@max_connections").await?;
    let limit = limit.first().and_then(|row| row.first()?.as_deref());
    let value = |name: &str| status.get(name).map(String::as_str);
    let number = |name| {
        value(name)
            .and_then(|text| text.parse().ok())
            .unwrap_or(0.0)
    };
    let read = |name, unit, key| Figure::read(name, unit, value(key));
    let missed: f64 = number("Innodb_buffer_pool_reads");
    let asked: f64 = number("Innodb_buffer_pool_read_requests");
    let connections = read("Connections", Unit::Count, "Threads_connected");
    Ok([
        connections.map(|figure| figure.of(limit)),
        read("Statements", Unit::Total, "Questions"),
        read("Slow statements", Unit::Total, "Slow_queries"),
        // Those that the server reads ahead at its start are misses that nobody asked for.
        Figure::share("Pages found in memory", asked - missed, missed).filter(|_| asked > missed),
        read("Waits for a row lock", Unit::Total, "Innodb_row_lock_waits"),
        read(
            "Temporary tables on disk",
            Unit::Total,
            "Created_tmp_disk_tables",
        ),
        read("Up for", Unit::Seconds, "Uptime"),
    ]
    .into_iter()
    .flatten()
    .collect())
}

/// Versions before MySQL 8.0.22 and MariaDB 10.5.1 only know the old words.
async fn first_known(
    client: &mut Client,
    statements: [&str; 2],
) -> Result<Vec<HashMap<String, String>>> {
    const SYNTAX: &str = "1064";
    match named(client, statements[0]).await {
        Err(Error::Server { code, .. }) if code.as_deref() == Some(SYNTAX) => {
            named(client, statements[1]).await
        }
        known => known,
    }
}

fn source(mut row: HashMap<String, String>) -> Link {
    let mut take = |names: [&str; 2]| {
        let found = names.iter().find_map(|name| row.remove(*name));
        found.filter(|text| !text.is_empty())
    };
    let host = take(["Source_Host", "Master_Host"]).unwrap_or_default();
    let channel = take(["Channel_Name", "Connection_name"]);
    let threads = [
        ["Replica_IO_Running", "Slave_IO_Running"],
        ["Replica_SQL_Running", "Slave_SQL_Running"],
    ];
    let running = threads.map(|names| take(names).is_some_and(|text| text == "Yes"));
    let errors = ["Last_IO_Error", "Last_SQL_Error"].map(|name| take([name, name]));
    let errors: Vec<String> = errors.into_iter().flatten().collect();
    let state = match running {
        [true, true] => "running",
        [false, false] => "stopped",
        [true, false] => "receives, but does not apply",
        [false, true] => "applies what it has, but does not receive",
    };
    let problem = match errors.is_empty() {
        false => Some(errors.join("\n")),
        true if running == [true, true] => None,
        true => Some("It does not follow its source now.".into()),
    };
    Link {
        name: format!(
            "From {host}{}",
            channel.map(|name| format!(" ({name})")).unwrap_or_default()
        ),
        state: Some(state.into()),
        // Not known while it is stopped.
        seconds: take(["Seconds_Behind_Source", "Seconds_Behind_Master"])
            .and_then(|time| time.parse().ok()),
        bytes: None,
        problem,
    }
}

async fn replication(client: &mut Client, list: &str, mariadb: bool) -> Result<Replication> {
    let statements = if mariadb {
        ["SHOW ALL REPLICAS STATUS", "SHOW ALL SLAVES STATUS"]
    } else {
        ["SHOW REPLICA STATUS", "SHOW SLAVE STATUS"]
    };
    let sources = first_known(client, statements).await?;
    let sql =
        format!("SELECT HOST, STATE FROM {list} WHERE COMMAND LIKE 'Binlog Dump%' ORDER BY HOST");
    let readers = rows(client, &sql).await?;
    let role = match (sources.is_empty(), readers.is_empty()) {
        (true, true) => "This server follows no other, and none reads its log now.",
        (true, false) => "Other servers read the log of this one.",
        (false, _) => "This server is a replica.",
    };
    let readers = readers.into_iter().map(|mut row| Link {
        name: format!("To {}", row[0].take().unwrap_or_default()),
        state: row[1].take(),
        ..Link::default()
    });
    Ok(Replication {
        role: role.into(),
        links: sources.into_iter().map(source).chain(readers).collect(),
    })
}

/// The server only makes room for so many: the others are counted together, without a text. MariaDB
/// reads the limit as a comment.
const DIGESTS: &str = "SELECT /*+ MAX_EXECUTION_TIME(20000) */
        CASE WHEN DIGEST IS NULL THEN '(all the statements that the server had no more room for)'
            ELSE DIGEST_TEXT END,
        NULL, SCHEMA_NAME, COUNT_STAR, SUM_TIMER_WAIT / 1e12, MAX_TIMER_WAIT / 1e12,
        SUM_ROWS_EXAMINED, SUM_ROWS_SENT
    FROM performance_schema.events_statements_summary_by_digest
    ORDER BY SUM_TIMER_WAIT DESC LIMIT";

/// The other table does not count those that a program prepared first. This one forgets them when
/// they close, and MariaDB did not count those of a text in it.
const PREPARED: &str = "SELECT /*+ MAX_EXECUTION_TIME(20000) */ SQL_TEXT, NULL, NULL,
        SUM(COUNT_EXECUTE), SUM(SUM_TIMER_EXECUTE) / 1e12, MAX(MAX_TIMER_EXECUTE) / 1e12,
        SUM(SUM_ROWS_EXAMINED), SUM(SUM_ROWS_SENT)
    FROM performance_schema.prepared_statements_instances
    WHERE COUNT_EXECUTE > 0 GROUP BY SQL_TEXT ORDER BY 5 DESC LIMIT";

pub async fn heaviest(client: &mut Client) -> Result<Heaviest> {
    let mut found = Heaviest::default();
    let on = rows(client, "SELECT @@performance_schema").await?;
    if on.first().and_then(|row| row.first()?.as_deref()) != Some("1") {
        found.notes.push("The server counts them in performance_schema, which is off. An administrator sets performance_schema=ON in the settings of the server, then restarts it.".into());
        return Ok(found);
    }
    for (what, sql) in [("Statements", DIGESTS), ("Prepared statements", PREPARED)] {
        let read = rows(client, &format!("{sql} {HEAVIEST}")).await;
        let read = found.part(what, read)?.into_iter();
        found.statements.extend(read.map(Heavy::read));
    }
    found.keep_heaviest();
    found.covers =
        "Since the server started, or since an administrator emptied these counters.".into();
    found.notes.push("Those that a program prepares can be missing from this list, above all when it closes them after each run.".into());
    Ok(found)
}

pub async fn read(client: &mut Client, mariadb: bool) -> Result<Activity> {
    let mut found = Activity::default();
    let list = list(client, mariadb).await?;
    // Asked alone: joined to a list without a transaction, the server may never say that it refuses.
    let sees = rows(
        client,
        "SELECT trx_id FROM information_schema.INNODB_TRX LIMIT 1",
    )
    .await;
    let sees = match sees {
        Err(Error::Server { .. }) => {
            found.notes.push("The account only sees its own sessions, and not their transactions. It takes the privilege PROCESS to see the others.".into());
            false
        }
        sees => sees.map(|_| true)?,
    };
    found.sessions = sessions(client, list, sees).await?;
    let sql = if mariadb { MARIADB_LOCKS } else { LOCKS };
    let locks = rows(client, sql).await.map(Lock::gather).map(Some);
    found.locks = found.part("Locks", locks)?;
    if mariadb {
        found.notes.push("MariaDB does not say who holds the lock of a whole table, only that a session waits for it.".into());
    }
    let figures = figures(client).await;
    found.figures = found.part("Figures", figures)?;
    let replication = replication(client, list, mariadb).await.map(Some);
    found.replication = found.part("Replication", replication)?;
    Ok(found)
}

pub fn plan(id: &str, end: End) -> Result<Planned> {
    let id: u64 = id
        .parse()
        .map_err(|_| Error::Unsupported("this is not a session".into()))?;
    let (what, notes): (_, &[_]) = match end {
        End::Statement => (
            "QUERY",
            &[
                "Its transaction stays open. A table that is not in InnoDB keeps the rows already changed.",
            ],
        ),
        End::Session => (
            "CONNECTION",
            &["The server undoes the open transaction first, which can take as long as it ran."],
        ),
    };
    Ok(Planned::new(format!("KILL {what} {id}"), notes))
}
