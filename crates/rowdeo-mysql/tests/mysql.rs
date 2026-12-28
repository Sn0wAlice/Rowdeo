//! Against the real servers of testdata/mysql/compose.yml. Each has its module: start one, then run
//! `cargo test -p rowdeo-mysql <its name>::`.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Batch, Cell, Change, Column, ConnectConfig, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, NodeKind, READ_ONLY_REFUSAL, Secret, Session, Sort, TableQuery, Tls, Transaction,
    explore::Scope,
    plan::{self, How, Reads, Weight},
    routine,
};
use rowdeo_mysql::MysqlDriver;
use rowdeo_testkit::{Parts, check_filters, part, read_exploration, run_with};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

struct Server {
    product: &'static str,
    port: u16,
}

impl Server {
    fn config(&self, read_only: bool) -> ConnectConfig {
        ConnectConfig {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "rowdeo".into(),
            file: None,
            password: Secret::new("rowdeo_dev"),
            database: Some("demo".into()),
            tls: Tls::Disable,
            read_only,
            cluster: Default::default(),
        }
    }

    async fn connect(&self, read_only: bool) -> Arc<dyn Session> {
        rowdeo_testkit::connect(&MysqlDriver, self.product, self.config(read_only))
            .await
            .expect("start this server of testdata/mysql/compose.yml first")
    }

    fn is_singlestore(&self) -> bool {
        self.product == "singlestore"
    }

    /// A table with names that must be escaped. SingleStore refuses some of them.
    fn odd_table(&self) -> [&'static str; 2] {
        match self.product {
            "singlestore" => ["odd", "select <b>x"],
            "doris" | "starrocks" => ["odd", "select <b>x</b>"],
            _ => ["Odd \"names\"", "select <b>x</b>"],
        }
    }

    async fn refused(&self, config: ConnectConfig) -> Error {
        let connected = rowdeo_testkit::connect(&MysqlDriver, self.product, config).await;
        connected.err().expect("the server accepted the connection")
    }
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

fn path(names: [&str; 2]) -> Vec<String> {
    names.map(str::to_owned).to_vec()
}

async fn names(session: &Arc<dyn Session>, path: &[&str]) -> Vec<(NodeKind, String)> {
    let path: Vec<_> = path.iter().map(ToString::to_string).collect();
    let nodes = session.introspect(&path).await.unwrap();
    let mut names: Vec<_> = nodes.into_iter().map(|n| (n.kind, n.name)).collect();
    // Each server has its own order.
    names.sort_by(|a, b| a.1.cmp(&b.1));
    names
}

async fn browses_every_level(server: Server) {
    use NodeKind::*;
    let session = server.connect(false).await;
    let databases = names(&session, &[]).await;
    let odd = server.odd_table();
    for name in [odd[0], "demo", "scratch", "shop"] {
        assert!(databases.contains(&(Database, name.into())), "{name}");
    }
    assert_eq!(databases.len(), 4, "{databases:?}");
    let expected = [
        (View, "customer_totals"),
        (Table, "customers"),
        (Table, "orders"),
    ];
    assert_eq!(
        names(&session, &["shop"]).await,
        expected.map(|(kind, name)| (kind, name.to_owned()))
    );
    let odd = names(&session, &odd).await;
    // StarRocks leaves out the backticks.
    let first = match server.product {
        "starrocks" => "a b c",
        _ => "a `b` c",
    };
    let expected = [first, "Été"].map(|name| (Column, name.to_owned()));
    assert_eq!(odd, expected);
    let columns = session.introspect(&path(["shop", "orders"])).await.unwrap();
    let detail = columns[2].detail.as_deref().unwrap().replace(", ", ",");
    assert_eq!(detail, "decimal(12,2) not null");
    for table in session.introspect(&["shop".into()]).await.unwrap() {
        let size = table
            .detail
            .is_some_and(|detail| detail.contains(" rows, "));
        assert_eq!(size, table.kind == Table, "{}", table.name);
    }
}

const TYPES: [(&str, &str, &str, &str); 22] = [
    ("id", "int", "1", "2"),
    ("tiny", "tinyint unsigned", "255", "0"),
    (
        "big",
        "bigint",
        "9223372036854775807",
        "-9223372036854775808",
    ),
    ("ubig", "bigint unsigned", "18446744073709551615", "0"),
    (
        "num",
        "decimal",
        "12345678901234567890123456789012345.123456789012345678901234567890",
        "-0.000000000000000000000000000001",
    ),
    ("flt", "float", "16777216", "1.5e-10"),
    ("dbl", "double", "0.1", "-1.7976931348623157e308"),
    ("flag", "tinyint", "1", "0"),
    ("bits", "bit", "1000000101", "0000000000"),
    ("txt", "text", "tab\t quote' newline\n é 🦀", ""),
    ("code", "char", "ab", ""),
    ("bin", "varbinary", "0x00FF10", "0x"),
    ("fixed", "binary", "0x00FF10", "0x000000"),
    ("raw", "blob", "0xC328", "0x"),
    (
        "js",
        "json",
        r#"{"a": 1234567890123456789, "b": 1.1}"#,
        "null",
    ),
    ("day", "date", "2024-02-29", "0000-00-00"),
    (
        "at",
        "datetime",
        "2024-02-29 12:34:56.123456",
        "0000-00-00 00:00:00.000000",
    ),
    (
        "ts",
        "timestamp",
        "2024-02-29 12:34:56",
        "0000-00-00 00:00:00",
    ),
    ("span", "time", "-838:59:59.000", "00:00:00.500"),
    ("yr", "year", "2024", "1901"),
    ("mood", "enum", "happy", "sad"),
    ("tags", "set", "a,c", ""),
];

/// `others` are the columns that are not like those of MySQL.
async fn reads_every_type_without_loss(server: Server, others: &[(&str, &str, &str, &str)]) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT * FROM types ORDER BY id";
    let (columns, rows, affected) = run(&mut execution, sql).await.unwrap();
    assert_eq!(affected, None);
    assert_eq!(columns.len(), TYPES.len());
    for (i, expected) in TYPES.iter().enumerate() {
        let other = others.iter().find(|other| other.0 == expected.0);
        let (name, type_name, first, second) = *other.unwrap_or(expected);
        let column = (&*columns[i].name, &*columns[i].type_name);
        assert_eq!(column, (name, type_name));
        assert_eq!(rows[0][i].as_deref(), Some(first), "{name}");
        assert_eq!(rows[1][i].as_deref(), Some(second), "{name}");
    }
    assert!(rows[2][1..].iter().all(Option::is_none));

    // Computed, and in the text form of the protocol: SHOW cannot always be prepared.
    for (sql, expected) in [
        ("SELECT 18446744073709551615", "18446744073709551615"),
        ("SELECT CAST(-1 AS SIGNED)", "-1"),
        ("SELECT 0.1 + 0.2", "0.3"),
        ("SELECT 0.1e0 + 0.2e0", "0.30000000000000004"),
        ("SELECT CONCAT('é', 1)", "é1"),
        (
            "SELECT CAST('2024-02-29 12:34:56' AS DATETIME)",
            "2024-02-29 12:34:56",
        ),
    ] {
        assert_eq!(
            value(&session, sql).await.as_deref(),
            Some(expected),
            "{sql}"
        );
    }
}

async fn read_only_cannot_be_escaped(server: Server) {
    let session = server.connect(true).await;
    let write = "INSERT INTO contract VALUES (666, 'escaped')";
    for sql in [
        write,
        "CREATE TABLE written (a int)",
        "DROP TABLE contract",
        "TRUNCATE TABLE contract",
        "SELECT * FROM contract FOR UPDATE",
        "SET TRANSACTION READ WRITE",
        "COMMIT",
        "ROLLBACK",
        "START TRANSACTION READ WRITE",
        "LOCK TABLES contract WRITE",
        "CREATE USER written",
        // Commits, and starts a transaction that writes.
        "CALL escape()",
        "EXECUTE way_out",
    ] {
        let mut execution = session.open().await.unwrap();
        // Allowed, and lasts until the next statement.
        for sql in [
            "PREPARE way_out FROM 'COMMIT'",
            "SET SESSION TRANSACTION READ WRITE",
            "SET autocommit = 0",
        ] {
            run(&mut execution, sql).await.unwrap();
        }
        let error = run(&mut execution, sql).await.expect_err(sql);
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
        let error = run(&mut execution, write).await.expect_err(sql);
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
    }
    let mut execution = session.open().await.unwrap();
    let several = "COMMIT; INSERT INTO contract VALUES (666, 'escaped')";
    let error = run(&mut execution, several).await.unwrap_err();
    assert_eq!(code(error), "1064");
    let left = "SELECT count(*) FROM contract WHERE id = 666";
    assert_eq!(value(&session, left).await.as_deref(), Some("0"));

    let insert = Change::Insert {
        values: values(&[("id", Some("666"))]),
    };
    let table = path(["demo", "contract"]);
    assert_eq!(session.editing(&table).await.unwrap(), Editing::default());
    let error = session.apply(&table, &[insert]).await.unwrap_err();
    assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
}

/// MariaDB runs several statements in one, and its sequences write.
async fn blocks_cannot_escape_read_only(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let create = "CREATE SEQUENCE IF NOT EXISTS scratch.steps";
    run(&mut execution, create).await.unwrap();
    let session = server.connect(true).await;
    for sql in [
        "BEGIN NOT ATOMIC
            SET SESSION TRANSACTION READ WRITE;
            COMMIT;
            START TRANSACTION READ WRITE;
            INSERT INTO contract VALUES (666, 'escaped');
            COMMIT;
        END",
        "EXECUTE IMMEDIATE 'COMMIT'",
        "SELECT NEXTVAL(scratch.steps)",
    ] {
        let mut execution = session.open().await.unwrap();
        let error = run(&mut execution, sql).await.expect_err(sql);
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
    }
    let left = "SELECT count(*) FROM contract WHERE id = 666";
    assert_eq!(value(&session, left).await.as_deref(), Some("0"));
}

