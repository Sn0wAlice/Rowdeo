//! Against the real server of testdata/clickhouse/compose.yml, which must be running.

use std::{sync::Arc, time::Duration};

use rowdeo_clickhouse::ClickHouseDriver;
use rowdeo_core::{
    Cell, Change, Column, ConnectConfig, Driver, Editing, Error, Execution, ExploreQuery, NodeKind,
    READ_ONLY_REFUSAL, Secret, Session, Sort, TableQuery, Tls, explore::Scope, plan::How,
};
use rowdeo_testkit::{check_filters, part, read_exploration, run_with};
use tokio::time::{sleep, timeout};

fn config(read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port: 59000,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some("demo".into()),
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    }
}

async fn connect(read_only: bool) -> Arc<dyn Session> {
    rowdeo_testkit::connect(&ClickHouseDriver, "clickhouse", config(read_only))
        .await
        .expect("the databases of testdata/clickhouse/compose.yml must be running")
}

/// Runs one statement to its end.
async fn run(
    execution: &mut Box<dyn Execution>,
    sql: &str,
) -> Result<(Vec<Column>, Vec<Vec<Cell>>), Error> {
    let columns = execution.start(sql).await?;
    let mut rows = vec![];
    loop {
        let batch = execution.next_batch(1000).await?;
        rows.extend(batch.rows);
        if batch.done {
            return Ok((columns, rows));
        }
    }
}

/// The only value of a query, on its own connection.
async fn value(session: &Arc<dyn Session>, sql: &str) -> Cell {
    let mut execution = session.open().await.unwrap();
    run(&mut execution, sql).await.unwrap().1[0][0].clone()
}

fn code(error: Error) -> String {
    match error {
        Error::Server { code, .. } => code.unwrap(),
        other => panic!("not refused by the server: {other:?}"),
    }
}

async fn names(session: &Arc<dyn Session>, path: &[&str]) -> Vec<(NodeKind, String)> {
    let path: Vec<_> = path.iter().map(ToString::to_string).collect();
    let nodes = session.introspect(&path).await.unwrap();
    nodes.into_iter().map(|n| (n.kind, n.name)).collect()
}

