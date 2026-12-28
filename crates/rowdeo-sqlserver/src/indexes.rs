//! Reads the indexes of a schema, and how often the server used them.

use std::collections::HashMap;

use rowdeo_core::{
    Cell, Error, Result,
    indexes::{Catalog, Counters, Index, Key, UTC},
};

use crate::{
    client::Client,
    introspect::{text, yes},
    quote,
};

const ORDINARY: &str = "2";

pub async fn read(client: &mut Client, database: &str, schema: &str) -> Result<Catalog> {
    let from = quote(database);
    let path = |table: String| vec![database.to_owned(), schema.to_owned(), table];
    let schema_only: [Cell; 1] = [Some(schema.into())];
    let (uses, counters) = match count(client, database).await {
        Err(Error::Server { message, .. }) => {
            let reason = format!(
                "The server refused to show its counters: {message}\nIt takes VIEW SERVER PERFORMANCE STATE, or VIEW SERVER STATE before SQL Server 2022."
            );
            (None, Counters::Unknown { reason })
        }
        known => {
            let (uses, since) = known?;
            let notes = vec!["The counters start again with the server.".into()];
            (Some(uses), Counters::Known { since, notes })
        }
    };

    // The clustered index is the table itself, and the columns of a columnstore have no order.
    let sql = format!(
        "SELECT CONVERT(varchar(20), t.object_id), CONVERT(varchar(20), i.index_id), t.name, i.name,
            CONVERT(varchar(3), i.type), CONVERT(varchar(1), i.is_disabled),
            CASE WHEN i.is_unique = 1 OR i.is_primary_key = 1 OR i.is_unique_constraint = 1
                OR i.type IN (1, 5) THEN '1' ELSE '0' END,
            CONVERT(varchar(1), i.has_filter),
            CASE WHEN EXISTS (SELECT 1 FROM {from}.sys.index_columns o
                WHERE o.object_id = i.object_id AND o.index_id = i.index_id
                    AND o.is_included_column = 1) THEN '1' ELSE '0' END,
            c.name, CONVERT(varchar(1), k.is_descending_key),
            (SELECT CONVERT(varchar(20), SUM(a.total_pages) * 8192)
                FROM {from}.sys.partitions p
                JOIN {from}.sys.allocation_units a ON a.container_id = p.partition_id
                WHERE p.object_id = i.object_id AND p.index_id = i.index_id)
        FROM {from}.sys.indexes i
        JOIN {from}.sys.tables t ON t.object_id = i.object_id
        JOIN {from}.sys.schemas s ON s.schema_id = t.schema_id
        LEFT JOIN {from}.sys.index_columns k ON k.object_id = i.object_id
            AND k.index_id = i.index_id AND k.key_ordinal > 0
        LEFT JOIN {from}.sys.columns c
            ON c.object_id = k.object_id AND c.column_id = k.column_id
        WHERE s.name = @p1 AND i.type > 0 AND i.is_hypothetical = 0 AND t.is_ms_shipped = 0
        ORDER BY t.name, i.name, k.key_ordinal"
    );
    let mut indexes: Vec<Index> = vec![];
    for mut row in client.run(&sql, &schema_only).await? {
        let (path, name) = (path(text(&mut row[2])), text(&mut row[3]));
        let is_known = indexes
            .last()
            .is_some_and(|last| last.path == path && last.name == name);
        if !is_known {
            let id = (text(&mut row[0]), text(&mut row[1]));
            let method = text(&mut row[4]);
            let (is_part, has_more) = (yes(&row[7]), yes(&row[8]));
            // A server that lets us read them only lists the indexes that it used.
            let seen = uses.as_ref().map(|uses| uses.get(&id).cloned());
            let (uses, last) = match seen {
                Some(seen) => seen.map_or((Some(0), None), |(uses, last)| (Some(uses), last)),
                None => (None, None),
            };
            indexes.push(Index {
                path,
                name,
                family: (method == ORDINARY && !is_part && !has_more).then(|| "btree".into()),
                // Of a filtered index, or one that is not sorted: none.
                leads: vec![],
                ordered: !is_part && (method == ORDINARY || method == "1"),
                guards: yes(&row[6]),
                usable: !yes(&row[5]),
                size: text(&mut row[11]).parse().ok(),
                uses,
                last,
                ..Index::default()
            });
        }
        let index = indexes.last_mut().expect("just pushed");
        if let Some(column) = row[9].take() {
            if index.ordered {
                index.leads.push(column.clone());
            }
            let order = if yes(&row[10]) { " DESC" } else { "" };
            index.columns.push(format!("{column}{order}"));
        }
    }

    let sql = format!(
        "SELECT t.name, f.name, c.name
        FROM {from}.sys.foreign_key_columns k
        JOIN {from}.sys.foreign_keys f ON f.object_id = k.constraint_object_id
        JOIN {from}.sys.tables t ON t.object_id = k.parent_object_id
        JOIN {from}.sys.schemas s ON s.schema_id = t.schema_id
        JOIN {from}.sys.columns c
            ON c.object_id = k.parent_object_id AND c.column_id = k.parent_column_id
        WHERE s.name = @p1 ORDER BY t.name, f.name, k.constraint_column_id"
    );
    let rows = client.run(&sql, &schema_only).await?;
    let keys = rows.into_iter().map(|mut row| {
        let table = path(text(&mut row[0]));
        (table, text(&mut row[1]), text(&mut row[2]))
    });
    Ok(Catalog {
        indexes,
        keys: Key::gather(keys),
        bare_keys: true,
        counters,
    })
}

/// How many times, and the last one, by table and index.
type Uses = HashMap<(String, String), (u64, Option<String>)>;

async fn count(client: &mut Client, database: &str) -> Result<(Uses, Option<String>)> {
    // It writes its dates in its own time zone.
    let utc = |time: &str| {
        format!(
            "CONVERT(varchar(19), DATEADD(minute, DATEDIFF(minute, GETDATE(), GETUTCDATE()), {time}), 120)"
        )
    };
    let started = utc("sqlserver_start_time");
    let sql = format!("SELECT {started} FROM sys.dm_os_sys_info");
    let mut rows = client.run(&sql, &[]).await?;
    let since = rows.pop().and_then(|mut row| row.pop().flatten());
    let last = utc(
        "(SELECT MAX(t) FROM (VALUES (u.last_user_seek), (u.last_user_scan),
        (u.last_user_lookup)) v(t))",
    );
    let sql = format!(
        "SELECT CONVERT(varchar(20), u.object_id), CONVERT(varchar(20), u.index_id),
            CONVERT(varchar(20), u.user_seeks + u.user_scans + u.user_lookups), {last}
        FROM sys.dm_db_index_usage_stats u WHERE u.database_id = DB_ID(@p1)"
    );
    let rows = client.run(&sql, &[Some(database.into())]).await?;
    let uses = rows.into_iter().filter_map(|mut row| {
        let uses = text(&mut row[2]).parse().ok()?;
        let last = row[3].take().map(|time| time + UTC);
        Some(((text(&mut row[0]), text(&mut row[1])), (uses, last)))
    });
    Ok((uses.collect(), since.map(|time| time + UTC)))
}