/// The user may choose MySQL for a database that only looks like it.
async fn another_server_cannot_pass_for_read_only(server: Server) {
    let config = server.config(true);
    let connected = rowdeo_testkit::connect(&MysqlDriver, "mysql", config).await;
    let error = connected.err().unwrap();
    assert!(error.to_string().contains("cannot enforce"), "{error}");
}

async fn settings_last_for_the_whole_file(server: Server, read_only: bool) {
    let session = server.connect(read_only).await;
    let mut execution = session.open().await.unwrap();
    for sql in ["USE shop", "SET @n = 41"] {
        run(&mut execution, sql).await.unwrap();
    }
    let sql = "SELECT count(*) + max(@n) FROM customers";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows, [[Some("141".to_owned())]]);
}

async fn writes_when_asked_to(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    // Goes away with the connection.
    let create = "CREATE TEMPORARY TABLE w (a int)";
    run(&mut execution, create).await.unwrap();
    let insert = "INSERT INTO w VALUES (1), (2), (3)";
    let (columns, _, affected) = run(&mut execution, insert).await.unwrap();
    assert_eq!((columns.len(), affected), (0, Some(3)));
    let sql = "SELECT count(*) FROM w";
    assert_eq!(
        run(&mut execution, sql).await.unwrap().1[0][0].as_deref(),
        Some("3")
    );
}

async fn procedures_do_not_hide_results(server: Server) {
    let session = server.connect(true).await;
    let mut execution = session.open().await.unwrap();
    let error = run(&mut execution, "CALL several()").await.unwrap_err();
    assert!(error.to_string().contains("several results"), "{error}");
    // The connection is still good.
    let (_, rows, _) = run(&mut execution, "SELECT 1").await.unwrap();
    assert_eq!(rows, [[Some("1".to_owned())]]);
}

/// How many connections run a query that starts with `SELECT /* {name} */`.
async fn running(session: &Arc<dyn Session>, name: &str) -> usize {
    let start = format!("SELECT /* {name} */");
    let mut execution = session.open().await.unwrap();
    let (_, rows, _) = run(&mut execution, "SHOW FULL PROCESSLIST").await.unwrap();
    let has = |row: &&Vec<Cell>, start: &str| {
        let mut cells = row.iter().flatten();
        cells.any(|cell| cell.starts_with(start))
    };
    // StarRocks also shows the last query of those that do nothing.
    let busy = rows.iter().filter(|row| !has(row, "Sleep"));
    busy.filter(|row| has(row, &start)).count()
}

