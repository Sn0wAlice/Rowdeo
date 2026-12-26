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
    Cell, Change, ConnectConfig, Editing, Error, READ_ONLY_REFUSAL, Secret, Session, TableQuery,
    Tls,
};
use rowdeo_postgres::PostgresDriver;
use rowdeo_testkit::{Sample, check, run};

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
    reads(&session, VALUES).await;
    reads(&session, POSTGRES_VALUES).await;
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
