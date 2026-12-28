//! Against the real server of testdata/sqlserver/compose.yml: start it first.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Batch, Cell, Change, Column, ConnectConfig, Driver, Editing, Error, Execution, Exploration,
    ExploreQuery, NodeKind, READ_ONLY_REFUSAL, Secret, Session, Sort, TableQuery, Tls,
    explore::Scope, routine,
};
use rowdeo_sqlserver::SqlServerDriver;
use rowdeo_testkit::{Parts, check_filters, part, read_exploration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

/// Held by the tests that change many tables, or the rows of `contract`: the server may end one of two
/// in a deadlock, and each would see what the other does.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn config(read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port: 55700,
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
    rowdeo_testkit::connect(&SqlServerDriver, "sqlserver", config(read_only))
        .await
        .expect("start testdata/sqlserver/compose.yml first")
}

async fn refused(config: ConnectConfig) -> Error {
    let connected = rowdeo_testkit::connect(&SqlServerDriver, "sqlserver", config).await;
    connected.err().expect("the server accepted the connection")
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
    let result = run(&mut execution, sql).await;
    result.unwrap_or_else(|error| panic!("{error}: {sql}")).1[0][0].clone()
}

fn code(error: Error) -> String {
    match error {
        Error::Server { code, .. } => code.unwrap(),
        other => panic!("not refused by the server: {other:?}"),
    }
}

fn path(names: [&str; 2]) -> Vec<String> {
    ["demo", names[0], names[1]].map(str::to_owned).to_vec()
}

const ODD: [&str; 2] = ["Odd \"[names]\"", "select <b>x</b>"];

#[tokio::test]
async fn keeps_the_common_contract() {
    let _changing = CHANGING.lock().await;
    rowdeo_testkit::check(rowdeo_testkit::Sample {
        driver: &SqlServerDriver,
        product: "sqlserver",
        config: config(false),
        table: &["demo", "dbo", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some("WAITFOR DELAY '00:00:30'"),
    })
    .await;
}

#[tokio::test]
async fn browses_every_level() {
    use NodeKind::*;
    // It also lists what the other tests make.
    let _changing = CHANGING.lock().await;
    let session = connect(true).await;
    let names = async |path: &[&str]| -> Vec<(NodeKind, String)> {
        let path: Vec<_> = path.iter().map(ToString::to_string).collect();
        let nodes = session.introspect(&path).await.unwrap();
        nodes.into_iter().map(|n| (n.kind, n.name)).collect()
    };
    assert_eq!(names(&[]).await, [(Database, "demo".into())]);
    let schemas = ["dbo", ODD[0], "scratch", "shop"].map(|name| (Schema, name.into()));
    assert_eq!(names(&["demo"]).await, schemas);
    let tables = [
        (View, "customer_totals".into()),
        (Table, "customers".into()),
        (Table, "orders".into()),
    ];
    assert_eq!(names(&["demo", "shop"]).await, tables);
    let columns = ["a [b] c", "Été"].map(|name| (Column, name.into()));
    assert_eq!(names(&["demo", ODD[0], ODD[1]]).await, columns);
    let details = async |path: &[String]| -> Vec<Option<String>> {
        let nodes = session.introspect(path).await.unwrap().into_iter();
        nodes.map(|node| node.detail).collect()
    };
    let orders = details(&path(["shop", "orders"])).await;
    assert_eq!(orders[2].as_deref(), Some("decimal(12, 2) not null"));
    let types = details(&path(["dbo", "types"])).await;
    for expected in [
        "nvarchar(max)",
        "char(5)",
        "nchar(5)",
        "datetimeoffset(3)",
        "hierarchyid",
        // `sysname` is an alias.
        "nvarchar(128)",
    ] {
        assert!(types.contains(&Some(expected.into())), "{expected}");
    }
    let tables = details(&["demo".into(), "dbo".into()]).await;
    let million = tables.iter().flatten();
    let sizes: Vec<_> = million
        .filter(|size| size.starts_with("1M rows, "))
        .collect();
    assert_eq!(sizes.len(), 1, "{tables:?}");
}

const TYPES: [(&str, &str, &str, &str); 38] = [
    ("id", "int", "1", "2"),
    ("tiny", "tinyint", "255", "0"),
    ("small", "smallint", "32767", "-32768"),
    (
        "big",
        "bigint",
        "9223372036854775807",
        "-9223372036854775808",
    ),
    (
        "num",
        "decimal",
        "1234567890123456789012345678.0123456789",
        "-0.0000000001",
    ),
    (
        "cash",
        "money",
        "922337203685477.5807",
        "-922337203685477.5808",
    ),
    ("coins", "smallmoney", "214748.3647", "-214748.3648"),
    ("flt", "real", "16777216", "1.5e-10"),
    ("dbl", "float", "0.1", "-1.7976931348623157e308"),
    ("flag", "bit", "1", "0"),
    ("txt", "nvarchar", "tab\t quote' newline\n é 🦀", ""),
    ("latin", "varchar", "œuf à 5 €", ""),
    // How the server sends it.
    ("utf8", "nvarchar", "é🦀", ""),
    ("greek", "varchar", "αβγ", ""),
    ("japanese", "varchar", "日本語", ""),
    ("dos", "varchar", "é░", ""),
    ("dos850", "varchar", "éÁ", ""),
    ("code", "char", "ab   ", "     "),
    ("ncode", "nchar", "é    ", "     "),
    ("bin", "varbinary", "0x00FF10", "0x"),
    ("fixed", "binary", "0x00FF10", "0x000000"),
    ("raw", "varbinary", "0xC328", "0x"),
    ("old_text", "text", "old é", ""),
    ("old_ntext", "ntext", "old 🦀", ""),
    ("old_image", "image", "0xC328", "0x"),
    ("doc", "xml", "<a b=\"1\">é&lt;</a>", ""),
    ("day", "date", "2024-02-29", "0001-01-01"),
    (
        "at",
        "datetime",
        "2024-02-29 12:34:56.997",
        "1753-01-01 00:00:00.000",
    ),
    (
        "minute",
        "smalldatetime",
        "2024-02-29 12:34:00",
        "1900-01-01 00:00:00",
    ),
    (
        "at2",
        "datetime2",
        "2024-02-29 12:34:56.1234567",
        "0001-01-01 00:00:00.0000000",
    ),
    (
        "zone",
        "datetimeoffset",
        "2024-02-29 12:34:56.123 +05:30",
        "0001-01-01 00:00:00.000 +00:00",
    ),
    ("span", "time", "23:59:59.999", "00:00:00.500"),
    (
        "uid",
        "uniqueidentifier",
        "6F9619FF-8B86-D011-B42D-00C04FC964FF",
        "00000000-0000-0000-0000-000000000000",
    ),
    ("variant", "sql_variant", "1.50", "text é"),
    ("node", "hierarchyid", "0x5B40", "0x"),
    (
        "place",
        "geography",
        "0xE6100000010CCDCCCCCCCC6C4840CDCCCCCCCCCC0240",
        "0xE61000000104000000000000000001000000FFFFFFFFFFFFFFFF01",
    ),
    (
        "shape",
        "geometry",
        "0x00000000010C000000000000F03F0000000000000040",
        "0x000000000104000000000000000001000000FFFFFFFFFFFFFFFF01",
    ),
    ("owner", "nvarchar", "dbo", ""),
];

/// The same in a query and through a cursor, which are not sent the same way.
#[tokio::test]
async fn reads_every_type_without_loss() {
    for read_only in [false, true] {
        let session = connect(read_only).await;
        let mut execution = session.open().await.unwrap();
        let sql = "SELECT * FROM types ORDER BY id";
        let (columns, rows, affected) = run(&mut execution, sql).await.unwrap();
        assert_eq!((affected, rows.len()), (None, 3));
        assert_eq!(columns.len(), TYPES.len());
        for (i, (name, type_name, first, second)) in TYPES.into_iter().enumerate() {
            let column = (&*columns[i].name, &*columns[i].type_name);
            assert_eq!(column, (name, type_name));
            assert_eq!(rows[0][i].as_deref(), Some(first), "{name}");
            assert_eq!(rows[1][i].as_deref(), Some(second), "{name}");
        }
        assert!(rows[2][1..].iter().all(Option::is_none));
        for (sql, expected) in [
            ("SELECT 0.1 + 0.2", "0.3"),
            ("SELECT 0.1e0 + 0.2e0", "0.30000000000000004"),
            ("SELECT @@SPID - @@SPID", "0"),
            ("SELECT CAST(-1.5 AS sql_variant)", "-1.5"),
            (
                "SELECT CAST(CAST('2024-02-29 12:34:56.12' AS datetime2(2)) AS sql_variant)",
                "2024-02-29 12:34:56.12",
            ),
            (
                "SELECT CAST(CAST(N'αβγ' COLLATE Greek_CI_AS AS varchar(9)) AS sql_variant)",
                "αβγ",
            ),
            (
                "SELECT CAST(NEWID() AS sql_variant) WHERE 1 = 0 UNION ALL SELECT CAST(0x00FF AS sql_variant)",
                "0x00FF",
            ),
        ] {
            let value = value(&session, sql).await;
            assert_eq!(value.as_deref(), Some(expected), "{sql}");
        }
        assert_eq!(value(&session, "SELECT NULL").await, None);
    }
}

/// The server says for each of its collations what became of these characters, and Rowdeo reads the
/// same.
#[tokio::test]
async fn knows_the_characters_of_every_collation() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT name FROM fn_helpcollations() WHERE COLLATIONPROPERTY(name, 'CodePage') <> 0";
    let (_, names, _) = run(&mut execution, sql).await.unwrap();
    assert!(names.len() > 3000, "{}", names.len());
    let sample = "aé€ßøŁąłőŞğıĞЖшёΩάπשלוم عربيไทย日本語カナ漢字한글ĄžģẵơƯ░╣Áþ";
    for names in names.chunks(200) {
        let columns = names.iter().flatten().flatten().map(|name| {
            let text = format!("CAST(N'{sample}' COLLATE {name} AS varchar(200))");
            format!("{text}, CAST({text} AS nvarchar(200))")
        });
        let sql = format!("SELECT {}", columns.collect::<Vec<_>>().join(", "));
        let (_, rows, _) = run(&mut execution, &sql).await.unwrap();
        for (pair, name) in rows[0].chunks(2).zip(names) {
            assert_eq!(pair[0], pair[1], "{name:?}");
        }
    }
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let _changing = CHANGING.lock().await;
    let session = connect(true).await;
    let steps = "SELECT CONVERT(int, current_value) FROM sys.sequences WHERE name = 'steps'";
    let before = value(&session, steps).await;
    let write = "INSERT INTO contract VALUES (666, 'escaped')";
    let block = format!("BEGIN {write} END");
    let both = format!("SELECT 1 {write}");
    let dynamic = format!("EXEC ('{}')", write.replace('\'', "''"));
    let sp = format!("EXEC sp_executesql N'{}'", write.replace('\'', "''"));
    for sql in [
        write,
        &block,
        &both,
        &dynamic,
        &sp,
        "CREATE TABLE written (a int)",
        "SELECT * INTO written FROM contract",
        "DROP TABLE contract",
        "TRUNCATE TABLE contract",
        "MERGE contract t USING (SELECT 666 AS id) s ON t.id = s.id WHEN NOT MATCHED THEN INSERT (id) VALUES (666);",
        "SELECT * FROM (INSERT INTO contract OUTPUT inserted.id VALUES (666, 'escaped')) x",
        "UPDATE contract SET name = 'escaped' OUTPUT inserted.id",
        "SET ROWCOUNT 0",
        "SET IMPLICIT_TRANSACTIONS OFF",
        "BEGIN TRANSACTION",
        "COMMIT",
        "ROLLBACK",
        "USE master",
        "DECLARE @a int = 1 SELECT @a",
        "EXEC way_out",
        "way_out",
        "SELECT NEXT VALUE FOR steps",
        "EXEC next_step",
        "CREATE LOGIN written WITH PASSWORD = 'x'",
        "WAITFOR DELAY '00:00:00'",
        "SELECT 1 AS a FOR XML PATH",
        "SELECT 1 AS a FOR JSON PATH",
    ] {
        let mut execution = session.open().await.unwrap();
        for sql in [sql, write] {
            let error = run(&mut execution, sql).await.expect_err(sql);
            assert!(
                error.to_string().starts_with(READ_ONLY_REFUSAL),
                "{sql}: {error}"
            );
        }
        // The connection is still good.
        let (_, rows, _) = run(&mut execution, "SELECT 1").await.unwrap();
        assert_eq!(rows, [[Some("1".to_owned())]]);
    }
    let left = "SELECT COUNT(*) FROM contract WHERE id = 666 OR name = 'escaped'";
    assert_eq!(value(&session, left).await.as_deref(), Some("0"));
    let left = "SELECT COUNT(*) FROM sys.tables WHERE name = 'written'";
    assert_eq!(value(&session, left).await.as_deref(), Some("0"));
    assert_eq!(value(&session, steps).await, before);

    // A procedure that only reads.
    let mut execution = session.open().await.unwrap();
    let (columns, rows, _) = run(&mut execution, "EXEC one").await.unwrap();
    assert_eq!((columns.len(), rows.len()), (2, 3));

    let table = path(["dbo", "contract"]);
    assert_eq!(session.editing(&table).await.unwrap(), Editing::default());
    let insert = insert(&[("id", Some("666"))]);
    assert!(session.apply(&table, &[insert]).await.is_err());
}