async fn cancel_stops_the_query_on_the_server(server: Server) {
    let session = server.connect(false).await;
    for sql in [
        "SELECT /* cancel me */ SLEEP(30)",
        "SELECT /* cancel me */ count(*) FROM million a JOIN million b ON a.hash < b.hash",
    ] {
        let mut execution = session.open().await.unwrap();
        let canceller = execution.canceller();
        let query = tokio::spawn(async move {
            let error = run(&mut execution, sql).await.unwrap_err();
            (error, execution)
        });
        timeout(Duration::from_secs(10), async {
            while running(&session, "cancel me").await != 1 {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the query never started");
        canceller.cancel().await.unwrap();
        // The connection is still open: it is not its closing that stopped the query.
        let (error, mut execution) = timeout(Duration::from_secs(5), query)
            .await
            .expect("the query goes on")
            .unwrap();
        assert!(matches!(error, Error::Cancelled), "{error:?}");
        assert_eq!(running(&session, "cancel me").await, 0);
        // Nothing else starts after it.
        let next = run(&mut execution, "SELECT 1").await;
        assert!(matches!(next, Err(Error::Cancelled)), "{next:?}");
    }
}

async fn an_idle_reader_blocks_the_server_and_dropping_it_frees_it(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT /* slow reader */ * FROM million";
    execution.start(sql).await.unwrap();
    let batch = execution.next_batch(10).await.unwrap();
    assert_eq!((batch.rows.len(), batch.done), (10, false));
    sleep(Duration::from_secs(1)).await;
    assert_eq!(running(&session, "slow reader").await, 1);
    drop(execution);
    timeout(Duration::from_secs(5), async {
        while running(&session, "slow reader").await != 0 {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the server is still sending rows");
}

async fn reads_a_million_rows(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    execution.start("SELECT * FROM million").await.unwrap();
    let (mut count, mut done) = (0, false);
    while !done {
        let batch = execution.next_batch(1000).await.unwrap();
        assert!(batch.rows.len() <= 1000);
        (count, done) = (count + batch.rows.len(), batch.done);
    }
    assert_eq!(count, 1_000_000);
}

/// In a table of its own, which goes away with the connection.
async fn values_are_never_part_of_the_sql(server: Server) {
    let session = server.connect(false).await;
    let sql = "SELECT :a, ':b', \":c\", `:d`, @x := 1 -- :e\n # :f";
    assert_eq!(session.parameters(sql), ["a"]);
    let mut execution = session.open().await.unwrap();
    let create = "CREATE TEMPORARY TABLE w (id int, name text, at datetime(6), big decimal(40, 9))";
    run(&mut execution, create).await.unwrap();
    let evil = "\\'); DROP TABLE w; -- ' \" é🦀";
    let row = [
        ("id", Some("1")),
        ("name", Some(evil)),
        ("at", Some("2024-02-29 12:00:00.123456")),
        ("big", Some("12345678901234567890.123456789")),
        ("none", None),
    ];
    let insert = "INSERT INTO w VALUES (:id, :name, :at, :big), (2, :none, :none, :none)";
    let (columns, _) = run_with(&mut execution, insert, &row).await.unwrap();
    assert!(columns.is_empty());
    let sql = "SELECT * FROM w WHERE name = :name AND (id = :id OR :none IS NOT NULL) AND id = :id";
    let (columns, rows) = run_with(&mut execution, sql, &row).await.unwrap();
    assert_eq!(columns.len(), 4);
    let printed: Vec<Cell> = row[..4]
        .iter()
        .map(|(_, cell)| cell.map(Into::into))
        .collect();
    assert_eq!(rows, [printed]);
    // A place that only takes an integer.
    let page = "SELECT id FROM w ORDER BY id LIMIT :n OFFSET :id";
    let read = run_with(&mut execution, page, &[("n", Some("5")), ("id", Some("1"))]).await;
    match server.product {
        // Values travel as texts, and it does not read a number in one there.
        "tidb" => assert_eq!(code(read.unwrap_err()), "1210"),
        _ => assert_eq!(read.unwrap().1, [[Some("2".to_owned())]]),
    }

    // TiDB has no read-only connection.
    if server.product != "tidb" {
        let session = server.connect(true).await;
        let mut execution = session.open().await.unwrap();
        let write = "INSERT INTO demo.contract VALUES (:n, 'no')";
        let error = run_with(&mut execution, write, &[("n", Some("5"))]).await;
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with(READ_ONLY_REFUSAL), "{error}");
    }
    let error = run(&mut execution, "SELECT 1,\n 2\n FORM t")
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::Server { line: Some(3), .. }),
        "{error:?}"
    );
}

/// Longer than a packet of the protocol, both ways.
async fn long_texts_are_whole(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    // StarRocks makes no text over 1 MB.
    if server.product != "starrocks" {
        // TiDB answers NULL to such a long LPAD, and SingleStore has no REPEAT.
        let sql = match server.product {
            "tidb" => "SELECT REPEAT('é', 9000000)",
            _ => "SELECT LPAD('', 9000000, 'é')",
        };
        let (_, rows, _) = run(&mut execution, sql).await.unwrap();
        assert_eq!(rows[0][0].as_ref().unwrap().len(), 18_000_000);
    }
    let sql = format!("SELECT LENGTH('{}')", "x".repeat(17_000_000));
    let (_, rows, _) = run(&mut execution, &sql).await.unwrap();
    assert_eq!(rows[0][0].as_deref(), Some("17000000"));
}

async fn table(session: &Arc<dyn Session>, query: &TableQuery) -> Result<Vec<Vec<Cell>>, Error> {
    let (mut execution, statement) = session.open_table(query).await?;
    Ok(run(&mut execution, &statement).await?.1)
}

fn table_query(names: [&str; 2]) -> TableQuery {
    TableQuery {
        path: path(names),
        filter: String::new(),
        sort: None,
        limit: 2,
        offset: 0,
    }
}

fn first_cells(rows: &[Vec<Cell>]) -> Vec<&str> {
    rows.iter().map(|row| row[0].as_deref().unwrap()).collect()
}

async fn reads_tables_page_by_page(server: Server) {
    let session = server.connect(false).await;
    let mut query = table_query(["shop", "orders"]);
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
    // Another table of the same database in the filter, then names to escape.
    query.filter = "customer_id IN (SELECT id FROM customers WHERE id = 7)".into();
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(rows[0][1].as_deref(), Some("7"));
    let mut odd = table_query(server.odd_table());
    odd.sort = Some(Sort {
        column: names(&session, &server.odd_table()).await.remove(0).1,
        descending: false,
    });
    assert_eq!(table(&session, &odd).await.unwrap().len(), 1);
}

async fn a_filter_cannot_add_a_statement(server: Server) {
    let session = server.connect(false).await;
    let mut query = table_query(["shop", "orders"]);
    for filter in [
        "true); DELETE FROM shop.orders WHERE (true",
        "id = ?); DELETE FROM shop.orders WHERE (true",
        "true) # ' \n; DELETE FROM shop.orders WHERE (true",
    ] {
        query.filter = filter.into();
        assert!(table(&session, &query).await.is_err(), "{filter}");
    }
    let count = value(&session, "SELECT count(*) FROM shop.orders").await;
    assert_eq!(count.as_deref(), Some("1000"));
}

/// Doris replaces the row that has the same key, makes NULL of what does not fit, and
/// only changes the rows of some tables.
async fn edits_the_tables_of_doris(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let mut create = async |name: &str, columns: &str, model: &str| {
        let sql = format!(
            "DROP TABLE IF EXISTS scratch.`{name}` FORCE;
            CREATE TABLE scratch.`{name}` (id bigint NOT NULL, {columns}) {model} KEY (id)
            DISTRIBUTED BY HASH (id) BUCKETS 1 PROPERTIES ('replication_num' = '1')"
        );
        for statement in MysqlDriver.split(&sql) {
            run(&mut execution, statement).await.unwrap();
        }
        path(["scratch", name])
    };
    let columns = "`it's` varchar(8) DEFAULT 'new', small tinyint, n decimal(5, 2), flt float,
        dbl double, flag boolean, txt string, js json, day date, at datetime";
    let path = create("edits", columns, "UNIQUE").await;
    let editing = session.editing(&path).await.unwrap();
    assert!(editing.insert);
    assert_eq!(editing.key, ["id"]);
    let row = values(&[
        ("id", Some("9007199254740993")),
        ("it's", Some(r"a'b\")),
        ("small", Some("-128")),
        ("n", Some("123.45")),
        ("flt", Some("0.1")),
        ("dbl", Some("0.30000000000000004")),
        ("flag", Some("1")),
        ("txt", Some("tab\t quote' \\ \" newline\n é 🦀 ? ")),
        ("js", Some("[1234567890123456789, null]")),
        ("day", Some("2024-02-29")),
        ("at", Some("2024-02-29 12:34:56")),
    ]);
    let add = Change::Insert {
        values: row.clone(),
    };
    // Its neighbour has the same key once both are rounded to a double.
    let neighbour = insert(&[("id", Some("9007199254740992"))]);
    let applied = session.apply(&path, &[add.clone(), neighbour]).await;
    assert_eq!(applied.unwrap().count, 2);
    let rows = all(&session, &path).await;
    let compact = |row: &[(String, Cell)]| {
        let cell = |(name, cell): &(String, Cell)| match &**name {
            "js" => cell.as_ref().map(|cell| cell.replace(' ', "")),
            _ => cell.clone(),
        };
        row.iter().map(cell).collect::<Vec<_>>()
    };
    assert_eq!(compact(&rows[1]), compact(&row));
    assert_eq!(rows[0][1].1.as_deref(), Some("new"));

    // Neither replaced nor stored as something else.
    let set = |name, value| Change::Update {
        row: rows[0].clone(),
        values: values(&[(name, Some(value))]),
    };
    for bad in [
        add,
        insert(&[("id", Some("1")), ("small", Some("300"))]),
        insert(&[("id", Some("1")), ("day", Some("2023-02-29"))]),
        insert(&[("id", Some("1")), ("at", Some("2023-02-28 25:00:00"))]),
        insert(&[("id", Some("1")), ("n", Some("99999"))]),
        insert(&[("id", Some("1")), ("flag", Some("2"))]),
        insert(&[("id", Some("99999999999999999999"))]),
        // 10 bytes.
        insert(&[("id", Some("1")), ("it's", Some("ééééé"))]),
        set("small", "300"),
        set("day", "2023-02-29"),
        set("n", "99999"),
        set("it's", "ééééé"),
    ] {
        assert!(is_refused(&session, &path, &bad).await, "{bad:?}");
        assert_eq!(all(&session, &path).await, rows, "{bad:?}");
    }

    let sql = session.preview(&path, &[set("it's", r"\'); --")]).await;
    assert_eq!(
        sql.unwrap(),
        r"UPDATE `scratch`.`edits` SET `it's` = '\\''); --' WHERE `id` = '9007199254740992';
"
    );
    // The third comes too late.
    let changes = [set("it's", r"\'); --"), set("small", "3")];
    let applied = session.apply(&path, &changes).await.unwrap();
    assert_eq!(applied.count, 1);
    let error = applied.error.unwrap().to_string();
    assert!(error.contains("changed or deleted"), "{error}");
    let rows = all(&session, &path).await;
    assert_eq!(rows[0][1].1.as_deref(), Some(r"\'); --"));
    let delete = rows.into_iter().map(|row| Change::Delete { row });
    let applied = session.apply(&path, &delete.collect::<Vec<_>>()).await;
    assert_eq!(applied.unwrap().count, 2);
    assert!(all(&session, &path).await.is_empty());

    for model in ["AGGREGATE", "DUPLICATE"] {
        let n = if model == "AGGREGATE" {
            "n int SUM"
        } else {
            "n int"
        };
        let path = create(model, n, model).await;
        let editing = session.editing(&path).await.unwrap();
        assert!(editing.insert && editing.key.is_empty(), "{model}");
        let row = insert(&[("id", Some("1")), ("n", Some("2"))]);
        let applied = session.apply(&path, &[row.clone(), row]).await.unwrap();
        // Two rows with the same key are only two rows in the last model.
        let expected = if model == "DUPLICATE" { 2 } else { 1 };
        assert_eq!(applied.count, expected, "{model}");
        let rows = all(&session, &path).await;
        assert_eq!((rows.len(), rows[0][1].1.as_deref()), (expected, Some("2")));
        let delete = Change::Delete {
            row: rows[0].clone(),
        };
        assert!(is_refused(&session, &path, &delete).await, "{model}");
    }
}

async fn is_refused(session: &Arc<dyn Session>, path: &[String], change: &Change) -> bool {
    let applied = session.apply(path, std::slice::from_ref(change)).await;
    applied.is_err() || applied.is_ok_and(|applied| applied.count == 0 && applied.error.is_some())
}

async fn refuses_every_edit(server: Server) {
    let session = server.connect(false).await;
    let table = path(["demo", "contract"]);
    assert_eq!(session.editing(&table).await.unwrap(), Editing::default());
    let row = insert(&[("id", Some("5"))]);
    let error = session.apply(&table, &[row]).await.unwrap_err();
    assert!(error.to_string().contains("to stay safe"), "{error}");
}

/// The same in the table tab and in a query, which are not sent the same way.
async fn reads_analytic_types(server: Server, js: &str, last: &str) {
    let session = server.connect(false).await;
    let types = path(["demo", "types"]);
    let rows = cells(&all(&session, &types).await);
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT * FROM types ORDER BY id";
    assert_eq!(run(&mut execution, sql).await.unwrap().1, rows);
    let text = |row: &Vec<Cell>| {
        let cells: Vec<_> = row.iter().map(|cell| cell.as_deref().unwrap()).collect();
        cells.join("|")
    };
    let first = format!(
        "1|127|9223372036854775807|170141183460469231731687303715884105727|\
        12345678901234567890.123456789012345678|16777216|0.1|1|tab\t quote' newline\n é 🦀|ab|\
        {js}|2024-02-29|2024-02-29 12:34:56.123456|{last}"
    );
    assert_eq!(text(&rows[0]), first);
    let second = "2|-128|-9223372036854775808|-170141183460469231731687303715884105728|\
        -0.000000000000000001|1.5e-10|-1.7976931348623157e308|0|||";
    assert!(text(&rows[1]).starts_with(second), "{}", text(&rows[1]));
    assert!(rows[2][1..].iter().all(Option::is_none));
    // Prepared, its answer cannot be read.
    let (_, rows, _) = run(&mut execution, "EXPLAIN SELECT * FROM types")
        .await
        .unwrap();
    assert!(rows.len() > 5);
}

/// A table of its own for each test, in a database the other tests do not look at.
async fn scratch(server: &Server, name: &str, columns: &str) -> (Arc<dyn Session>, Vec<String>) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let table = format!("scratch.`edit ``{name}`");
    for sql in [
        "SET sql_mode = ''".into(),
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} ({columns}"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    (session, path(["scratch", &format!("edit `{name}")]))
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

fn insert(row: &[(&str, Option<&str>)]) -> Change {
    Change::Insert {
        values: values(row),
    }
}

async fn edits_rows_and_shows_the_sql_first(server: Server) {
    let name = match server.is_singlestore() {
        true => "its",
        false => "it's",
    };
    let twice = match server.is_singlestore() {
        true => "AS n * 2 PERSISTED decimal(6, 2)",
        false => "decimal(6, 2) AS (n * 2) STORED",
    };
    let columns = format!(
        "id int AUTO_INCREMENT PRIMARY KEY, `{name}` varchar(8) DEFAULT 'new',
        n decimal(5, 2), bin varbinary(4), twice {twice})"
    );
    let (session, path) = scratch(&server, "rows", &columns).await;
    let editing = session.editing(&path).await.unwrap();
    assert!(editing.insert);
    assert_eq!(editing.key, ["id"]);
    assert_eq!(editing.automatic, ["id", "twice"]);

    // Not the next number. SingleStore cannot store it: Rowdeo says so.
    let mut first_id = "0";
    if server.is_singlestore() {
        let zero = insert(&[("id", Some("0"))]);
        let error = session.apply(&path, &[zero]).await.unwrap_err();
        assert!(error.to_string().contains("not 0"), "{error}");
        first_id = "-1";
    }
    let added = [
        insert(&[(name, Some(r"a'b\")), ("n", Some("1.5"))]),
        insert(&[(name, None), ("bin", Some("0x00ff"))]),
        insert(&[]),
        insert(&[("id", Some(first_id))]),
    ];
    assert_eq!(session.apply(&path, &added).await.unwrap().count, 4);
    let rows = all(&session, &path).await;
    let first = [
        ("id", Some("1")),
        (name, Some(r"a'b\")),
        ("n", Some("1.50")),
        ("bin", None),
        ("twice", Some("3.00")),
    ];
    assert_eq!(first_cells(&cells(&rows)), [first_id, "1", "2", "3"]);
    assert_eq!(rows[1], values(&first));
    assert_eq!(
        (&rows[2][1].1, rows[2][3].1.as_deref()),
        (&None, Some("0x00FF"))
    );
    assert_eq!(rows[3][1].1.as_deref(), Some("new"));

    let changes = [
        Change::Delete {
            row: rows[3].clone(),
        },
        Change::Update {
            row: rows[1].clone(),
            values: values(&[(name, Some(r"\'); --")), ("n", None), ("bin", Some("0x0A"))]),
        },
    ];
    let sql = session.preview(&path, &changes).await.unwrap();
    assert_eq!(
        sql,
        r"START TRANSACTION;
DELETE FROM `scratch`.`edit ``rows` WHERE `id` = '3';
UPDATE `scratch`.`edit ``rows` SET `NAME` = '\\''); --', `n` = NULL, `bin` = UNHEX('0A') WHERE `id` = '1';
COMMIT;
"
        .replace("NAME", name)
    );
    let unchanged = all(&session, &path).await;
    assert_eq!(unchanged, rows, "the review writes nothing");
    session.apply(&path, &changes).await.unwrap();
    let after = all(&session, &path).await;
    assert_eq!(after.len(), 3);
    assert_eq!(after[1][1].1.as_deref(), Some(r"\'); --"));
    assert_eq!(after[1][3].1.as_deref(), Some("0x0A"));

    // What the review shows does the same as what runs.
    let mut execution = session.open().await.unwrap();
    let back = [Change::Update {
        row: after[1].clone(),
        values: values(&[(name, Some(r"'\"))]),
    }];
    let script = session.preview(&path, &back).await.unwrap();
    for statement in MysqlDriver.split(&script) {
        run(&mut execution, statement).await.unwrap();
    }
    assert_eq!(all(&session, &path).await[1][1].1.as_deref(), Some(r"'\"));
}

fn cells(rows: &[Vec<(String, Cell)>]) -> Vec<Vec<Cell>> {
    let row = |row: &Vec<(String, Cell)>| row.iter().map(|(_, cell)| cell.clone()).collect();
    rows.iter().map(row).collect()
}

async fn a_failed_change_undoes_the_others(server: Server) {
    let columns = "id int PRIMARY KEY, name varchar(3), small tinyint, day date)";
    let (session, path) = scratch(&server, "undo", columns).await;
    let row = |id, name| insert(&[("id", Some(id)), ("name", name)]);
    session.apply(&path, &[row("1", None)]).await.unwrap();
    let before = all(&session, &path).await;
    let rename = |to| Change::Update {
        row: before[0].clone(),
        values: values(&[("name", Some(to))]),
    };
    // Out of range, impossible and already there: refused by the server, even if its own mode
    // would let them through.
    let bad_date = if server.is_singlestore() {
        "2363"
    } else {
        "1292"
    };
    for (bad, expected) in [
        (insert(&[("id", Some("2")), ("small", Some("300"))]), "1264"),
        (
            insert(&[("id", Some("2")), ("day", Some("2023-02-29"))]),
            bad_date,
        ),
        (row("1", None), "1062"),
    ] {
        let changes = [rename("a"), bad];
        let error = session.apply(&path, &changes).await.unwrap_err();
        assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
        assert_eq!(code(error), expected);
        assert_eq!(all(&session, &path).await, before);
    }
    // Refused before anything runs.
    let changes = [rename("a"), row("2", Some("long"))];
    let error = session.apply(&path, &changes).await.unwrap_err();
    assert!(error.to_string().contains("3 characters"), "{error}");
    assert!(session.preview(&path, &changes).await.is_err());
    // Somebody else was faster.
    session.apply(&path, &[rename("b")]).await.unwrap();
    let delete = Change::Delete {
        row: before[0].clone(),
    };
    for late in [rename("c"), delete] {
        let changes = [row("5", None), late];
        let error = session.apply(&path, &changes).await.unwrap_err();
        assert!(error.to_string().contains("changed or deleted"), "{error}");
        assert_eq!(all(&session, &path).await.len(), 1);
    }
}

async fn edits_rows_of_every_type(server: Server) {
    let mut js = r#"{"a": 1.5, "b": [1234567890123456789, null]}"#.to_owned();
    let (mut precision, mut millis, mut new_id) = (3, "2024-02-29 12:34:56.123", "7");
    let (mut zerofill, mut zero) = ("zerofill", "00042");
    if server.is_singlestore() {
        // It has no other precision and no ZEROFILL, and never changes a key.
        (precision, millis) = (6, "2024-02-29 12:34:56.123000");
        new_id = "18446744073709551615";
        (zerofill, zero) = ("", "42");
        js = js.replace(' ', "");
    }
    let columns = format!(
        "id bigint unsigned, part varbinary(4), num decimal(65, 30), flt float, dbl double,
        flag boolean, bits bit(64), txt text, code char(5), fixed binary(3), raw blob, js json,
        day date, at datetime(6), ts timestamp({precision}) NULL, span time, yr year,
        mood enum ('a', 'it''s'), tags set ('a', 'b', 'c'), zero int(5) {zerofill},
        PRIMARY KEY (id, part))"
    );
    let (session, path) = scratch(&server, "types", &columns).await;
    let row = values(&[
        ("id", Some("18446744073709551615")),
        ("part", Some("0x00FF")),
        (
            "num",
            Some("12345678901234567890123456789012345.123456789012345678901234567890"),
        ),
        ("flt", Some("16777216")),
        ("dbl", Some("0.30000000000000004")),
        ("flag", Some("1")),
        (
            "bits",
            Some("1000000000000000000000000000000000000000000000000000000000000001"),
        ),
        ("txt", Some("tab\t quote' \\ newline\n é 🦀 ")),
        ("code", Some("ab")),
        ("fixed", Some("0x00FF10")),
        ("raw", Some("0xC328")),
        ("js", Some(&js)),
        ("day", Some("2024-02-29")),
        ("at", Some("2024-02-29 12:34:56.123456")),
        ("ts", Some(millis)),
        ("span", Some("-838:59:59")),
        ("yr", Some("2024")),
        ("mood", Some("it's")),
        ("tags", Some("a,c")),
        ("zero", Some(zero)),
    ]);
    let add = Change::Insert {
        values: row.clone(),
    };
    session.apply(&path, &[add]).await.unwrap();
    assert_eq!(all(&session, &path).await, std::slice::from_ref(&row));
    // Its neighbour has the same key once both are rounded to a double.
    let neighbour = insert(&[
        ("id", Some("18446744073709551614")),
        ("part", Some("0x00FF")),
    ]);
    session.apply(&path, &[neighbour]).await.unwrap();
    // Every column takes part in the check that the row is still the same.
    let changed = match server.is_singlestore() {
        true => &[("flag", None)][..],
        false => &[("flag", None), ("id", Some(new_id))],
    };
    let update = Change::Update {
        row: row.clone(),
        values: values(changed),
    };
    session.apply(&path, &[update]).await.unwrap();
    let rows = all(&session, &path).await;
    assert_eq!(rows.len(), 2);
    let changed = rows.iter().find(|row| row[0].1.as_deref() == Some(new_id));
    assert_eq!(changed.unwrap()[5].1, None);
    for row in rows {
        let delete = Change::Delete { row };
        session.apply(&path, &[delete]).await.unwrap();
    }
    assert!(all(&session, &path).await.is_empty());
}

/// They stop SingleStore as soon as a value is bound.
async fn refuses_names_with_quotes(server: Server) {
    let columns = "id int PRIMARY KEY, `it's` varchar(8))";
    let (session, path) = scratch(&server, "quotes", columns).await;
    let row = insert(&[("id", Some("1")), ("it's", Some("x"))]);
    let error = session.apply(&path, &[row]).await.unwrap_err();
    assert!(error.to_string().contains("quotes"), "{error}");
    assert!(all(&session, &path).await.is_empty());
}

/// Without transactions, the changes before the error stay, and Rowdeo says how many.
async fn counts_the_changes_without_transactions(server: Server) {
    let columns = "id int PRIMARY KEY) ENGINE = MyISAM";
    let (session, path) = scratch(&server, "engine", columns).await;
    let changes = ["1", "2", "1", "3"].map(|id| insert(&[("id", Some(id))]));
    let sql = session.preview(&path, &changes[..1]).await.unwrap();
    assert!(sql.starts_with("INSERT"), "{sql}");
    let applied = session.apply(&path, &changes).await.unwrap();
    assert_eq!(applied.count, 2);
    assert!(
        applied
            .error
            .unwrap()
            .to_string()
            .starts_with("Change 3 of 4")
    );
    assert_eq!(all(&session, &path).await.len(), 2);
}

async fn refuses_edits_where_it_must(server: Server) {
    let session = server.connect(false).await;
    let view = path(["shop", "customer_totals"]);
    let no_key = path(["demo", "million"]);
    assert_eq!(session.editing(&view).await.unwrap(), Editing::default());
    assert!(session.apply(&view, &[insert(&[])]).await.is_err());
    let editing = session.editing(&no_key).await.unwrap();
    assert!(editing.insert && editing.key.is_empty());
    let delete = Change::Delete {
        row: values(&[("id", Some("1"))]),
    };
    let error = session.apply(&no_key, &[delete]).await.unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)), "{error:?}");
}

async fn connection_errors_are_clear_and_hold_no_secret(server: Server) {
    let mut wrong = server.config(false);
    wrong.password = Secret::new("hunter2");
    let error = server.refused(wrong).await;
    assert!(!error.to_string().contains("hunter2"));
    assert_eq!(code(error), "1045");
    let mut wrong = server.config(false);
    wrong.database = Some("nope".into());
    let unknown = match server.product {
        "starrocks" => "5501",
        _ => "1049",
    };
    assert_eq!(code(server.refused(wrong).await), unknown);
    // Its certificate is its own: the password must not leave.
    let mut secure = server.config(false);
    secure.tls = Tls::Verify;
    let error = server.refused(secure).await;
    assert!(error.to_string().contains("TLS"), "{error}");
}

async fn reads_places(server: Server) {
    let session = server.connect(true).await;
    // MySQL reads the latitude first in this system, MariaDB does not: both store it last.
    let paris = match server.product {
        "mysql" => "POINT(48.85 2.35)",
        _ => "POINT(2.35 48.85)",
    };
    let sql = format!(
        "SELECT ST_GeomFromText('{paris}', 4326),
            ST_GeomFromText('GEOMETRYCOLLECTION(POINT(1 2), LINESTRING(0 0, 1 1))')"
    );
    let texts = [
        "POINT (2.35 48.85)°",
        "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))",
    ];
    rowdeo_testkit::check_places(&MysqlDriver, session.as_ref(), &sql, &texts).await;
}

async fn copies_every_type_as_sql(server: Server) {
    let session = server.connect(false).await;
    // Its catalog leaves out the backticks: such a table cannot be found there.
    let copy = match server.product {
        "starrocks" => "copied types",
        _ => "copied `types",
    };
    let (from, to) = (path(["demo", "types"]), path(["scratch", copy]));
    let table = format!("scratch.`{}`", copy.replace('`', "``"));
    // The test data has zero dates, which the servers refuse by default.
    let create = format!(
        "SET sql_mode = 'STRICT_ALL_TABLES'; DROP TABLE IF EXISTS {table};
        CREATE TABLE {table} LIKE demo.types"
    );
    rowdeo_testkit::copy_types(&MysqlDriver, session.as_ref(), &from, (&to, &create)).await;
    let mut execution = session.open().await.unwrap();
    run(&mut execution, &format!("DROP TABLE {table}"))
        .await
        .unwrap();
}

async fn keeps_the_common_contract(server: Server) {
    rowdeo_testkit::check(rowdeo_testkit::Sample {
        driver: &MysqlDriver,
        product: server.product,
        config: server.config(false),
        table: &["demo", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some("SELECT SLEEP(30)"),
    })
    .await;
}

async fn explains_statements(server: Server) {
    let (session, _) = scratch(&server, "plans", "id bigint, name varchar(9))").await;
    let table = "scratch.`edit ``plans`";
    let fill = format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b'), (3, 'c')");
    let mut execution = session.open().await.unwrap();
    run(&mut execution, &fill).await.unwrap();
    let config = server.config(false);
    let plans =
        rowdeo_testkit::check_plans(&MysqlDriver, server.product, config, table, ":id").await;
    if server.product == "tidb" {
        assert_eq!(plans.len(), 1);
        return;
    }
    assert_eq!(plans[1].weight, Some(Weight::Time));
    // Planning could run a function that writes: the server only plans that with write access.
    let session = server.connect(true).await;
    let ways = session.explain(&format!("DELETE FROM {table}"), false);
    let mut execution = session.open().await.unwrap();
    let refused = plan::explain(&mut *execution, &ways, &vec![], false).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.starts_with(READ_ONLY_REFUSAL), "{refused}");
    // UPDATE and DELETE have no tree in MySQL.
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    let planned = plan::explain(&mut *execution, &ways, &vec![], false).await;
    assert!(!planned.unwrap().steps.is_empty());
}

async fn a_plan_says_how_a_table_is_read(server: Server) {
    let columns = "id int PRIMARY KEY, x int, y int, KEY by_x (x))";
    let (session, _) = scratch(&server, "reads", columns).await;
    let mut execution = session.open().await.unwrap();
    let table = "scratch.`edit ``reads`";
    let digits = "(SELECT 0 d UNION SELECT 1 UNION SELECT 2 UNION SELECT 3 UNION SELECT 4
        UNION SELECT 5 UNION SELECT 6 UNION SELECT 7 UNION SELECT 8 UNION SELECT 9)";
    for sql in [
        format!(
            "INSERT INTO {table} SELECT n, n, n FROM
            (SELECT a.d * 100 + b.d * 10 + c.d AS n FROM {digits} a, {digits} b, {digits} c) numbers"
        ),
        format!("ANALYZE TABLE {table}"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    for (what, how, index) in [
        ("* FROM t WHERE y = 5", How::Table, None),
        ("x FROM t", How::WholeIndex, Some("by_x")),
        ("* FROM t WHERE x = 5", How::Index, Some("by_x")),
        ("* FROM t WHERE x < 5", How::Index, Some("by_x")),
    ] {
        let sql = format!(
            "SELECT {}",
            what.replace("FROM t", &format!("FROM {table} AS t"))
        );
        let reads = rowdeo_testkit::reads(&*session, &sql, false).await;
        let wanted = Reads::new("t", how, index.map(str::to_owned));
        assert_eq!(Some(reads), wanted, "{what}");
    }
}

async fn keeps_a_transaction_open(server: Server) {
    // Not the table of the contract, which another test reads at the same time.
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS kept_open",
        "CREATE TABLE kept_open (id bigint PRIMARY KEY, name text)",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    rowdeo_testkit::check_transactions(rowdeo_testkit::Sample {
        driver: &MysqlDriver,
        product: server.product,
        config: server.config(false),
        table: &["demo", "kept_open"],
        select: "SELECT id, name FROM kept_open ORDER BY id",
        write: "INSERT INTO kept_open VALUES (5, 'no')",
        slow: None,
    })
    .await;
    run(&mut execution, "DROP TABLE kept_open").await.unwrap();

    // What commits on its own is said by the server, and expected by the driver.
    for (sql, commits) in [
        ("CREATE TABLE IF NOT EXISTS contract (id int)", true),
        ("CREATE TABLE contract (id int)", true),
        ("SELECT * FROM contract", false),
        ("SELECT * FROM nowhere", false),
        ("INSERT INTO nowhere VALUES (1)", false),
    ] {
        execution.begin().await.unwrap();
        run(&mut execution, sql).await.ok();
        let state = execution.transaction().await.unwrap();
        assert_eq!(state == Transaction::None, commits, "{sql}");
        assert_eq!(MysqlDriver.commits(sql), commits, "{sql}");
        execution.end(false).await.unwrap();
    }
}

/// `test(arguments)` for each function above that the server must pass. `heavy` is `all()` for yes
/// and `any()` for no.
async fn explore(
    session: &Arc<dyn Session>,
    path: &[String],
    filter: &str,
    whole: bool,
) -> (Exploration, Vec<Parts>) {
    let query = ExploreQuery {
        path: path.to_vec(),
        filter: filter.into(),
        whole,
    };
    let read = read_exploration(session.as_ref(), &query).await;
    read.unwrap_or_else(|error| panic!("{path:?}: {error}"))
}

/// Lower bounds.
fn bins(parts: &Parts) -> Vec<&str> {
    let bins = part(parts, "bin").into_iter();
    bins.map(|bin| bin[0].as_deref().unwrap()).collect()
}

async fn explores_every_table_and_view(server: Server) {
    let session = server.connect(false).await;
    for database in ["demo", "shop", server.odd_table()[0]] {
        for node in session.introspect(&[database.into()]).await.unwrap() {
            if ["million", "ready"].contains(&&*node.name) {
                continue;
            }
            let path = path([database, &node.name]);
            let (plan, parts) = explore(&session, &path, "", false).await;
            for (column, parts) in plan.columns.iter().zip(&parts) {
                assert_eq!(part(parts, "rows").len(), 1, "{} {column:?}", node.name);
                check_filters(session.as_ref(), &path, parts).await;
            }
        }
    }
    let orders = explore(&session, &path(["shop", "orders"]), "", false)
        .await
        .1;
    assert_eq!(bins(&orders[2])[..3], ["0", "50", "100"]);
    assert_eq!(bins(&orders[3])[..2], ["2023-12-31", "2024-01-02"]);
}

async fn explores_numbers_and_dates_at_their_limits(server: Server) {
    let session = server.connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS scratch.steps",
        "CREATE TABLE scratch.steps (id int, tenths double, close bigint, small decimal(38, 18), day date, at datetime,
            wide decimal(38, 0))",
        "INSERT INTO scratch.steps SELECT id, id / 10e0 - 50, 9007199254740993 + id, id * 0.000000000000000001,
            DATE_ADD('2020-01-15', INTERVAL id DAY),
            CASE id WHEN 1 THEN '1000-05-05' WHEN 2 THEN '9999-12-31 23:59:59' ELSE '2000-01-01' END,
            CAST('-1000000000000000000000000000000' AS DECIMAL(38, 0)) + id
            FROM demo.million WHERE id <= 1000",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let path = path(["scratch", "steps"]);
    let (_, parts) = explore(&session, &path, "", false).await;
    for parts in &parts[..7] {
        let bins = bins(parts);
        assert!((5..=31).contains(&bins.len()), "{bins:?}");
        check_filters(session.as_ref(), &path, parts).await;
        let counts = part(parts, "bin").into_iter();
        let counts = counts.map(|bin| bin[2].as_deref().unwrap().parse::<u32>().unwrap());
        assert_eq!(counts.sum::<u32>(), 1000, "{bins:?}");
    }
    assert_eq!(bins(&parts[1])[..3], ["-50", "-45", "-40"]);
    assert_eq!(bins(&parts[3])[1], "0.00000000000000005");
    assert_eq!(bins(&parts[4])[..2], ["2020-01-01", "2020-04-01"]);
    assert_eq!(bins(&parts[6])[0], "-1000000000000000000000000000000");
    // They all rise together.
    let correlation: f64 = parts[7][0][3].as_deref().unwrap().parse().unwrap();
    assert!((correlation - 1.0).abs() < 1e-6, "{correlation}");
    run(&mut execution, "DROP TABLE scratch.steps")
        .await
        .unwrap();
}

async fn explores_a_big_table_by_its_first_rows(server: Server) {
    let session = server.connect(false).await;
    let path = path(["demo", "million"]);
    let (plan, parts) = explore(&session, &path, "", false).await;
    assert_eq!(plan.scope, Scope::First { rows: 100_000 });
    // All columns tell of the same rows, except where only a key could say which come first.
    let any = matches!(server.product, "singlestore" | "doris" | "starrocks");
    for (parts, last) in parts
        .iter()
        .zip(["100000", "", "100000.1", "2024-01-02 03:46:40"])
    {
        assert_eq!(part(parts, "rows")[0][2].as_deref(), Some("100000"));
        let highest = part(parts, "max").first().and_then(|max| max[0].clone());
        assert!(any || highest.unwrap_or_default().starts_with(last));
    }
    let (plan, parts) = explore(&session, &path, "id > 900000 -- note", true).await;
    assert_eq!(plan.scope, Scope::Whole);
    assert_eq!(part(&parts[1], "rows")[0][2].as_deref(), Some("100000"));
    let view = self::path(["shop", "customer_totals"]);
    let (plan, _) = explore(&session, &view, "", false).await;
    assert_eq!(plan.scope, Scope::First { rows: 100_000 });
}

async fn a_query_laid_out_gives_the_same_rows(server: Server) {
    let queries = [
        // The name of a column is the text of its expression.
        "select a+  1,count( * ) ,  ( 2 ),  a  from (select 1 as a) t group by a",
        "select `a+  1`  from (select a+  1 from (select 1 as a) t) u",
        "select 'a' 'b'  as c, 'it\\'s  ', \"d  e\" , 5--1  as f, # g  h\n  2 as i",
    ];
    // TiDB has no read-only connection.
    let session = server.connect(server.product != "tidb").await;
    rowdeo_testkit::check_layout(&MysqlDriver, session.as_ref(), &queries).await;
}

async fn shows_definitions(server: Server) {
    let session = server.connect(false).await;
    let table = "CREATE TABLE `def ``x``` (
        id int PRIMARY KEY, a varchar(9) DEFAULT 'b;''', KEY (a))";
    let view = "CREATE VIEW def_view AS SELECT 1 AS a";
    for (name, create, drop) in [
        ("def `x`", table, "DROP TABLE IF EXISTS `def ``x```"),
        ("def_view", view, "DROP VIEW IF EXISTS def_view"),
    ] {
        let path = ["demo", name];
        rowdeo_testkit::check_definition(&MysqlDriver, session.as_ref(), &path, create, drop).await;
    }
}

async fn edits_and_calls_routines(server: Server) {
    let id = std::process::id();
    for (kind, create, call) in [
        (
            NodeKind::Function,
            "CREATE FUNCTION scratch.$() RETURNS varchar(20) CHARACTER SET utf8mb4 DETERMINISTIC
            BEGIN DECLARE a int; SET a = 1; RETURN 'one'; END",
            "SELECT `scratch`.$();\n",
        ),
        (
            NodeKind::Procedure,
            "CREATE PROCEDURE scratch.$(OUT `a b` varchar(20) CHARACTER SET utf8mb4)
            BEGIN SET `a b` = 'one'; END",
            "CALL `scratch`.$(@`p1`);\nSELECT @`p1` AS `p1`;\n",
        ),
    ] {
        // Both have the same name.
        let name = format!("rou é'\"`]( {id}");
        let quoted = |text: &str| text.replace('$', &MysqlDriver.quote(&name));
        let word = if kind == NodeKind::Function {
            "FUNCTION"
        } else {
            "PROCEDURE"
        };
        let made = rowdeo_testkit::Made {
            kind,
            path: &["scratch", &name],
            create: &quoted(create),
            drop: &quoted(&format!("DROP {word} scratch.$")),
            call: &quoted(call),
        };
        let config = server.config(false);
        rowdeo_testkit::check_routines(&MysqlDriver, server.product, config, made).await;
    }
}

/// The server runs a routine with the settings of the session that made it.
async fn keeps_the_settings_of_a_routine(server: Server) {
    let session = server.connect(false).await;
    let session = &*session;
    let name = format!("settings_{}", std::process::id());
    let path = ["scratch".to_owned(), name.clone()];
    let kind = NodeKind::Procedure;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "SET SESSION sql_mode = 'ANSI_QUOTES', collation_connection = utf8mb4_bin".to_owned(),
        format!("CREATE PROCEDURE scratch.{name}(IN a int, INOUT b int) SET b = a + b"),
    ] {
        rowdeo_core::finish(&mut *execution, &sql).await.unwrap();
    }
    let first = session.routine(&path, kind).await.unwrap();
    assert!(
        first
            .state
            .starts_with("SET SESSION sql_mode = 'ANSI_QUOTES'")
    );
    let sql = first.sql.replace("a + b", "a - b");
    let plan = session.plan_routine(&path, kind, &sql, &first).await;
    let statements = plan.unwrap().statements;
    let done = routine::run(session, &path, kind, &sql, &first.state, &statements);
    let second = done.await.unwrap();
    assert_eq!(second.state.lines().next(), first.state.lines().next());
    assert!(second.state.contains("a - b"));

    // MySQL drops the old one first. If the last step then fails, it comes back as it was.
    if server.product == "mysql" {
        let mut failing = statements[..4].to_vec();
        failing.push("CREATE PROCEDURE nonsense".into());
        let failed = session.replace(&path, kind, &sql, &second, &failing).await;
        let failed = failed.unwrap_err().to_string();
        assert!(failed.contains("put it back"), "{failed}");
        assert_eq!(session.routine(&path, kind).await.unwrap(), second);
    }

    let script = session.call(&path, kind).await.unwrap();
    let written =
        format!("SET @`b` = :b;\nCALL `scratch`.`{name}`(:a, @`b`);\nSELECT @`b` AS `b`;\n");
    assert_eq!(script, written);
    let values = vec![
        ("a".to_owned(), Some("9".to_owned())),
        ("b".to_owned(), Some("2".to_owned())),
    ];
    let mut last = vec![];
    for statement in MysqlDriver.split(&script) {
        if session.parameters(statement).is_empty() {
            execution.start(statement).await.unwrap();
        } else {
            execution.start_with(statement, &values).await.unwrap();
        }
        loop {
            let batch = execution.next_batch(9).await.unwrap();
            last = if batch.rows.is_empty() {
                last
            } else {
                batch.rows
            };
            if batch.done {
                break;
            }
        }
    }
    assert_eq!(last, [[Some("7".to_owned())]]);
    let drop = format!("DROP PROCEDURE scratch.{name}");
    rowdeo_core::finish(&mut *execution, &drop).await.unwrap();
}

