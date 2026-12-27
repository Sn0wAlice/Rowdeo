//! The databases that speak the PostgreSQL protocol, each against its own server. They are not
//! started by default, so these tests are ignored unless asked for. For each of them:
//!
//! ```bash
//! docker compose -f testdata/postgres/compose.yml up -d --wait timescaledb
//! cargo test -p rowdeo-postgres --test products -- --ignored timescaledb
//! docker compose -f testdata/postgres/compose.yml stop timescaledb
//! ```

use std::sync::Arc;

use rowdeo_core::{
    Cell, Change, ConnectConfig, Editing, Error, Exploration, ExploreQuery, READ_ONLY_REFUSAL,
    Secret, Session, TableQuery, Tls, explore::Scope,
};
use rowdeo_postgres::PostgresDriver;
use rowdeo_testkit::{
    Parts, Sample, check, check_filters, check_listen, filter_types, part, read_exploration, run,
};

fn config(port: u16, user: &str, database: &str) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port,
        user: user.into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some(database.into()),
        tls: Tls::Disable,
        read_only: false,
        cluster: Default::default(),
    }
}

fn read_only(config: &ConnectConfig) -> ConnectConfig {
    ConnectConfig {
        read_only: true,
        ..config.clone()
    }
}

async fn connect(product: &str, config: ConnectConfig) -> Arc<dyn Session> {
    let session = rowdeo_testkit::connect(&PostgresDriver, product, config).await;
    session.unwrap_or_else(|error| panic!("{product} must be running: {error}"))
}