/// Waits until `sql` returns `expected`.
async fn until(session: &Arc<dyn Session>, sql: &str, expected: &str) {
    timeout(Duration::from_secs(10), async {
        while value(session, sql).await.as_deref() != Some(expected) {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never {expected}: {sql}"));
}

#[tokio::test]
async fn browses_every_level() {
    use NodeKind::*;
    let session = connect(true).await;
    assert!(session.server_version().starts_with("ClickHouse 26.3"));
    let databases = names(&session, &[]).await;
    assert!(databases.contains(&(Database, "demo".into())));
    let tables = names(&session, &["demo"]).await;
    for (kind, name) in [
        (Table, "events"),
        (View, "events_by_kind"),
        (Table, "select <b>x</b>"),
    ] {
        assert!(tables.contains(&(kind, name.into())), "{name}");
    }
    assert_eq!(
        names(&session, &["demo", "select <b>x</b>"]).await,
        ["a `b` c", "Été"].map(|name| (Column, name.to_owned()))
    );
    let path = ["demo", "events"].map(str::to_owned);
    let columns = session.introspect(&path).await.unwrap();
    assert_eq!(columns[1].detail.as_deref(), Some("LowCardinality(String)"));
    // Names are bound, never part of the SQL.
    assert_eq!(names(&session, &["' OR 1 = 1 --"]).await, []);
}

/// Every column of `from` must read exactly as the server prints it.
async fn same_as_server(from: &str) {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let (columns, rows) = run(&mut execution, &format!("SELECT * FROM {from}"))
        .await
        .unwrap();
    assert!(!rows.is_empty());
    for (i, column) in columns.iter().enumerate() {
        let name = column.name.replace('\\', "\\\\").replace('`', "\\`");
        let sql = format!("SELECT toString(`{name}`) AS text FROM {from}");
        let (_, expected) = run(&mut execution, &sql).await.unwrap();
        for (row, expected) in rows.iter().zip(expected) {
            assert_eq!(row[i], expected[0], "{} {}", column.name, column.type_name);
        }
    }
}

#[tokio::test]
async fn reads_every_type_as_the_server_prints_it() {
    same_as_server("(SELECT * FROM demo.types ORDER BY id)").await;
    same_as_server(
        "(SELECT toDateTime64('1950-01-01 00:00:00.5', 3, 'UTC') AS old,
            toDateTime('2024-07-01 12:00:00', 'America/New_York') AS summer,
            [toDate('2024-01-01')] AS days, [toDateTime64('2024-01-01', 2, 'UTC')] AS times,
            [toUUID('3f2504e0-4f89-11d3-9a0c-0305e82c3301')] AS ids, [toIPv4('1.2.3.4')] AS ips,
            CAST(['a\\'b'], 'Array(Enum8(\\'a\\\\\\'b\\' = 1))') AS enums,
            ['q\\'uote', 'back\\\\slash', 'line\\n\\ttab\\r\\0\\b\\f'] AS escapes,
            [1e300, 1e21, 1e20, 123456789.125, 1e-6, 1e-7, 1.5e-10, 0, -0., nan, -inf] AS floats,
            toFloat32(0.1) AS f32, toFloat32(1e30) AS f32big, toBFloat16(1.5) AS bf,
            toDecimal32(-0.05, 4) AS dec, toDecimal32(100, 2) AS round, [toDecimal64(1.5, 3)] AS decs,
            map('a', [1, 2], 'b', []) AS lists, tuple(1) AS single, (1, 2)::Point AS p,
            [(1.5, 2), (3, 4)]::Ring AS ring, toIntervalDay(3) AS span,
            '{\"a\":12345678901234567,\"b\":[1,\"x\"]}'::JSON AS js, 'x'::Variant(String, Int8) AS var,
            [1::Dynamic, 'x'::Dynamic, NULL::Dynamic] AS dyns, [true, false] AS flags,
            '-12:30:15'::Time AS t, '100:00:01.250'::Time64(3) AS t64, NULL AS nothing, [] AS empty)",
    )
    .await;
}

#[tokio::test]
async fn reads_big_numbers_and_nulls() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT u64, i128, dec, dt64, arr, nullable, lc, named FROM demo.types ORDER BY id FORMAT JSON";
    let (columns, rows) = run(&mut execution, sql).await.unwrap();
    assert_eq!(columns[2].type_name, "Decimal(76, 20)");
    let first: Vec<_> = rows[0][..7]
        .iter()
        .map(|cell| cell.as_deref().unwrap())
        .collect();
    assert_eq!(
        first,
        [
            "18446744073709551615",
            "-170141183460469231731687303715884105728",
            "12345678901234567890123456789012345678901234567890.1234567890123456789",
            "2024-02-29 12:34:56.123456789",
            "[18446744073709551615,NULL]",
            "-9223372036854775808",
            "x"
        ]
    );
    assert_eq!(rows[1][5..7], [None, None]);
    // Bytes that are not text stay readable.
    let raw = value(&session, "SELECT unhex('61FF00C3')").await;
    assert_eq!(raw.as_deref(), Some("a\\xFF\0\\xC3"));
}

#[tokio::test]
async fn dates_without_a_time_zone_use_the_one_of_the_session() {
    // Read-only sessions cannot change their settings.
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    run(&mut execution, "SET session_timezone = 'Asia/Tokyo'")
        .await
        .unwrap();
    let sql = "SELECT toDateTime(0) AS at, [toDateTime64(0, 1)] AS list";
    let (columns, rows) = run(&mut execution, sql).await.unwrap();
    assert_eq!(columns[0].type_name, "DateTime('Asia/Tokyo')");
    assert_eq!(rows[0][0].as_deref(), Some("1970-01-01 09:00:00"));
    assert_eq!(rows[0][1].as_deref(), Some("['1970-01-01 09:00:00.0']"));
}

#[tokio::test]
async fn columns_with_the_same_name_are_never_lost_in_silence() {
    let session = connect(true).await;
    for sql in [
        "SELECT 1 AS a, a",
        "SELECT 1 AS a, a -- x",
        "SELECT 1 AS a, a\nFORMAT JSON",
    ] {
        let mut execution = session.open().await.unwrap();
        let error = run(&mut execution, sql).await.unwrap_err();
        assert!(error.to_string().contains("\"a\""), "{sql}: {error}");
    }
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let session = connect(true).await;
    for sql in [
        "INSERT INTO demo.ready VALUES (2)",
        "INSERT INTO demo.ready SELECT 2",
        "INSERT INTO demo.ready SETTINGS readonly = 0 VALUES (2)",
        "INSERT INTO FUNCTION file('escaped.csv') SELECT 1",
        "INSERT INTO FUNCTION null('a UInt8') SELECT 1",
        "CREATE TEMPORARY TABLE t ENGINE = File(CSV) AS SELECT 1 AS a",
        "SET readonly = 2",
        "CREATE TABLE demo.escaped (a Int8) ENGINE = Memory",
        "DROP TABLE demo.ready",
        "TRUNCATE TABLE demo.ready",
        "ALTER TABLE demo.ready DELETE WHERE 1",
        "DELETE FROM demo.ready WHERE 1",
        "OPTIMIZE TABLE demo.ready",
        "CREATE USER escaped",
        "SET readonly = 0",
        "SELECT 1 SETTINGS readonly = 0",
    ] {
        let mut execution = session.open().await.unwrap();
        let error = run(&mut execution, sql).await.unwrap_err();
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
        assert_eq!(code(error), "164", "{sql}");
        let error = run(&mut execution, "INSERT INTO demo.ready VALUES (2)").await;
        assert_eq!(code(error.unwrap_err()), "164", "after {sql}");
    }
    let mut execution = session.open().await.unwrap();
    let two = "SELECT 1; INSERT INTO demo.ready VALUES (2)";
    assert_eq!(code(run(&mut execution, two).await.unwrap_err()), "62");
    let left = value(&session, "SELECT count() FROM demo.ready").await;
    assert_eq!(left.as_deref(), Some("1"));
}

/// The day the server refuses these, the warning can go.
#[tokio::test]
async fn says_what_read_only_lets_through() {
    let admin = connect(false).await;
    assert_eq!(admin.gap(), None, "it may write anyway");
    let mut writing = admin.open().await.unwrap();
    for sql in [
        "DROP USER IF EXISTS gap_none, gap_role",
        "DROP ROLE IF EXISTS gap_backup",
        "DROP TABLE IF EXISTS default.gap_dropped SYNC",
        "CREATE USER gap_none IDENTIFIED BY 'gap_dev'",
        "CREATE USER gap_role IDENTIFIED BY 'gap_dev'",
        "GRANT SELECT ON demo.* TO gap_none, gap_role",
        "CREATE ROLE gap_backup",
        "GRANT BACKUP ON demo.* TO gap_backup",
        "GRANT gap_backup TO gap_role",
        "SET DEFAULT ROLE NONE TO gap_role",
        "CREATE TABLE default.gap_dropped (a Int8) ENGINE = MergeTree ORDER BY a",
        "DROP TABLE default.gap_dropped",
    ] {
        run(&mut writing, sql).await.expect(sql);
    }
    let user = |name: &str| {
        let mut config = config(true);
        (config.user, config.password) = (name.into(), Secret::new("gap_dev"));
        rowdeo_testkit::connect(&ClickHouseDriver, "clickhouse", config)
    };
    let says = |session: &Arc<dyn Session>, rights: &str| {
        let reason = session.gap().unwrap().reason;
        assert!(
            reason.contains(&format!("may run {rights}, and")),
            "{reason}"
        );
    };
    let backup = "BACKUP TABLE demo.ready TO Null";

    let all = connect(true).await;
    let mut execution = all.open().await.unwrap();
    let backed_up = run(&mut execution, backup).await;
    let undropped = run(&mut execution, "UNDROP TABLE default.gap_dropped").await;

    let role = user("gap_role").await.unwrap();
    let mut execution = role.open().await.unwrap();
    let before = run(&mut execution, backup).await;
    let taken = run(&mut execution, "SET ROLE gap_backup").await;
    let after = run(&mut execution, backup).await;

    let none = user("gap_none").await.unwrap();
    let mut execution = none.open().await.unwrap();
    let refused = run(&mut execution, backup).await;

    for sql in [
        "DROP USER gap_none, gap_role",
        "DROP ROLE gap_backup",
        "DROP TABLE IF EXISTS default.gap_dropped SYNC",
    ] {
        run(&mut writing, sql).await.expect(sql);
    }
    says(&all, "BACKUP and UNDROP TABLE");
    assert!(backed_up.is_ok() && undropped.is_ok(), "{undropped:?}");
    // It can take a role that it does not have at first.
    says(&role, "BACKUP");
    assert_eq!(code(before.unwrap_err()), "497");
    assert!(taken.is_ok() && after.is_ok(), "{after:?}");
    assert_eq!(none.gap(), None);
    assert_eq!(code(refused.unwrap_err()), "497");
}

/// The way the server writes the rights is what the driver reads.
#[tokio::test]
async fn reads_every_kind_of_grant() {
    const BOTH: &str = "BACKUP and UNDROP TABLE";
    let cases = [
        ("GRANT BACKUP ON demo.* TO gap_kind", Some("BACKUP")),
        ("REVOKE BACKUP ON demo.* FROM gap_kind", None),
        ("GRANT BACKUP ON *.* TO gap_kind", Some("BACKUP")),
        // Taken back on one database only.
        ("REVOKE BACKUP ON demo.* FROM gap_kind", Some("BACKUP")),
        ("REVOKE BACKUP ON *.* FROM gap_kind", None),
        (
            "GRANT UNDROP TABLE ON demo.* TO gap_kind",
            Some("UNDROP TABLE"),
        ),
        ("GRANT ALL ON demo.* TO gap_kind", Some(BOTH)),
        ("REVOKE ALL ON *.* FROM gap_kind", None),
        // As close to GRANT ALL ON *.* as the user of the tests can give.
        ("GRANT CURRENT GRANTS(ALL ON *.*) TO gap_kind", Some(BOTH)),
    ];
    let admin = connect(false).await;
    let mut writing = admin.open().await.unwrap();
    for sql in [
        "DROP USER IF EXISTS gap_kind",
        "CREATE USER gap_kind IDENTIFIED BY 'gap_dev'",
    ] {
        run(&mut writing, sql).await.expect(sql);
    }
    let mut found = vec![];
    for (sql, _) in cases {
        run(&mut writing, sql).await.expect(sql);
        let mut config = config(true);
        (config.user, config.password) = ("gap_kind".into(), Secret::new("gap_dev"));
        // No database: it may not have the right to see any.
        config.database = None;
        let session = rowdeo_testkit::connect(&ClickHouseDriver, "clickhouse", config).await;
        found.push(session.map(|session| session.gap().map(|gap| gap.reason)));
    }
    run(&mut writing, "DROP USER gap_kind").await.unwrap();
    for ((sql, rights), found) in cases.into_iter().zip(found) {
        let reason = found.expect(sql);
        let expected = rights.map(|rights| format!("This user may run {rights}, and"));
        match (&reason, &expected) {
            (Some(reason), Some(start)) => assert!(reason.starts_with(start), "{sql}: {reason}"),
            _ => assert_eq!(reason, expected, "{sql}"),
        }
    }
}

#[tokio::test]
async fn writes_when_asked_to() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    // Left out of the shared test data: the table goes away with the connection.
    for sql in [
        "CREATE TEMPORARY TABLE w (a Int32, s String)",
        "INSERT INTO w VALUES (1, 'a;b'), (2, 'c')",
        "INSERT INTO w SELECT 3, 'd'",
        "INSERT INTO w FORMAT JSONEachRow {\"a\": 4, \"s\": \"e\"}",
    ] {
        let (columns, rows) = run(&mut execution, sql).await.unwrap();
        assert!(columns.is_empty() && rows.is_empty(), "{sql}");
    }
    let sql = "SELECT arrayStringConcat(groupArray(s), ',') FROM (SELECT s FROM w ORDER BY a)";
    let (_, rows) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows[0][0].as_deref(), Some("a;b,c,d,e"));
}

#[tokio::test]
async fn values_are_never_part_of_the_sql() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let evil = "'\\'); DROP TABLE w; -- \t\n é🦀 \\N";
    let given = [
        ("text", Some(evil)),
        ("list", Some("[1, 2]")),
        ("at", Some("2024-02-29")),
        ("none", None),
        ("table", Some("numbers")),
    ];
    let sql = "SELECT {text:String}, {list:Array(UInt8)}, {at:Date}, {none:Nullable(String)}, ':a'
        FROM system.{table:Identifier} LIMIT 1";
    let (columns, rows) = run_with(&mut execution, sql, &given).await.unwrap();
    assert_eq!(columns[1].type_name, "Array(UInt8)");
    let expected = [
        Some(evil),
        Some("[1,2]"),
        Some("2024-02-29"),
        None,
        Some(":a"),
    ];
    assert_eq!(rows, [expected.map(|cell| cell.map(str::to_owned))]);
    for sql in [
        "CREATE TEMPORARY TABLE w (s String)",
        "INSERT INTO w SELECT {text:String}",
    ] {
        run_with(&mut execution, sql, &given).await.unwrap();
    }
    let (_, rows) = run(&mut execution, "SELECT s FROM w").await.unwrap();
    assert_eq!(rows, [[Some(evil.to_owned())]]);

    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let write = "INSERT INTO demo.ready SELECT {n:UInt8}";
    let error = run_with(&mut execution, write, &[("n", Some("1"))]).await;
    assert_eq!(code(error.unwrap_err()), "164");
    let error = run(&mut execution, "SELECT 1,\n 2\n FORM t WHERE").await;
    let error = error.unwrap_err();
    assert!(
        matches!(error, Error::Server { line: Some(3), .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn cancel_stops_the_query_on_the_server() {
    let session = connect(false).await;
    for (tag, sql) in [
        (
            "one",
            "SELECT /* cancel one */ sum(sipHash64(number)) FROM numbers(1000000000000)",
        ),
        (
            "two",
            "INSERT /* cancel two */ INTO FUNCTION null('a UInt64') SELECT sipHash64(number) FROM numbers(1000000000000)",
        ),
    ] {
        let mut execution = session.open().await.unwrap();
        let canceller = execution.canceller();
        let running = format!(
            "SELECT count() FROM system.processes
                WHERE query LIKE '%/* cancel {tag} */%' AND query NOT LIKE '%system.processes%'"
        );
        let query = tokio::spawn(async move { run(&mut execution, sql).await.unwrap_err() });
        until(&session, &running, "1").await;
        canceller.cancel().await.unwrap();
        timeout(Duration::from_secs(5), query)
            .await
            .expect("the reader is still waiting")
            .unwrap();
        until(&session, &running, "0").await;
    }
}

#[tokio::test]
async fn an_idle_reader_blocks_the_server_and_dropping_it_frees_it() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT /* slow reader */ number, repeat('x', 1000) AS s FROM numbers(1000000000)";
    execution.start(sql).await.unwrap();
    let batch = execution.next_batch(10).await.unwrap();
    assert_eq!((batch.rows.len(), batch.done), (10, false));
    let state = "SELECT toString(ifNull(max(read_rows), 0)) FROM system.processes
        WHERE query LIKE 'SELECT /* slow reader */%'";
    // Long enough to read hundreds of millions of rows if nothing held the server back.
    sleep(Duration::from_secs(2)).await;
    let read: u64 = value(&session, state).await.unwrap().parse().unwrap();
    assert!((1..500_000).contains(&read), "{read} rows read");
    drop(execution);
    until(&session, state, "0").await;
}

#[tokio::test]
async fn reads_a_million_rows() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    execution.start("SELECT * FROM demo.million").await.unwrap();
    let (mut count, mut done) = (0, false);
    while !done {
        let batch = execution.next_batch(1000).await.unwrap();
        assert!(batch.rows.len() <= 1000);
        (count, done) = (count + batch.rows.len(), batch.done);
    }
    assert_eq!(count, 1_000_000);
}

#[tokio::test]
async fn connection_errors_are_clear_and_hold_no_secret() {
    let mut wrong = config(true);
    wrong.password = Secret::new("hunter2");
    let error = rowdeo_testkit::connect(&ClickHouseDriver, "clickhouse", wrong)
        .await
        .err()
        .unwrap();
    let message = error.to_string();
    assert!(
        !message.contains("hunter2") && !message.contains("0x"),
        "{message}"
    );
    assert_eq!(code(error), "516");
    // This port has no TLS: falling back to plaintext would leak the password.
    let mut secure = config(true);
    secure.tls = Tls::Verify;
    let error = rowdeo_testkit::connect(&ClickHouseDriver, "clickhouse", secure)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("TLS"), "{error}");
}

async fn table(session: &Arc<dyn Session>, query: &TableQuery) -> Result<Vec<Vec<Cell>>, Error> {
    let (mut execution, statement) = session.open_table(query).await?;
    Ok(run(&mut execution, &statement).await?.1)
}

fn table_query(name: &str) -> TableQuery {
    TableQuery {
        path: vec!["demo".into(), name.into()],
        filter: String::new(),
        sort: None,
        limit: 2,
        offset: 0,
    }
}

fn first_cells(rows: &[Vec<Cell>]) -> Vec<&str> {
    rows.iter().map(|row| row[0].as_deref().unwrap()).collect()
}

#[tokio::test]
async fn reads_tables_page_by_page() {
    let session = connect(true).await;
    let mut query = table_query("events");
    query.offset = 1;
    // By sorting key (kind, id): the first kind is "buy".
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["5", "8"]);
    query.sort = Some(Sort {
        column: "id".into(),
        descending: true,
    });
    query.filter = "id < 100 -- the first ones".into();
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["98", "97"]);
    let mut odd = table_query("select <b>x</b>");
    odd.sort = Some(Sort {
        column: "a `b` c".into(),
        descending: false,
    });
    assert_eq!(table(&session, &odd).await.unwrap().len(), 1);
    let view = table_query("events_by_kind");
    assert_eq!(table(&session, &view).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_filter_cannot_add_a_statement() {
    let session = connect(false).await;
    let mut query = table_query("ready");
    query.filter = "1); TRUNCATE TABLE demo.ready; SELECT (1".into();
    assert_eq!(code(table(&session, &query).await.unwrap_err()), "62");
    let count = value(&session, "SELECT count() FROM demo.ready").await;
    assert_eq!(count.as_deref(), Some("1"));
}

#[tokio::test]
async fn shows_the_size_of_tables() {
    let session = connect(true).await;
    let nodes = session.introspect(&["demo".to_owned()]).await.unwrap();
    let detail = |name| {
        nodes
            .iter()
            .find(|n| n.name == name)
            .unwrap()
            .detail
            .clone()
    };
    let events = detail("events").unwrap();
    assert!(events.starts_with("10K rows, ") && events.ends_with(", MergeTree"));
    assert_eq!(detail("events_by_kind"), None);
}

/// A table of its own for each test, in a database the other tests do not look at.
async fn scratch(name: &str, columns: &str) -> (Arc<dyn Session>, Vec<String>) {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        format!(r"DROP TABLE IF EXISTS default.`edit \`{name}`"),
        format!(r"CREATE TABLE default.`edit \`{name}` {columns}"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    let path = ["default", &format!("edit `{name}")];
    (session, path.map(str::to_owned).to_vec())
}

async fn all(session: &Arc<dyn Session>, path: &[String]) -> Vec<Vec<(String, Cell)>> {
    let query = TableQuery {
        path: path.to_vec(),
        filter: String::new(),
        sort: None,
        limit: 100,
        offset: 0,
    };
    let (mut execution, sql) = session.open_table(&query).await.unwrap();
    let (columns, rows) = run(&mut execution, &sql).await.unwrap();
    let named = |row: Vec<Cell>| columns.iter().map(|c| c.name.clone()).zip(row).collect();
    rows.into_iter().map(named).collect()
}

fn insert(values: &[(&str, Option<&str>)]) -> Change {
    let owned = |(name, value): &(&str, Option<&str>)| (name.to_string(), value.map(str::to_owned));
    Change::Insert {
        values: values.iter().map(owned).collect(),
    }
}

#[tokio::test]
async fn adds_rows_and_shows_the_sql_first() {
    let columns = "(id UInt8, s String DEFAULT 'new') ENGINE = MergeTree ORDER BY id";
    let (session, path) = scratch("rows", columns).await;
    let editing = session.editing(&path).await.unwrap();
    assert!(editing.insert && editing.key.is_empty());
    let changes = [
        insert(&[("id", Some("1")), ("s", Some(r"a'b\n; --"))]),
        insert(&[("id", Some("2"))]),
    ];
    let sql = session.preview(&path, &changes).await.unwrap();
    assert_eq!(
        sql,
        r"INSERT INTO `default`.`edit \`rows` (`id`, `s`) SELECT '1', 'a\'b\\n; --';
INSERT INTO `default`.`edit \`rows` (`id`) SELECT '2';
"
    );
    let unchanged = all(&session, &path).await;
    assert!(unchanged.is_empty(), "the review writes nothing");
    assert_eq!(session.apply(&path, &changes).await.unwrap().count, 2);
    let rows = all(&session, &path).await;
    assert_eq!(rows[0][1].1.as_deref(), Some(r"a'b\n; --"));
    assert_eq!(rows[1][1].1.as_deref(), Some("new"));

    // The reviewed SQL, run as it is, does the same.
    let mut execution = session.open().await.unwrap();
    for statement in sql.lines() {
        let statement = statement.trim_end_matches(';');
        run(&mut execution, statement).await.unwrap();
    }
    let twice = all(&session, &path).await;
    assert_eq!((&twice[0], &twice[2]), (&twice[1], &twice[3]));
}

#[tokio::test]
async fn copies_rows_of_every_type() {
    let (session, path) = scratch("types", "AS demo.types").await;
    let mut rows = all(&session, &["demo", "types"].map(str::to_owned)).await;
    let copy = |values: &Vec<_>| Change::Insert {
        values: values.clone(),
    };
    let error = session.preview(&path, &[copy(&rows[0])]).await.unwrap_err();
    assert!(error.to_string().contains("cannot write the type Map"));

    let map = rows[0].iter().position(|(name, _)| name == "m").unwrap();
    rows.iter_mut().for_each(|row| drop(row.remove(map)));
    let copies: Vec<_> = rows.iter().map(copy).collect();
    session.preview(&path, &copies).await.unwrap();
    let applied = session.apply(&path, &copies).await.unwrap();
    assert!(applied.error.is_none(), "{:?}", applied.error);
    let mut copied = all(&session, &path).await;
    copied.iter_mut().for_each(|row| drop(row.remove(map)));
    assert_eq!(copied, rows);
}

#[tokio::test]
async fn never_stores_something_else_than_what_was_typed() {
    let columns = "(n UInt8, day Date, list Array(UInt8), s String, any Dynamic)
        ENGINE = MergeTree ORDER BY n";
    let (session, path) = scratch("exact", columns).await;
    for (column, value) in [
        ("n", Some("300")),
        ("n", Some("x")),
        ("n", None),
        ("day", Some("2024-13-45")),
        ("list", Some("[1,300]")),
        ("s", Some(r"a\xFF")),
        ("any", Some("5")),
        ("nope", Some("5")),
    ] {
        let changes = [insert(&[("n", Some("1"))]), insert(&[(column, value)])];
        for error in [
            session.preview(&path, &changes).await.unwrap_err(),
            session.apply(&path, &changes).await.unwrap_err(),
        ] {
            assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
            assert!(error.to_string().contains(column), "{error}");
        }
    }
    assert!(all(&session, &path).await.is_empty());
}

#[tokio::test]
async fn tells_how_many_rows_were_added_before_an_error() {
    let columns = "(n UInt8, CONSTRAINT small CHECK n < 10) ENGINE = MergeTree ORDER BY n";
    let (session, path) = scratch("partial", columns).await;
    let changes = ["1", "50", "2"].map(|n| insert(&[("n", Some(n))]));
    let applied = session.apply(&path, &changes).await.unwrap();
    assert_eq!(applied.count, 1);
    assert!(applied.error.unwrap().to_string().contains("small"));
    assert_eq!(all(&session, &path).await.len(), 1);
}

#[tokio::test]
async fn refuses_edits_where_it_must() {
    let events = ["demo", "events"].map(str::to_owned);
    let read_only = connect(true).await;
    let editing = read_only.editing(&events).await.unwrap();
    assert_eq!(editing, Editing::default());
    let row = [insert(&[("id", Some("1"))])];
    let applied = read_only.apply(&events, &row).await.unwrap();
    assert_eq!(applied.count, 0);
    assert_eq!(code(applied.error.unwrap()), "164");

    let session = connect(false).await;
    let one = ["system", "one"].map(str::to_owned);
    assert_eq!(session.editing(&one).await.unwrap(), Editing::default());
    let delete = Change::Delete { row: vec![] };
    let error = session.apply(&events, &[delete]).await.unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)));
}

#[tokio::test]
async fn keeps_the_common_contract() {
    rowdeo_testkit::check(rowdeo_testkit::Sample {
        driver: &ClickHouseDriver,
        product: "clickhouse",
        config: config(false),
        table: &["demo", "contract"],
        select: "SELECT id, name FROM demo.contract ORDER BY id",
        write: "INSERT INTO demo.contract VALUES (5, 'no')",
        slow: Some("SELECT sleepEachRow(1) FROM numbers(30) SETTINGS max_block_size = 1"),
    })
    .await;
}

fn exploring(path: &[&str]) -> ExploreQuery {
    ExploreQuery {
        path: path.iter().map(ToString::to_string).collect(),
        filter: String::new(),
        whole: false,
    }
}

#[tokio::test]
async fn explores_every_type() {
    let session = connect(true).await;
    for table in ["types", "select <b>x</b>", "events"] {
        let query = exploring(&["demo", table]);
        let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
        assert_eq!(exploration.scope, Scope::Whole);
        for parts in &columns[..exploration.columns.len()] {
            check_filters(session.as_ref(), &query.path, parts).await;
        }
    }
    let query = exploring(&["demo", "types"]);
    let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    let column = |name: &str| {
        let index = exploration.columns.iter().position(|c| c.name == name);
        &columns[index.unwrap()]
    };
    assert_eq!(
        part(column("nullable"), "filled")[0][2].as_deref(),
        Some("1")
    );
    assert_eq!(part(column("arr"), "rows")[0][2].as_deref(), Some("2"));
    assert_eq!(part(column("f64"), "min")[0][0].as_deref(), Some("-inf"));
    assert!(part(column("f64"), "mean").is_empty());
}

#[tokio::test]
async fn explores_dates_by_calendar_and_numbers_by_round_steps() {
    let session = connect(true).await;
    let query = exploring(&["demo", "events"]);
    let (_, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    let kinds = part(&columns[1], "value");
    assert_eq!(
        kinds[0][..3],
        [Some("view".into()), None, Some("3334".into())]
    );
    let amounts = part(&columns[2], "bin");
    assert_eq!(amounts[0][..2], [Some("0".into()), Some("500".into())]);
    // Not quite three hours, by periods of 15 minutes.
    let times = part(&columns[3], "bin");
    assert_eq!(times[1][0].as_deref(), Some("2024-01-01 00:15:00"));
}

#[tokio::test]
async fn explores_a_view_by_its_first_rows_and_a_big_table_by_a_sample() {
    let session = connect(false).await;
    let view = exploring(&["demo", "events_by_kind"]);
    let (exploration, columns) = read_exploration(session.as_ref(), &view).await.unwrap();
    assert_eq!(exploration.scope, Scope::First { rows: 1_000_000 });
    assert_eq!(part(&columns[0], "rows")[0][2].as_deref(), Some("3"));

    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS demo.explore_sampled SYNC",
        "DROP TABLE IF EXISTS demo.explore_sorted SYNC",
        "CREATE TABLE demo.explore_sampled (id UInt64, half Float32, minus Nullable(Int64)) ENGINE = MergeTree
            ORDER BY cityHash64(id) SAMPLE BY cityHash64(id)",
        "CREATE TABLE demo.explore_sorted (id UInt64, half Float32) ENGINE = MergeTree ORDER BY id",
        "INSERT INTO demo.explore_sampled SELECT number, number / 2, -number FROM numbers(11000000)",
        "INSERT INTO demo.explore_sorted SELECT number, number / 2 FROM numbers(11000000)",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let sampled = exploring(&["demo", "explore_sampled"]);
    let sampled = read_exploration(session.as_ref(), &sampled).await;
    let sorted = exploring(&["demo", "explore_sorted"]);
    let sorted = read_exploration(session.as_ref(), &sorted).await;
    for table in ["explore_sampled", "explore_sorted"] {
        let sql = format!("DROP TABLE demo.{table} SYNC");
        run(&mut execution, &sql).await.unwrap();
    }

    let (exploration, columns) = sampled.unwrap();
    assert_eq!(exploration.scope, Scope::Sample { rows: 1_000_000 });
    assert_eq!(exploration.total, Some(11_000_000));
    let read: u64 = part(&columns[0], "rows")[0][2]
        .as_ref()
        .unwrap()
        .parse()
        .unwrap();
    assert!((900_000..1_100_000).contains(&read), "{read}");
    assert_eq!(part(&columns[0], "bin").len(), 22);
    let together: f64 = part(&columns[3], "correlation")[0][2]
        .as_ref()
        .unwrap()
        .parse()
        .unwrap();
    assert!(together < -0.999, "{together}");

    let (exploration, columns) = sorted.unwrap();
    assert_eq!(exploration.scope, Scope::First { rows: 1_000_000 });
    assert_eq!(part(&columns[0], "max")[0][0].as_deref(), Some("999999"));
}

#[tokio::test]
async fn copies_every_type_as_sql() {
    let (session, to) = scratch("copied", "AS demo.types").await;
    let from = ["demo", "types"].map(str::to_owned);
    rowdeo_testkit::copy_types(&ClickHouseDriver, session.as_ref(), &from, (&to, "")).await;
    let column = Column {
        name: "s".into(),
        type_name: "String".into(),
    };
    let raw = [vec![Some(r"a\xFF".to_owned())]];
    let refused = rowdeo_core::script::list(&ClickHouseDriver, &[column], &raw);
    assert!(refused.unwrap_err().to_string().contains("raw bytes"));
}

#[tokio::test]
async fn finds_lists_of_values() {
    let types = [
        "Int64",
        "Decimal(20, 2)",
        "Date32",
        "DateTime64(6)",
        "String",
    ];
    let end = "ENGINE = MergeTree ORDER BY id";
    rowdeo_testkit::check_lists(&ClickHouseDriver, "clickhouse", config(false), types, end).await;
}

/// Nothing is declared here: only names suggest links.
#[tokio::test]
async fn follows_relations() {
    let adapt = |sql: &str| match sql.starts_with("CREATE") {
        true => format!("{sql} ENGINE = MergeTree"),
        false => sql.to_owned(),
    };
    let config = config(false);
    rowdeo_testkit::check_relations(&ClickHouseDriver, "clickhouse", config, &["default"], adapt)
        .await;
}

#[tokio::test]
async fn reads_places() {
    let session = connect(true).await;
    let sql =
        "SELECT (1.5, 2)::Point, [(0, 0), (1, 1), (2, 0)]::Ring, [(0, 0), (1, 1)]::LineString,
        [[(0, 0), (4, 0), (4, 4)], [(1, 1), (2, 1), (2, 2)]]::Polygon";
    let texts = [
        "POINT (1.5 2)",
        "POLYGON ((0 0, 1 1, 2 0, 0 0))",
        "LINESTRING (0 0, 1 1)",
        "POLYGON ((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1))",
    ];
    rowdeo_testkit::check_places(&ClickHouseDriver, session.as_ref(), sql, &texts).await;
}

#[tokio::test]
async fn a_query_laid_out_gives_the_same_rows() {
    let queries = [
        "select [1,2][1]  as a, (1,2).1 as b, 'it\\'s  ' as c , `d  e` from (select 1 `d  e`) t",
        "select n,arrayMap(x->x+1,[n])  as m from (select 1 as n) t array join [1,2] as k
            limit 1 by k settings max_threads=1",
        "select a+  1,count( * )  from (select 1 as a) t group by a",
        "select * except (a)  from (select 1 as a,2 as b) t",
    ];
    let session = connect(false).await;
    rowdeo_testkit::check_layout(&ClickHouseDriver, session.as_ref(), &queries).await;
}

#[tokio::test]
async fn shows_definitions() {
    let session = connect(false).await;
    for (name, create, drop) in [
        (
            "def `x`",
            r"CREATE TABLE default.`def \`x\`` (
                id UInt64, a Nullable(String) DEFAULT 'b;', c Enum8('d  e' = 1), d Date)
                ENGINE = MergeTree PARTITION BY id % 2 ORDER BY id TTL d + INTERVAL 1 DAY",
            r"DROP TABLE IF EXISTS default.`def \`x\`` SYNC",
        ),
        (
            "def_view",
            "CREATE VIEW default.def_view AS
                SELECT 1 AS a, count() AS b FROM system.one WHERE dummy = 0",
            "DROP VIEW IF EXISTS default.def_view SYNC",
        ),
    ] {
        let (session, path) = (session.as_ref(), ["default", name]);
        let check = rowdeo_testkit::check_definition;
        let found = check(&ClickHouseDriver, session, &path, create, drop).await;
        assert!(found.lines().count() > 3, "{found}");
    }
}

#[test]
fn lays_out_whole_scripts() {
    for script in [
        include_str!("../../../testdata/clickhouse/init.sql"),
        include_str!("../../../testdata/samples/clickhouse.sql"),
    ] {
        rowdeo_testkit::lay_out(&ClickHouseDriver, script);
    }
}

#[tokio::test]
async fn explains_statements() {
    let (session, path) = scratch(
        "plans",
        "(id UInt64, name String) ENGINE = MergeTree ORDER BY id",
    )
    .await;
    let table = format!(r"default.`{}`", path[1].replace('`', r"\`"));
    let fill = format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b'), (3, 'c')");
    let mut execution = session.open().await.unwrap();
    run(&mut execution, &fill).await.unwrap();
    let config = config(false);
    let plans = rowdeo_testkit::check_plans(
        &ClickHouseDriver,
        "clickhouse",
        config,
        &table,
        "{id:UInt64}",
    )
    .await;
    let [plan] = &*plans else {
        panic!("only estimated");
    };
    // The server weighs nothing, so neither does Rowdeo.
    assert_eq!(plan.weight, None);
    let mut step = &plan.steps[0];
    while let Some(below) = step.steps.first() {
        step = below;
    }
    let index = step
        .facts
        .iter()
        .find(|(name, _)| name == "Index PrimaryKey");
    assert!(index.unwrap().1.contains("Granules: 1 of 1"), "{step:?}");
}

/// Functions belong to the whole server.
#[tokio::test]
async fn edits_and_calls_routines() {
    let name = format!("rou é'\"`]( {}", std::process::id());
    let quoted = |text: &str| text.replace('$', &ClickHouseDriver.quote(&name));
    let made = rowdeo_testkit::Made {
        kind: NodeKind::Function,
        path: &[&name],
        create: &quoted("CREATE FUNCTION $ AS (a, `b c`) -> if(a = `b c`, 'no', 'one')"),
        drop: &quoted("DROP FUNCTION $"),
        call: &quoted("SELECT $(NULL /* a */, NULL /* b c */);\n"),
    };
    rowdeo_testkit::check_routines(&ClickHouseDriver, "clickhouse", config(false), made).await;
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["demo"],
        prefix: "demo.",
        table: "(id Int32, name Nullable(String)) ENGINE = MergeTree ORDER BY id",
    };
    rowdeo_testkit::check_actions(&ClickHouseDriver, "clickhouse", site).await;
}