async fn renames_empties_and_drops(server: Server) {
    let site = rowdeo_testkit::Site {
        config: server.config(false),
        parent: &["scratch"],
        prefix: "scratch.",
        // The number that comes next must not count as a change.
        table: "(id int AUTO_INCREMENT PRIMARY KEY, name varchar(50))",
    };
    rowdeo_testkit::check_actions(&MysqlDriver, server.product, site).await;
}

async fn shows_and_ends_what_runs(server: Server) {
    let (session, reader) = (server.connect(false).await, server.connect(true).await);
    let busy = rowdeo_testkit::Busy {
        hold: &[
            "CREATE TABLE scratch.NAME (id int PRIMARY KEY)",
            "INSERT INTO scratch.NAME VALUES (1)",
            "BEGIN",
            "UPDATE scratch.NAME SET id = 2",
        ],
        wait: &["UPDATE scratch.NAME SET id = 3"],
    };
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_activity(&MysqlDriver, server.product, sessions, busy).await;
    let mut execution = session.open().await.unwrap();
    let drop = format!("DROP TABLE scratch.activity{}", std::process::id());
    rowdeo_testkit::run(&mut execution, &drop).await.unwrap();
}

async fn makes_and_drops_accounts(server: Server) {
    // The usual one may not give the rights that it has.
    let mut config = server.config(false);
    config.user = "root".into();
    rowdeo_testkit::check_access(rowdeo_testkit::Door {
        driver: &MysqlDriver,
        product: server.product,
        config,
        place: Some("%"),
        select: "SELECT id FROM demo.contract",
        table: &["demo", "contract"],
        role: None,
    })
    .await;
}

