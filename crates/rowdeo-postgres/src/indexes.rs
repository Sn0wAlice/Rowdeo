//! Reads the indexes of a schema, and how often the server used them.

use rowdeo_core::{
    Result,
    indexes::{Catalog, Counters, Index, Key},
};
use tokio_postgres::Client;

use crate::error;

const NEWEST_FIRST_SCAN: i32 = 160_000;

/// An index of a partitioned table is the sum of those of its partitions, which cannot go alone.
/// `indoption` is 0 for `ASC`, 3 for `DESC`, and another number when NULL is not where it usually is.
const INDEXES: &str = "SELECT t.relname::text, c.relname::text, i.indisvalid AND i.indisready,
        i.indisprimary OR i.indisunique OR i.indisexclusion OR i.indisreplident,
        ARRAY(SELECT pg_catalog.pg_get_indexdef(c.oid, k, true)
                || CASE WHEN i.indoption[k - 1] & 1 = 1 AND am.amname = 'btree' THEN ' DESC' ELSE '' END
            FROM generate_series(1, i.indnkeyatts) k ORDER BY k),
        CASE WHEN i.indpred IS NOT NULL OR am.amname NOT IN ('btree', 'hash') THEN '{}'
            ELSE ARRAY(SELECT a.attname::text FROM generate_series(1, i.indnkeyatts) k
                JOIN pg_catalog.pg_attribute a
                    ON a.attrelid = i.indrelid AND a.attnum = i.indkey[k - 1]
                WHERE NOT EXISTS (SELECT FROM generate_series(1, k) e WHERE i.indkey[e - 1] = 0)
                ORDER BY k) END,
        am.amname = 'btree' AND i.indpred IS NULL AND i.indexprs IS NULL
            AND i.indnatts = i.indnkeyatts
            AND NOT EXISTS (SELECT FROM generate_series(1, i.indnkeyatts) k
                JOIN pg_catalog.pg_opclass o ON o.oid = i.indclass[k - 1]
                JOIN pg_catalog.pg_attribute a
                    ON a.attrelid = i.indrelid AND a.attnum = i.indkey[k - 1]
                WHERE NOT o.opcdefault OR a.attcollation <> i.indcollation[k - 1]
                    OR i.indoption[k - 1] NOT IN (0, 3)),
        (SELECT sum(pg_catalog.pg_relation_size(p.oid))::int8 FROM parts p),
        (SELECT sum(pg_catalog.pg_stat_get_numscans(p.oid))::int8 FROM parts p),
        {last}
    FROM pg_catalog.pg_index i
    JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid
    JOIN pg_catalog.pg_am am ON am.oid = c.relam
    JOIN pg_catalog.pg_class t ON t.oid = i.indrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
    WHERE n.nspname = $1 AND t.relkind IN ('r', 'p') AND NOT t.relispartition
    ORDER BY t.relname, c.relname";

const PARTS: &str = "(SELECT c.oid UNION SELECT relid FROM pg_catalog.pg_partition_tree(c.oid))";

pub async fn read(client: &Client, database: &str, schema: &str) -> Result<Catalog> {
    let sql = "SELECT current_setting('server_version_num')::int4,
            current_setting('track_counts')::bool, pg_catalog.pg_is_in_recovery(),
            to_char(stats_reset AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS \"UTC\"')
        FROM pg_catalog.pg_stat_database WHERE datname = current_database()";
    let row = client.query_one(sql, &[]).await.map_err(error)?;
    let (version, counts, replica): (i32, bool, bool) = (row.get(0), row.get(1), row.get(2));
    let since: Option<String> = row.get(3);

    let last = match version >= NEWEST_FIRST_SCAN {
        true => {
            "(SELECT to_char(max(pg_catalog.pg_stat_get_lastscan(p.oid)) AT TIME ZONE 'UTC',
                'YYYY-MM-DD HH24:MI:SS \"UTC\"') FROM parts p)"
        }
        false => "NULL::text",
    };
    let sql = INDEXES
        .replace("{last}", last)
        .replace("FROM parts p", &format!("FROM {PARTS} p(oid)"));
    let path = |table: String| vec![database.to_owned(), schema.to_owned(), table];
    let rows = client.query(&sql, &[&schema]).await.map_err(error)?;
    let indexes = rows.iter().map(|row| {
        let size: Option<i64> = row.get(7);
        let uses: Option<i64> = row.get(8);
        Index {
            path: path(row.get(0)),
            name: row.get(1),
            usable: row.get(2),
            guards: row.get(3),
            columns: row.get(4),
            leads: row.get(5),
            family: row.get::<_, bool>(6).then(|| "btree".into()),
            ordered: true,
            size: size.and_then(|size| u64::try_from(size).ok()),
            uses: uses
                .filter(|_| counts)
                .and_then(|uses| u64::try_from(uses).ok()),
            since: None,
            last: row.get(9),
        }
    });
    let indexes = indexes.collect();

    let sql = "SELECT t.relname::text, k.conname::text,
            ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY u(number, place)
                JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid AND a.attnum = u.number
                ORDER BY u.place)
        FROM pg_catalog.pg_constraint k
        JOIN pg_catalog.pg_class t ON t.oid = k.conrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
        WHERE n.nspname = $1 AND k.contype = 'f' AND NOT t.relispartition
        ORDER BY t.relname, k.conname";
    let rows = client.query(sql, &[&schema]).await.map_err(error)?;
    let keys = rows.iter().map(|row| Key {
        path: path(row.get(0)),
        name: row.get(1),
        columns: row.get(2),
    });

    let mut notes = vec!["A crash of PostgreSQL sets its counters back to zero.".into()];
    if since.is_none() {
        notes.insert(0, "PostgreSQL does not say since when it counts.".into());
    }
    if replica {
        notes.push("This server is a replica: it only counts its own reads.".into());
    }
    let counters = match counts {
        true => Counters::Known { since, notes },
        false => Counters::Unknown {
            reason: "PostgreSQL counts nothing: its setting track_counts is off.".into(),
        },
    };
    Ok(Catalog {
        indexes,
        keys: keys.collect(),
        bare_keys: true,
        counters,
    })
}