#[tokio::test]
async fn shows_and_ends_what_runs() {
    let (session, reader) = (connect(false).await, connect(true).await);
    let busy = rowdeo_testkit::Busy {
        hold: &[],
        wait: &["SELECT sleepEachRow(1), 'NAME' FROM numbers(30) SETTINGS max_block_size = 1"],
    };
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_activity(&ClickHouseDriver, "clickhouse", sessions, busy).await;
}

#[tokio::test]
async fn makes_and_drops_accounts() {
    rowdeo_testkit::check_access(rowdeo_testkit::Door {
        driver: &ClickHouseDriver,
        product: "clickhouse",
        config: config(false),
        place: None,
        select: "SELECT id FROM demo.contract",
        table: &["demo", "contract"],
        role: None,
    })
    .await;
}

#[tokio::test]
async fn counts_the_heaviest_statements() {
    let (session, reader) = (connect(false).await, connect(true).await);
    let sql = "SELECT sleep(2) AS NAME";
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_heaviest(&ClickHouseDriver, "clickhouse", sessions, &[], sql, None).await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_migrations(
        &ClickHouseDriver,
        "clickhouse",
        [&*session, &*reader],
        &["demo"],
        "demo.",
        ["Nullable(String)", "Nullable(Int32)", "Nullable(Bool)"],
        " ENGINE = MergeTree ORDER BY tuple()",
    )
    .await;
}