#[tokio::test]
async fn writes_when_asked_to() {
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    // Goes away with the connection, and not with the statement.
    run(&mut execution, "CREATE TABLE #w (a int)")
        .await
        .unwrap();
    let insert = "INSERT INTO #w VALUES (1), (2), (3)";
    let (columns, _, affected) = run(&mut execution, insert).await.unwrap();
    assert_eq!((columns.len(), affected), (0, Some(3)));
    let sql = "DECLARE @n int = 4; INSERT INTO #w VALUES (@n); SELECT COUNT(*) FROM #w";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows, [[Some("4".to_owned())]]);
    // A transaction lasts from one statement to the next.
    for sql in [
        "BEGIN TRAN",
        "DELETE FROM #w",
        "ROLLBACK",
        "USE master",
        "USE demo",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let sql = "SELECT COUNT(*) FROM #w";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows, [[Some("4".to_owned())]]);
}

#[tokio::test]
async fn procedures_do_not_hide_results() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let error = run(&mut execution, "EXEC several").await.unwrap_err();
    assert!(error.to_string().contains("several results"), "{error}");
    // An error after the rows is not lost, and the connection is still good.
    let late = "SELECT 1 AS a; THROW 50000, 'too late', 1";
    let error = run(&mut execution, late).await.unwrap_err();
    assert_eq!(error.to_string(), "too late");
    let (_, rows, _) = run(&mut execution, "SELECT 1").await.unwrap();
    assert_eq!(rows, [[Some("1".to_owned())]]);
}

/// How many connections run a query that holds `/* {name} */`.
async fn running(session: &Arc<dyn Session>, name: &str) -> usize {
    let sql = format!(
        "SELECT COUNT(*) FROM sys.dm_exec_requests r CROSS APPLY sys.dm_exec_sql_text(r.sql_handle) t
        WHERE r.session_id <> @@SPID AND t.text LIKE '%/* {name} */%'"
    );
    value(session, &sql).await.unwrap().parse().unwrap()
}