/// `performance_schema` is off by default in MariaDB. Rowdeo closes the statements it prepares.
async fn counts_the_heaviest_statements(server: Server) {
    let (session, reader) = (server.connect(false).await, server.connect(true).await);
    let off = (server.product == "mariadb").then_some("performance_schema=ON");
    let before = ["PREPARE NAME FROM 'SELECT SLEEP(2) AS NAME'"];
    let sessions = [&*session, &*reader];
    let (product, sql) = (server.product, "EXECUTE NAME");
    rowdeo_testkit::check_heaviest(&MysqlDriver, product, sessions, &before, sql, off).await;
}

async fn reads_the_migrations(server: Server) {
    let (session, reader) = (server.connect(false).await, server.connect(true).await);
    rowdeo_testkit::check_migrations(
        &MysqlDriver,
        server.product,
        [&*session, &*reader],
        &["scratch"],
        "scratch.",
        ["varchar(200)", "int", "boolean"],
        "",
    )
    .await;
}

/// The foreign key has its own index, which the server needs.
async fn checks_the_indexes(server: Server) {
    let (session, reader) = (server.connect(false).await, server.connect(true).await);
    // MariaDB counts nothing, as usual.
    let expected: &[&str] = match server.product {
        "mariadb" => &["a1_$: repeats ab_$", "b1_$: repeats uniq_$"],
        _ => &[
            "a1_$: repeats ab_$",
            "ab_$: unused",
            "ad_$: unused",
            "b1_$: repeats uniq_$",
            "part_$: unused",
        ],
    };
    rowdeo_testkit::check_indexes(
        &MysqlDriver,
        server.product,
        [&*session, &*reader],
        &["scratch"],
        [&[
            "CREATE TABLE scratch.parent_$ (id int PRIMARY KEY)",
            "CREATE TABLE scratch.child_$ (id int PRIMARY KEY, a int, b varchar(50), c int, INDEX a1_$ (a), INDEX ab_$ (a, b), INDEX ad_$ (a DESC), INDEX part_$ (b(5)), UNIQUE uniq_$ (b), INDEX b1_$ (b), CONSTRAINT fk_$ FOREIGN KEY (c) REFERENCES scratch.parent_$ (id))",
        ], &[
            "DROP TABLE scratch.child_$",
            "DROP TABLE scratch.parent_$",
        ]],
        expected,
    )
    .await;
}