/// Only one of the same kind on the same expression does the same.
#[tokio::test]
async fn checks_the_indexes() {
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_indexes(
        &ClickHouseDriver,
        "clickhouse",
        [&*session, &*reader],
        &["demo"],
        [&[
            "CREATE TABLE demo.child_$ (id Int32, a Int32, b Int32, INDEX a1 a TYPE minmax GRANULARITY 1, INDEX a2 a TYPE minmax GRANULARITY 1, INDEX a3 a TYPE minmax GRANULARITY 4, INDEX a4 a TYPE set(100) GRANULARITY 1, INDEX ab (a, b) TYPE minmax GRANULARITY 1) ENGINE = MergeTree ORDER BY id",
        ], &[
            "DROP TABLE demo.child_$",
        ]],
        &[
            "a2: repeats a1",
        ],
    )
    .await;
}

#[tokio::test]
async fn compares_two_databases() {
    let session = connect(false).await;
    rowdeo_testkit::check_structure(
        &ClickHouseDriver,
        "clickhouse",
        [(&*session, &["$_a"]), (&*session, &["demo"])],
        [&[
            "CREATE DATABASE $_a",
            "CREATE TABLE $_a.a_$ (id Int32, name String DEFAULT 'x') ENGINE = MergeTree ORDER BY id",
            "CREATE TABLE $_a.b_$ (id Int32, k Int32, a Int64 DEFAULT 3, s Nullable(String), z Int32 CODEC(ZSTD(1)), twice Int32 MATERIALIZED id * 2, INDEX by_a a TYPE minmax GRANULARITY 1, CONSTRAINT ck CHECK a > 0) ENGINE = ReplacingMergeTree ORDER BY id",
            "CREATE TABLE $_a.c_$ (id UInt64, at DateTime DEFAULT now()) ENGINE = MergeTree ORDER BY (id, at)",
        ], &[
            "CREATE TABLE demo.a_$ (id Int32, name String DEFAULT 'x') ENGINE = MergeTree ORDER BY id",
            "CREATE TABLE demo.b_$ (id Int32, k Int32, a Int32, old String, INDEX by_old old TYPE set(100) GRANULARITY 1) ENGINE = MergeTree ORDER BY (id, k)",
        ], &[
            "DROP DATABASE $_a",
            "DROP TABLE demo.a_$", "DROP TABLE demo.b_$", "DROP TABLE demo.c_$",
        ]],
        &[
            "b_$ ~column a",
            "b_$ +column s",
            "b_$ +column z !",
            "b_$ +column twice !",
            "b_$ -column old",
            "b_$ ~primary  !",
            "b_$ +check ck",
            "b_$ +index by_a",
            "b_$ -index by_old",
            "b_$ ~options  !",
        ],
    )
    .await;
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["demo"],
        prefix: "demo.",
        table: "(id Int32, name Nullable(String)) ENGINE = MergeTree ORDER BY id",
    };
    rowdeo_testkit::check_design(
        &ClickHouseDriver,
        "clickhouse",
        site,
        ["Int32", "Int64", "Nullable(String)"],
    )
    .await;
}