#[tokio::test]
async fn cancel_stops_the_query_on_the_server() {
    let session = connect(false).await;
    for (read_only, sql) in [
        (false, "/* cancel me */ WAITFOR DELAY '00:01'"),
        (
            false,
            "SELECT /* cancel me */ COUNT(*) FROM million a JOIN million b ON a.hash < b.hash",
        ),
        (
            true,
            "SELECT /* cancel me */ COUNT(*) FROM million a JOIN million b ON a.hash < b.hash",
        ),
    ] {
        let mut execution = connect(read_only).await.open().await.unwrap();
        let canceller = execution.canceller();
        let query = tokio::spawn(async move {
            let error = run(&mut execution, sql).await.unwrap_err();
            (error, execution)
        });
        timeout(Duration::from_secs(20), async {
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

/// While its rows are being read, and nobody asks for the next ones.
#[tokio::test]
async fn an_idle_reader_blocks_the_server_and_can_be_stopped() {
    let session = connect(false).await;
    for cancel in [true, false] {
        let mut execution = session.open().await.unwrap();
        let sql = "SELECT /* slow reader */ * FROM million";
        execution.start(sql).await.unwrap();
        let batch = execution.next_batch(10).await.unwrap();
        assert_eq!((batch.rows.len(), batch.done), (10, false));
        sleep(Duration::from_secs(1)).await;
        assert_eq!(running(&session, "slow reader").await, 1);
        if cancel {
            execution.canceller().cancel().await.unwrap();
            let next = execution.next_batch(10).await;
            assert!(matches!(next, Err(Error::Cancelled)), "{next:?}");
        }
        drop(execution);
        timeout(Duration::from_secs(5), async {
            while running(&session, "slow reader").await != 0 {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the server is still sending rows");
    }
}

#[tokio::test]
async fn reads_a_million_rows() {
    for read_only in [false, true] {
        let mut execution = connect(read_only).await.open().await.unwrap();
        execution.start("SELECT * FROM million").await.unwrap();
        let (mut count, mut done) = (0, false);
        while !done {
            let batch = execution.next_batch(1000).await.unwrap();
            assert!(batch.rows.len() <= 1000);
            (count, done) = (count + batch.rows.len(), batch.done);
        }
        assert_eq!(count, 1_000_000);
    }
}

/// Longer than a packet of the protocol, both ways.
#[tokio::test]
async fn long_texts_are_whole() {
    let mut execution = connect(true).await.open().await.unwrap();
    let sql = "SELECT REPLICATE(CAST(N'é' AS nvarchar(max)), 9000000)";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows[0][0].as_ref().unwrap().len(), 18_000_000);
    let sql = format!("SELECT DATALENGTH('{}')", "x".repeat(9_000_000));
    let (_, rows, _) = run(&mut execution, &sql).await.unwrap();
    assert_eq!(rows[0][0].as_deref(), Some("9000000"));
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

fn sort(column: &str, descending: bool) -> Option<Sort> {
    Some(Sort {
        column: column.into(),
        descending,
    })
}

#[tokio::test]
async fn reads_tables_page_by_page() {
    let session = connect(false).await;
    let mut query = table_query(["shop", "orders"]);
    query.offset = 2;
    // By primary key, though nothing asked for an order.
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["3", "4"]);
    query.sort = sort("customer_id", true);
    query.filter = "id > 100 -- not the first ones".into();
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["399", "499"]);
    // By the key itself, and with another table of the database in the filter.
    query.sort = sort("id", true);
    query.filter = "customer_id IN (SELECT id FROM shop.customers WHERE id = 7)".into();
    let rows = table(&session, &query).await.unwrap();
    assert_eq!(first_cells(&rows), ["706", "606"]);
    // Without a key, then names to escape, then a view.
    assert_eq!(
        table(&session, &table_query(["dbo", "million"]))
            .await
            .unwrap()
            .len(),
        2
    );
    let mut odd = table_query(ODD);
    odd.sort = sort("a [b] c", false);
    assert_eq!(table(&session, &odd).await.unwrap().len(), 1);
    let view = table_query(["shop", "customer_totals"]);
    assert_eq!(table(&session, &view).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_filter_cannot_add_a_statement() {
    let session = connect(false).await;
    let mut query = table_query(["shop", "orders"]);
    for filter in [
        "1 = 1); DELETE FROM shop.orders WHERE (1 = 1",
        "1 = 1) DELETE FROM shop.orders WHERE (1 = 1",
        "1 = 1) DELETE FROM shop.orders --",
        "1 = 1) /* ' */ EXEC ('DELETE FROM shop.orders') --",
    ] {
        query.filter = filter.into();
        let error = table(&session, &query).await.expect_err(filter);
        assert!(!error.to_string().contains("read-only"), "{error}");
        let explored = ExploreQuery {
            path: query.path.clone(),
            filter: filter.into(),
            whole: true,
        };
        let explored = read_exploration(session.as_ref(), &explored).await;
        assert!(explored.is_err(), "{filter}");
    }
    let count = value(&session, "SELECT COUNT(*) FROM shop.orders").await;
    assert_eq!(count.as_deref(), Some("1000"));
}

/// A table of its own for each test, in a schema the other tests do not look at.
async fn scratch(name: &str, columns: &str) -> (Arc<dyn Session>, Vec<String>) {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    let table = format!("scratch.[edit []]{name}]");
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} ({columns})"),
    ] {
        run(&mut execution, &sql).await.unwrap();
    }
    (session, path(["scratch", &format!("edit []{name}")]))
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

#[tokio::test]
async fn edits_rows_and_shows_the_sql_first() {
    let columns = "id int IDENTITY PRIMARY KEY, [it's] varchar(8) DEFAULT 'new', n decimal(5, 2),
        bin varbinary(4), twice AS n * 2, version rowversion";
    let (session, path) = scratch("rows", columns).await;
    let editing = session.editing(&path).await.unwrap();
    assert!(editing.insert);
    assert_eq!(editing.key, ["id"]);
    assert_eq!(editing.automatic, ["id", "twice", "version"]);

    let added = [
        insert(&[("it's", Some(r"a'b\")), ("n", Some("1.5"))]),
        insert(&[("it's", None), ("bin", Some("0x00ff"))]),
        insert(&[]),
    ];
    assert_eq!(session.apply(&path, &added).await.unwrap().count, 3);
    let rows = all(&session, &path).await;
    let first = [
        ("id", Some("1")),
        ("it's", Some(r"a'b\")),
        ("n", Some("1.50")),
        ("bin", None),
        ("twice", Some("3.00")),
    ];
    assert_eq!(rows[0][..5], values(&first));
    let second = (rows[1][1].1.as_deref(), rows[1][3].1.as_deref());
    assert_eq!(second, (None, Some("0x00FF")));
    assert_eq!(rows[2][1].1.as_deref(), Some("new"));

    let changes = [
        Change::Delete {
            row: rows[2].clone(),
        },
        Change::Update {
            row: rows[0].clone(),
            values: values(&[
                ("it's", Some(r"\'); --")),
                ("n", None),
                ("bin", Some("0x0A")),
            ]),
        },
    ];
    let sql = session.preview(&path, &changes).await.unwrap();
    let collation = "SELECT CONVERT(nvarchar(128), DATABASEPROPERTYEX('demo', 'Collation'))";
    let collation = value(&session, collation).await.unwrap();
    assert_eq!(
        sql,
        format!(
            r"SET XACT_ABORT ON;
BEGIN TRANSACTION;
DELETE FROM [scratch].[edit []]rows] WHERE [id] = CONVERT(int, N'3');
UPDATE [scratch].[edit []]rows] SET [it's] = CONVERT(varchar(8), N'\''); --' COLLATE {collation}), [n] = NULL, [bin] = CONVERT(varbinary(4), N'0x0A', 1) WHERE [id] = CONVERT(int, N'1');
COMMIT;
"
        )
    );
    let unchanged = all(&session, &path).await;
    assert_eq!(unchanged, rows, "the review writes nothing");
    session.apply(&path, &changes).await.unwrap();
    let after = all(&session, &path).await;
    assert_eq!(after.len(), 2);
    assert_eq!(after[0][1].1.as_deref(), Some(r"\'); --"));
    assert_eq!(after[0][3].1.as_deref(), Some("0x0A"));

    // What the review shows does the same as what runs.
    let mut execution = session.open().await.unwrap();
    let back = [Change::Update {
        row: after[0].clone(),
        values: values(&[("it's", Some("'\\\nx"))]),
    }];
    let script = session.preview(&path, &back).await.unwrap();
    for statement in SqlServerDriver.split(&script) {
        run(&mut execution, statement).await.unwrap();
    }
    let after = all(&session, &path).await;
    assert_eq!(after[0][1].1.as_deref(), Some("'\\\nx"));
}

#[tokio::test]
async fn a_failed_change_undoes_the_others() {
    let columns =
        "id int PRIMARY KEY, name varchar(3), small tinyint CHECK (small < 200), day date";
    let (session, path) = scratch("undo", columns).await;
    let row = |id, name| insert(&[("id", Some(id)), ("name", name)]);
    session.apply(&path, &[row("1", None)]).await.unwrap();
    let before = all(&session, &path).await;
    let rename = |to| Change::Update {
        row: before[0].clone(),
        values: values(&[("name", Some(to))]),
    };
    // Out of range, impossible, against a constraint and already there.
    for (bad, expected) in [
        (insert(&[("id", Some("2")), ("small", Some("300"))]), "244"),
        (
            insert(&[("id", Some("2")), ("day", Some("2023-02-29"))]),
            "241",
        ),
        (insert(&[("id", Some("2")), ("small", Some("250"))]), "547"),
        (row("1", None), "2627"),
    ] {
        let changes = [rename("a"), bad];
        let error = session.apply(&path, &changes).await.unwrap_err();
        assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
        assert_eq!(code(error), expected);
        assert_eq!(all(&session, &path).await, before);
    }
    // The server would cut it without a word.
    let changes = [rename("a"), row("2", Some("long"))];
    let error = session.apply(&path, &changes).await.unwrap_err();
    assert!(error.to_string().contains("store \"lon\""), "{error}");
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

/// Somebody else's lock is not waited for forever, and triggers do not confuse the counts.
#[tokio::test]
async fn edits_among_locks_and_triggers() {
    let (session, path) = scratch("locks", "id int PRIMARY KEY, n int").await;
    let mut other = session.open().await.unwrap();
    let trigger =
        "CREATE OR ALTER TRIGGER scratch.noisy ON scratch.[edit []]locks] AFTER INSERT, UPDATE AS
        BEGIN UPDATE scratch.[edit []]locks] SET n = n + 1; SELECT 'noise' AS a; END";
    run(&mut other, trigger).await.unwrap();
    let rows = ["1", "2"].map(|id| insert(&[("id", Some(id)), ("n", Some("0"))]));
    session.apply(&path, &rows).await.unwrap();
    let rows = all(&session, &path).await;
    let update = Change::Update {
        row: rows[0].clone(),
        values: values(&[("n", Some("7"))]),
    };
    for sql in [
        "BEGIN TRAN",
        "UPDATE scratch.[edit []]locks] SET n = n WHERE id = 1",
    ] {
        // The trigger answers rows too.
        run(&mut other, sql).await.ok();
    }
    let changes = [update];
    let locked = timeout(Duration::from_secs(20), session.apply(&path, &changes)).await;
    let error = locked.expect("it still waits").unwrap_err();
    assert_eq!(code(error), "1222");
    run(&mut other, "ROLLBACK").await.unwrap();
    assert_eq!(session.apply(&path, &changes).await.unwrap().count, 1);
    assert_eq!(all(&session, &path).await[0][1].1.as_deref(), Some("8"));
}

#[tokio::test]
async fn edits_rows_of_every_type() {
    let columns = "id bigint, part varchar(9) COLLATE Greek_CI_AS, num decimal(38, 10), cash money, flt real,
        dbl float, flag bit, txt nvarchar(max), utf8 varchar(9) COLLATE Latin1_General_100_CI_AS_SC_UTF8,
        code char(5), ncode nchar(5), fixed binary(3), raw varbinary(max), old_text text,
        old_ntext ntext, old_image image, doc xml, day date, at datetime, minute smalldatetime,
        at2 datetime2, zone datetimeoffset(3), span time(3), uid uniqueidentifier, node hierarchyid,
        place geography, owner sysname, other sql_variant, PRIMARY KEY (id, part)";
    let (session, path) = scratch("types", columns).await;
    let row = values(&[
        ("id", Some("9223372036854775807")),
        ("part", Some("αβγ")),
        ("num", Some("1234567890123456789012345678.0123456789")),
        ("cash", Some("-922337203685477.5808")),
        ("flt", Some("0.1")),
        ("dbl", Some("0.30000000000000004")),
        ("flag", Some("1")),
        ("txt", Some("tab\t quote' \\ newline\\\n é 🦀 ")),
        ("utf8", Some("é🦀")),
        ("code", Some("ab   ")),
        ("ncode", Some("é    ")),
        ("fixed", Some("0x00FF10")),
        ("raw", Some("0xC328")),
        ("old_text", Some("old é")),
        ("old_ntext", Some("old 🦀")),
        ("old_image", Some("0xC328")),
        ("doc", Some("<a>&#x20;<b/>é </a>")),
        ("day", Some("2024-02-29")),
        ("at", Some("2024-02-29 12:34:56.997")),
        ("minute", Some("2024-02-29 12:34:00")),
        ("at2", Some("2024-02-29 12:34:56.1234567")),
        ("zone", Some("2024-02-29 12:34:56.123 +05:30")),
        ("span", Some("23:59:59.999")),
        ("uid", Some("6F9619FF-8B86-D011-B42D-00C04FC964FF")),
        ("node", Some("0x5B40")),
        ("place", Some(TYPES[35].2)),
        ("owner", Some("dbo")),
        ("other", None),
    ]);
    let add = Change::Insert {
        values: row.clone(),
    };
    session.apply(&path, &[add]).await.unwrap();
    assert_eq!(all(&session, &path).await, std::slice::from_ref(&row));
    // What the server would store as something else.
    for (name, value) in [
        ("id", ""),
        ("num", "0.12345678901"),
        ("cash", "1,5"),
        ("flag", "2"),
        ("utf8", "123456789é"),
        ("part", "日本"),
        ("code", "abcdef"),
        ("fixed", "0x00FF1011"),
        ("old_text", "日本"),
        ("doc", "<a>"),
        ("day", "2024-02-29 12:00"),
        ("at", "2024-02-29 12:34:56.995"),
        ("minute", "2024-02-29 12:34:56"),
        ("at2", "2024-02-29 12:34:56.12345678"),
        ("span", "10:00:00.0001"),
        ("uid", "6F9619FF-8B86-D011-B42D-00C04FC964FF and more"),
        ("other", "1"),
    ] {
        let changes = [Change::Update {
            row: row.clone(),
            values: values(&[(name, Some(value))]),
        }];
        let error = session.preview(&path, &changes).await;
        let error = error.expect_err(name).to_string();
        assert!(error.contains(&format!("\"{name}\"")), "{error}");
    }
    // Its neighbour has the same key once both are rounded to a double.
    let neighbour = insert(&[
        ("id", Some("9223372036854775806")),
        ("part", Some("αβγ")),
        ("owner", Some("")),
    ]);
    session.apply(&path, &[neighbour]).await.unwrap();
    // Every column takes part in the check that the row is still the same.
    let update = Change::Update {
        row: row.clone(),
        values: values(&[("flag", None), ("id", Some("7"))]),
    };
    session.apply(&path, &[update]).await.unwrap();
    let rows = all(&session, &path).await;
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0][0].1.as_deref(), &rows[0][6].1), (Some("7"), &None));
    for row in rows {
        let delete = Change::Delete { row };
        session.apply(&path, &[delete]).await.unwrap();
    }
    assert!(all(&session, &path).await.is_empty());
}

#[tokio::test]
async fn refuses_edits_where_it_must() {
    let session = connect(false).await;
    let view = path(["shop", "customer_totals"]);
    let no_key = path(["dbo", "million"]);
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

#[tokio::test]
async fn copies_every_type_as_sql() {
    let session = connect(false).await;
    let (from, to) = (path(["dbo", "types"]), path(["scratch", "copied [types]"]));
    let table = "scratch.[copied [types]]]";
    // SELECT INTO copies the types, but not the key.
    let create = format!(
        "DROP TABLE IF EXISTS {table}
        GO
        SELECT * INTO {table} FROM types WHERE 1 = 0
        GO
        ALTER TABLE {table} ADD PRIMARY KEY (id)"
    );
    rowdeo_testkit::copy_types(&SqlServerDriver, session.as_ref(), &from, (&to, &create)).await;
    let mut execution = session.open().await.unwrap();
    run(&mut execution, &format!("DROP TABLE {table}"))
        .await
        .unwrap();
    let cut = SqlServerDriver
        .literal("nvarchar", &Some("a\\\nb\\\r\n".into()))
        .unwrap();
    let read = value(&session, &format!("SELECT {cut}")).await;
    assert_eq!(read.as_deref(), Some("a\\\nb\\\r\n"));
}

#[tokio::test]
async fn follows_relations() {
    let create = |sql: &str| sql.to_owned();
    let (driver, config) = (&SqlServerDriver, config(false));
    let parent = ["demo", "scratch"];
    rowdeo_testkit::check_relations(driver, "sqlserver", config, &parent, create).await;
}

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

#[tokio::test]
async fn explores_every_table_and_view() {
    let session = connect(true).await;
    for schema in ["dbo", "shop", ODD[0]] {
        let tables = ["demo".into(), schema.into()];
        for node in session.introspect(&tables).await.unwrap() {
            if node.name == "million" {
                continue;
            }
            let path = path([schema, &node.name]);
            let (plan, parts) = explore(&session, &path, "", false).await;
            for (column, parts) in plan.columns.iter().zip(&parts) {
                assert_eq!(part(parts, "rows").len(), 1, "{} {column:?}", node.name);
                check_filters(session.as_ref(), &path, parts).await;
            }
        }
    }
    let orders = explore(&session, &path(["shop", "orders"]), "", false).await;
    assert_eq!(bins(&orders.1[2])[..3], ["0", "50", "100"]);
    assert_eq!(bins(&orders.1[3])[..2], ["2023-12-31", "2024-01-02"]);
}

#[tokio::test]
async fn explores_numbers_and_dates_at_their_limits() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS scratch.steps",
        "CREATE TABLE scratch.steps (id int, tenths float, close_ bigint, small decimal(38, 18), day date,
            at datetime2(0), wide decimal(38, 0), old datetime, minute smalldatetime,
            zone datetimeoffset(0), huge float, tiny real)",
        "INSERT INTO scratch.steps SELECT id, id / 10e0 - 50, 9007199254740993 + id, id * 0.000000000000000001,
            DATEADD(day, id, '2020-01-15'),
            CASE id WHEN 1 THEN '1000-05-05' WHEN 2 THEN '9999-12-31 23:59:59' ELSE '2000-01-01' END,
            CAST('-1000000000000000000000000000000' AS decimal(38, 0)) + id,
            CASE id WHEN 1 THEN '17530101' WHEN 2 THEN '99991231 23:59:59.997' ELSE '20000101' END,
            DATEADD(minute, id, '2020-01-15'), DATEADD(minute, id, CAST('2020-01-15 00:00:00 +05:30' AS datetimeoffset)),
            id * 1e200, id * 1e-20
            FROM million WHERE id <= 1000",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let path = path(["scratch", "steps"]);
    let (_, parts) = explore(&session, &path, "", false).await;
    for parts in &parts[..12] {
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
    let correlation: f64 = parts[12][0][3].as_deref().unwrap().parse().unwrap();
    assert!((correlation - 1.0).abs() < 1e-5, "{correlation}");
    run(&mut execution, "DROP TABLE scratch.steps")
        .await
        .unwrap();
}

#[tokio::test]
async fn explores_a_sample_of_a_big_table() {
    let session = connect(true).await;
    let path = path(["dbo", "million"]);
    let (plan, parts) = explore(&session, &path, "", false).await;
    assert_eq!(plan.scope, Scope::Sample { rows: 100_000 });
    assert_eq!(plan.total, Some(1_000_000));
    let rows = |parts: &Parts| part(parts, "rows")[0][2].clone().unwrap();
    let read: u32 = rows(&parts[0]).parse().unwrap();
    assert!((50_000..200_000).contains(&read), "{read}");
    // All columns tell of the same rows.
    assert!(
        parts[..4]
            .iter()
            .all(|column| rows(column) == read.to_string())
    );
    let (plan, parts) = explore(&session, &path, "id > 900000 -- note", true).await;
    assert_eq!(plan.scope, Scope::Whole);
    assert_eq!(rows(&parts[1]), "100000");
    let view = self::path(["shop", "customer_totals"]);
    let (plan, _) = explore(&session, &view, "", false).await;
    assert_eq!(plan.scope, Scope::First { rows: 100_000 });
}

#[tokio::test]
async fn connection_errors_are_clear_and_hold_no_secret() {
    let mut wrong = config(false);
    wrong.password = Secret::new("hunter2");
    let error = refused(wrong).await;
    assert!(!error.to_string().contains("hunter2"));
    assert_eq!(code(error), "18456");
    let mut wrong = config(false);
    wrong.database = Some("nope".into());
    assert_eq!(code(refused(wrong).await), "4060");
    // Its certificate is its own: the password must not leave.
    let mut secure = config(false);
    (secure.host, secure.tls) = ("localhost".into(), Tls::Verify);
    let error = refused(secure).await;
    assert!(error.to_string().contains("certificate"), "{error}");
}

/// Neither with encryption nor without it: the password always leaves encrypted.
#[tokio::test]
async fn a_server_without_tls_gets_nothing() {
    for (tls, why) in [
        (Tls::Verify, "does not support TLS"),
        (Tls::Disable, "cannot encrypt the password"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = config(true);
        (config.port, config.tls) = (listener.local_addr().unwrap().port(), tls);
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.read_exact(&mut [0; 26]).await.unwrap();
            // One option: encryption is not supported.
            let answer = [4, 1, 0, 15, 0, 0, 1, 0, 1, 0, 6, 0, 1, 0xff, 2];
            stream.write_all(&answer).await.unwrap();
            let mut sent = vec![];
            stream.read_to_end(&mut sent).await.ok();
            sent.is_empty()
        });
        let error = refused(config).await;
        assert!(error.to_string().contains(why), "{error}");
        assert!(served.await.unwrap());
    }
}

#[tokio::test]
async fn reads_places() {
    let session = connect(true).await;
    let sql = "SELECT geography::Point(48.85, 2.35, 4326) a, geometry::Point(1, 2, 0) b,
        geography::STGeomFromText('POLYGON((2 48, 3 48, 3 49, 2 48))', 4326) c";
    let texts = [
        "POINT (2.35 48.85)°",
        "POINT (1 2)",
        "POLYGON ((2 48, 3 48, 3 49, 2 48))°",
    ];
    rowdeo_testkit::check_places(&SqlServerDriver, session.as_ref(), sql, &texts).await;
    let other = "SELECT geography::STGeomFromText('POLYGON((2 48, 3 49, 3 48, 2 48))', 4326)";
    let other = value(&session, other).await.unwrap();
    let refused = SqlServerDriver.place("geography", &other).unwrap();
    assert!(refused.unwrap_err().to_string().contains("whole globe"));
}

#[tokio::test]
async fn ends_nested_transactions_and_sees_those_that_an_error_ends() {
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    for commit in [true, false] {
        execution.begin().await.unwrap();
        rowdeo_testkit::run(&mut execution, "BEGIN TRANSACTION")
            .await
            .unwrap();
        rowdeo_testkit::run(&mut execution, "COMMIT").await.unwrap();
        let state = execution.transaction().await.unwrap();
        assert_eq!(state, rowdeo_core::Transaction::Open);
        rowdeo_testkit::run(&mut execution, "BEGIN TRANSACTION")
            .await
            .unwrap();
        execution.end(commit).await.unwrap();
        let state = execution.transaction().await.unwrap();
        assert_eq!(state, rowdeo_core::Transaction::None);
    }
    execution.begin().await.unwrap();
    let failed = rowdeo_testkit::run(&mut execution, "SELECT CONVERT(int, 'a')").await;
    assert!(failed.is_err());
    let state = execution.transaction().await.unwrap();
    assert_eq!(state, rowdeo_core::Transaction::None);
}

#[tokio::test]
async fn a_query_laid_out_gives_the_same_rows() {
    let queries = [
        "select [a  b]  from (select 1 [a  b]) t where [a  b]=1",
        "select x, y  from (values (1),(2)) v(x) cross apply (select 3 y) w
            order by x offset 0 rows fetch next 1 rows only",
        "select top 1 N'c  d'  as e from sys.objects with (nolock) where object_id> -1",
    ];
    let session = connect(true).await;
    rowdeo_testkit::check_layout(&SqlServerDriver, session.as_ref(), &queries).await;
}

#[tokio::test]
async fn shows_definitions() {
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS scratch.[def [x]]]",
        "DROP TABLE IF EXISTS scratch.def_parents",
        "CREATE TABLE scratch.def_parents (a int, b nvarchar(9), PRIMARY KEY (a, b))",
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let table = "CREATE TABLE scratch.[def [x]]] (
            id bigint IDENTITY(5, 2) NOT NULL CONSTRAINT def_key PRIMARY KEY NONCLUSTERED,
            name varchar(20) COLLATE Latin1_General_BIN2 NOT NULL
                CONSTRAINT def_name DEFAULT 'a''b',
            twice AS id * 2 PERSISTED NOT NULL,
            half AS id / 2,
            parent int NULL, code nvarchar(9) NULL, price decimal(10, 2) NULL, big varchar(max),
            CONSTRAINT def_unique UNIQUE (code DESC, parent),
            CONSTRAINT def_check CHECK (id > 0),
            CONSTRAINT def_parent FOREIGN KEY (parent, code) REFERENCES scratch.def_parents
                ON DELETE SET NULL
        );
        CREATE INDEX def_index ON scratch.[def [x]]] (name, parent DESC) INCLUDE (price)
            WHERE parent > 5;";
    let drop = "DROP TABLE IF EXISTS scratch.[def [x]]]";
    let check = rowdeo_testkit::check_definition;
    let path = ["demo", "scratch", "def [x]"];
    let found = check(&SqlServerDriver, session.as_ref(), &path, table, drop).await;
    run(&mut execution, "DROP TABLE scratch.def_parents")
        .await
        .unwrap();
    for part in [
        "IDENTITY(5, 2)",
        "COLLATE Latin1_General_BIN2",
        "PERSISTED",
        "ON DELETE SET NULL",
        "[code] DESC, [parent]",
        "INCLUDE ([price]) WHERE",
    ] {
        assert!(found.contains(part), "{part}: {found}");
    }
    let view = "CREATE VIEW scratch.def_view AS  SELECT 1 AS a";
    let drop = "DROP VIEW IF EXISTS scratch.def_view";
    let path = ["demo", "scratch", "def_view"];
    check(&SqlServerDriver, session.as_ref(), &path, view, drop).await;
}

#[test]
fn lays_out_whole_scripts() {
    let script = "select  1\nGO 3\ndeclare @a  int = 1; select  @a\ngo\nselect  2 as [a  b]\nGO\n";
    let laid = rowdeo_testkit::lay_out(&SqlServerDriver, script);
    let expected = script
        .replace("select  1", "select 1")
        .replace("select  2", "select 2");
    assert_eq!(laid, expected);
    for script in [
        include_str!("../../../testdata/sqlserver/sqlserver.sql"),
        include_str!("../../../testdata/samples/sqlserver.sql"),
    ] {
        rowdeo_testkit::lay_out(&SqlServerDriver, script);
    }
}

#[test]
fn keeps_scripts_without_their_secrets() {
    let keep = |sql: &str| rowdeo_core::keep::keep(sql, &SqlServerDriver);
    let script = "-- all\nSELECT 1\nGO 3\nSELECT 2;\n";
    let kept = keep(script);
    assert!(kept.whole);
    assert_eq!(kept.text, script);

    let kept = keep("SELECT 1\nGO 3\nCREATE LOGIN a WITH PASSWORD = 'hunter2'\nGO\nSELECT 2");
    assert!(!kept.whole);
    assert_eq!(
        kept.text,
        "SELECT 1;\n-- CREATE LOGIN: not kept, it may hold a secret\nSELECT 2;"
    );
    // Between two statements, and after the last one.
    for script in [
        "SELECT 1;\n-- password: hunter2\n;SELECT 2",
        "SELECT 1\nGO\n-- the pwd is hunter2",
        "hunter2",
    ] {
        let kept = keep(script);
        assert!(!kept.whole && !kept.text.contains("hunter2"), "{kept:?}");
    }
    let long = keep(&format!("SELECT '{}'", "a".repeat(100_000)));
    assert!(!long.whole && long.text.len() < 100);
}

#[tokio::test]
async fn edits_and_calls_routines() {
    let _changing = CHANGING.lock().await;
    let id = std::process::id();
    for (kind, word, create, call) in [
        (
            NodeKind::Procedure,
            "PROCEDURE",
            "-- first\nCREATE   PROC scratch.$ @a nvarchar(20) OUTPUT AS SET @a = N'one'",
            "DECLARE @a nvarchar(20);\nEXEC [demo].[scratch].$ @a = @a OUTPUT;\nSELECT @a AS [a];\n",
        ),
        (
            NodeKind::Function,
            "FUNCTION",
            "CREATE OR ALTER FUNCTION scratch.$(@a int) RETURNS nvarchar(20) AS BEGIN RETURN N'one'; END",
            "-- Write the values, or DEFAULT where there is a default value.\nSELECT [demo].[scratch].$(NULL /* @a int */);\n",
        ),
        (
            NodeKind::Function,
            "FUNCTION",
            "CREATE FUNCTION scratch.$() RETURNS TABLE AS RETURN (SELECT N'one' AS b)",
            "SELECT * FROM [demo].[scratch].$();\n",
        ),
    ] {
        let name = format!("rou é'\"`]({word}{} {id}", call.len());
        let quoted = |text: &str| text.replace('$', &SqlServerDriver.quote(&name));
        let made = rowdeo_testkit::Made {
            kind,
            path: &["demo", "scratch", &name],
            create: &quoted(create),
            drop: &quoted(&format!("DROP {word} scratch.$")),
            call: &quoted(call),
        };
        rowdeo_testkit::check_routines(&SqlServerDriver, "sqlserver", config(false), made).await;
    }
}

/// Without its schema, a name leads to the one of the default schema.
#[tokio::test]
async fn never_changes_the_routine_of_another_schema() {
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    let session = &*session;
    let name = format!("twice_{}", std::process::id());
    let mut execution = session.open().await.unwrap();
    let mut write = async |sql: String| {
        rowdeo_core::finish(&mut *execution, &sql).await.unwrap();
    };
    for schema in ["dbo", "scratch"] {
        write(format!("CREATE PROCEDURE {schema}.{name} AS SELECT 1")).await;
    }
    let path = |schema: &str| ["demo", schema, &name].map(str::to_owned);
    let kind = NodeKind::Procedure;
    let (mine, other) = (path("scratch"), path("dbo"));
    let known = session.routine(&mine, kind).await.unwrap();
    let before = session.routine(&other, kind).await.unwrap();
    let sql = format!("ALTER PROCEDURE {name} AS SELECT 2");
    let plan = session.plan_routine(&mine, kind, &sql, &known).await;
    let statements = plan.unwrap().statements;
    let refused = routine::run(session, &mine, kind, &sql, &known.state, &statements);
    let refused = refused.await.unwrap_err().to_string();
    assert!(refused.contains("with its schema"), "{refused}");
    assert_eq!(session.routine(&other, kind).await.unwrap(), before);
    for schema in ["dbo", "scratch"] {
        write(format!("DROP PROCEDURE {schema}.{name}")).await;
    }
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let _changing = CHANGING.lock().await;
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["demo", "scratch"],
        prefix: "scratch.",
        table: "(id int PRIMARY KEY, name nvarchar(50))",
    };
    rowdeo_testkit::check_actions(&SqlServerDriver, "sqlserver", site).await;
}

/// A table that somebody else uses is refused after a while: nobody waits for ever.
#[tokio::test]
async fn an_action_gives_up_on_a_lock() {
    use rowdeo_core::Action;
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    let mut holder = session.open().await.unwrap();
    let name = format!("held_{}", std::process::id());
    for sql in [
        format!("CREATE TABLE scratch.{name} (id int)"),
        "BEGIN TRANSACTION".into(),
        format!("INSERT INTO scratch.{name} VALUES (1)"),
    ] {
        run(&mut holder, &sql).await.unwrap();
    }
    let path = path(["scratch", &name]);
    let action = Action::Empty;
    let plan = session.plan_action(&path, NodeKind::Table, &action).await;
    let sql = plan.unwrap().sql;
    let done = tokio::time::timeout(Duration::from_secs(25), session.act(&path, &action, &sql));
    let error = done.await.expect("it still waits").unwrap_err();
    assert!(
        matches!(&error, Error::Server { code: Some(code), .. } if code == "1222"),
        "{error:?}"
    );
    run(&mut holder, "ROLLBACK").await.unwrap();
    let drop = format!("DROP TABLE scratch.{name}");
    run(&mut holder, &drop).await.unwrap();
}

#[tokio::test]
async fn makes_and_drops_accounts() {
    // Making a login takes a right on the whole server.
    let config = ConnectConfig {
        user: "sa".into(),
        password: Secret::new("Rowdeo_dev1"),
        ..config(false)
    };
    rowdeo_testkit::check_access(rowdeo_testkit::Door {
        driver: &SqlServerDriver,
        product: "sqlserver",
        config,
        place: None,
        select: "SELECT id FROM dbo.contract",
        table: &["demo", "dbo", "contract"],
        role: None,
    })
    .await;
}

#[tokio::test]
async fn shows_and_ends_what_runs() {
    let _changing = CHANGING.lock().await;
    // Ending a session takes a right on the whole server.
    let writer = ConnectConfig {
        user: "sa".into(),
        password: Secret::new("Rowdeo_dev1"),
        ..config(false)
    };
    let writer = rowdeo_testkit::connect(&SqlServerDriver, "sqlserver", writer).await;
    let (session, reader) = (writer.unwrap(), connect(true).await);
    let busy = rowdeo_testkit::Busy {
        hold: &[
            "CREATE TABLE scratch.NAME (id int PRIMARY KEY)",
            "BEGIN TRANSACTION",
            "INSERT INTO scratch.NAME VALUES (1)",
        ],
        wait: &["SELECT count(*) FROM scratch.NAME"],
    };
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_activity(&SqlServerDriver, "sqlserver", sessions, busy).await;
    let mut execution = session.open().await.unwrap();
    let table = format!("scratch.activity{}", std::process::id());

    // A table that changes in a transaction locks its name too: the page never waits for it.
    let mut waiter = session.open().await.unwrap();
    for sql in [
        "BEGIN TRANSACTION",
        &format!("ALTER TABLE {table} ADD x int"),
    ] {
        run(&mut execution, sql).await.unwrap();
    }
    let sql = format!("SELECT count(*) FROM {table}");
    let waiting = tokio::spawn(async move { run(&mut waiter, &sql).await.map(drop) });
    let on = "a table whose name is locked too, in demo";
    let shown = async {
        loop {
            let locks = reader.activity().await.unwrap().locks.unwrap();
            if locks.iter().any(|lock| lock.on.as_deref() == Some(on)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), shown)
        .await
        .unwrap();
    run(&mut execution, "ROLLBACK").await.unwrap();
    waiting.await.unwrap().unwrap();
    let drop = format!("DROP TABLE {table}");
    run(&mut execution, &drop).await.unwrap();
}

/// The Query Store is on by default since 2022. It leaves out a statement that reads nothing. The
/// name is that of a table: with another alias, the statement counts as the one of an earlier run.
#[tokio::test]
async fn counts_the_heaviest_statements() {
    let (session, reader) = (connect(false).await, connect(true).await);
    let sql = "SELECT count_big(*) FROM (SELECT TOP (60000000) 1 AS x
        FROM sys.all_columns a, sys.all_columns b, sys.all_columns c) t
        WHERE NOT EXISTS (SELECT 1 FROM #NAME) OPTION (MAXDOP 1)";
    let sessions = [&*session, &*reader];
    let before = ["CREATE TABLE #NAME (id int)"];
    rowdeo_testkit::check_heaviest(&SqlServerDriver, "sqlserver", sessions, &before, sql, None)
        .await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let _changing = CHANGING.lock().await;
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_migrations(
        &SqlServerDriver,
        "sqlserver",
        [&*session, &*reader],
        &["demo", "scratch"],
        "scratch.",
        ["nvarchar(200)", "int", "BIT"],
        "",
    )
    .await;
}

/// Nothing was read yet: all that can be is unused.
#[tokio::test]
async fn checks_the_indexes() {
    let _changing = CHANGING.lock().await;
    let (session, reader) = (connect(false).await, connect(true).await);
    rowdeo_testkit::check_indexes(
        &SqlServerDriver,
        "sqlserver",
        [&*session, &*reader],
        &["demo", "scratch"],
        [&[
            "CREATE TABLE scratch.parent_$ (id int PRIMARY KEY, other int UNIQUE)",
            "CREATE TABLE scratch.child_$ (id int PRIMARY KEY, a int, b int, c int REFERENCES scratch.parent_$ (id), d int REFERENCES scratch.parent_$ (other))",
            "CREATE INDEX a1_$ ON scratch.child_$ (a)",
            "CREATE INDEX ab_$ ON scratch.child_$ (a, b)",
            "CREATE INDEX part_$ ON scratch.child_$ (b) WHERE a > 0",
            "CREATE UNIQUE INDEX uniq_$ ON scratch.child_$ (b)",
            "CREATE INDEX b1_$ ON scratch.child_$ (b)",
            "CREATE INDEX incl_$ ON scratch.child_$ (b) INCLUDE (a)",
            "CREATE INDEX i1_$ ON scratch.child_$ (id)",
        ], &[
            "DROP TABLE scratch.child_$",
            "DROP TABLE scratch.parent_$",
        ]],
        &[
            "a1_$: repeats ab_$",
            "ab_$: unused",
            "b1_$: repeats uniq_$",
            "i1_$: unused",
            "incl_$: unused",
            "part_$: unused",
            "child_$ (c): needs child_$_c_idx",
            "child_$ (d): needs child_$_d_idx",
        ],
    )
    .await;
}

/// The server chooses the names of the keys and the defaults: they never count.
#[tokio::test]
async fn compares_two_schemas() {
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    rowdeo_testkit::check_structure(
        &SqlServerDriver,
        "sqlserver",
        [(&*session, &["demo", "$_a"]), (&*session, &["demo", "scratch"])],
        [&[
            "CREATE SCHEMA $_a",
            "CREATE TABLE $_a.a_$ (id int PRIMARY KEY, n int DEFAULT 1 CHECK (n > 0))",
            "CREATE TABLE $_a.b_$ (id int IDENTITY PRIMARY KEY, a bigint NOT NULL, d date DEFAULT getdate(), p int, twice AS (p * 2), CONSTRAINT fk_$ FOREIGN KEY (p) REFERENCES $_a.a_$ (id) ON DELETE CASCADE)",
            "CREATE INDEX by_a_$ ON $_a.b_$ (a DESC)",
            "CREATE INDEX part_$ ON $_a.b_$ (a) WHERE p > 0",
            "CREATE TABLE $_a.c_$ (id int IDENTITY PRIMARY KEY, name nvarchar(20) NOT NULL DEFAULT 'x', a int REFERENCES $_a.a_$ (id))",
        ], &[
            "CREATE TABLE scratch.a_$ (id int PRIMARY KEY, n int DEFAULT 1 CHECK (n > 0))",
            "CREATE TABLE scratch.b_$ (id int IDENTITY PRIMARY KEY, a int, old int, p int)",
            "CREATE INDEX by_p_$ ON scratch.b_$ (p)",
        ], &[
            "DROP TABLE $_a.b_$, $_a.c_$, $_a.a_$, scratch.b_$, scratch.c_$, scratch.a_$",
            "DROP SCHEMA $_a",
        ]],
        &[
            "b_$ ~column a",
            "b_$ +column d",
            "b_$ +column twice !",
            "b_$ -column old",
            "b_$ +foreign fk_$",
            "b_$ +index by_a_$",
            "b_$ +index part_$ !",
            "b_$ -index by_p_$",
        ],
    )
    .await;
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let _changing = CHANGING.lock().await;
    let site = rowdeo_testkit::Site {
        config: config(false),
        parent: &["demo", "scratch"],
        prefix: "scratch.",
        table: "(id int PRIMARY KEY, name nvarchar(50))",
    };
    rowdeo_testkit::check_design(
        &SqlServerDriver,
        "sqlserver",
        site,
        ["int", "bigint", "nvarchar(50)"],
    )
    .await;
}

/// What the form does not show stays as it is, or the driver refuses.
#[tokio::test]
async fn keeps_what_the_form_does_not_show() {
    let _changing = CHANGING.lock().await;
    let session = connect(false).await;
    let session = &*session;
    let mut execution = session.open().await.unwrap();
    let [table, parent] = ["t", "p"].map(|name| format!("shape_{name}_{}", std::process::id()));
    let sql = |text: &str| text.replace("$t", &table).replace("$p", &parent);
    for text in [
        "CREATE TABLE scratch.$p (id int PRIMARY KEY)",
        "INSERT INTO scratch.$p VALUES (1)",
        "CREATE TABLE scratch.$t (
            id int IDENTITY(10, 5) PRIMARY KEY,
            p int CONSTRAINT away_$t REFERENCES scratch.$p (id) ON DELETE CASCADE,
            name nvarchar(20) COLLATE Latin1_General_BIN2 NOT NULL CONSTRAINT df_$t DEFAULT N'a,)''b',
            twice AS (p * 2) PERSISTED,
            few int SPARSE NULL,
            hidden varchar(20) MASKED WITH (FUNCTION = 'default()') NULL,
            amount decimal(10, 2) NULL,
            CONSTRAINT more_$t CHECK (amount > 0))",
        "CREATE INDEX partly ON scratch.$t (name) INCLUDE (amount) WHERE amount > 1",
        "CREATE INDEX back ON scratch.$t (p DESC, amount)",
        "INSERT INTO scratch.$t (p, amount) VALUES (1, 2.5)",
    ] {
        run(&mut execution, &sql(text)).await.unwrap();
    }
    let path = ["demo", "scratch", &table].map(String::from);
    let order = async || rowdeo_testkit::order(session, &path).await.unwrap();
    let apply = async |order: &_| {
        rowdeo_testkit::reshape(&SqlServerDriver, "sqlserver", session, order).await
    };
    let mut wanted = order().await;
    let parts = wanted.draft.parts.iter();
    let fixed: Vec<_> = parts
        .filter(|part| part.now.fixed.is_some())
        .map(|part| &*part.now.name)
        .collect();
    assert_eq!(fixed, ["partly"]);
    assert!(wanted.draft.columns[3].now.computed.is_some());
    let mut parts = wanted.draft.parts.iter();
    let key = parts.find(|part| part.now.kind == rowdeo_core::PartKind::Foreign);
    assert_eq!(key.unwrap().now.to, ["demo", "scratch", &parent]);

    // Its filter and its index hold the column, and its default would hold its type.
    wanted.draft.columns[2].now.type_name = "nvarchar(30) COLLATE Latin1_General_BIN2".into();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(work.all_or_nothing);
    assert!(done.error.is_none(), "{done:?} {work:#?}");
    let name = &order().await.draft.columns[2].now;
    assert_eq!(name.type_name, "nvarchar(30) COLLATE Latin1_General_BIN2");
    let kept = sql("SELECT count(*) FROM sys.default_constraints WHERE name = 'df_$t'");
    let kept = run(&mut execution, &kept).await.unwrap().1;
    assert_eq!(kept[0][0].as_deref(), Some("1"));

    // The server would silently show what is masked.
    for at in [4, 5] {
        let mut wanted = order().await;
        wanted.draft.columns[at].now.type_name = "nvarchar(40)".into();
        let refused = apply(&wanted).await.map(drop).unwrap_err().to_string();
        assert!(refused.contains("would forget it"), "{refused}");
    }

    // After an error in the middle, all is as it was.
    let mut wanted = order().await;
    wanted.draft.columns[2].now.name = "la]b'el".into();
    wanted.draft.columns[4].now.default = Some("1".into());
    wanted.draft.columns[6].now.type_name = "decimal(2, 1)".into();
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(work.statements.len() > 3 && done.error.is_some() && done.count == 0);
    assert_eq!(order().await.state, wanted.state);

    // No other statement gets in, though the language needs nothing between two of them.
    let mut wanted = order().await;
    let bad = sql("int DROP TABLE scratch.$p");
    wanted.draft.columns[6].now.type_name = bad;
    apply(&wanted).await.map(drop).unwrap_err();
    let mut wanted = order().await;
    wanted.draft.columns[6].now.default = Some(sql("1 DROP TABLE scratch.$p"));
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_some() && done.count == 0);
    for name in [&table, &parent] {
        run(&mut execution, &format!("DROP TABLE scratch.{name}"))
            .await
            .unwrap();
    }
}
