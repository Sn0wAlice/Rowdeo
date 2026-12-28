//! Reads the indexes of a database, and how often the server used them. InnoDB makes an index for
//! each foreign key, and never lets it go: no key is without one.

use std::collections::HashMap;

use rowdeo_core::{
    Cell, Error, Result,
    indexes::{Catalog, Counters, Index, Key, UTC},
};

use crate::client::Client;

fn text(row: &mut [Cell], at: usize) -> String {
    row.get_mut(at).and_then(Option::take).unwrap_or_default()
}

fn is_yes(row: &[Cell], at: usize) -> bool {
    row.get(at)
        .and_then(Option::as_deref)
        .is_some_and(|value| value.eq_ignore_ascii_case("yes"))
}

/// By table and index.
type Uses = HashMap<(String, String), u64>;

async fn uses(client: &mut Client, sql: &str, database: &str) -> Result<Uses> {
    let (rows, _) = client.run(sql, &[Some(database.into())]).await?;
    let uses = rows.into_iter().filter_map(|mut row| {
        let uses = text(&mut row, 2).parse().ok()?;
        Some(((text(&mut row, 0), text(&mut row, 1)), uses))
    });
    Ok(uses.collect())
}

/// When the server started.
async fn started(client: &mut Client) -> Result<Option<String>> {
    let (mut rows, _) = client.run("SHOW GLOBAL STATUS LIKE 'Uptime'", &[]).await?;
    let uptime = rows.first_mut().map(|row| text(row, 1));
    let sql = "SELECT DATE_FORMAT(UTC_TIMESTAMP() - INTERVAL ? SECOND, '%Y-%m-%d %H:%i:%s')";
    let (mut rows, _) = client.run(sql, &[uptime]).await?;
    Ok(rows
        .pop()
        .and_then(|mut row| row.pop().flatten())
        .map(|time| time + UTC))
}

const SCHEMA_IS_OFF: &str = "performance_schema is off";

/// The counters, and what an index without one means: `None` when nobody knows.
async fn count(
    client: &mut Client,
    database: &str,
    mariadb: bool,
) -> Result<(Uses, Option<u64>, Counters)> {
    let unknown = |reason: String| Ok((Uses::new(), None, Counters::Unknown { reason }));
    let sql = "SELECT IF(@@performance_schema, 'yes', 'no')";
    let (rows, _) = client.run(sql, &[]).await?;
    if rows.first().is_some_and(|row| is_yes(row, 0)) {
        // Without them, the counters stay at zero.
        let sql = "SELECT
            (SELECT ENABLED FROM performance_schema.setup_instruments
                WHERE NAME = 'wait/io/table/sql/handler'),
            (SELECT ENABLED FROM performance_schema.setup_consumers
                WHERE NAME = 'global_instrumentation')";
        let (rows, _) = client.run(sql, &[]).await?;
        if !rows
            .first()
            .is_some_and(|row| is_yes(row, 0) && is_yes(row, 1))
        {
            return unknown("performance_schema does not count the reads of the tables: wait/io/table/sql/handler or global_instrumentation is off.".into());
        }
        let sql = "SELECT OBJECT_NAME, INDEX_NAME, COUNT_READ
            FROM performance_schema.table_io_waits_summary_by_index_usage
            WHERE OBJECT_SCHEMA = ? AND INDEX_NAME IS NOT NULL";
        let uses = uses(client, sql, database).await?;
        let counters = Counters::Known {
            since: started(client).await?,
            notes: vec![
                "The counters start again with the server, and an administrator can empty them."
                    .into(),
            ],
        };
        // The server knows nothing of a table that nobody opened.
        return Ok((uses, None, counters));
    }
    if !mariadb {
        return unknown(format!("{SCHEMA_IS_OFF}, and nothing else counts them."));
    }
    let (rows, _) = client
        .run("SELECT IF(@@userstat, 'yes', 'no')", &[])
        .await?;
    if !rows.first().is_some_and(|row| is_yes(row, 0)) {
        return unknown(format!(
            "MariaDB does not count them: {SCHEMA_IS_OFF}, and so is userstat, as usual. Rowdeo does not turn them on: it is up to who runs the server."
        ));
    }
    // Without it, the server shows an empty table and says nothing.
    let sql = r"SELECT 'yes' FROM information_schema.USER_PRIVILEGES
        WHERE PRIVILEGE_TYPE IN ('PROCESS', 'SUPER')
            AND GRANTEE = CONCAT('\'', REPLACE(CURRENT_USER(), '@', '\'@\''), '\'') LIMIT 1";
    let (rows, _) = client.run(sql, &[]).await?;
    if rows.is_empty() {
        return unknown("userstat is on, but Rowdeo does not see that this account has the PROCESS privilege, which MariaDB needs to show its counters.".into());
    }
    let sql = "SELECT 'yes' FROM information_schema.COLUMNS
        WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'INDEX_STATISTICS'
            AND COLUMN_NAME = 'QUERIES'";
    let (rows, _) = client.run(sql, &[]).await?;
    let mut notes = vec!["MariaDB does not say when userstat was turned on, nor when its counters were emptied: it may be a moment ago.".into()];
    let column = match rows.is_empty() {
        true => {
            notes.push("This version counts the rows, not the reads: an index that never found a row looks unused.".into());
            "ROWS_READ"
        }
        false => "QUERIES",
    };
    let sql = format!(
        "SELECT TABLE_NAME, INDEX_NAME, {column} FROM information_schema.INDEX_STATISTICS
        WHERE TABLE_SCHEMA = ?"
    );
    let uses = uses(client, &sql, database).await?;
    // It only lists what was read.
    Ok((uses, Some(0), Counters::Known { since: None, notes }))
}