/// The server would write other values without a word.
#[tokio::test]
async fn refuses_a_type_that_values_do_not_fit_in() {
    let session = connect(false).await;
    let session = &*session;
    let mut execution = session.open().await.unwrap();
    let table = format!("shape_fit_{}", std::process::id());
    for sql in [
        "CREATE TABLE demo.$ (id Int32, n Int32 DEFAULT 3 COMMENT 'it\\'s' CODEC(ZSTD(1)),
            s Nullable(String), d Int32 MATERIALIZED id + 1,
            INDEX both (id, n) TYPE minmax GRANULARITY 2, INDEX low lower(s) TYPE set(10),
            CONSTRAINT more CHECK n > 0, CONSTRAINT sure ASSUME id > 0)
            ENGINE = MergeTree ORDER BY (id, abs(id))",
        "INSERT INTO demo.$ (id, n, s) VALUES (1, 300, NULL), (2, 5, 'x')",
    ] {
        run(&mut execution, &sql.replace('$', &table))
            .await
            .unwrap();
    }
    let path = ["demo".to_owned(), table.clone()];
    let order = async || rowdeo_testkit::order(session, &path).await.unwrap();
    let apply = async |order: &_| {
        rowdeo_testkit::reshape(&ClickHouseDriver, "clickhouse", session, order).await
    };
    let first = order().await;
    let parts = first.draft.parts.iter();
    let parts: Vec<_> = parts
        .map(|p| (&*p.now.name, p.now.fixed.is_some()))
        .collect();
    let expected = [
        ("", true),
        ("more", false),
        ("sure", true),
        ("both", false),
        ("low", true),
    ];
    assert_eq!(parts, expected);
    for (at, type_name) in [(1, "UInt8"), (2, "String"), (2, "LowCardinality(String)")] {
        let mut wanted = order().await;
        wanted.draft.columns[at].now.type_name = type_name.into();
        let refused = apply(&wanted).await.map(drop).unwrap_err().to_string();
        assert!(refused.starts_with("One value of"), "{refused}");
    }
    // One that they fit in, under a new name. The codec and the comment stay.
    let mut wanted = order().await;
    let column = &mut wanted.draft.columns[1].now;
    (column.name, column.type_name) = ("m".into(), "UInt16".into());
    let index = wanted.draft.parts.iter().position(|p| p.now.name == "both");
    wanted.draft.parts.remove(index.unwrap());
    let check = wanted.draft.parts.iter_mut().find(|p| p.now.name == "more");
    check.unwrap().now.expression = "m > 1".into();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_none(), "{done:?} {work:#?}");
    assert!(!work.all_or_nothing);
    let after = order().await.draft.columns;
    assert_eq!(after[1].now.other, first.draft.columns[1].now.other);
    let sql = format!("SELECT toString(groupArray(m)) FROM demo.{table}");
    assert_eq!(
        run(&mut execution, &sql).await.unwrap().1[0][0].as_deref(),
        Some("[300,5]")
    );
    run(&mut execution, &format!("DROP TABLE demo.{table}"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_plan_says_how_a_table_is_read() {
    let columns = "(id UInt64, x UInt64, INDEX by_x x TYPE minmax) ENGINE = MergeTree ORDER BY id";
    let (session, _) = scratch("reads", columns).await;
    let mut execution = session.open().await.unwrap();
    let table = r"default.`edit \`reads`";
    let fill = format!("INSERT INTO {table} SELECT number, number FROM numbers(100000)");
    run(&mut execution, &fill).await.unwrap();
    for (condition, part) in [
        ("id < 5", "1 of 12 granules"),
        ("x < 5", "1 of 12 granules"),
        ("x + id != 1", "12 of 12 granules"),
    ] {
        let sql = format!("SELECT id, x FROM {table} WHERE {condition}");
        let reads = rowdeo_testkit::reads(&*session, &sql, false).await;
        assert_eq!(reads.how, How::Part(part.into()), "{condition}");
    }
}
