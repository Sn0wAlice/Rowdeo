//! Against the real server of testdata/postgres/compose.yml, which must be running.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Action, Batch, Cell, Change, Column, ConnectConfig, Editing, Error, Execution, ExploreQuery,
    NodeKind, READ_ONLY_REFUSAL, Secret, Session, Sort, TableQuery, Tls, action,
    explore::Scope,
    plan::{How, Reads, Weight},
    routine,
};
use rowdeo_postgres::PostgresDriver;
use rowdeo_testkit::{check_filters, check_listen, part, read_exploration, run_with};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

fn config(read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port: 55432,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some("rowdeo".into()),
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    }
}

async fn connect(read_only: bool) -> Arc<dyn Session> {
    rowdeo_testkit::connect(&PostgresDriver, "postgres", config(read_only))
        .await
        .expect("the databases of testdata/postgres/compose.yml must be running")
}

/// Runs one statement to its end.
async fn run(
    execution: &mut Box<dyn Execution>,
    sql: &str,
) -> Result<(Vec<Column>, Vec<Vec<Cell>>, Option<u64>), Error> {
    let columns = execution.start(sql).await?;
    let mut rows = vec![];
    loop {
        let Batch {
            rows: more,
            done,
            affected,
            ..
        } = execution.next_batch(1000).await?;
        rows.extend(more);
        if done {
            return Ok((columns, rows, affected));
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

#[tokio::test]
async fn browses_every_level() {
    use NodeKind::*;
    let session = connect(true).await;
    assert!(session.server_version().starts_with("PostgreSQL 17"));
    let databases = names(&session, &[]).await;
    for name in ["rowdeo", "rowdeo_other"] {
        assert!(databases.contains(&(Database, name.into())));
    }
    let schemas = names(&session, &["rowdeo"]).await;
    let expected = ["Odd \"names\"", "public", "shop"].map(|name| (Schema, name.to_owned()));
    assert_eq!(schemas, expected);
    assert_eq!(
        names(&session, &["rowdeo", "shop"]).await,
        [
            (View, "customer_totals"),
            (Table, "customers"),
            (MaterializedView, "daily_orders"),
            (Table, "orders")
        ]
        .map(|(kind, name)| (kind, name.to_owned()))
    );
    let odd = ["rowdeo", "Odd \"names\"", "select <b>x</b>"];
    assert_eq!(
        names(&session, &odd).await,
        ["a \"b\" c", "Été"].map(|name| (Column, name.to_owned()))
    );
    let path = ["rowdeo", "shop", "orders"].map(str::to_owned);
    let columns = session.introspect(&path).await.unwrap();
    assert_eq!(columns[2].detail.as_deref(), Some("numeric(12,2) not null"));
    let other = names(&session, &["rowdeo_other", "public"]).await;
    assert_eq!(other, [(Table, "notes".to_owned())]);
}

#[tokio::test]
async fn reads_every_type_without_loss() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT * FROM public.types ORDER BY id";
    let (columns, rows, affected) = run(&mut execution, sql).await.unwrap();
    assert_eq!(affected, None);
    let expected = [
        ("id", "int4", "1"),
        ("big", "int8", "9223372036854775807"),
        (
            "num",
            "numeric",
            "123456789012345678901234567890.123456789012345678901234567890",
        ),
        ("dbl", "float8", "0.1"),
        ("flag", "bool", "t"),
        ("txt", "text", "tab\t quote' newline\n é 🦀"),
        ("bin", "bytea", "\\x00ff10"),
        ("uid", "uuid", "3f2504e0-4f89-11d3-9a0c-0305e82c3301"),
        ("js", "json", r#"{"b": 1.10, "a": 12345678901234567890}"#),
        ("jsb", "jsonb", r#"{"a": 12345678901234567890, "b": 1.10}"#),
        ("ints", "int4[]", "{1,NULL,3}"),
        ("texts", "text[]", r#"{"a,b","NULL",NULL,"","\"q\""}"#),
        ("matrix", "int4[]", "{{1,2},{3,4}}"),
        ("day", "date", "2024-02-29"),
        ("ts", "timestamp", "2024-02-29 12:34:56.123456"),
        ("tstz", "timestamptz", "2024-02-29 10:34:56.123456+00"),
        ("span", "interval", "1 year 2 mons 3 days 04:05:06.789"),
        ("ip", "inet", "2001:db8::1/64"),
        (
            "during",
            "tstzrange",
            r#"["2024-01-01 00:00:00+00","2024-02-01 00:00:00+00")"#,
        ),
        ("feeling", "mood", "happy"),
        ("composite", "pair", r#"(1,"a,b")"#),
    ];
    assert_eq!(columns.len(), expected.len());
    for (i, (name, type_name, text)) in expected.into_iter().enumerate() {
        assert_eq!(
            (&*columns[i].name, &*columns[i].type_name),
            (name, type_name)
        );
        assert_eq!(rows[0][i].as_deref(), Some(text), "{name}");
    }
    assert_eq!(rows[1][2].as_deref(), Some("NaN"));
    // An empty text is not NULL.
    assert_eq!(rows[1][5].as_deref(), Some(""));
    assert!(rows[2][1..].iter().all(Option::is_none));
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let session = connect(true).await;
    let write = "INSERT INTO shop.customers (name) VALUES ('escaped')";
    let refused = [
        (write, "25006"),
        ("CREATE TABLE public.escaped (a int)", "25006"),
        ("DROP TABLE shop.orders", "25006"),
        ("SELECT nextval('shop.customers_id_seq')", "25006"),
        ("SET transaction_read_only = off", "25001"),
        ("SET TRANSACTION READ WRITE", "25001"),
        (
            "SELECT set_config('transaction_read_only', 'off', false)",
            "25001",
        ),
        (
            "COMMIT; INSERT INTO shop.customers (name) VALUES ('escaped')",
            "42601",
        ),
        (
            "DO $$ BEGIN COMMIT; INSERT INTO shop.customers (name) VALUES ('escaped'); END $$",
            "2D000",
        ),
    ];
    for (sql, expected) in refused {
        let mut execution = session.open().await.unwrap();
        let error = run(&mut execution, sql).await.unwrap_err();
        assert_eq!(code(error), expected, "{sql}");
    }
    // Allowed by the server, but they must not open the way to the next statement.
    for sql in [
        "SET default_transaction_read_only = off",
        "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        "COMMIT",
        "ROLLBACK",
        "COMMIT AND CHAIN",
    ] {
        let mut execution = session.open().await.unwrap();
        run(&mut execution, sql).await.unwrap();
        let error = run(&mut execution, write).await.unwrap_err();
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
        assert_eq!(code(error), "25006", "{sql}");
    }
    let left = "SELECT count(*) FROM shop.customers WHERE name = 'escaped'";
    assert_eq!(value(&session, left).await.as_deref(), Some("0"));
}

#[tokio::test]
async fn settings_last_for_the_whole_file() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    run(&mut execution, "SET search_path = shop").await.unwrap();
    let sql = "SELECT count(*) FROM customers";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows, [[Some("100".to_owned())]]);
}

#[tokio::test]
async fn writes_when_asked_to() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    // Left out of the shared test data: the table goes away with the connection.
    run(&mut execution, "CREATE TEMP TABLE w (a int)")
        .await
        .unwrap();
    let insert = "INSERT INTO w SELECT generate_series(1, 5)";
    let (_, _, affected) = run(&mut execution, insert).await.unwrap();
    assert_eq!(affected, Some(5));
    // Refused inside a transaction block, so statements run on their own.
    run(&mut execution, "VACUUM w").await.unwrap();
}

#[tokio::test]
async fn values_are_never_part_of_the_sql() {
    let session = connect(false).await;
    let sql = "SELECT :a::int, ':b', x.c FROM (SELECT 1 AS \":c\", 2 AS c) x -- :d";
    assert_eq!(session.parameters(sql), ["a"]);
    let mut execution = session.open().await.unwrap();
    for sql in [
        "CREATE TEMP TABLE w (id int, name text, at timestamptz, big numeric, bits bytea)",
        "SET TIME ZONE 'UTC'",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let evil = "'); DROP TABLE w; --";
    let row = [
        ("id", Some("1")),
        ("name", Some(evil)),
        ("at", Some("2024-02-29 12:00:00.123456+02")),
        ("big", Some("12345678901234567890.123456789")),
        ("bits", Some("\\x00ff")),
        // One value has one type for PostgreSQL, wherever it goes.
        ("no_name", None),
        ("no_date", None),
        ("no_number", None),
        ("no_bits", None),
    ];
    let insert = "INSERT INTO w VALUES (:id, :name, :at, :big, :bits), (2, :no_name, :no_date, :no_number, :no_bits)";
    let (columns, rows) = run_with(&mut execution, insert, &row).await.unwrap();
    assert!(columns.is_empty() && rows.is_empty());
    // As the server prints them, whether a cursor reads them or not.
    let printed = [
        Some("1"),
        Some(evil),
        Some("2024-02-29 10:00:00.123456+00"),
        Some("12345678901234567890.123456789"),
        Some("\\x00ff"),
    ];
    for sql in [
        "SELECT * FROM w WHERE name = :name",
        "UPDATE w SET id = id WHERE name = :name RETURNING *",
        "WITH one AS (SELECT :name AS n) UPDATE w SET id = id FROM one WHERE name = n RETURNING w.*",
    ] {
        let (columns, rows) = run_with(&mut execution, sql, &row).await.unwrap();
        assert_eq!((columns.len(), &*columns[2].type_name), (5, "timestamptz"));
        assert_eq!(rows, [printed.map(|cell| cell.map(str::to_owned))], "{sql}");
    }
    let none = "UPDATE w SET id = id WHERE id = :id + 1 RETURNING name, bits";
    let (_, rows) = run_with(&mut execution, none, &row).await.unwrap();
    assert_eq!(rows, [[None, None]]);
    for sql in [
        "EXPLAIN SELECT * FROM w WHERE id = :id",
        "EXPLAIN (FORMAT JSON) DELETE FROM w WHERE id = :id",
    ] {
        let (_, rows) = run_with(&mut execution, sql, &row).await.unwrap();
        assert!(rows[0][0].as_deref().unwrap().contains("w"), "{sql}");
    }
    // Several times the size of what the cursor fetches at once, and exactly one of them.
    for count in ["2500", "1000", "0"] {
        let sql = "SELECT generate_series(1, :n::int)";
        let (_, rows) = run_with(&mut execution, sql, &[("n", Some(count))])
            .await
            .unwrap();
        assert_eq!(rows.len().to_string(), count);
    }
}

#[tokio::test]
async fn values_leave_transactions_alone() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let one = [("n", Some("1"))];
    run(&mut execution, "CREATE TEMP TABLE w (a int)")
        .await
        .unwrap();
    let count = "SELECT count(*) FROM w";
    // On its own, a statement is kept.
    let insert = "INSERT INTO w VALUES (:n)";
    run_with(&mut execution, insert, &one).await.unwrap();
    run_with(&mut execution, "SELECT :n::int", &one)
        .await
        .unwrap();
    run(&mut execution, "BEGIN").await.unwrap();
    run_with(&mut execution, insert, &one).await.unwrap();
    // Would end the transaction of the user if the cursor took it for its own.
    run_with(&mut execution, "SELECT :n::int", &one)
        .await
        .unwrap();
    assert_eq!(
        run(&mut execution, count).await.unwrap().1,
        [[Some("2".to_owned())]]
    );
    run(&mut execution, "ROLLBACK").await.unwrap();
    assert_eq!(
        run(&mut execution, count).await.unwrap().1,
        [[Some("1".to_owned())]]
    );
}

#[tokio::test]
async fn values_cannot_escape_read_only() {
    let session = connect(true).await;
    let one = [("n", Some("1"))];
    for sql in [
        "INSERT INTO shop.customers (name) VALUES (:n)",
        "DELETE FROM shop.customers WHERE id = :n RETURNING id",
        "SELECT nextval('shop.customers_id_seq') + :n",
    ] {
        let mut execution = session.open().await.unwrap();
        run_with(&mut execution, "SELECT :n::int", &one)
            .await
            .unwrap();
        let error = run_with(&mut execution, sql, &one).await.unwrap_err();
        assert!(
            error.to_string().starts_with(READ_ONLY_REFUSAL),
            "{sql}: {error}"
        );
    }
    let mut execution = session.open().await.unwrap();
    let two = run_with(&mut execution, "SELECT :n::int; SELECT 2", &one).await;
    assert_eq!(code(two.unwrap_err()), "42601");
}

#[tokio::test]
async fn errors_say_their_line() {
    let session = connect(true).await;
    let line = |error: Error| match error {
        Error::Server { line, .. } => line,
        other => panic!("{other}"),
    };
    for (sql, expected) in [
        ("SELECT 'é🦀',\n 1,\n nope", Some(3)),
        ("SELECT 1\nFORM t WHERE :n = 1", Some(2)),
        ("SELECT 1 / 0", None),
    ] {
        let mut execution = session.open().await.unwrap();
        let error = match sql.contains(":n") {
            true => run_with(&mut execution, sql, &[("n", None)])
                .await
                .map(drop),
            false => run(&mut execution, sql).await.map(drop),
        };
        assert_eq!(line(error.unwrap_err()), expected, "{sql}");
    }
}

#[tokio::test]
async fn cancel_stops_the_query_on_the_server() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let canceller = execution.canceller();
    let running = "SELECT count(*) FROM pg_stat_activity
        WHERE state = 'active' AND query LIKE 'SELECT /* cancel me */%'";
    let query = tokio::spawn(async move {
        let sql = "SELECT /* cancel me */ count(*) FROM generate_series(1, 1000000000000)";
        let error = run(&mut execution, sql).await.unwrap_err();
        (error, execution)
    });
    timeout(Duration::from_secs(10), async {
        while value(&session, running).await.as_deref() != Some("1") {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the query never started");
    canceller.cancel().await.unwrap();
    // The connection is still open: it is not its closing that stopped the query.
    let (error, _execution) = timeout(Duration::from_secs(5), query)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code(error), "57014");
    assert_eq!(value(&session, running).await.as_deref(), Some("0"));
}

#[tokio::test]
async fn an_idle_reader_blocks_the_server_and_dropping_it_frees_it() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT /* slow reader */ * FROM public.million";
    execution.start(sql).await.unwrap();
    let batch = execution.next_batch(10).await.unwrap();
    assert_eq!((batch.rows.len(), batch.done), (10, false));
    let state = "SELECT coalesce(max(wait_event), 'gone') FROM pg_stat_activity
        WHERE query LIKE 'SELECT /* slow reader */%'";
    timeout(Duration::from_secs(10), async {
        while value(&session, state).await.as_deref() != Some("ClientWrite") {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the server does not wait for the reader");
    drop(execution);
    timeout(Duration::from_secs(5), async {
        while value(&session, state).await.as_deref() != Some("gone") {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the server is still sending rows");
}

#[tokio::test]
async fn reads_a_million_rows() {
    let session = connect(true).await;
    let mut execution = session.open().await.unwrap();
    execution
        .start("SELECT * FROM public.million")
        .await
        .unwrap();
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
    let error = rowdeo_testkit::connect(&PostgresDriver, "postgres", wrong)
        .await
        .err()
        .unwrap();
    assert!(!error.to_string().contains("hunter2"));
    assert_eq!(code(error), "28P01");
    // This server has no TLS: falling back to plaintext would leak the password.
    let mut secure = config(true);
    secure.tls = Tls::Verify;
    let error = rowdeo_testkit::connect(&PostgresDriver, "postgres", secure)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("TLS"), "{error}");
}

#[tokio::test]
async fn untrusted_certificates_are_refused() {
    let key = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![key.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // The SSLRequest message, answered by "yes".
        stream.read_exact(&mut [0; 8]).await.unwrap();
        stream.write_all(b"S").await.unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
        acceptor.accept(stream).await.is_ok()
    });
    let mut secure = config(true);
    (secure.host, secure.port, secure.tls) = ("localhost".into(), port, Tls::Verify);
    let error = rowdeo_testkit::connect(&PostgresDriver, "postgres", secure)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("certificate"), "{error}");
    assert!(!accepted.await.unwrap());
}

async fn table(session: &Arc<dyn Session>, query: &TableQuery) -> Result<Vec<Vec<Cell>>, Error> {
    let (mut execution, statement) = session.open_table(query).await?;
    Ok(run(&mut execution, &statement).await?.1)
}

fn table_query(path: [&str; 3]) -> TableQuery {
    TableQuery {
        path: path.map(str::to_owned).to_vec(),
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
    let mut query = table_query(["rowdeo", "shop", "orders"]);
    query.offset = 2;
    // By primary key, though nothing asked for an order.
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["3", "4"]);
    query.sort = Some(Sort {
        column: "customer_id".into(),
        descending: true,
    });
    query.filter = "id > 100 -- not the first ones".into();
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["399", "499"]);
    // Another database than the one of the connection, then names to escape.
    let other = table_query(["rowdeo_other", "public", "notes"]);
    assert_eq!(table(&session, &other).await.unwrap().len(), 1);
    let mut odd = table_query(["rowdeo", "Odd \"names\"", "select <b>x</b>"]);
    odd.sort = Some(Sort {
        column: "a \"b\" c".into(),
        descending: false,
    });
    assert_eq!(table(&session, &odd).await.unwrap().len(), 1);
}

#[tokio::test]
async fn pages_follow_each_other_without_a_key() {
    let session = connect(true).await;
    // Another reader in the middle of the table: a plain scan would start from there.
    let mut other = session.open().await.unwrap();
    let sql = "SELECT * FROM public.million";
    other.start(sql).await.unwrap();
    other.next_batch(5000).await.unwrap();
    let mut query = table_query(["rowdeo", "public", "million"]);
    for (offset, expected) in [
        (0, ["1", "2"]),
        (2, ["3", "4"]),
        (500_000, ["500001", "500002"]),
    ] {
        query.offset = offset;
        let rows = table(&session, &query).await.unwrap();
        assert_eq!(first_cells(&rows), expected);
    }
}

#[tokio::test]
async fn a_filter_cannot_add_a_statement() {
    let session = connect(false).await;
    let mut query = table_query(["rowdeo", "shop", "orders"]);
    query.filter = "true); DELETE FROM shop.orders WHERE (true".into();
    assert_eq!(code(table(&session, &query).await.unwrap_err()), "42601");
    let count = value(&session, "SELECT count(*) FROM shop.orders").await;
    assert_eq!(count.as_deref(), Some("1000"));
}

#[tokio::test]
async fn shows_the_size_of_tables() {
    let session = connect(true).await;
    let path = ["rowdeo", "shop"].map(str::to_owned);
    let nodes = session.introspect(&path).await.unwrap();
    let detail = |name| {
        nodes
            .iter()
            .find(|n| n.name == name)
            .unwrap()
            .detail
            .clone()
    };
    assert!(detail("orders").unwrap().starts_with("1K rows, "));
    assert_eq!(detail("customer_totals"), None);
}

/// A table of its own for each test, in a database the other tests do not look at.
async fn scratch(name: &str, columns: &str) -> (Arc<dyn Session>, Vec<String>) {
    let config = ConnectConfig {
        database: Some("postgres".into()),
        ..config(false)
    };
    let session = rowdeo_testkit::connect(&PostgresDriver, "postgres", config)
        .await
        .unwrap();
    let mut execution = session.open().await.unwrap();
    let table = format!(r#""edit ""{name}""#);
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} ({columns})"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    let path = ["postgres", "public", &format!("edit \"{name}")];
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
    let (columns, rows, _) = run(&mut execution, &sql).await.unwrap();
    let named = |row: Vec<Cell>| columns.iter().map(|c| c.name.clone()).zip(row).collect();
    rows.into_iter().map(named).collect()
}

fn values(values: &[(&str, Option<&str>)]) -> Vec<(String, Cell)> {
    let owned = |(name, value): &(&str, Option<&str>)| (name.to_string(), value.map(str::to_owned));
    values.iter().map(owned).collect()
}

#[tokio::test]
async fn edits_rows_and_shows_the_sql_first() {
    let columns = r#"id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        "it's" varchar(8) DEFAULT 'new', n numeric(5, 2)"#;
    let (session, path) = scratch("rows", columns).await;
    let editing = session.editing(&path).await.unwrap();
    assert!(editing.insert);
    assert_eq!(editing.key, ["id"]);
    assert_eq!(editing.automatic, ["id"]);

    let insert = |v: &[(&str, Option<&str>)]| Change::Insert { values: values(v) };
    let added = [
        insert(&[("it's", Some(r"a'b\")), ("n", Some("1.5"))]),
        insert(&[("it's", None)]),
        insert(&[]),
    ];
    assert_eq!(session.apply(&path, &added).await.unwrap().count, 3);
    let rows = all(&session, &path).await;
    let first = [
        ("id", Some("1")),
        ("it's", Some(r"a'b\")),
        ("n", Some("1.50")),
    ];
    assert_eq!(rows[0], values(&first));
    assert_eq!(rows[1][1].1, None);
    assert_eq!(rows[2][1].1.as_deref(), Some("new"));

    let changes = [
        Change::Delete {
            row: rows[2].clone(),
        },
        Change::Update {
            row: rows[0].clone(),
            values: values(&[("it's", Some("'); --")), ("n", None)]),
        },
    ];
    let sql = session.preview(&path, &changes).await.unwrap();
    assert_eq!(
        sql,
        r#"BEGIN;
DELETE FROM "public"."edit ""rows" WHERE "id" = '3';
UPDATE "public"."edit ""rows" SET "it's" = '''); --', "n" = NULL WHERE "id" = '1';
COMMIT;
"#
    );
    let unchanged = all(&session, &path).await;
    assert_eq!(unchanged, rows, "the review writes nothing");
    session.apply(&path, &changes).await.unwrap();
    let after = all(&session, &path).await;
    assert_eq!(after.len(), 2);
    let first = [("id", Some("1")), ("it's", Some("'); --")), ("n", None)];
    assert_eq!(after[0], values(&first));
}

#[tokio::test]
async fn a_failed_change_undoes_the_others() {
    let (session, path) = scratch("undo", "id int PRIMARY KEY, name varchar(3)").await;
    let insert = |id, name| Change::Insert {
        values: values(&[("id", Some(id)), ("name", name)]),
    };
    session.apply(&path, &[insert("1", None)]).await.unwrap();
    let before = all(&session, &path).await;
    let rename = |to| Change::Update {
        row: before[0].clone(),
        values: values(&[("name", Some(to))]),
    };
    // Too long, not a number, and already there.
    for (bad, expected) in [
        (insert("2", Some("long")), "22001"),
        (insert("x", None), "22P02"),
        (insert("1", None), "23505"),
    ] {
        let changes = [rename("a"), bad];
        let error = session.apply(&path, &changes).await.unwrap_err();
        assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
        assert_eq!(code(error), expected);
        assert_eq!(all(&session, &path).await, before);
    }
    // Somebody else was faster.
    session.apply(&path, &[rename("b")]).await.unwrap();
    let delete = Change::Delete {
        row: before[0].clone(),
    };
    for late in [rename("c"), delete] {
        let changes = [insert("5", None), late];
        let error = session.apply(&path, &changes).await.unwrap_err();
        assert!(error.to_string().contains("changed or deleted"), "{error}");
        assert_eq!(all(&session, &path).await.len(), 1);
    }
}

#[tokio::test]
async fn edits_rows_of_every_type() {
    let columns = r#"id int PRIMARY KEY, flag boolean, code char(5), js json, x xml, bits bit(3),
        at timestamptz, bin bytea, texts text[], spot point, during tstzrange, dbl float8,
        span interval, cash money, kind pg_catalog."char", empty text,
        long text GENERATED ALWAYS AS (empty || 'x') STORED"#;
    let (session, path) = scratch("types", columns).await;
    let row = values(&[
        ("id", Some("1")),
        ("flag", Some("t")),
        ("code", Some("ab   ")),
        ("js", Some(r#"{"b": 1.10,  "a": 1}"#)),
        ("x", Some("<a>é</a>")),
        ("bits", Some("101")),
        ("at", Some("2024-02-29 10:34:56.123456+00")),
        ("bin", Some(r"\x00ff10")),
        ("texts", Some(r#"{"a,b","NULL",NULL,"","\"q\""}"#)),
        ("spot", Some("(1.5,-2)")),
        ("during", Some(r#"["2024-01-01 00:00:00+00",)"#)),
        ("dbl", Some("0.30000000000000004")),
        ("span", Some("1 year 2 mons 3 days 04:05:06.789")),
        ("cash", Some("$1,234.50")),
        ("kind", Some("r")),
        ("empty", Some("")),
    ]);
    let insert = Change::Insert {
        values: row.clone(),
    };
    session.apply(&path, &[insert]).await.unwrap();
    let read = all(&session, &path).await.remove(0);
    assert_eq!(read[..16], row);
    // Every column takes part in the check that the row is still the same.
    let update = Change::Update {
        row: read,
        values: values(&[("flag", None), ("empty", Some("y"))]),
    };
    session.apply(&path, &[update]).await.unwrap();
    let row = all(&session, &path).await.remove(0);
    assert_eq!((&row[1].1, row[16].1.as_deref()), (&None, Some("yx")));
    session
        .apply(&path, &[Change::Delete { row }])
        .await
        .unwrap();
    assert!(all(&session, &path).await.is_empty());
    let automatic = session.editing(&path).await.unwrap().automatic;
    assert_eq!(automatic, ["long"]);
}

#[tokio::test]
async fn refuses_edits_where_it_must() {
    let table = ["rowdeo", "shop", "customers"].map(str::to_owned);
    let view = ["rowdeo", "shop", "customer_totals"].map(str::to_owned);
    let no_key = ["rowdeo", "public", "million"].map(str::to_owned);
    let read_only = connect(true).await;
    let editing = read_only.editing(&table).await.unwrap();
    assert_eq!(editing, Editing::default());
    let insert = Change::Insert {
        values: values(&[("name", Some("x"))]),
    };
    let error = read_only.apply(&table, &[insert]).await.unwrap_err();
    assert_eq!(code(error), "25006");

    let session = connect(false).await;
    let editing = session.editing(&view).await.unwrap();
    assert_eq!(editing, Editing::default());
    let editing = session.editing(&no_key).await.unwrap();
    assert!(editing.insert && editing.key.is_empty());
    let delete = Change::Delete {
        row: values(&[("id", Some("1"))]),
    };
    let error = session.apply(&no_key, &[delete]).await.unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)));
}

#[tokio::test]
async fn keeps_the_common_contract() {
    rowdeo_testkit::check(rowdeo_testkit::Sample {
        driver: &PostgresDriver,
        product: "postgres",
        config: config(false),
        table: &["rowdeo", "public", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some("SELECT pg_sleep(30)"),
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
    for path in [
        ["rowdeo", "public", "types"],
        ["rowdeo", "Odd \"names\"", "select <b>x</b>"],
        ["rowdeo", "shop", "orders"],
        ["rowdeo", "shop", "daily_orders"],
        ["rowdeo", "shop", "customers"],
    ] {
        let query = exploring(&path);
        let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
        assert_eq!(exploration.scope, Scope::Whole);
        for parts in &columns[..exploration.columns.len()] {
            check_filters(session.as_ref(), &query.path, parts).await;
        }
    }
    let query = exploring(&["rowdeo", "public", "types"]);
    let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    let column = |name: &str| {
        let index = exploration.columns.iter().position(|c| c.name == name);
        &columns[index.unwrap()]
    };
    assert_eq!(part(column("js"), "filled")[0][2].as_deref(), Some("2"));
    assert_eq!(
        part(column("dbl"), "min")[0][0].as_deref(),
        Some("-Infinity")
    );
    assert_eq!(
        part(column("day"), "max")[0][0].as_deref(),
        Some("infinity")
    );
    assert!(part(column("dbl"), "mean").is_empty());
}

#[tokio::test]
async fn explores_dates_by_calendar_and_numbers_by_round_steps() {
    let session = connect(true).await;
    let query = exploring(&["rowdeo", "shop", "orders"]);
    let (_, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    let amounts = part(&columns[2], "bin");
    assert_eq!(amounts[0][..2], [Some("0".into()), Some("50".into())]);
    // 42 days, by periods of two days.
    let days = part(&columns[3], "bin");
    assert!(
        days.iter()
            .all(|bin| bin[0].as_ref().unwrap().ends_with(" 00:00:00"))
    );
    assert!((20..=31).contains(&days.len()), "{days:?}");
    assert_eq!(columns.len(), 4, "identifiers were compared");
}

#[tokio::test]
async fn explores_a_view_by_its_first_rows_and_a_big_table_by_a_sample() {
    let session = connect(false).await;
    let view = exploring(&["rowdeo", "shop", "customer_totals"]);
    let (exploration, columns) = read_exploration(session.as_ref(), &view).await.unwrap();
    assert_eq!(exploration.scope, Scope::First { rows: 100_000 });
    assert_eq!(exploration.total, None);
    assert_eq!(part(&columns[0], "rows")[0][2].as_deref(), Some("100"));

    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS public.explore_big",
        "CREATE TABLE public.explore_big (id bigint, half float8, at date, minus numeric) PARTITION BY RANGE (id)",
        "CREATE TABLE public.explore_big_1 PARTITION OF public.explore_big FOR VALUES FROM (0) TO (700000)",
        "CREATE TABLE public.explore_big_2 PARTITION OF public.explore_big FOR VALUES FROM (700000) TO (9000000)",
        "INSERT INTO public.explore_big SELECT i, i / 2.0, date '2000-01-01' + i / 1000, -i FROM generate_series(1, 1500000) i",
        "ANALYZE public.explore_big",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let mut query = exploring(&["rowdeo", "public", "explore_big"]);
    let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    query.whole = true;
    let whole = session.explore(&query).await.unwrap().1;
    run(&mut execution, "DROP TABLE public.explore_big")
        .await
        .unwrap();

    assert_eq!(whole.scope, Scope::Whole);
    assert_eq!(exploration.scope, Scope::Sample { rows: 100_000 });
    let total = exploration.total.unwrap();
    assert!((1_400_000..1_600_000).contains(&total), "{total}");
    let rows = |parts| part(parts, "rows")[0][2].clone().unwrap();
    let read: u64 = rows(&columns[0]).parse().unwrap();
    assert!((50_000..150_000).contains(&read), "{read}");
    assert!(
        columns[..3]
            .iter()
            .all(|parts| rows(parts) == read.to_string())
    );
    let together = part(&columns[4], "correlation");
    assert_eq!(
        together[0][..3],
        [Some("half".into()), Some("minus".into()), Some("-1".into())]
    );
    // From both ends of the table.
    let bins = part(&columns[0], "bin");
    assert!(
        bins.len() >= 10 && bins[0][0].as_deref() == Some("0"),
        "{bins:?}"
    );
    assert_eq!(bins.last().unwrap()[1].as_deref(), Some("1500000"));
}

#[tokio::test]
async fn finds_columns_that_move_together() {
    let session = connect(true).await;
    let mut query = exploring(&["rowdeo", "shop", "customer_totals"]);
    let (_, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    // As many orders for everybody: nothing to compare.
    assert!(columns[4].is_empty(), "{:?}", columns[4]);
    query.path = ["rowdeo", "public", "million"].map(Into::into).to_vec();
    let (exploration, columns) = read_exploration(session.as_ref(), &query).await.unwrap();
    assert_eq!(exploration.scope, Scope::Whole);
    assert_eq!(columns.len(), 4, "one number is not a pair");
    assert_eq!(
        part(&columns[1], "distinct")[0][2].as_deref(),
        Some("1000000")
    );
}

#[tokio::test]
async fn copies_every_type_as_sql() {
    let session = connect(false).await;
    let [from, to] =
        ["types", "copied types"].map(|name| ["rowdeo", "public", name].map(str::to_owned));
    let create = r#"DROP TABLE IF EXISTS "copied types";
        CREATE TABLE "copied types" (LIKE types INCLUDING ALL)"#;
    rowdeo_testkit::copy_types(&PostgresDriver, session.as_ref(), &from, (&to, create)).await;

    // The server fills `twice` itself, and asks for special words to write `id`.
    let [from, to] =
        ["copied from", "copied to"].map(|name| ["rowdeo", "public", name].map(str::to_owned));
    let create = r#"DROP TABLE IF EXISTS "copied from", "copied to";
        CREATE TABLE "copied from" (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, n real,
            twice real GENERATED ALWAYS AS (n * 2) STORED);
        INSERT INTO "copied from" (n) VALUES (0.1), (NULL), ('NaN');
        CREATE TABLE "copied to" (LIKE "copied from" INCLUDING ALL)"#;
    rowdeo_testkit::copy_types(&PostgresDriver, session.as_ref(), &from, (&to, create)).await;
    let mut execution = session.open().await.unwrap();
    let drop = r#"DROP TABLE "copied types", "copied from", "copied to""#;
    run(&mut execution, drop).await.unwrap();
}

#[tokio::test]
async fn finds_lists_of_values() {
    let types = ["bigint", "numeric(20, 2)", "date", "timestamptz", "text"];
    rowdeo_testkit::check_lists(&PostgresDriver, "postgres", config(false), types, "").await;
}

#[tokio::test]
async fn follows_relations() {
    let parent = ["rowdeo", "public"];
    let create = str::to_owned;
    rowdeo_testkit::check_relations(&PostgresDriver, "postgres", config(false), &parent, create)
        .await;
}

/// A key between schemas is seen from both, and a partition does not repeat those of its parent.
#[tokio::test]
async fn follows_relations_out_of_the_schema() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let drop = "DROP TABLE IF EXISTS public.nav_visits";
    for sql in [
        drop,
        "CREATE TABLE public.nav_visits (day int, visitor bigint REFERENCES shop.customers)
            PARTITION BY RANGE (day)",
        "CREATE TABLE public.nav_visits_1 PARTITION OF public.nav_visits FOR VALUES FROM (0) TO (9)",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let path = |schema: &str, table: &str| ["rowdeo", schema, table].map(str::to_owned);
    let visits = session.relations(&path("public", "nav_visits")).await;
    let customers = session.relations(&path("shop", "customers")).await;
    run(&mut execution, drop).await.unwrap();
    let [out] = &visits.unwrap()[..] else {
        panic!("one key was declared");
    };
    assert_eq!(out.path, path("shop", "customers"));
    assert_eq!((&*out.columns[0], &*out.others[0]), ("visitor", "id"));
    let customers = customers.unwrap();
    let from: Vec<_> = customers
        .iter()
        .map(|relation| &*relation.path[2])
        .collect();
    assert_eq!(from, ["nav_visits", "orders"]);
    assert!(customers.iter().all(|r| r.incoming && !r.guessed));
    // A view declares nothing, and nothing refers to it.
    let view = session.relations(&path("shop", "customer_totals")).await;
    assert!(view.unwrap().iter().all(|r| r.guessed && !r.incoming));
}

#[tokio::test]
async fn reads_places() {
    let session = connect(true).await;
    let sql = "SELECT point(1.5, 2), lseg '[(0,0),(1,1)]', path '[(0,0),(1,1),(2,0)]',
        path '((0,0),(1,1),(2,0))', polygon '((0,0),(1,1),(2,0))', box '((0,0),(2,1))'";
    let texts = [
        "POINT (1.5 2)",
        "LINESTRING (0 0, 1 1)",
        "LINESTRING (0 0, 1 1, 2 0)",
        "POLYGON ((0 0, 1 1, 2 0, 0 0))",
        "POLYGON ((0 0, 1 1, 2 0, 0 0))",
        "POLYGON ((0 0, 2 0, 2 1, 0 1, 0 0))",
    ];
    rowdeo_testkit::check_places(&PostgresDriver, session.as_ref(), sql, &texts).await;
}

#[tokio::test]
async fn listens_to_channels() {
    let path = ["rowdeo".to_owned()];
    // Messages can be sent from a read-only connection too: they write nothing.
    for read_only in [true, false] {
        let session = connect(read_only).await;
        let notify = |channel: &str, text: &str| format!("SELECT pg_notify('{channel}', '{text}')");
        check_listen(session.as_ref(), &path, notify).await;
    }
    let session = connect(false).await;
    let refused = session.listen(&path, &["é".repeat(32)]).await.err();
    let refused = refused.unwrap().to_string();
    assert!(refused.contains("63 bytes"), "{refused}");
    assert!(session.listen(&path, &[]).await.is_err());
}

#[tokio::test]
async fn a_slow_listener_loses_the_oldest_messages_only() {
    let session = connect(true).await;
    let channels = ["rowdeo_flood".to_owned()];
    let mut listening = session.listen(&["rowdeo".into()], &channels).await.unwrap();
    // The texts differ: the server sends equal ones of a transaction once.
    let flood = "SELECT count(pg_notify('rowdeo_flood', i::text)) FROM generate_series(1, 5010) i";
    assert_eq!(value(&session, flood).await.unwrap(), "5010");
    sleep(Duration::from_secs(2)).await;
    let mut rows = vec![];
    while rows.len() < 5000 {
        let batch = timeout(Duration::from_secs(10), listening.next_batch(1000)).await;
        rows.extend(batch.unwrap().unwrap().rows);
    }
    assert_eq!(rows.len(), 5000);
    assert_eq!(rows[0][0].as_deref(), Some("11"));
    assert_eq!(rows[4999][2].as_deref(), Some("5010"));
}

#[tokio::test]
async fn listening_ends_on_both_sides() {
    let session = connect(true).await;
    // Alone in this database, so that the test finds its connection.
    let (path, channels) = (["postgres".to_owned()], ["rowdeo_ends".to_owned()]);
    let listeners = "FROM pg_stat_activity WHERE datname = 'postgres' AND query = 'SELECT pg_listening_channels()'";
    let count = format!("SELECT count(*) {listeners}");

    let mut listening = session.listen(&path, &channels).await.unwrap();
    assert_eq!(value(&session, &count).await.unwrap(), "1");
    value(
        &session,
        &format!("SELECT pg_terminate_backend(pid) {listeners}"),
    )
    .await;
    // The reason is the one of the server.
    let ended = timeout(Duration::from_secs(10), listening.next_batch(10)).await;
    assert_eq!(code(ended.unwrap().unwrap_err()), "57P01");

    drop(session.listen(&path, &channels).await.unwrap());
    let mut left = String::new();
    for _ in 0..50 {
        left = value(&session, &count).await.unwrap();
        if left == "0" {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(left, "0");
}

#[tokio::test]
async fn an_error_in_a_query_with_values_leaves_a_transaction_to_roll_back() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    execution.begin().await.unwrap();
    // The cursor fails while it is read.
    let sql = "SELECT 1 / (1500 - i) FROM generate_series(1, 2000) i WHERE i > :a::int";
    let failed = rowdeo_testkit::run_with(&mut execution, sql, &[("a", Some("0"))]).await;
    assert!(failed.is_err());
    let state = execution.transaction().await.unwrap();
    assert_eq!(state, rowdeo_core::Transaction::Failed);
    // As the user may write it.
    rowdeo_testkit::run(&mut execution, "ROLLBACK")
        .await
        .unwrap();
    let state = execution.transaction().await.unwrap();
    assert_eq!(state, rowdeo_core::Transaction::None);
}

#[tokio::test]
async fn a_query_laid_out_gives_the_same_rows() {
    let queries = [
        "select 'a'\n   'b',  1 - -1,  $$ a  b $$, E'\\'  a'",
        "select a[1 :2],  a @> array[1]  from (select array[1,2,3] a) t where a[1]=1",
        r#"select '{"a":  1}'::jsonb->>'a',  1<>2, 3!= -4 , ':a  :b'"#,
        "select extract(year  from date '2024-01-01'),  1 is distinct  from 2",
        "select sum(n) over (partition by n%2 order by n rows between 1 preceding and current row)
            from generate_series(1,5) n where n between 1 and 4  and not n=3",
    ];
    let session = connect(true).await;
    rowdeo_testkit::check_layout(&PostgresDriver, session.as_ref(), &queries).await;
}

#[tokio::test]
async fn shows_definitions() {
    let session = connect(false).await;
    let check = async |name: &str, create: &str, drop: &str| {
        let path = ["rowdeo", "public", name];
        rowdeo_testkit::check_definition(&PostgresDriver, session.as_ref(), &path, create, drop)
            .await
    };
    let mut execution = session.open().await.unwrap();
    let parents =
        "CREATE UNLOGGED TABLE IF NOT EXISTS def_parents (a int, b text, PRIMARY KEY (a, b))";
    run(&mut execution, parents).await.unwrap();
    let table = r#"
        CREATE UNLOGGED TABLE "Def ""x""" (
            id bigint GENERATED BY DEFAULT AS IDENTITY,
            "Full Name" varchar(20) COLLATE "C" DEFAULT 'a''b' NOT NULL,
            twice bigint GENERATED ALWAYS AS (id * 2) STORED,
            parent int, code text, price numeric(10, 2)[],
            PRIMARY KEY (id), UNIQUE (code, parent), CHECK (id > 0),
            FOREIGN KEY (parent, code) REFERENCES def_parents ON DELETE SET NULL
        ) WITH (fillfactor = 70);
        CREATE UNIQUE INDEX def_name ON "Def ""x""" (lower("Full Name")) WHERE id > 5;"#;
    let drop = r#"DROP TABLE IF EXISTS "Def ""x""""#;
    let found = check(r#"Def "x""#, table, drop).await;
    run(&mut execution, "DROP TABLE def_parents").await.unwrap();
    for part in [
        "UNLOGGED",
        "COLLATE",
        "STORED",
        "ON DELETE SET NULL",
        "fillfactor",
        "WHERE",
    ] {
        assert!(found.contains(part), "{part}: {found}");
    }
    let drop = "DROP VIEW IF EXISTS def_view";
    let view = "CREATE VIEW def_view WITH (security_barrier = true) AS SELECT 1 AS a, 'b;' AS b";
    check("def_view", view, drop).await;
    let drop = "DROP MATERIALIZED VIEW IF EXISTS def_kept";
    let view = "CREATE MATERIALIZED VIEW def_kept AS SELECT 1 AS a;
        CREATE INDEX def_kept_a ON def_kept (a)";
    check("def_kept", view, drop).await;
    let drop = "DROP TABLE IF EXISTS def_parts";
    let table = "CREATE TABLE def_parts (a int NOT NULL, b text) PARTITION BY RANGE (a)";
    check("def_parts", table, drop).await;
    let gone = ["rowdeo", "public", "def_parts"].map(str::to_owned);
    assert_eq!(session.definition(&gone).await.unwrap(), None);
}

#[test]
fn lays_out_whole_scripts() {
    let script = "-- 🦀 first\n  select 'é🦀',1; select 2 -- last\n;\n\nselect  $$ a;\n b $$";
    let expected = "-- 🦀 first\nSELECT 'é🦀', 1; SELECT 2 -- last\n;\n\nSELECT $$ a;\n b $$";
    let laid = rowdeo_testkit::lay_out(&PostgresDriver, script);
    // Never the case.
    assert_eq!(laid, expected.replace("SELECT", "select"));
    for script in [
        include_str!("../../../testdata/postgres/init.sql"),
        include_str!("../../../testdata/samples/postgres.sql"),
        include_str!("../../../testdata/samples/postgres-heavy.sql"),
    ] {
        rowdeo_testkit::lay_out(&PostgresDriver, script);
    }
}

#[tokio::test]
async fn explains_statements() {
    let (session, path) = scratch("plans", "id bigint, name text").await;
    let table = format!(r#""{}""#, path[2].replace('"', "\"\""));
    let fill = format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b'), (3, 'c')");
    let mut execution = session.open().await.unwrap();
    run(&mut execution, &fill).await.unwrap();
    let config = ConnectConfig {
        database: Some("postgres".into()),
        ..config(false)
    };
    let plans =
        rowdeo_testkit::check_plans(&PostgresDriver, "postgres", config, &table, ":id").await;
    let [estimated, measured] = &*plans else {
        panic!("both kinds");
    };
    assert_eq!(estimated.weight, Some(Weight::Cost));
    assert_eq!(measured.weight, Some(Weight::Time));
    assert_eq!(measured.steps[0].rows, Some(2.0));
    assert!(
        measured
            .facts
            .iter()
            .any(|(name, _)| name == "Execution Time")
    );
}

#[tokio::test]
async fn edits_and_calls_routines() {
    let id = std::process::id();
    for (kind, types, create, drop, call) in [
        // An overload, whose name needs quotes, with a value that its types decide.
        (
            NodeKind::Function,
            "",
            r#"CREATE FUNCTION public."$"() RETURNS text LANGUAGE sql AS 'SELECT ''one'' '"#,
            r#"DROP FUNCTION public."$"()"#,
            "SELECT * FROM \"public\".\"$\"();\n",
        ),
        // The body holds a `;`, and a default value looks like a statement.
        (
            NodeKind::Function,
            "integer, text",
            r#"CREATE FUNCTION public."$"(a int DEFAULT 1, b text DEFAULT E'x;\n drop') RETURNS text
                BEGIN ATOMIC SELECT 1; SELECT 'one'; END"#,
            r#"DROP FUNCTION public."$"(int, text)"#,
            "-- Left out, with their default values: a integer, b text\nSELECT * FROM \"public\".\"$\"();\n",
        ),
        (
            NodeKind::Procedure,
            "text",
            r#"CREATE PROCEDURE public."$"(OUT a text) LANGUAGE plpgsql AS 'BEGIN a := ''one''; END'"#,
            r#"DROP PROCEDURE public."$""#,
            "CALL \"public\".\"$\"(NULL);\n",
        ),
    ] {
        // Those that are made at the same time must not be overloads: one call would fit two.
        let base = format!("rou é'\"`]({kind:?}{}{id}", types.len());
        let quoted = |text: &str| text.replace('$', &base.replace('"', "\"\""));
        // A procedure says what it gives back in its types since PostgreSQL 14.
        let types = if kind == NodeKind::Procedure {
            ""
        } else {
            types
        };
        let named = format!("{base}({types})");
        let made = rowdeo_testkit::Made {
            kind,
            path: &["rowdeo", "public", &named],
            create: &quoted(create),
            drop: &quoted(drop),
            call: &quoted(call),
        };
        rowdeo_testkit::check_routines(&PostgresDriver, "postgres", config(false), made).await;
    }
}

/// Only the server knows which function a text makes.
#[tokio::test]
async fn never_changes_another_overload() {
    let session = connect(false).await;
    let session = &*session;
    let name = format!("overload_{}", std::process::id());
    let mut execution = session.open().await.unwrap();
    let mut write = async |sql: &str| {
        rowdeo_core::finish(&mut *execution, &sql.replace('$', &name))
            .await
            .unwrap();
    };
    for sql in [
        "CREATE FUNCTION public.$(a int, VARIADIC b text[]) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION public.$(a text) RETURNS int LANGUAGE sql AS 'SELECT 2'",
        "CREATE FUNCTION public.$t() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        "CREATE FUNCTION public.$r(a anyelement) RETURNS record LANGUAGE sql AS 'SELECT 1, 2'",
        "CREATE PROCEDURE public.$p(INOUT a int, b int DEFAULT 1) LANGUAGE sql AS 'SELECT a'",
    ] {
        write(sql).await;
    }
    let path = |named: String| ["rowdeo", "public", &named].map(str::to_owned);
    let function = NodeKind::Function;
    let (first, other) = (
        path(format!("{name}(integer, text[])")),
        path(format!("{name}(text)")),
    );
    let known = session.routine(&first, function).await.unwrap();
    for types in ["a text", "a bigint"] {
        let sql = format!(
            "CREATE OR REPLACE FUNCTION public.{name}({types}) RETURNS int LANGUAGE sql AS 'SELECT 3'"
        );
        let plan = session.plan_routine(&first, function, &sql, &known).await;
        let statements = plan.unwrap().statements;
        let refused = routine::run(session, &first, function, &sql, &known.state, &statements);
        let refused = refused.await.unwrap_err().to_string();
        assert!(refused.contains("another"), "{refused}");
    }
    let kept = session.routine(&other, function).await.unwrap();
    assert!(kept.sql.contains("SELECT 2"));
    let nodes = session.routines(&first[..2]).await.unwrap();
    let same = nodes
        .iter()
        .filter(|node| node.name.starts_with(&format!("{name}(")));
    assert_eq!(same.count(), 2);

    let call = session.call(&first, function).await.unwrap();
    let written = format!(
        "SELECT * FROM \"public\".\"{name}\"(CAST(:a AS integer), VARIADIC CAST(:b AS text[]));\n"
    );
    assert_eq!(call, written);
    let trigger = session.call(&path(format!("{name}t()")), function).await;
    assert!(trigger.is_err());
    let record = path(format!("{name}r(anyelement)"));
    let record = session.call(&record, function);
    let written = format!("SELECT \"public\".\"{name}r\"(NULL /* a anyelement */);\n");
    assert_eq!(record.await.unwrap(), written);

    // What a procedure gives back comes with a bound value too.
    let procedure = path(format!("{name}p(integer, integer)"));
    let call = session.call(&procedure, NodeKind::Procedure).await.unwrap();
    let written = format!(
        "-- Left out, with their default values: b integer\nCALL \"public\".\"{name}p\"(CAST(:a AS integer));\n"
    );
    assert_eq!(call, written);
    let mut execution = session.open().await.unwrap();
    let values = vec![("a".to_owned(), Some("7".to_owned()))];
    let call = call.trim().trim_end_matches(';');
    execution.start_with(call, &values).await.unwrap();
    let rows = execution.next_batch(9).await.unwrap().rows;
    assert_eq!(rows, [[Some("7".to_owned())]]);
    drop(execution);
    leaves_no_value(session, &name).await;

    for sql in [
        "DROP PROCEDURE public.$s",
        "DROP FUNCTION public.$(int, text[])",
        "DROP FUNCTION public.$(text)",
        "DROP FUNCTION public.$t()",
        "DROP FUNCTION public.$r(anyelement)",
        "DROP PROCEDURE public.$p",
    ] {
        write(sql).await;
    }
}

/// The values of a `CALL` go through settings: a pooler may lend their session to others.
async fn leaves_no_value(session: &dyn Session, name: &str) {
    let mut execution = session.open().await.unwrap();
    // It commits, so it cannot run in a transaction, and it says how its value came.
    let sql = format!(
        "CREATE PROCEDURE public.{name}s(INOUT a text, stop bool) LANGUAGE plpgsql AS $$ BEGIN
            IF stop THEN RAISE EXCEPTION '%', current_query(); END IF;
            IF a = 'commits' THEN COMMIT; END IF;
            a := current_query(); END $$"
    );
    rowdeo_core::finish(&mut *execution, &sql).await.unwrap();
    let setting = |text: &str| {
        let from = text.find("rowdeo.v").expect(text);
        text[from..].split('\'').next().unwrap().to_owned()
    };
    let mut names = vec![];
    for (transaction, stop) in [(false, false), (false, true), (true, false)] {
        if transaction {
            rowdeo_core::finish(&mut *execution, "BEGIN").await.unwrap();
        }
        let value = if transaction { "inside" } else { "commits" };
        let values = vec![("a".to_owned(), Some(value.to_owned()))];
        let call = format!("CALL public.{name}s(:a, {stop})");
        let started = execution.start_with(&call, &values).await;
        let answer = match started {
            Ok(_) => execution.next_batch(9).await,
            Err(refused) => Err(refused),
        };
        let used = match answer {
            Ok(batch) => {
                assert!(!stop && batch.done);
                setting(batch.rows[0][0].as_deref().unwrap())
            }
            Err(refused) => {
                assert!(stop, "{refused}");
                setting(&refused.to_string())
            }
        };
        if transaction {
            rowdeo_core::finish(&mut *execution, "COMMIT")
                .await
                .unwrap();
        }
        let left = format!("SELECT coalesce(current_setting('{used}', true), '')");
        execution.start(&left).await.unwrap();
        let left = execution.next_batch(9).await.unwrap().rows;
        assert_eq!(left, [[Some(String::new())]]);
        assert!(!names.contains(&used));
        names.push(used);
    }
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["rowdeo", "public"],
        prefix: "public.",
        table: "(id int PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_actions(&PostgresDriver, "postgres", site).await;
}

#[tokio::test]
async fn shows_and_ends_what_runs() {
    let (session, reader) = (connect(false).await, connect(true).await);
    let busy = rowdeo_testkit::Busy {
        hold: &[
            "BEGIN",
            "CREATE TABLE NAME (id int)",
            "COMMIT",
            "BEGIN",
            "LOCK TABLE NAME",
        ],
        wait: &["SELECT count(*) FROM NAME"],
    };
    rowdeo_testkit::check_activity(&PostgresDriver, "postgres", [&*session, &*reader], busy).await;
    let mut execution = session.open().await.unwrap();
    let drop = format!("DROP TABLE activity{}", std::process::id());
    rowdeo_testkit::run(&mut execution, &drop).await.unwrap();
}

/// In a database of its own: an extension puts views where other tests count them.
#[tokio::test]
async fn counts_the_heaviest_statements() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let name = format!("heaviest_{}", std::process::id());
    let make = format!("CREATE DATABASE {name}");
    rowdeo_testkit::run(&mut execution, &make).await.unwrap();
    let inside = async |read_only| {
        let config = ConnectConfig {
            database: Some(name.clone()),
            ..config(read_only)
        };
        let session = rowdeo_testkit::connect(&PostgresDriver, "postgres", config).await;
        session.unwrap()
    };
    {
        let (writer, reader) = (inside(false).await, inside(true).await);
        let found = reader.heaviest().await.unwrap();
        assert!(found.statements.is_empty() && found.notes[0].contains("CREATE EXTENSION"));
        let mut own = writer.open().await.unwrap();
        for sql in [
            r#"CREATE SCHEMA "odd ""name""#,
            r#"CREATE EXTENSION pg_stat_statements SCHEMA "odd ""name""#,
        ] {
            rowdeo_testkit::run(&mut own, sql).await.unwrap();
        }
        rowdeo_testkit::check_heaviest(
            &PostgresDriver,
            "postgres",
            [&*writer, &*reader],
            &[],
            "SELECT pg_sleep(2) AS NAME",
            Some("shared_preload_libraries"),
        )
        .await;
    }
    let drop = format!("DROP DATABASE {name} WITH (FORCE)");
    rowdeo_testkit::run(&mut execution, &drop).await.unwrap();
}

#[tokio::test]
async fn makes_and_drops_accounts() {
    rowdeo_testkit::check_access(rowdeo_testkit::Door {
        driver: &PostgresDriver,
        product: "postgres",
        config: config(false),
        place: None,
        select: "SELECT id FROM public.contract",
        table: &["rowdeo", "public", "contract"],
        role: None,
    })
    .await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_migrations(
        &PostgresDriver,
        "postgres",
        [&*session, &*reader],
        &["rowdeo", "public"],
        "public.",
        ["text", "int", "boolean"],
        "",
    )
    .await;
}

/// Nothing was read yet: all that can be is unused.
#[tokio::test]
async fn checks_the_indexes() {
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_indexes(
        &PostgresDriver,
        "postgres",
        [&*session, &*reader],
        &["rowdeo", "public"],
        [&[
            "CREATE TABLE public.parent_$ (id int PRIMARY KEY, other int UNIQUE)",
            "CREATE TABLE public.child_$ (id int PRIMARY KEY, a int, b int, c int REFERENCES public.parent_$ (id), d int REFERENCES public.parent_$ (other))",
            "CREATE INDEX a1_$ ON public.child_$ (a)",
            "CREATE INDEX a2_$ ON public.child_$ (a)",
            "CREATE INDEX ab_$ ON public.child_$ (a, b)",
            "CREATE INDEX ad_$ ON public.child_$ (a DESC)",
            "CREATE INDEX part_$ ON public.child_$ (b) WHERE a > 0",
            "CREATE INDEX expr_$ ON public.child_$ ((a + b))",
            "CREATE UNIQUE INDEX uniq_$ ON public.child_$ (b)",
            "CREATE INDEX b1_$ ON public.child_$ (b)",
            "CREATE INDEX incl_$ ON public.child_$ (b) INCLUDE (a)",
            "CREATE INDEX cc_$ ON public.child_$ (c, a)",
            "CREATE TABLE public.many_$ (id int, k int) PARTITION BY RANGE (id)",
            "CREATE TABLE public.many_1_$ PARTITION OF public.many_$ FOR VALUES FROM (0) TO (9)",
            "CREATE INDEX many_k_$ ON public.many_$ (k)",
        ], &[
            "DROP TABLE public.child_$, public.parent_$, public.many_$",
        ]],
        &[
            "a1_$: repeats ab_$",
            "a2_$: repeats ab_$",
            "ab_$: unused",
            "ad_$: unused",
            "b1_$: repeats uniq_$",
            "expr_$: unused",
            "incl_$: unused",
            "part_$: unused",
            "many_k_$: unused",
            "child_$ (d): needs child_$_d_idx",
        ],
    )
    .await;
}

/// Names that mean something else in the other schema are the hard part: types and sequences.
#[tokio::test]
async fn compares_two_schemas() {
    let session = connect(false).await;
    let both = |sql: &str| ["$_a", "$_b"].map(|schema| sql.replace("SCHEMA", schema));
    let [mood_a, mood_b] = both("CREATE TYPE SCHEMA.mood AS ENUM ('good', 'bad')");
    let [parent_a, parent_b] = both("CREATE TABLE SCHEMA.p_$ (id int PRIMARY KEY)");
    let [same_a, same_b] = both(
        "CREATE TABLE SCHEMA.same_$ (id serial PRIMARY KEY, m SCHEMA.mood DEFAULT 'good', p int REFERENCES SCHEMA.p_$ (id), CHECK (m <> 'bad'::SCHEMA.mood))",
    );
    let [expr_a, expr_b] = both("CREATE INDEX same_expr_$ ON SCHEMA.same_$ ((p + 1))");
    rowdeo_testkit::check_structure(
        &PostgresDriver,
        "postgres",
        [(&*session, &["rowdeo", "$_a"]), (&*session, &["rowdeo", "$_b"])],
        [&[
            "CREATE SCHEMA $_a",
            &mood_a, &parent_a, &same_a, &expr_a,
            "CREATE TABLE $_a.child_$ (id int PRIMARY KEY, a bigint NOT NULL DEFAULT 3, m $_a.mood, s serial, twice int GENERATED ALWAYS AS (id * 2) STORED, p int, CONSTRAINT fk_$ FOREIGN KEY (p) REFERENCES $_a.p_$ (id) ON DELETE CASCADE, CONSTRAINT ck_$ CHECK (a > 0))",
            "CREATE INDEX by_a_$ ON $_a.child_$ (a DESC)",
            "CREATE INDEX part_$ ON $_a.child_$ (a) WHERE p > 0",
            "CREATE TABLE $_a.new_$ (id bigserial PRIMARY KEY, m $_a.mood NOT NULL, p int REFERENCES $_a.p_$ (id))",
            "CREATE INDEX new_m_$ ON $_a.new_$ (m)",
        ], &[
            "CREATE SCHEMA $_b",
            &mood_b, &parent_b, &same_b, &expr_b,
            "CREATE TABLE $_b.child_$ (id int PRIMARY KEY, a int, old text, p int, CONSTRAINT ck_$ CHECK (a > 1)) WITH (fillfactor = 50)",
            "CREATE INDEX by_a_$ ON $_b.child_$ (a)",
            "CREATE INDEX by_old_$ ON $_b.child_$ (old)",
        ], &[
            "DROP TABLE $_a.new_$, $_a.child_$, $_a.same_$, $_a.p_$, $_b.new_$, $_b.child_$, $_b.same_$, $_b.p_$",
            "DROP TYPE $_a.mood", "DROP TYPE $_b.mood",
            "DROP SCHEMA $_a", "DROP SCHEMA $_b",
        ]],
        &[
            "child_$ ~column a",
            "child_$ +column m",
            "child_$ +column s",
            "child_$ +column twice !",
            "child_$ -column old",
            "child_$ ~check ck_$",
            "child_$ +foreign fk_$",
            "child_$ ~index by_a_$",
            "child_$ +index part_$ !",
            "child_$ -index by_old_$",
            "child_$ ~options  !",
        ],
    )
    .await;
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["rowdeo", "public"],
        prefix: "public.",
        table: "(id int PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_design(
        &PostgresDriver,
        "postgres",
        site,
        ["integer", "bigint", "varchar(50)"],
    )
    .await;
}

/// Without `CASCADE`, what depends on a table keeps it.
#[tokio::test]
async fn an_action_never_reaches_other_tables() {
    let session = connect(false).await;
    let session = &*session;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS public.act_child, public.act_parent CASCADE",
        "CREATE TABLE public.act_parent (id int PRIMARY KEY)",
        "INSERT INTO public.act_parent VALUES (1)",
        "CREATE TABLE public.act_child (id int REFERENCES public.act_parent ON DELETE CASCADE)",
        "INSERT INTO public.act_child VALUES (1)",
        "CREATE MATERIALIZED VIEW public.act_kept AS SELECT id FROM public.act_parent",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let path = |name: &str| ["rowdeo", "public", name].map(String::from);
    let act = async |name: &str, kind, action: &Action| {
        let path = path(name);
        let seen = action::review(session, &path, kind, action).await?;
        action::run(session, &path, kind, action, &seen.plan.sql, &seen.state).await
    };
    for action in [Action::Empty, Action::Drop] {
        let refused = act("act_parent", NodeKind::Table, &action).await;
        assert!(["0A000", "2BP01"].contains(&&*code(refused.unwrap_err())));
    }
    let sql =
        "SELECT (SELECT count(*) FROM public.act_parent) + (SELECT count(*) FROM public.act_child)";
    assert_eq!(
        run(&mut execution, sql).await.unwrap().1[0][0].as_deref(),
        Some("2")
    );

    // The server would cut it, and only say so in a notice.
    let long = Action::Rename {
        name: "é".repeat(32),
    };
    act("act_child", NodeKind::Table, &long).await.unwrap_err();

    // Views follow, and a materialized one is not a table.
    let name = Action::Rename {
        name: "act_renamed".into(),
    };
    act("act_kept", NodeKind::MaterializedView, &name)
        .await
        .unwrap();
    act("act_renamed", NodeKind::Table, &Action::Drop)
        .await
        .unwrap_err();
    act("act_renamed", NodeKind::MaterializedView, &Action::Drop)
        .await
        .unwrap();

    // Somebody else holds the table: it gives up instead of waiting for ever.
    run(&mut execution, "BEGIN").await.unwrap();
    run(&mut execution, "SELECT * FROM public.act_child")
        .await
        .unwrap();
    let refused = act("act_child", NodeKind::Table, &Action::Drop).await;
    assert_eq!(code(refused.unwrap_err()), "55P03");
    run(&mut execution, "COMMIT").await.unwrap();
    for name in ["act_child", "act_parent"] {
        act(name, NodeKind::Table, &Action::Drop).await.unwrap();
    }
}

/// What the form does not show stays as it is, and what cannot be changed here says so.
#[tokio::test]
async fn keeps_what_the_form_does_not_show() {
    let session = connect(false).await;
    let session = &*session;
    let mut execution = session.open().await.unwrap();
    let schema = format!("shape_{}", std::process::id());
    for sql in [
        "CREATE SCHEMA $",
        "CREATE TABLE $.\"Parent\" (id int, part int, PRIMARY KEY (id, part))",
        "CREATE TABLE $.t (
            id serial PRIMARY KEY,
            a int, b int,
            total int GENERATED ALWAYS AS (a + 1) STORED,
            name text COLLATE \"C\" DEFAULT 'a,)''b',
            during int4range,
            price numeric(10, 2) NOT NULL DEFAULT 1.5,
            CONSTRAINT away FOREIGN KEY (a, b) REFERENCES $.\"Parent\" (id, part)
                ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED,
            CONSTRAINT near FOREIGN KEY (a, b) REFERENCES $.\"Parent\" (id, part) ON DELETE CASCADE,
            CONSTRAINT apart EXCLUDE USING gist (during WITH &&),
            CONSTRAINT same UNIQUE NULLS NOT DISTINCT (b),
            CHECK (a > 0 OR name IN ('x', 'y')))",
        "CREATE INDEX partly ON $.t (lower(name)) WHERE b > 1",
        "CREATE INDEX back ON $.t (b DESC, a)",
        "INSERT INTO $.t (name, price) VALUES ('x', 3)",
        "CREATE VIEW $.v AS SELECT price FROM $.t",
        "CREATE TABLE $.whole (id int, at date) PARTITION BY RANGE (at)",
        "CREATE TABLE $.half PARTITION OF $.whole FOR VALUES FROM ('2020-01-01') TO ('2021-01-01')",
        "CREATE TABLE $.child () INHERITS ($.t)",
    ] {
        run(&mut execution, &sql.replace('$', &schema))
            .await
            .unwrap();
    }
    let path = |name: &str| ["rowdeo", &schema, name].map(String::from);
    let order = async |name: &str| rowdeo_testkit::order(session, &path(name)).await;
    let apply =
        async |order| rowdeo_testkit::reshape(&PostgresDriver, "postgres", session, order).await;
    for other in ["half", "child", "v"] {
        order(other).await.map(drop).unwrap_err();
    }
    order("whole").await.unwrap();

    let mut wanted = order("t").await.unwrap();
    let state = wanted.state.clone();
    let part = |name: &str| {
        let mut parts = wanted.draft.parts.iter();
        let found = parts.find(|part| part.now.name == name);
        found.unwrap_or_else(|| panic!("{name}")).now.clone()
    };
    for fixed in ["away", "apart", "same", "partly"] {
        assert!(part(fixed).fixed.is_some(), "{fixed}");
    }
    let near = part("near");
    assert_eq!((near.to, near.fixed), (path("Parent").to_vec(), None));
    assert_eq!(near.on_delete, "CASCADE");
    let back = part("back").columns;
    assert_eq!(
        back.iter().map(|c| c.descending).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(wanted.draft.columns[3].now.computed.is_some());

    // The parent has a view and a child: the server refuses, and all is as it was.
    wanted.draft.columns[2].now.nullable = false;
    wanted.draft.columns[6].now.type_name = "text".into();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(work.all_or_nothing && done.error.is_some() && done.count == 0);
    assert_eq!(order("t").await.unwrap().state, state);

    run(&mut execution, &format!("DROP VIEW {schema}.v"))
        .await
        .unwrap();
    let mut wanted = order("t").await.unwrap();
    let price = &mut wanted.draft.columns[6].now;
    (price.type_name, price.default) = ("bigint".into(), Some("1 + 1".into()));
    wanted.draft.columns[4].now.name = "Label".into();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_none(), "{done:?} {work:#?}");
    let after = order("t").await.unwrap();
    assert_eq!(after.draft.parts.len(), wanted.draft.parts.len());
    assert_eq!(
        after.draft.columns[4].now.type_name,
        "text COLLATE pg_catalog.\"C\""
    );
    let sql = format!("SELECT \"Label\" || price FROM {schema}.t");
    let row = run(&mut execution, &sql).await.unwrap().1;
    assert_eq!(row[0][0].as_deref(), Some("x3"));

    // The server would cut it, and only say so in a notice.
    let mut wanted = order("t").await.unwrap();
    wanted.draft.columns[1].now.name = "é".repeat(32);
    apply(&wanted).await.map(drop).unwrap_err();
    run(&mut execution, &format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_plan_says_how_a_table_is_read() {
    let (session, _) = scratch("reads", "id int PRIMARY KEY, x int, y int").await;
    let mut execution = session.open().await.unwrap();
    let table = r#""edit ""reads""#;
    for sql in [
        format!("INSERT INTO {table} SELECT n, n, n FROM generate_series(1, 5000) n"),
        format!("CREATE INDEX by_x ON {table} (x)"),
        format!("ANALYZE {table}"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    for (condition, how, index) in [
        ("y = 5", How::Table, None),
        ("x = 5", How::Index, Some("by_x")),
        (
            "x IN (5, 900, 4000) OR id = 7",
            How::Index,
            Some("by_x, edit \"reads_pkey"),
        ),
    ] {
        let sql = format!("SELECT * FROM {table} WHERE {condition}");
        let reads = rowdeo_testkit::reads(&*session, &sql, false).await;
        let wanted = Reads::new("edit \"reads", how, index.map(str::to_owned));
        assert_eq!(Some(reads), wanted, "{condition}");
    }
}
