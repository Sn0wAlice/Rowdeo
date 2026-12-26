//! Against the real server of docker-compose.yml: `docker compose up -d --wait` first.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Batch, Cell, Column, ConnectConfig, Driver, Error, Execution, NodeKind, READ_ONLY_REFUSAL,
    Secret, Session, Sort, TableQuery, Tls,
};
use rowdeo_postgres::PostgresDriver;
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
        password: Secret::new("rowdeo_dev"),
        database: Some("rowdeo".into()),
        tls: Tls::Disable,
        read_only,
    }
}

async fn connect(read_only: bool) -> Arc<dyn Session> {
    PostgresDriver
        .connect(config(read_only))
        .await
        .expect("the databases of docker-compose.yml must be running")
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
    sleep(Duration::from_millis(500)).await;
    let state = "SELECT coalesce(max(wait_event), 'gone') FROM pg_stat_activity
        WHERE query LIKE 'SELECT /* slow reader */%'";
    assert_eq!(value(&session, state).await.as_deref(), Some("ClientWrite"));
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
    let error = PostgresDriver.connect(wrong).await.err().unwrap();
    assert!(!error.to_string().contains("hunter2"));
    assert_eq!(code(error), "28P01");
    // This server has no TLS: falling back to plaintext would leak the password.
    let mut secure = config(true);
    secure.tls = Tls::Verify;
    let error = PostgresDriver.connect(secure).await.err().unwrap();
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
    let error = PostgresDriver.connect(secure).await.err().unwrap();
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