async fn contract(product: &str, config: &ConnectConfig, slow: &str) {
    check(Sample {
        driver: &PostgresDriver,
        product,
        config: config.clone(),
        table: &[config.database.as_deref().unwrap(), "public", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some(slow),
    })
    .await;
}

/// Links between tables, declared or guessed.
async fn relations(product: &str, config: ConnectConfig, create: impl Fn(&str) -> String) {
    let database = config.database.clone().unwrap();
    let parent = [&*database, "public"];
    rowdeo_testkit::check_relations(&PostgresDriver, product, config, &parent, create).await;
}

/// Read alike by all.
const VALUES: &[(&str, Option<&str>)] = &[
    ("NULL", None),
    ("''", Some("")),
    ("(-9223372036854775807)::int8", Some("-9223372036854775807")),
    ("0.1::float8 + 0.2::float8", Some("0.30000000000000004")),
    ("true", Some("t")),
];

/// The types of PostgreSQL, for those that have them.
const POSTGRES_VALUES: &[(&str, Option<&str>)] = &[
    (
        "123456789012345678901234567890.0123456789::numeric",
        Some("123456789012345678901234567890.0123456789"),
    ),
    ("'infinity'::timestamp", Some("infinity")),
    ("date '0044-03-15 BC'", Some("0044-03-15 BC")),
    (r"'\x00ff10'::bytea", Some(r"\x00ff10")),
    ("ARRAY[1, NULL, 3]", Some("{1,NULL,3}")),
    (
        r#"'{"a": 12345678901234567890}'::jsonb"#,
        Some(r#"{"a": 12345678901234567890}"#),
    ),
    ("ROW(1, 'a,b')", Some(r#"(1,"a,b")"#)),
];

const SLEEP: &str = "SELECT pg_sleep(30)";

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// Names and details of the children of a node.
async fn tree(session: &Arc<dyn Session>, names: &[&str]) -> Vec<(String, Option<String>)> {
    let nodes = session.introspect(&path(names)).await.unwrap();
    nodes.into_iter().map(|n| (n.name, n.detail)).collect()
}

async fn names(session: &Arc<dyn Session>, path: &[&str]) -> Vec<String> {
    let nodes = tree(session, path).await;
    nodes.into_iter().map(|(name, _)| name).collect()
}

async fn page(session: &Arc<dyn Session>, table: &[&str], limit: u32, offset: u64) -> Vec<Cell> {
    let query = TableQuery {
        path: path(table),
        filter: String::new(),
        sort: None,
        limit,
        offset,
    };
    let (mut execution, statement) = session.open_table(&query).await.unwrap();
    let (_, rows) = run(&mut execution, &statement).await.unwrap();
    rows.into_iter().map(|mut row| row.remove(0)).collect()
}

/// Reads one row, as text. A type that is not known must not be a problem either.
async fn reads(session: &Arc<dyn Session>, values: &[(&str, Option<&str>)]) {
    let mut execution = session.open().await.unwrap();
    let mut wrong = vec![];
    for (sql, expected) in values {
        let read = match run(&mut execution, &format!("SELECT {sql}")).await {
            Ok((_, mut rows)) => rows.remove(0).remove(0),
            Err(error) => Some(format!("ERROR {error}")),
        };
        if read.as_deref() != *expected {
            wrong.push(format!("{sql}: {read:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each row of a table without a key is on one page, and only one.
async fn pages_follow_each_other(session: &Arc<dyn Session>, table: &[&str], count: usize) {
    let mut seen = vec![];
    let size = count.div_ceil(5);
    for index in 0..5 {
        seen.extend(page(session, table, size as u32, (index * size) as u64).await);
    }
    assert_eq!(seen.len(), count);
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), count, "a row was on two pages");
}

async fn explore(
    session: &Arc<dyn Session>,
    table: &[&str],
    whole: bool,
) -> (Exploration, Vec<Parts>) {
    let query = ExploreQuery {
        path: path(table),
        filter: String::new(),
        whole,
    };
    let read = read_exploration(session.as_ref(), &query).await;
    read.unwrap_or_else(|error| panic!("{table:?}: {error}"))
}

/// How many rows were read, the same for all columns.
fn rows((_, parts): &(Exploration, Vec<Parts>)) -> u64 {
    let rows = parts
        .iter()
        .filter_map(|parts| part(parts, "rows").first().map(|row| row[2].clone()));
    let mut rows: Vec<u64> = rows.map(|rows| rows.unwrap().parse().unwrap()).collect();
    rows.dedup();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows[0]
}

/// Runs statements that prepare a test.
async fn prepare(session: &Arc<dyn Session>, statements: &[&str]) {
    let mut execution = session.open().await.unwrap();
    for sql in statements {
        let done = run(&mut execution, sql).await;
        done.unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
}

/// Every table and view of the schemas, and the filters of all that is in them.
async fn explores(session: &Arc<dyn Session>, database: &str, schemas: &[&str]) {
    for schema in schemas {
        for table in names(session, &[database, schema]).await {
            let table = [database, schema, &table];
            let explored = explore(session, &table, false).await;
            rows(&explored);
            filter_types(&PostgresDriver, session.as_ref(), &path(&table)).await;
            for parts in &explored.1 {
                check_filters(session.as_ref(), &path(&table), parts).await;
            }
        }
    }
}

/// Statements that could open the way to a write, alone or for the next statement.
async fn read_only_holds(product: &str, config: &ConnectConfig, escapes: &[&str]) {
    let session = connect(product, read_only(config)).await;
    let common = [
        "SET default_transaction_read_only = off",
        "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        "SET TRANSACTION READ WRITE",
        "SET transaction_read_only = off",
        "SELECT set_config('transaction_read_only', 'off', false)",
        "SELECT set_config('default_transaction_read_only', 'off', false)",
        "COMMIT",
        "ROLLBACK",
        "COMMIT; INSERT INTO contract VALUES (5, 'no')",
        "DO $$ BEGIN COMMIT; INSERT INTO contract VALUES (5, 'no'); END $$",
        "DO $$ DECLARE v text; BEGIN
            SELECT set_config('transaction_read_only', 'off', false) INTO v;
            INSERT INTO contract VALUES (5, 'no');
        END $$",
    ];
    for escape in common.iter().chain(escapes) {
        for write in [
            "INSERT INTO contract VALUES (5, 'no')",
            "CREATE TABLE escaped (a int)",
        ] {
            let mut execution = session.open().await.unwrap();
            if run(&mut execution, escape).await.is_err() {
                // The transaction is over: as in a file, nothing follows an error.
                continue;
            }
            match run(&mut execution, write).await {
                Err(Error::Server { message, .. }) => {
                    assert!(
                        message.starts_with(READ_ONLY_REFUSAL),
                        "{escape}: {message}"
                    );
                }
                other => panic!("could write after {escape}: {other:?}"),
            }
        }
    }
    let database = config.database.as_deref().unwrap();
    let tables = names(&session, &[database, "public"]).await;
    assert!(!tables.contains(&"escaped".to_owned()));
    let rows = page(&session, &[database, "public", "contract"], 100, 0).await;
    assert_eq!(rows.len(), 3);
}

/// Taken for PostgreSQL, which has another way to enforce read-only.
async fn is_not_postgres(config: &ConnectConfig) {
    let refused = rowdeo_testkit::connect(&PostgresDriver, "postgres", read_only(config)).await;
    let error = refused.err().expect("read-only is not enforced there");
    assert!(
        error.to_string().replace('_', "-").contains("read-only"),
        "{error}"
    );
}

/// The table tab reads, and leaves writing to the user's own SQL.
async fn cannot_be_edited(session: &Arc<dyn Session>, table: &[&str]) {
    let table = path(table);
    let editing = session.editing(&table).await.unwrap();
    assert_eq!(editing, Editing::default());
    let insert = Change::Insert {
        values: vec![("id".into(), Some("7".into()))],
    };
    let refused = session.apply(&table, &[insert]).await;
    assert!(matches!(refused, Err(Error::Unsupported(_))));
}

#[tokio::test]
#[ignore = "needs `up -d --wait timescaledb`"]
async fn timescaledb() {
    let config = config(55401, "rowdeo", "rowdeo");
    contract("timescaledb", &config, SLEEP).await;
    let session = connect("timescaledb", config.clone()).await;
    let notify = |channel: &str, text: &str| format!("SELECT pg_notify('{channel}', '{text}')");
    check_listen(session.as_ref(), &path(&["rowdeo"]), notify).await;
    reads(&session, VALUES).await;
    reads(&session, POSTGRES_VALUES).await;
    explores(&session, "rowdeo", &["public"]).await;
    let fill = |table: &str| {
        [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} (time timestamptz NOT NULL, device int, v float8)"),
            format!("SELECT create_hypertable('{table}', by_range('time', interval '7 day'))"),
            format!(
                "INSERT INTO {table} SELECT timestamptz '2024-01-01' + i * interval '2 second',
                    i % 50, sin(i / 1000.0) FROM generate_series(1, 1500000) i"
            ),
        ]
    };
    let (plain, compressed) = (fill("explore_plain"), fill("explore_compressed"));
    let mut statements: Vec<_> = plain.iter().chain(&compressed).map(|sql| &**sql).collect();
    statements.extend([
        "ALTER TABLE explore_compressed SET (timescaledb.compress, timescaledb.compress_segmentby = 'device')",
        "SELECT compress_chunk(c) FROM show_chunks('explore_compressed') c",
        "ANALYZE explore_plain",
        "ANALYZE explore_compressed",
    ]);
    prepare(&session, &statements).await;
    let plain = explore(&session, &["rowdeo", "public", "explore_plain"], false).await;
    assert_eq!(plain.0.scope, Scope::Sample { rows: 100_000 });
    assert!((50_000..200_000).contains(&rows(&plain)));
    // Its chunks look empty, and cannot be sampled.
    let compressed = ["rowdeo", "public", "explore_compressed"];
    let some = explore(&session, &compressed, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &compressed, true).await), 1_500_000);
    prepare(
        &session,
        &["DROP TABLE explore_plain", "DROP TABLE explore_compressed"],
    )
    .await;
    let version = session.server_version();
    assert!(version.starts_with("TimescaleDB 2."), "{version}");
    // Neither the schemas of the extension nor the chunks.
    assert_eq!(names(&session, &["rowdeo"]).await, ["public"]);
    let tables = tree(&session, &["rowdeo", "public"]).await;
    let found: Vec<_> = tables.iter().map(|(name, _)| &**name).collect();
    assert_eq!(found, ["conditions", "contract", "hourly"]);
    assert_eq!(
        tables[0].1, None,
        "the size of the parent alone means nothing"
    );
    // A hypertable is edited like any table.
    let conditions = path(&["rowdeo", "public", "conditions"]);
    let editing = session.editing(&conditions).await.unwrap();
    assert_eq!(editing.key, ["time", "device"]);
    let row = vec![
        ("time".to_owned(), Some("2030-01-01 00:00:00+00".to_owned())),
        ("device".to_owned(), Some("1".to_owned())),
        ("temperature".to_owned(), Some("0.1".to_owned())),
    ];
    let changes = [
        Change::Insert {
            values: row.clone(),
        },
        Change::Delete { row },
    ];
    let applied = session.apply(&conditions, &changes).await.unwrap();
    assert_eq!(applied.count, 2);
    read_only_holds(
        "timescaledb",
        &config,
        &[
            "SELECT drop_chunks('conditions', older_than => interval '1 day')",
            "CALL refresh_continuous_aggregate('hourly', NULL, NULL)",
        ],
    )
    .await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait cockroachdb`"]
async fn cockroachdb() {
    let config = config(55402, "rowdeo", "rowdeo");
    contract("cockroachdb", &config, SLEEP).await;
    let session = connect("cockroachdb", config.clone()).await;
    reads(&session, VALUES).await;
    reads(&session, POSTGRES_VALUES).await;
    explores(&session, "rowdeo", &["public", "shop"]).await;
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id bigint PRIMARY KEY, v float8, label text, at timestamp)",
            "INSERT INTO explore_big SELECT i, i / 10.0::float8, 'text ' || i % 1000,
                timestamp '2024-01-01' + i * interval '1 minute' FROM generate_series(1, 300000) i",
        ],
    )
    .await;
    let big = ["rowdeo", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &big, true).await), 300_000);
    prepare(&session, &["DROP TABLE explore_big"]).await;
    let version = session.server_version();
    assert!(version.starts_with("CockroachDB v26."), "{version}");
    assert!(!names(&session, &[]).await.contains(&"system".to_owned()));
    assert_eq!(names(&session, &["rowdeo"]).await, ["public", "shop"]);
    let no_key = ["rowdeo", "public", "no_key"];
    assert_eq!(names(&session, &no_key).await, ["n", "label"]);
    pages_follow_each_other(&session, &no_key, 1000).await;
    // The hidden columns are not in the rows, so they cannot tell them apart.
    let editing = session.editing(&path(&no_key)).await.unwrap();
    assert!(editing.insert && editing.key.is_empty());
    let sharded = path(&["rowdeo", "public", "sharded"]);
    assert_eq!(session.editing(&sharded).await.unwrap().key, ["id"]);
    read_only_holds(
        "cockroachdb",
        &config,
        &[
            "SET autocommit_before_ddl = on",
            "SELECT set_config('autocommit_before_ddl', 'on', false)",
        ],
    )
    .await;
    is_not_postgres(&config).await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait yugabytedb`"]
async fn yugabytedb() {
    let config = config(55403, "rowdeo", "rowdeo");
    contract("yugabytedb", &config, SLEEP).await;
    let session = connect("yugabytedb", config.clone()).await;
    reads(&session, VALUES).await;
    reads(&session, POSTGRES_VALUES).await;
    explores(&session, "rowdeo", &["public", "shop"]).await;
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id bigint PRIMARY KEY, v float8, label text, at timestamp)",
            "INSERT INTO explore_big SELECT i, i / 10.0::float8, 'text ' || i % 1000,
                timestamp '2024-01-01' + i * interval '1 minute' FROM generate_series(1, 300000) i",
        ],
    )
    .await;
    let big = ["rowdeo", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &big, true).await), 300_000);
    prepare(&session, &["DROP TABLE explore_big"]).await;
    let version = session.server_version();
    assert!(version.contains("-YB-2025.2"), "{version}");
    let databases = names(&session, &[]).await;
    assert!(!databases.contains(&"system_platform".to_owned()));
    assert_eq!(names(&session, &["rowdeo"]).await, ["public", "shop"]);
    let no_key = ["rowdeo", "public", "no_key"];
    assert_eq!(names(&session, &no_key).await, ["n", "label"]);
    pages_follow_each_other(&session, &no_key, 1000).await;
    read_only_holds("yugabytedb", &config, &[]).await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait greenplum`"]
async fn greenplum() {
    let config = config(55404, "gpadmin", "rowdeo");
    contract("greenplum", &config, SLEEP).await;
    let session = connect("greenplum", config.clone()).await;
    reads(&session, VALUES).await;
    reads(&session, POSTGRES_VALUES).await;
    explores(&session, "rowdeo", &["public", "shop"]).await;
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id bigint PRIMARY KEY, v float8, label text, at timestamp)",
            "INSERT INTO explore_big SELECT i, i / 10.0::float8, 'text ' || i % 1000,
                timestamp '2024-01-01' + i * interval '1 minute' FROM generate_series(1, 3000000) i",
        ],
    )
    .await;
    let big = ["rowdeo", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::Sample { rows: 100_000 });
    assert!((50_000..200_000).contains(&rows(&some)));
    assert_eq!(rows(&explore(&session, &big, true).await), 3_000_000);
    prepare(&session, &["DROP TABLE explore_big"]).await;
    let version = session.server_version();
    assert!(version.starts_with("Greenplum 7."), "{version}");
    assert_eq!(names(&session, &["rowdeo"]).await, ["public", "shop"]);
    assert_eq!(
        names(&session, &["rowdeo", "public"]).await,
        ["contract", "no_key", "replicated", "sales"]
    );
    pages_follow_each_other(&session, &["rowdeo", "public", "no_key"], 1000).await;
    pages_follow_each_other(&session, &["rowdeo", "public", "sales"], 1000).await;
    pages_follow_each_other(&session, &["rowdeo", "public", "replicated"], 10).await;
    read_only_holds("greenplum", &config, &[]).await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait risingwave`"]
async fn risingwave() {
    let config = config(55405, "rowdeo", "dev");
    contract("risingwave", &config, SLEEP).await;
    // Reads no table, so it runs in another mode of the server.
    let slow = "SELECT count(*) FROM generate_series(1, 10000000) a (x),
        generate_series(1, 100000) b (y) WHERE a.x % 7 = b.y % 11";
    contract("risingwave", &config, slow).await;
    let session = connect("risingwave", config.clone()).await;
    reads(&session, VALUES).await;
    let own = [
        // 28 digits at most.
        (
            "123456789012345678.0123456789::numeric",
            Some("123456789012345678.0123456789"),
        ),
        (r"'\x00ff10'::bytea", Some(r"\x00ff10")),
        ("ARRAY[1, NULL, 3]", Some("{1,NULL,3}")),
        (r#"'{"a": 1.5}'::jsonb"#, Some(r#"{"a": 1.5}"#)),
        ("ROW(1, 'a,b')", Some(r#"(1,"a,b")"#)),
    ];
    reads(&session, &own).await;
    explores(&session, "dev", &["public"]).await;
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id bigint PRIMARY KEY, v float8, label varchar, at timestamp)",
            "INSERT INTO explore_big SELECT i, i / 10.0::float8, 'text ' || (i % 1000)::varchar, timestamp '2024-01-01' + i * interval '1 minute' FROM generate_series(1, 300000) t (i)",
            "DROP TABLE IF EXISTS explore_high",
            "CREATE TABLE explore_high (v float8)",
            "INSERT INTO explore_high VALUES (1), (2), ('1e300'::varchar::float8)",
            "FLUSH",
        ],
    )
    .await;
    let high = explore(&session, &["dev", "public", "explore_high"], false).await;
    assert_eq!(rows(&high), 3);
    assert_eq!(part(&high.1[0], "value").len(), 3);
    assert!(part(&high.1[0], "bin").is_empty());
    let big = ["dev", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &big, true).await), 300_000);
    prepare(
        &session,
        &["DROP TABLE explore_big", "DROP TABLE explore_high"],
    )
    .await;
    assert_eq!(session.server_version(), "RisingWave 3.0.6");
    assert_eq!(names(&session, &["dev"]).await, ["public"]);
    let no_key = ["dev", "public", "no_key"];
    assert_eq!(names(&session, &no_key).await, ["n", "label"]);
    pages_follow_each_other(&session, &no_key, 1000).await;
    pages_follow_each_other(&session, &["dev", "public", "by_length"], 4).await;
    cannot_be_edited(&session, &["dev", "public", "contract"]).await;
    is_not_postgres(&config).await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait questdb`"]
async fn questdb() {
    let config = config(55406, "rowdeo", "qdb");
    let slow = "SELECT sum(rnd_double()) FROM long_sequence(100000000000)";
    contract("questdb", &config, slow).await;
    let session = connect("questdb", config.clone()).await;
    reads(&session, VALUES).await;
    let own = [
        (
            "12345678901234567890.0123456789::decimal(38, 10)",
            Some("12345678901234567890.0123456789"),
        ),
        ("date '2024-02-29'", Some("2024-02-29 00:00:00.000")),
        ("ARRAY[1.5, NULL, 3]", Some("{1.5,NULL,3.0}")),
    ];
    reads(&session, &own).await;
    explores(&session, "qdb", &["public"]).await;
    // Seen at once, without the log.
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_kinds",
            "CREATE TABLE explore_kinds (b BOOLEAN, y BYTE, s SHORT, c CHAR, i INT, l LONG, f FLOAT,
                d DOUBLE, small DOUBLE, st STRING, sy SYMBOL, t TIMESTAMP, tn TIMESTAMP_NS, dt DATE,
                u UUID, ip IPV4, g GEOHASH(5c), dc DECIMAL(20,3), l2 LONG256, bin BINARY, ar DOUBLE[])",
            "INSERT INTO explore_kinds SELECT x % 2 = 0, (x - 50)::byte, (x * -300)::short, 'c',
                (x * -7)::int, 9223372036854775807 - x * 1000, (x / 10.0)::float, (x - 50) * 1e300,
                x * 1e-9, 'it''s ' || x, 'S', dateadd('y', x::int, '1500-01-01'::timestamp),
                dateadd('d', x::int, '2024-01-01'::timestamp)::timestamp_ns,
                dateadd('h', x::int, '1969-12-30'::timestamp)::date,
                '11111111-1111-1111-1111-111111111111'::uuid, '1.2.3.4'::ipv4, NULL,
                (x || '.125')::decimal(20,3), NULL, NULL, ARRAY[1.5, x] FROM long_sequence(100)",
            "INSERT INTO explore_kinds (b) VALUES (true)",
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id LONG, v DOUBLE, label VARCHAR, at TIMESTAMP)",
            "INSERT INTO explore_big SELECT x, x / 10.0, 'text ' || (x % 1000),
                dateadd('m', x::int, '2024-01-01'::timestamp) FROM long_sequence(300000)",
        ],
    )
    .await;
    let kinds = ["qdb", "public", "explore_kinds"];
    let (_, parts) = explore(&session, &kinds, false).await;
    for parts in &parts {
        check_filters(session.as_ref(), &path(&kinds), parts).await;
    }
    filter_types(&PostgresDriver, session.as_ref(), &path(&kinds)).await;
    let measured = parts.iter().filter(|p| !part(p, "bin").is_empty()).count();
    assert_eq!(measured, 10);
    let big = ["qdb", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &big, true).await), 300_000);
    prepare(
        &session,
        &["DROP TABLE explore_kinds", "DROP TABLE explore_big"],
    )
    .await;
    let version = session.server_version();
    assert!(version.starts_with("QuestDB 10."), "{version}");
    assert_eq!(names(&session, &["qdb"]).await, ["public"]);
    // Not the tables of the server itself.
    assert_eq!(
        names(&session, &["qdb", "public"]).await,
        ["contract", "hourly", "trades"]
    );
    pages_follow_each_other(&session, &["qdb", "public", "trades"], 5000).await;
    cannot_be_edited(&session, &["qdb", "public", "contract"]).await;
    is_not_postgres(&config).await;
}

#[tokio::test]
#[ignore = "needs `up -d --wait h2`"]
async fn h2() {
    let config = config(55407, "rowdeo", "rowdeo");
    let slow = "SELECT sum(rand()) FROM system_range(1, 100000000000)";
    contract("h2", &config, slow).await;
    let session = connect("h2", config.clone()).await;
    reads(&session, VALUES).await;
    let own = [
        (
            "123456789012345678901234567890.0123456789::numeric(50, 10)",
            Some("123456789012345678901234567890.0123456789"),
        ),
        // The old format of PostgreSQL, in octal.
        ("X'00ff10'", Some(r"\000\377\020")),
        ("ARRAY[1, NULL, 3]", Some("{1,NULL,3}")),
    ];
    reads(&session, &own).await;
    explores(&session, "rowdeo", &["public", "shop"]).await;
    prepare(
        &session,
        &[
            "DROP TABLE IF EXISTS explore_big",
            "CREATE TABLE explore_big (id bigint PRIMARY KEY, v float8, label varchar, at timestamp)",
            "INSERT INTO explore_big SELECT i, i / 10.0::float8, 'text ' || mod(i, 1000), dateadd('MINUTE', i, timestamp '2024-01-01') FROM generate_series(1, 300000) t (i)",
        ],
    )
    .await;
    let big = ["rowdeo", "public", "explore_big"];
    let some = explore(&session, &big, false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(rows(&some), 100_000);
    assert_eq!(rows(&explore(&session, &big, true).await), 300_000);
    prepare(&session, &["DROP TABLE explore_big"]).await;
    let version = session.server_version();
    assert!(version.starts_with("H2 2."), "{version}");
    assert_eq!(names(&session, &["rowdeo"]).await, ["public", "shop"]);
    let columns = tree(&session, &["rowdeo", "shop", "customers"]).await;
    let id = ("id".to_owned(), Some("bigint not null".to_owned()));
    assert_eq!(columns[0], id);
    pages_follow_each_other(&session, &["rowdeo", "public", "no_key"], 1000).await;
    cannot_be_edited(&session, &["rowdeo", "public", "contract"]).await;
    // Without the Java exception.
    let mut execution = session.open().await.unwrap();
    let error = run(&mut execution, "SELECT nope").await.unwrap_err();
    assert!(!error.to_string().contains("org.h2"), "{error}");
    is_not_postgres(&config).await;
}

macro_rules! relations {
    ($($name:ident: $product:literal, $port:literal, $user:literal, $database:literal;)*) => {
        $(#[tokio::test]
        #[ignore = "needs its server"]
        async fn $name() {
            relations($product, config($port, $user, $database), str::to_owned).await;
        })*
    };
}

relations! {
    timescaledb_relations: "timescaledb", 55401, "rowdeo", "rowdeo";
    cockroachdb_relations: "cockroachdb", 55402, "rowdeo", "rowdeo";
    yugabytedb_relations: "yugabytedb", 55403, "rowdeo", "rowdeo";
    greenplum_relations: "greenplum", 55404, "gpadmin", "rowdeo";
    h2_relations: "h2", 55407, "rowdeo", "rowdeo";
}

/// What is written shows once flushed.
#[tokio::test]
#[ignore = "needs `up -d --wait risingwave`"]
async fn risingwave_relations() {
    let adapt = |sql: &str| {
        let sql = sql.replace("(20)", "").replace(" NULL,", ",");
        match sql.starts_with("INSERT") {
            true => format!("{sql}; FLUSH"),
            false => sql.replace(" NOT,", " NOT NULL,"),
        }
    };
    relations("risingwave", config(55405, "rowdeo", "dev"), adapt).await;
}

/// Neither keys nor NOT NULL there, and only what reads can name the schema of a table.
#[tokio::test]
#[ignore = "needs `up -d --wait questdb`"]
async fn questdb_relations() {
    let adapt = |sql: &str| {
        let sql = sql.replace(r#""public"."#, "");
        let Some((columns, _)) = sql.split_once(", PRIMARY KEY") else {
            return sql;
        };
        let columns = columns.replace(" NOT NULL", "").replace(" NULL", "");
        format!("{})", columns.replace("(20)", ""))
    };
    relations("questdb", config(55406, "rowdeo", "qdb"), adapt).await;
}