async fn compares_two_databases(server: Server) {
    let session = server.connect(false).await;
    rowdeo_testkit::check_structure(
        &MysqlDriver,
        server.product,
        [(&*session, &["$_a"]), (&*session, &["scratch"])],
        [&[
            "CREATE DATABASE $_a",
            "CREATE TABLE $_a.a_$ (id int AUTO_INCREMENT PRIMARY KEY, name varchar(20) DEFAULT 'x')",
            "INSERT INTO $_a.a_$ (name) VALUES ('y')",
            "CREATE TABLE $_a.b_$ (id int PRIMARY KEY, a bigint NOT NULL DEFAULT 3, at timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP, note text COMMENT 'it''s, new', twice int AS (a * 2) STORED, p int, INDEX by_a_$ (a DESC), INDEX part_$ (note(5)), CONSTRAINT fk_$ FOREIGN KEY (p) REFERENCES $_a.a_$ (id) ON DELETE CASCADE)",
            "CREATE TABLE $_a.c_$ (id int AUTO_INCREMENT PRIMARY KEY, at datetime DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT 'last', a int, FOREIGN KEY (a) REFERENCES $_a.a_$ (id))",
        ], &[
            "CREATE TABLE scratch.a_$ (id int AUTO_INCREMENT PRIMARY KEY, name varchar(20) DEFAULT 'x')",
            "CREATE TABLE scratch.b_$ (id int PRIMARY KEY, a int, note text COMMENT 'old', old int, p int, INDEX by_old_$ (old)) ENGINE = InnoDB ROW_FORMAT = COMPRESSED",
        ], &[
            "DROP DATABASE $_a",
            "DROP TABLE scratch.b_$", "DROP TABLE scratch.c_$", "DROP TABLE scratch.a_$",
        ]],
        &[
            "b_$ ~column a",
            "b_$ +column at",
            "b_$ ~column note",
            "b_$ +column twice !",
            "b_$ -column old",
            "b_$ +index by_a_$",
            "b_$ +index part_$ !",
            "b_$ +index fk_$",
            "b_$ +foreign fk_$",
            "b_$ -index by_old_$",
            "b_$ ~options  !",
        ],
    )
    .await;
}