pub async fn read(client: &mut Client, database: &str, mariadb: bool) -> Result<Catalog> {
    let (uses, missing, counters) = match count(client, database, mariadb).await {
        // Most accounts may not read performance_schema.
        Err(Error::Server { message, .. }) => {
            let reason = format!("The server refused to show its counters: {message}");
            (Uses::new(), None, Counters::Unknown { reason })
        }
        known => known?,
    };

    // Each server has its own columns here.
    let sql = "SELECT COLUMN_NAME FROM information_schema.COLUMNS
        WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'STATISTICS'
            AND COLUMN_NAME IN ('IS_VISIBLE', 'IGNORED', 'EXPRESSION')";
    let (rows, _) = client.run(sql, &[]).await?;
    let known: Vec<_> = rows.into_iter().flatten().flatten().collect();
    let has = |name: &str| known.iter().any(|own| own == name);
    let expression = if has("EXPRESSION") {
        "EXPRESSION"
    } else {
        "NULL"
    };
    let hidden = if has("IS_VISIBLE") {
        "IF(IS_VISIBLE = 'YES', 'no', 'yes')"
    } else if has("IGNORED") {
        "IGNORED"
    } else {
        "'no'"
    };
    let sql = format!(
        "SELECT TABLE_NAME, INDEX_NAME, IF(NON_UNIQUE, 'no', 'yes'), {hidden}, INDEX_TYPE,
            COLUMN_NAME, {expression}, SUB_PART, COLLATION
        FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ?
        ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX"
    );
    let (rows, _) = client.run(&sql, &[Some(database.into())]).await?;
    let mut indexes: Vec<Index> = vec![];
    for mut row in rows {
        let (guards, hidden) = (is_yes(&row, 2), is_yes(&row, 3));
        let mut next = |at| text(&mut row, at);
        let path = vec![database.to_owned(), next(0)];
        let (name, method, column) = (next(1), next(4), next(5));
        let (expression, length, order) = (next(6), next(7), next(8));
        if indexes
            .last()
            .is_none_or(|last| last.path != path || last.name != name)
        {
            let key = (path[1].clone(), name.clone());
            indexes.push(Index {
                uses: uses.get(&key).copied().or(missing),
                path,
                name,
                family: (method == "BTREE").then_some(method),
                ordered: true,
                guards,
                usable: !hidden,
                ..Index::default()
            });
        }
        let index = indexes.last_mut().expect("just pushed");
        let is_whole = expression.is_empty() && length.is_empty();
        if is_whole && index.family.is_some() && index.leads.len() == index.columns.len() {
            index.leads.push(column.clone());
        }
        // Of a part of its text.
        if !is_whole {
            index.family = None;
        }
        let what = match (&*expression, &*length) {
            ("", "") => column,
            ("", length) => format!("{column}({length})"),
            (expression, _) => format!("({expression})"),
        };
        let order = if order == "D" { " DESC" } else { "" };
        index.columns.push(format!("{what}{order}"));
    }

    // They only tell which indexes the server needs.
    let sql = "SELECT TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME
        FROM information_schema.KEY_COLUMN_USAGE
        WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL
        ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION";
    let (rows, _) = client.run(sql, &[Some(database.into())]).await?;
    let keys = rows.into_iter().map(|mut row| {
        let mut next = |at| text(&mut row, at);
        (vec![database.to_owned(), next(0)], next(1), next(2))
    });
    Ok(Catalog {
        indexes,
        keys: Key::gather(keys),
        bare_keys: false,
        counters,
    })
}