async fn changes_and_makes_tables(server: Server) {
    let site = rowdeo_testkit::Site {
        config: server.config(false),
        parent: &["scratch"],
        prefix: "scratch.",
        table: "(id int AUTO_INCREMENT PRIMARY KEY, name varchar(50))",
    };
    rowdeo_testkit::check_design(
        &MysqlDriver,
        server.product,
        site,
        ["int", "bigint", "varchar(50)"],
    )
    .await;
}

/// What the form does not show stays as it is.
async fn keeps_what_the_form_does_not_show(server: Server) {
    let session = server.connect(false).await;
    let session = &*session;
    let mut execution = session.open().await.unwrap();
    let is_mariadb = server.product == "mariadb";
    let [parent, table] = ["parent", "child"].map(|n| format!("shape_{n}_{}", std::process::id()));
    let sql = |text: &str| text.replace("$p", &parent).replace("$t", &table);
    for text in [
        "CREATE TABLE scratch.$p (id int PRIMARY KEY, other int, UNIQUE (other))",
        "INSERT INTO scratch.$p VALUES (1, 1)",
        "CREATE TABLE scratch.$t (
            id int unsigned AUTO_INCREMENT PRIMARY KEY COMMENT 'it''s, (here)',
            p int,
            name varchar(20) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT 'a,)''b',
            kind enum('x', 'y,z') DEFAULT 'x',
            at timestamp(3) NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3),
            twice int GENERATED ALWAYS AS (char_length(name)) STORED,
            note text,
            CONSTRAINT away_$t FOREIGN KEY (p) REFERENCES scratch.$p (id) ON DELETE CASCADE,
            KEY partly (name(5), kind), KEY plain (kind, name), FULLTEXT KEY words (note),
            CONSTRAINT more_$t CHECK (length(name) < 15))",
        "INSERT INTO scratch.$t (p, name, at) VALUES (1, 'ten chars!', '2020-01-01')",
    ] {
        run(&mut execution, &sql(text)).await.unwrap();
    }
    let path = path(["scratch", &table]);
    let order = async || rowdeo_testkit::order(session, &path).await.unwrap();
    let apply = async |order: &_| {
        rowdeo_testkit::reshape(&MysqlDriver, server.product, session, order).await
    };
    let mut wanted = order().await;
    for (name, fixed) in [("partly", true), ("plain", false), ("words", true)] {
        let mut parts = wanted.draft.parts.iter();
        let part = parts.find(|part| part.now.name == name).unwrap();
        assert_eq!(part.now.fixed.is_some(), fixed, "{name}");
    }
    assert!(wanted.draft.columns[5].now.computed.is_some());

    // Each column that changes is written whole.
    let columns = &mut wanted.draft.columns;
    columns[0].now.type_name = "bigint unsigned".into();
    columns[4].now.nullable = false;
    columns[6].now.name = "Note `x`".into();
    let others = |order: &rowdeo_core::design::Order| {
        let columns = order.draft.columns.iter();
        columns
            .map(|column| column.now.other.clone())
            .collect::<Vec<_>>()
    };
    let before = others(&wanted);
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(work.all_or_nothing && work.statements.len() == 1);
    assert!(done.error.is_none(), "{done:?} {work:#?}");
    let after = order().await;
    assert_eq!(others(&after), before);
    let default = after.draft.columns[2].now.default.as_deref();
    assert_eq!(default, Some("'a,)''b'"));
    // No value was touched, not even the one that follows the updates.
    let row = "SELECT concat(name, year(at), twice) FROM scratch.$t";
    let row = run(&mut execution, &sql(row)).await.unwrap().1;
    assert_eq!(row[0][0].as_deref(), Some("ten chars!202010"));

    // A value that does not fit is an error, never cut.
    let mut wanted = order().await;
    wanted.draft.columns[2].now.type_name = "varchar(5)".into();
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_some() && done.count == 0);
    assert_eq!(order().await.state, wanted.state);

    // The same name again needs two statements, and what the first did stays.
    let mut wanted = order().await;
    let mut parts = wanted.draft.parts.iter_mut();
    let key = parts.find(|part| part.now.kind == rowdeo_core::PartKind::Foreign);
    let key = &mut key.unwrap().now;
    assert_eq!(key.to, ["scratch", &parent]);
    key.others = vec!["other".into()];
    key.on_delete = String::new();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(!work.all_or_nothing && work.statements.len() == 2);
    assert!(done.error.is_none() && done.count == 2, "{done:?}");
    let mut wanted = order().await;
    let mut parts = wanted.draft.parts.iter_mut();
    let key = parts.find(|part| part.now.kind == rowdeo_core::PartKind::Foreign);
    key.unwrap().now.others = vec!["nope".into()];
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_some() && done.count == 1, "{done:?}");
    let left = order().await.draft.parts;
    assert!(
        left.iter()
            .all(|part| part.now.kind != rowdeo_core::PartKind::Foreign)
    );

    // A default that is an expression.
    let mut wanted = order().await;
    wanted.draft.columns[6].now.default = Some("concat('a', 'b')".into());
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_none(), "{is_mariadb} {done:?}");
    for name in [&table, &parent] {
        run(&mut execution, &format!("DROP TABLE scratch.{name}"))
            .await
            .unwrap();
    }
}

async fn follows_relations(server: Server) {
    let model = match server.product {
        "doris" => "UNIQUE KEY",
        "starrocks" => "PRIMARY KEY",
        _ => "",
    };
    let create = |sql: &str| match sql.split_once(", PRIMARY KEY (") {
        // Their key comes after the columns.
        Some((columns, key)) if !model.is_empty() => {
            let key = key.trim_end_matches(')');
            format!(
                "{columns}) {model} ({key}) DISTRIBUTED BY HASH ({key}) BUCKETS 1
                PROPERTIES ('replication_num' = '1')"
            )
        }
        _ => sql.to_owned(),
    };
    let config = server.config(false);
    let parent = ["scratch"];
    rowdeo_testkit::check_relations(&MysqlDriver, server.product, config, &parent, create).await;
}

async fn finds_lists_of_values(server: Server) {
    let types = ["bigint", "decimal(20, 2)", "date", "datetime(6)", "text"];
    let mut config = server.config(false);
    config.database = Some("scratch".into());
    rowdeo_testkit::check_lists(&MysqlDriver, server.product, config, types, "").await;
}

macro_rules! server {
    ($name:ident, $port:literal, heavy: $heavy:meta, $($test:ident($($argument:expr),*))*) => {
        mod $name {
            use super::*;

            $(#[tokio::test]
            #[cfg_attr($heavy, ignore = "needs a lot of memory: start this server alone")]
            async fn $test() {
                let server = Server { product: stringify!($name), port: $port };
                super::$test(server $(, $argument)*).await;
            })*
        }
    };
}

server! { mysql, 55500, heavy: any(),
    explains_statements()
    a_plan_says_how_a_table_is_read()
    reads_the_migrations()
    shows_and_ends_what_runs()
    makes_and_drops_accounts()
    counts_the_heaviest_statements()
    checks_the_indexes()
    compares_two_databases()
    values_are_never_part_of_the_sql()
    keeps_a_transaction_open()
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    edits_and_calls_routines()
    keeps_the_settings_of_a_routine()
    renames_empties_and_drops()
    changes_and_makes_tables()
    keeps_what_the_form_does_not_show()
    follows_relations()
    finds_lists_of_values()
    reads_places()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    reads_every_type_without_loss(&[])
    read_only_cannot_be_escaped()
    settings_last_for_the_whole_file(true)
    writes_when_asked_to()
    procedures_do_not_hide_results()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    edits_rows_and_shows_the_sql_first()
    a_failed_change_undoes_the_others()
    edits_rows_of_every_type()
    counts_the_changes_without_transactions()
    refuses_edits_where_it_must()
    connection_errors_are_clear_and_hold_no_secret()
}

server! { mariadb, 55501, heavy: any(),
    explains_statements()
    a_plan_says_how_a_table_is_read()
    reads_the_migrations()
    shows_and_ends_what_runs()
    makes_and_drops_accounts()
    counts_the_heaviest_statements()
    checks_the_indexes()
    compares_two_databases()
    values_are_never_part_of_the_sql()
    keeps_a_transaction_open()
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    edits_and_calls_routines()
    keeps_the_settings_of_a_routine()
    renames_empties_and_drops()
    changes_and_makes_tables()
    keeps_what_the_form_does_not_show()
    follows_relations()
    finds_lists_of_values()
    reads_places()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    reads_every_type_without_loss(&[("js", "text", r#"{"b": 1.10, "a": 1234567890123456789}"#, "null")])
    read_only_cannot_be_escaped()
    settings_last_for_the_whole_file(true)
    writes_when_asked_to()
    procedures_do_not_hide_results()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    edits_rows_and_shows_the_sql_first()
    a_failed_change_undoes_the_others()
    edits_rows_of_every_type()
    counts_the_changes_without_transactions()
    refuses_edits_where_it_must()
    connection_errors_are_clear_and_hold_no_secret()
    blocks_cannot_escape_read_only()
}

server! { tidb, 55502, heavy: any(),
    explains_statements()
    values_are_never_part_of_the_sql()
    keeps_a_transaction_open()
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    follows_relations()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    reads_every_type_without_loss(&[])
    another_server_cannot_pass_for_read_only()
    settings_last_for_the_whole_file(false)
    writes_when_asked_to()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    edits_rows_and_shows_the_sql_first()
    a_failed_change_undoes_the_others()
    edits_rows_of_every_type()
    refuses_edits_where_it_must()
    connection_errors_are_clear_and_hold_no_secret()
}

server! { singlestore, 55503, heavy: all(),
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    follows_relations()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    reads_every_type_without_loss(&[
        ("js", "json", r#"{"a":1234567890123456789,"b":1.5}"#, "null"),
        ("day", "date", "2024-02-29", "1000-01-01"),
        ("at", "datetime", "2024-02-29 12:34:56.123456", "1000-01-01 00:00:00.000000"),
        ("ts", "timestamp", "2024-02-29 12:34:56", "1970-01-02 00:00:00"),
        ("span", "time", "-838:59:59.000000", "00:00:00.500000"),
    ])
    another_server_cannot_pass_for_read_only()
    settings_last_for_the_whole_file(false)
    writes_when_asked_to()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    edits_rows_and_shows_the_sql_first()
    a_failed_change_undoes_the_others()
    edits_rows_of_every_type()
    refuses_names_with_quotes()
    refuses_edits_where_it_must()
    connection_errors_are_clear_and_hold_no_secret()
}

/// No server is needed for these.
mod any {
    use super::*;

    #[tokio::test]
    async fn untrusted_certificates_are_refused() {
        let key = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![key.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
            )
            .unwrap();
        let (port, accepted) = pretend(true, move |mut stream| async move {
            // The request for TLS, which holds no name yet.
            stream.read_exact(&mut [0; 36]).await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            acceptor.accept(stream).await.is_ok()
        })
        .await;
        let error = refused(port).await;
        assert!(error.to_string().contains("certificate"), "{error}");
        assert!(!accepted.await.unwrap());
    }

    #[tokio::test]
    async fn a_server_without_tls_gets_nothing() {
        let (port, sent) = pretend(false, |mut stream| async move {
            let mut sent = vec![];
            stream.read_to_end(&mut sent).await.ok();
            sent.is_empty()
        })
        .await;
        let error = refused(port).await;
        assert!(
            error.to_string().contains("does not support TLS"),
            "{error}"
        );
        assert!(sent.await.unwrap());
    }

    async fn refused(port: u16) -> Error {
        let server = Server {
            product: "mysql",
            port,
        };
        let mut config = server.config(true);
        (config.host, config.tls) = ("localhost".into(), Tls::Verify);
        server.refused(config).await
    }

    /// Greets one client like a server, then does `next`.
    async fn pretend<F: Future<Output = bool> + Send + 'static>(
        tls: bool,
        next: impl FnOnce(tokio::net::TcpStream) -> F + Send + 'static,
    ) -> (u16, tokio::task::JoinHandle<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let flags: u32 = 0x000f_f7ff | if tls { 0x800 } else { 0 };
        let mut greeting = b"\x0a8.0\0\x01\0\0\0AAAAAAAA\0".to_vec();
        greeting.extend(&flags.to_le_bytes()[..2]);
        greeting.extend([45, 2, 0]);
        greeting.extend(&flags.to_le_bytes()[2..]);
        greeting.push(21);
        greeting.extend([0; 10]);
        greeting.extend(b"AAAAAAAAAAAA\0caching_sha2_password\0");
        let mut packet = (greeting.len() as u32).to_le_bytes().to_vec();
        packet.extend(greeting);
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(&packet).await.unwrap();
            next(stream).await
        });
        (port, served)
    }
}

server! { doris, 55504, heavy: all(),
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    follows_relations()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    another_server_cannot_pass_for_read_only()
    settings_last_for_the_whole_file(false)
    writes_when_asked_to()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    reads_analytic_types(
        r#"{"b":1.5,"a":1234567890123456789}"#,
        r#"[1, null, 3]|{"k":1}|{"a":1, "b":"x"}|192.168.0.1"#
    )
    edits_the_tables_of_doris()
    connection_errors_are_clear_and_hold_no_secret()
}

server! { starrocks, 55505, heavy: all(),
    keeps_the_common_contract()
    a_query_laid_out_gives_the_same_rows()
    shows_definitions()
    follows_relations()
    copies_every_type_as_sql()
    explores_every_table_and_view()
    explores_a_big_table_by_its_first_rows()
    explores_numbers_and_dates_at_their_limits()
    browses_every_level()
    another_server_cannot_pass_for_read_only()
    settings_last_for_the_whole_file(false)
    writes_when_asked_to()
    cancel_stops_the_query_on_the_server()
    an_idle_reader_blocks_the_server_and_dropping_it_frees_it()
    reads_a_million_rows()
    long_texts_are_whole()
    reads_tables_page_by_page()
    a_filter_cannot_add_a_statement()
    reads_analytic_types(
        r#"{"a": 1234567890123456789, "b": 1.5}"#,
        r#"[1,null,3]|{"k":1}|{"a":1,"b":"x"}|0x00FF10"#
    )
    refuses_every_edit()
    connection_errors_are_clear_and_hold_no_secret()
}

#[test]
fn lays_out_whole_scripts() {
    let script =
        "select  1;\nDELIMITER //\ncreate procedure p() begin select  1; end//\nselect  2//
DELIMITER ;\n/*!40101 SET  NAMES utf8 */;\nselect  3 # it's";
    let laid = rowdeo_testkit::lay_out(&MysqlDriver, script);
    let expected = script
        .replace("select  1;\nD", "select 1;\nD")
        .replace("select  2", "select 2")
        .replace("select  3", "select 3");
    assert_eq!(laid, expected);
    for script in [
        include_str!("../../../testdata/mysql/common.sql"),
        include_str!("../../../testdata/mysql/mysql.sql"),
        include_str!("../../../testdata/samples/mysql.sql"),
    ] {
        rowdeo_testkit::lay_out(&MysqlDriver, script);
    }
}
