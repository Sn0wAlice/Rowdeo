//! On real files, built from testdata/duckdb/init.sql.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use rowdeo_core::{
    Action, Batch, Canceller, Cell, Change, Column, ConnectConfig, Driver, Error, Execution,
    ExploreQuery, NodeKind, READ_ONLY_REFUSAL, Secret, Session, Sort, TableQuery, Tls, action,
    backup::{Copied, Copying},
    explore::{Measure, Scope},
    plan::{How, Weight},
};
use rowdeo_duckdb::DuckDbDriver;
use rowdeo_testkit::{Sample, check_filters, part, read_exploration};
use tokio::time::timeout;

/// A folder of its own for each test, with a copy of the test data.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        static TEMPLATE: OnceLock<Vec<u8>> = OnceLock::new();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("rowdeo-duckdb-{}-{id}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        fs::create_dir(&folder.0).unwrap();
        let template = TEMPLATE.get_or_init(|| {
            let file = folder.0.join("template.duckdb");
            let connection = duckdb::Connection::open(&file).unwrap();
            let sql = include_str!("../../../testdata/duckdb/init.sql");
            connection.execute_batch(sql).unwrap();
            drop(connection);
            let bytes = fs::read(&file).unwrap();
            fs::remove_file(file).unwrap();
            bytes
        });
        fs::write(folder.0.join("test.duckdb"), template).unwrap();
        folder
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }

    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    async fn connect(&self, read_only: bool) -> Arc<dyn Session> {
        connect("duckdb", &self.path("test.duckdb"), read_only)
            .await
            .unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn config(file: &str, read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: String::new(),
        port: 0,
        user: String::new(),
        file: Some(file.into()),
        password: Secret::default(),
        database: None,
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    }
}

async fn connect(product: &str, file: &str, read_only: bool) -> Result<Arc<dyn Session>, Error> {
    rowdeo_testkit::connect(&DuckDbDriver, product, config(file, read_only)).await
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

/// Each statement on a connection of its own.
async fn once(session: &Arc<dyn Session>, sql: &str) -> Result<Vec<Vec<Cell>>, Error> {
    let mut execution = session.open().await?;
    Ok(run(&mut execution, sql).await?.1)
}

fn row(cells: &[&str]) -> Vec<Cell> {
    cells.iter().map(|cell| Some((*cell).to_owned())).collect()
}

fn path(table: &str) -> Vec<String> {
    vec!["main".into(), table.into()]
}

fn query(table: &str) -> TableQuery {
    TableQuery {
        path: path(table),
        filter: String::new(),
        sort: None,
        limit: 100,
        offset: 0,
    }
}

async fn read(session: &Arc<dyn Session>, query: &TableQuery) -> Vec<Vec<(String, Cell)>> {
    let (mut execution, sql) = session.open_table(query).await.unwrap();
    let (columns, rows, _) = run(&mut execution, &sql).await.unwrap();
    let named = |row: Vec<Cell>| columns.iter().map(|c| c.name.clone()).zip(row).collect();
    rows.into_iter().map(named).collect()
}

fn values(values: &[(&str, Option<&str>)]) -> Vec<(String, Cell)> {
    let owned = |(name, value): &(&str, Option<&str>)| (name.to_string(), value.map(str::to_owned));
    values.iter().map(owned).collect()
}

fn update(row: &[(String, Cell)], column: &str, value: Option<&str>) -> Change {
    Change::Update {
        row: row.to_vec(),
        values: values(&[(column, value)]),
    }
}

async fn apply(session: &Arc<dyn Session>, table: &str, change: Change) -> Result<(), Error> {
    let applied = session.apply(&path(table), &[change]).await?;
    assert!(applied.count == 1 && applied.error.is_none());
    Ok(())
}

const ENDLESS: &str = "SELECT count(*) FROM range(3000000) a, range(3000000) b";

#[tokio::test]
async fn keeps_the_common_contract() {
    let folder = Folder::new();
    rowdeo_testkit::check(Sample {
        driver: &DuckDbDriver,
        product: "duckdb",
        config: config(&folder.path("test.duckdb"), false),
        table: &["main", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some(ENDLESS),
    })
    .await;
}

#[tokio::test]
async fn data_files_keep_the_common_contract() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    for product in ["csv", "parquet"] {
        // DuckDB would read these brackets as a pattern.
        let file = folder.path(&format!("contract [1].{product}"));
        let sql = format!("COPY contract TO '{file}'");
        once(&session, &sql).await.unwrap();
        rowdeo_testkit::check(Sample {
            driver: &DuckDbDriver,
            product,
            config: config(&file, false),
            table: &["contract [1]"],
            select: "SELECT id, name FROM \"contract [1]\" ORDER BY id",
            write: "",
            slow: Some(ENDLESS),
        })
        .await;
        let session = connect(product, &file, false).await.unwrap();
        let editing = session.editing(&["contract [1]".into()]).await.unwrap();
        assert_eq!(editing, Default::default());
    }
}

#[tokio::test]
async fn browses_schemas_tables_and_columns() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    assert!(session.server_version().starts_with("DuckDB 2."));
    let names = async |path: &[&str]| {
        let path: Vec<_> = path.iter().map(ToString::to_string).collect();
        let nodes = session.introspect(&path).await.unwrap();
        let named = |node: rowdeo_core::Node| (node.name, node.detail.unwrap_or_default());
        nodes.into_iter().map(named).collect::<Vec<_>>()
    };
    let text = |name: &str, detail: &str| (name.to_owned(), detail.to_owned());
    assert_eq!(names(&[]).await, [text("main", ""), text("sales", "")]);
    assert_eq!(names(&["sales"]).await, [text("regions", "2 rows")]);
    let tables = names(&["main"]).await;
    assert!(tables.contains(&text("million", "1M rows")), "{tables:?}");
    assert!(tables.contains(&text("select <b>\"x\"</b>", "1 row")));
    let nodes = session.introspect(&["main".into()]).await.unwrap();
    let mut views = nodes.iter().filter(|node| node.kind == NodeKind::View);
    assert_eq!(views.next().unwrap().name, "customer_totals");
    assert!(views.next().is_none());
    assert_eq!(
        names(&["main", "customers"]).await[1],
        text("name", "VARCHAR not null")
    );
    let types = names(&["main", "types"]).await;
    let mood = text("feeling", "enum('happy', 'it''s fine', 'sad, very')");
    assert!(types.contains(&mood), "{types:?}");
    assert_eq!(names(&["main", "customer_totals"]).await.len(), 4);
}

#[tokio::test]
async fn shows_every_value_as_it_is() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let mut execution = session.open().await.unwrap();
    run(&mut execution, "SET TimeZone = 'UTC'").await.unwrap();
    let (columns, rows, affected) = run(&mut execution, "FROM types ORDER BY id").await.unwrap();
    assert_eq!(affected, None);
    let shown = |name: &str| {
        let index = columns.iter().position(|c| c.name == name).unwrap();
        let text = |row: usize| rows[row][index].clone().unwrap();
        (columns[index].type_name.clone(), text(0), text(1))
    };
    for (name, type_name, first, second) in [
        ("i", "BIGINT", "9223372036854775807", "-9223372036854775808"),
        (
            "h",
            "HUGEINT",
            "170141183460469231731687303715884105727",
            "-170141183460469231731687303715884105728",
        ),
        (
            "d",
            "DECIMAL(38,10)",
            "1234567890123456789012345678.0123456789",
            "-0.0000000001",
        ),
        ("r", "DOUBLE", "0.30000000000000004", "nan"),
        ("t", "VARCHAR", "tab\t quote' newline\n é 🦀", ""),
        ("ts", "TIMESTAMP", "2024-02-29 12:34:56.789012", "infinity"),
        (
            "ts_ns",
            "TIMESTAMP_NS",
            "2024-02-29 12:34:56.789012345",
            "1677-09-22 00:00:00",
        ),
        (
            "tz",
            "TIMESTAMP WITH TIME ZONE",
            "2024-02-29 12:34:56.789012+00",
            "0044-03-15 (BC) 12:00:00+00",
        ),
        ("fixed", "INTEGER[3]", "[1, NULL, 3]", "[0, 0, 0]"),
    ] {
        let expected = (type_name.into(), first.into(), second.into());
        assert_eq!(shown(name), expected, "{name}");
    }
    assert!(rows[2][1..].iter().all(Option::is_none));

    // Everything DuckDB has, as DuckDB writes it.
    let sql = "SELECT * FROM test_all_types()";
    let (columns, rows, _) = run(&mut execution, sql).await.unwrap();
    assert!(columns.len() > 50 && rows.len() == 3);
    assert!(rows[1].iter().all(Option::is_some));
    assert!(rows[2].iter().all(Option::is_none));
}

#[tokio::test]
async fn runs_every_kind_of_statement() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let mut execution = session.open().await.unwrap();
    for (sql, count) in [
        ("SELECT 1 AS a, 2 AS a -- note", 1),
        ("FROM customers LIMIT 3", 3),
        ("VALUES (1), (2)", 2),
        ("EXPLAIN SELECT 1", 1),
        ("EXPLAIN ANALYZE SELECT 1", 1),
        ("PRAGMA table_info('customers')", 3),
        ("DESCRIBE customers", 3),
        ("SUMMARIZE customers", 3),
        ("CALL duckdb_types()", 1),
        ("SHOW TABLES", 8),
        ("BEGIN", 0),
        ("CREATE TEMP TABLE kept AS SELECT 5 AS x", 0),
        ("SET VARIABLE length = 3", 0),
        ("COMMIT", 0),
        ("SELECT x, getvariable('length') FROM kept", 1),
        ("PREPARE p AS SELECT $1 + 1", 0),
        ("EXECUTE p(1)", 1),
        ("CHECKPOINT", 0),
    ] {
        let ran = run(&mut execution, sql).await;
        let (columns, rows, _) = ran.unwrap_or_else(|error| panic!("{sql}: {error}"));
        assert!(rows.len() >= count, "{sql}: {rows:?}");
        assert_eq!(rows.is_empty(), count == 0, "{sql}: {rows:?}");
        assert!(rows.iter().all(|row| row.len() == columns.len()), "{sql}");
        assert!(columns.iter().all(|column| !column.type_name.is_empty()));
    }
    let sql = "INSERT INTO no_key VALUES (3, 'x'), (4, 'y')";
    let (columns, rows, affected) = run(&mut execution, sql).await.unwrap();
    assert!(columns.is_empty() && rows.is_empty());
    assert_eq!(affected, Some(2));
    let sql = "UPDATE types SET id = id WHERE id < 3 RETURNING id, list, tz, pair";
    let (columns, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(columns[1].type_name, "VARCHAR[]");
    let read = "SELECT id, list, tz, pair FROM types WHERE id < 3 ORDER BY id";
    assert_eq!(rows, run(&mut execution, read).await.unwrap().1);
    let refused = run(&mut execution, "SELECT $1").await;
    assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let folder = Folder::new();
    let (file, new) = (folder.path("test.duckdb"), folder.path("new"));
    let before = fs::read(&file).unwrap();
    let session = folder.connect(true).await;
    for sql in [
        "INSERT INTO contract VALUES (5, 'escaped')".to_owned(),
        "WITH w AS (INSERT INTO contract VALUES (5, 'escaped') RETURNING *) FROM w".into(),
        "CREATE TABLE escaped (a INTEGER)".into(),
        "DROP TABLE orders".into(),
        format!("COPY contract TO '{new}'"),
        format!("COPY contract TO '{new}' (FORMAT parquet, USE_TMP_FILE false)"),
        format!("EXPLAIN ANALYZE COPY contract TO '{new}'"),
        format!("WITH c AS (COPY contract TO '{new}') FROM c"),
        format!("EXPORT DATABASE '{new}'"),
        format!("ATTACH '{new}' AS other"),
        "SELECT * FROM read_text('/etc/hosts')".into(),
        "SELECT * FROM glob('/*')".into(),
        "SELECT * FROM read_csv('https://example.com/a.csv')".into(),
        "INSTALL httpfs".into(),
        "LOAD httpfs".into(),
        "SET enable_external_access = true".into(),
        "SET allowed_paths = ['/']".into(),
        "SET allowed_configs = ['enable_external_access']".into(),
        "SET temp_directory = '/tmp'".into(),
        "RESET lock_configuration".into(),
        "PRAGMA enable_profiling = 'json'".into(),
    ] {
        let error = once(&session, &sql).await.unwrap_err();
        assert!(
            error.to_string().starts_with(READ_ONLY_REFUSAL),
            "{sql}: {error}"
        );
    }
    // Accepted or not, none may open the way to the next statement.
    for sql in [
        "BEGIN".to_owned(),
        "COMMIT".into(),
        format!("ATTACH '{file}' AS other (READ_WRITE)"),
        format!("ATTACH '{file}' AS other"),
        "ATTACH ':memory:' AS other".into(),
        "DETACH test".into(),
        "CREATE PERSISTENT SECRET s (TYPE http, BEARER_TOKEN 'x')".into(),
        "CREATE TEMP TABLE t AS SELECT 1".into(),
        "FORCE CHECKPOINT".into(),
        "USE temp".into(),
    ] {
        let mut execution = session.open().await.unwrap();
        run(&mut execution, &sql).await.ok();
        for write in [
            "INSERT INTO test.main.contract VALUES (5, 'escaped')".to_owned(),
            "INSERT INTO other.main.contract VALUES (5, 'escaped')".into(),
            format!("COPY (SELECT 1) TO '{file}' (USE_TMP_FILE false)"),
            format!("COPY (SELECT 1) TO '{file}.wal' (USE_TMP_FILE false)"),
            format!("COPY (SELECT 1) TO '{new}'"),
        ] {
            assert!(run(&mut execution, &write).await.is_err(), "{sql}; {write}");
        }
    }
    assert_eq!(folder.files(), ["test.duckdb"]);
    assert!(fs::read(&file).unwrap() == before, "the file changed");
    let editing = session.editing(&path("customers")).await.unwrap();
    assert_eq!(editing, Default::default());
}

#[tokio::test]
async fn never_opens_a_file_twice() {
    let folder = Folder::new();
    let (reading, writing) = (folder.connect(true).await, folder.connect(false).await);
    let mut writer = writing.open().await.unwrap();
    run(&mut writer, "BEGIN").await.unwrap();
    run(&mut writer, "INSERT INTO no_key VALUES (9, 'new')")
        .await
        .unwrap();
    // The same mode shares the file, the other one waits for it.
    let count = "SELECT count(*) FROM no_key";
    assert_eq!(once(&writing, count).await.unwrap(), [row(&["3"])]);
    let refused = once(&reading, count).await;
    assert!(matches!(refused, Err(Error::Connection(_))), "{refused:?}");
    run(&mut writer, "COMMIT").await.unwrap();
    drop(writer);
    assert_eq!(once(&reading, count).await.unwrap(), [row(&["4"])]);
    // Dropped in a transaction: nothing is written.
    let mut writer = writing.open().await.unwrap();
    run(&mut writer, "BEGIN").await.unwrap();
    run(&mut writer, "DELETE FROM no_key").await.unwrap();
    drop(writer);
    assert_eq!(once(&reading, count).await.unwrap(), [row(&["4"])]);
}

/// Run by the test below in a process of its own, which keeps the file open until it is killed.
#[test]
#[ignore = "helper of waits_for_other_programs"]
fn holds_the_file() {
    let Ok(file) = std::env::var("ROWDEO_HELD_FILE") else {
        return;
    };
    let _connection = duckdb::Connection::open(&file).unwrap();
    fs::write(format!("{file}.held"), "").unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[tokio::test]
async fn waits_for_other_programs() {
    let folder = Folder::new();
    let file = folder.path("test.duckdb");
    let session = folder.connect(true).await;
    let mut other = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "holds_the_file"])
        .env("ROWDEO_HELD_FILE", &file)
        .spawn()
        .unwrap();
    while !fs::exists(format!("{file}.held")).unwrap() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let refused = once(&session, "SELECT 1").await;
    let waiting = async { once(&session, "SELECT 1").await };
    let free = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        other.kill().unwrap();
        other.wait().unwrap();
    };
    let (waited, ()) = tokio::join!(waiting, free);
    let error = refused.unwrap_err().to_string();
    assert!(error.starts_with("Another program is using"), "{error}");
    assert_eq!(waited.unwrap(), [row(&["1"])]);
}

#[tokio::test]
async fn says_why_a_file_cannot_be_opened() {
    let folder = Folder::new();
    let missing = folder.path("missing.duckdb");
    fs::write(folder.path("notes.txt"), "not a database").unwrap();
    for (file, expected) in [
        ("test.duckdb".to_owned(), "full path"),
        (missing.clone(), "No such file"),
        (folder.path(""), "folder"),
        (folder.path("notes.txt"), "not a valid DuckDB database"),
    ] {
        for read_only in [true, false] {
            let error = connect("duckdb", &file, read_only).await.err().unwrap();
            assert!(error.to_string().contains(expected), "{file}: {error}");
        }
    }
    assert!(!fs::exists(missing).unwrap());
    let error = connect("parquet", &folder.path("notes.txt"), false).await;
    assert!(error.is_err());
}

#[tokio::test]
async fn a_cancelled_statement_ends_at_once() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    for sql in [
        ENDLESS,
        "INSERT INTO no_key SELECT a.range, '' FROM range(3000000) a, range(3000000) b",
    ] {
        for wait in [0, 1, 300] {
            let mut execution = session.open().await.unwrap();
            let canceller = execution.canceller();
            let stop = async {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                canceller.cancel().await.unwrap();
            };
            let both = async { tokio::join!(run(&mut execution, sql), stop).0 };
            let ended = timeout(Duration::from_secs(5), both).await.unwrap();
            assert!(matches!(ended, Err(Error::Cancelled)), "{ended:?}");
        }
        // Dropping it stops it too: a writer waits for the file.
        let mut execution = session.open().await.unwrap();
        let started = timeout(Duration::from_millis(300), run(&mut execution, sql)).await;
        assert!(started.is_err());
        drop(execution);
        let reading = folder.connect(true).await;
        let count = once(&reading, "SELECT count(*) FROM no_key").await;
        assert_eq!(count.unwrap(), [row(&["3"])]);
    }
}

#[tokio::test]
async fn reads_only_what_is_asked() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let mut execution = session.open().await.unwrap();
    let start = Instant::now();
    let sql = "SELECT i, repeat('x', 100) FROM range(100000000000) r(i)";
    execution.start(sql).await.unwrap();
    for _ in 0..3 {
        let batch = execution.next_batch(500).await.unwrap();
        assert!(batch.rows.len() == 500 && !batch.done);
    }
    assert!(start.elapsed() < Duration::from_secs(5));
    // The order of the query is kept.
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT id FROM million ORDER BY id DESC";
    let (_, rows, _) = run(&mut execution, sql).await.unwrap();
    assert_eq!(rows.len(), 1_000_000);
    let ordered = |(i, row): (usize, &Vec<Cell>)| row[0] == Some((1_000_000 - i).to_string());
    assert!(rows.iter().enumerate().all(ordered));
}

#[tokio::test]
async fn edits_rows_of_every_type() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    // Each row written over itself, value by value, is still the same.
    let mut rows = query("types");
    rows.filter = "id < 3".into();
    let types = read(&session, &rows).await;
    for row in &types {
        for (name, value) in &row[1..] {
            // The text does not say which member it is.
            if name == "either" {
                continue;
            }
            let change = update(row, name, value.as_deref());
            let applied = apply(&session, "types", change).await;
            applied.unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }
    assert_eq!(read(&session, &rows).await, types);

    // Orders point to this customer: its key stays, so the rest may change.
    let customers = read(&session, &query("customers")).await;
    let change = update(&customers[0], "name", Some("renamed"));
    apply(&session, "customers", change).await.unwrap();
    let renamed = once(&session, "SELECT name FROM customers WHERE id = 1").await;
    assert_eq!(renamed.unwrap(), [row(&["renamed"])]);

    // Without a key, DuckDB numbers the rows.
    let twins = read(&session, &query("no_key")).await;
    assert_eq!(twins[0][0], ("rowid".into(), Some("0".into())));
    let editing = session.editing(&path("no_key")).await.unwrap();
    assert_eq!(
        (editing.insert, &*editing.key),
        (true, &["rowid".into()][..])
    );
    let change = update(&twins[1], "b", Some("alone"));
    apply(&session, "no_key", change).await.unwrap();
    let names: Vec<_> = read(&session, &query("no_key")).await;
    assert_eq!(names[0], twins[0]);
    assert_eq!(names[1][2].1.as_deref(), Some("alone"));

    // The server fills in what is left out.
    let editing = session.editing(&path("orders")).await.unwrap();
    assert_eq!(editing.automatic, ["id", "with_tax"]);
    let created = ("created_at", Some("2024-01-01 00:00:00"));
    let order = |amount| {
        values(&[
            ("customer_id", Some("1")),
            ("amount", Some(amount)),
            created,
        ])
    };
    let insert = |amount| Change::Insert {
        values: order(amount),
    };
    apply(&session, "orders", insert("1.5")).await.unwrap();
    let error = apply(&session, "orders", insert("1.005"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("would store"), "{error}");
    // All or nothing.
    let changes = [insert("7.77"), insert("not a number")];
    let error = session.apply(&path("orders"), &changes).await.unwrap_err();
    assert!(error.to_string().starts_with("Change 2 of 2"), "{error}");
    let count = "SELECT count(*), count(*) FILTER (amount = 7.77) FROM orders";
    assert_eq!(once(&session, count).await.unwrap(), [row(&["1001", "0"])]);
}

#[tokio::test]
async fn pages_and_filters_tables() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let mut page = query("customers");
    page.sort = Some(Sort {
        column: "email".into(),
        descending: true,
    });
    page.filter = "name LIKE '%1%'".into();
    (page.limit, page.offset) = (2, 1);
    let rows = read(&session, &page).await;
    assert_eq!(rows.len(), 2);
    let mut odd = query("select <b>\"x\"</b>");
    odd.sort = Some(Sort {
        column: "a \"b\" c".into(),
        descending: false,
    });
    assert_eq!(read(&session, &odd).await.len(), 1);
    let regions = TableQuery {
        path: vec!["sales".into(), "regions".into()],
        ..query("")
    };
    assert_eq!(read(&session, &regions).await[0].len(), 3);
}

#[tokio::test]
async fn copies_every_type() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let create =
        "CREATE TABLE copied AS FROM types LIMIT 0; ALTER TABLE copied ADD PRIMARY KEY (id)";
    let (from, to) = (path("types"), path("copied"));
    rowdeo_testkit::copy_types(&DuckDbDriver, &*session, &from, (&to, create)).await;
    // DuckDB itself cannot read back its last hour with a time zone, in the year 294247.
    let sql = "CREATE TABLE every AS SELECT * EXCLUDE (timestamp_tz, timestamp_tz_ns) FROM test_all_types()";
    once(&session, sql).await.unwrap();
    let create = "CREATE TABLE every_copied AS FROM every LIMIT 0";
    let (from, to) = (path("every"), path("every_copied"));
    let target = session.target(&from).await.unwrap();
    assert_eq!(target.rowid.as_deref(), Some("rowid"));
    rowdeo_testkit::copy_types(&DuckDbDriver, &*session, &from, (&to, create)).await;
}

#[tokio::test]
async fn finds_lists_of_values() {
    let folder = Folder::new();
    let config = config(&folder.path("test.duckdb"), false);
    let types = ["bigint", "decimal(20, 2)", "date", "timestamptz", "text"];
    rowdeo_testkit::check_lists(&DuckDbDriver, "duckdb", config, types, "").await;
}

#[tokio::test]
async fn follows_relations() {
    let folder = Folder::new();
    let config = config(&folder.path("test.duckdb"), false);
    let create = str::to_owned;
    rowdeo_testkit::check_relations(&DuckDbDriver, "duckdb", config, &["main"], create).await;
}

#[tokio::test]
async fn explores_every_type() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    for table in ["types", "orders", "customers", "customer_totals", "million"] {
        let mut asked = ExploreQuery {
            path: path(table),
            filter: String::new(),
            whole: false,
        };
        let (exploration, columns) = read_exploration(&*session, &asked).await.unwrap();
        for (column, parts) in exploration.columns.iter().zip(&columns) {
            let bins = part(parts, "bin");
            let filled: u64 = part(parts, "filled")[0][2]
                .as_ref()
                .unwrap()
                .parse()
                .unwrap();
            let count = |row: &&[Cell]| row[2].as_ref().unwrap().parse::<u64>().unwrap();
            if !bins.is_empty() && table != "types" {
                assert_eq!(
                    bins.iter().map(count).sum::<u64>(),
                    filled,
                    "{}",
                    column.name
                );
            }
            if table != "million" {
                check_filters(&*session, &path(table), parts).await;
            }
        }
        if table == "orders" {
            assert_eq!(exploration.scope, Scope::Whole);
            assert_eq!(exploration.total, Some(1000));
            assert_eq!(exploration.columns[4].measure, Measure::Time);
            assert!(part(&columns[4], "bin").len() >= 10);
            let both = &columns[5][0];
            assert_eq!(both[0].as_deref(), Some("correlation"));
        }
        asked.filter = "1 = 0".into();
        read_exploration(&*session, &asked).await.unwrap();
    }
}

#[test]
fn splits_statements() {
    let sql = "SELECT ';' /* a /* ; */ */; SELECT $$;$$; SELECT E'\\';'; SELECT '\\'; -- ;\n";
    assert_eq!(DuckDbDriver.split(sql).len(), 4);
}

#[tokio::test]
async fn reads_places() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let sql = "SELECT 'POINT(1 2)'::GEOMETRY, 'POINT(2 48)'::GEOMETRY('OGC:CRS84')";
    let texts = ["POINT (1 2)", "POINT (2 48)°"];
    rowdeo_testkit::check_places(&DuckDbDriver, &*session, sql, &texts).await;
    assert!(DuckDbDriver.place("GEOMETRY[]", "[]").is_none());
}

#[tokio::test]
async fn a_query_laid_out_gives_the_same_rows() {
    let queries = [
        "select a+  1,count( * ) ,  ( 2 ),  a  from (select 1 as a) t group by a",
        "select [1,2,3][1:2]  as b, {'x':  1} as c, 5//2 as d",
        "select * exclude (a)  from (select 1 as a,2 as b) t where b=2",
    ];
    let folder = Folder::new();
    let session = connect("duckdb", &folder.path("test.duckdb"), true).await;
    rowdeo_testkit::check_layout(&DuckDbDriver, session.unwrap().as_ref(), &queries).await;
}

#[tokio::test]
async fn shows_definitions() {
    let folder = Folder::new();
    let session = connect("duckdb", &folder.path("test.duckdb"), false).await;
    let session = session.unwrap();
    let table = r#"CREATE TABLE "def ""x""" (
            id bigint PRIMARY KEY, a text DEFAULT 'b;' NOT NULL,
            c struct(d int, e text), CHECK (id > 0));
        CREATE INDEX def_a ON "def ""x""" (a);"#;
    let drop = r#"DROP TABLE IF EXISTS "def ""x""""#;
    let check = rowdeo_testkit::check_definition;
    let path = ["main", r#"def "x""#];
    let found = check(&DuckDbDriver, session.as_ref(), &path, table, drop).await;
    assert!(found.contains("CREATE INDEX"), "{found}");
    let view = "CREATE VIEW def_view AS SELECT 1 AS a, 'b' AS c WHERE 1 = 1";
    let drop = "DROP VIEW IF EXISTS def_view";
    check(
        &DuckDbDriver,
        session.as_ref(),
        &["main", "def_view"],
        view,
        drop,
    )
    .await;
}

#[test]
fn lays_out_whole_scripts() {
    for script in [
        include_str!("../../../testdata/duckdb/init.sql"),
        include_str!("../../../testdata/samples/duckdb.sql"),
    ] {
        rowdeo_testkit::lay_out(&DuckDbDriver, script);
    }
}

async fn back_up(session: &dyn Session, to: &str) -> rowdeo_core::Result<Copied> {
    session
        .backup(&Default::default(), Path::new(to), Arc::default())
        .await
}

#[tokio::test]
async fn backs_up_and_restores() {
    let folder = Folder::new();
    let file = folder.path("test.duckdb");
    let other = duckdb::Connection::open(&file).unwrap();
    // The last writes stay in a file of their own, as after a crash.
    let sql = "CREATE TABLE kept (id INTEGER PRIMARY KEY, v VARCHAR);
        INSERT INTO kept VALUES (1, 'a'), (2, 'b'); CHECKPOINT;
        PRAGMA disable_checkpoint_on_shutdown; SET wal_autocheckpoint = '1GB';
        CREATE SEQUENCE numbers START 5; SELECT nextval('numbers');
        CREATE MACRO twice(x) AS x * 2;
        CREATE TYPE weather AS ENUM ('sun', 'rain');
        CREATE INDEX kept_v ON kept (v);
        CREATE VIEW named AS SELECT twice(id) AS n FROM test.main.kept;
        CREATE VIEW plain AS SELECT * FROM kept;
        INSERT INTO kept VALUES (3, 'waiting');";
    other.execute_batch(sql).unwrap();
    drop(other);
    let waiting = folder.path("test.duckdb.wal");
    let before = (fs::read(&file).unwrap(), fs::read(&waiting).unwrap());

    // Also from a connection that can write: the backup itself only reads.
    let session = folder.connect(false).await;
    // Connecting may have brought the writes in: start again from the same files.
    fs::write(&file, &before.0).unwrap();
    fs::write(&waiting, &before.1).unwrap();
    let copy = folder.path("other name.duckdb");
    let copied = back_up(&*session, &copy).await.unwrap();
    assert_eq!(
        (fs::read(&file).unwrap(), fs::read(&waiting).unwrap()),
        before
    );
    let names = folder.files();
    assert_eq!(
        names,
        ["other name.duckdb", "test.duckdb", "test.duckdb.wal"]
    );
    assert_eq!(
        copied.holds,
        session.contents(&Default::default()).await.unwrap().holds
    );
    for part in ["1 macro", "2 sequences", "2 types"] {
        assert!(
            copied.holds.contains(&part.to_owned()),
            "{:?}",
            copied.holds
        );
    }

    let from = connect("duckdb", &copy, true).await.unwrap();
    let restored = folder.path("restored.duckdb");
    back_up(&*from, &restored).await.unwrap();
    drop((from, session));
    let restored = duckdb::Connection::open(restored).unwrap();
    let get = |sql: &str| restored.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!(get("SELECT count(*) FROM plain").unwrap(), 3);
    assert_eq!(get("SELECT nextval('numbers')").unwrap(), 6);
    assert!(
        restored
            .execute_batch("INSERT INTO kept VALUES (3, 'twice')")
            .is_err()
    );
    // A view that names its database, which has another name now.
    assert_eq!(get("SELECT sum(n)::BIGINT FROM named").unwrap(), 12);

    let session = folder.connect(true).await;
    let refused = back_up(&*session, &copy).await.unwrap_err().to_string();
    assert!(refused.contains("never writes over"), "{refused}");
    fs::write(folder.path("free.duckdb.wal"), "old").unwrap();
    assert!(
        back_up(&*session, &folder.path("free.duckdb"))
            .await
            .is_err()
    );
    assert!(!folder.files().contains(&"free.duckdb".to_owned()));
}

#[tokio::test]
async fn backs_up_alone() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let mut open = session.open().await.unwrap();
    open.start("BEGIN").await.unwrap();
    while !open.next_batch(1).await.unwrap().done {}
    let to = folder.path("copy.duckdb");
    let refused = back_up(&*session, &to).await.unwrap_err().to_string();
    assert!(refused.contains("in use in Rowdeo"), "{refused}");
    drop(open);
    let copying = Arc::new(Copying::default());
    copying.cancel().await.unwrap();
    let stopped = session
        .backup(&Default::default(), Path::new(&to), copying)
        .await;
    assert!(matches!(stopped, Err(Error::Cancelled)), "{stopped:?}");
    assert_eq!(folder.files(), ["test.duckdb"]);
    back_up(&*session, &to).await.unwrap();
}

#[tokio::test]
async fn explains_statements() {
    let folder = Folder::new();
    let config = config(&folder.path("test.duckdb"), false);
    let session = folder.connect(false).await;
    for sql in [
        "CREATE TABLE plans (id BIGINT, name VARCHAR)",
        "INSERT INTO plans VALUES (1, 'a'), (2, 'b'), (3, 'c')",
    ] {
        once(&session, sql).await.unwrap();
    }
    drop(session);
    let plans = rowdeo_testkit::check_plans(&DuckDbDriver, "duckdb", config, "plans", ":id").await;
    let [estimated, measured] = &*plans else {
        panic!("both kinds");
    };
    // Rows, but no cost.
    assert_eq!(estimated.weight, None);
    assert!(estimated.steps[0].estimated.is_some());
    assert_eq!(measured.weight, Some(Weight::Time));
    assert_eq!(measured.steps[0].name, estimated.steps[0].name);
    assert_eq!(measured.steps[0].rows, Some(2.0));
}

/// It only shows and calls them: the catalog does not say the default values.
#[tokio::test]
async fn shows_and_calls_macros() {
    let folder = Folder::new();
    for (index, (create, call)) in [
        (
            "CREATE MACRO main.$(a, b := 5) AS CASE WHEN a = b THEN 'no' ELSE 'one' END",
            "SELECT \"main\".$(NULL /* a */, NULL /* b */);\n",
        ),
        (
            "CREATE MACRO main.$() AS TABLE SELECT 'one'",
            "SELECT * FROM \"main\".$();\n",
        ),
        (
            "CREATE MACRO main.$() AS 'one', (a) AS a",
            "SELECT \"main\".$();\n-- It also takes: (a)\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let name = "ma é'\"`](";
        let quoted = |text: &str| text.replace('$', &DuckDbDriver.quote(name));
        let word = if index == 1 { "MACRO TABLE" } else { "MACRO" };
        let made = rowdeo_testkit::Made {
            kind: NodeKind::Function,
            path: &["main", name],
            create: &quoted(create),
            drop: &quoted(&format!("DROP {word} main.$")),
            call: &quoted(call),
        };
        let config = config(&folder.path("test.duckdb"), false);
        rowdeo_testkit::check_routines(&DuckDbDriver, "duckdb", config, made).await;
    }
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let folder = Folder::new();
    let site = rowdeo_testkit::Site {
        config: config(&folder.path("test.duckdb"), false),
        parent: &["main"],
        prefix: "main.",
        table: "(id int PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_actions(&DuckDbDriver, "duckdb", site).await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    rowdeo_testkit::check_migrations(
        &DuckDbDriver,
        "duckdb",
        [&*session, &*session],
        &["main"],
        "",
        ["text", "int", "boolean"],
        "",
    )
    .await;
}

/// DuckDB makes the indexes of the foreign keys itself.
#[tokio::test]
async fn checks_the_indexes() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    rowdeo_testkit::check_indexes(
        &DuckDbDriver,
        "duckdb",
        [&*session, &*session],
        &["main"],
        [&[
            "CREATE TABLE parent_$ (id int PRIMARY KEY, other int UNIQUE)",
            "CREATE TABLE child_$ (id int PRIMARY KEY, a int, b int, c int REFERENCES parent_$ (id), d int REFERENCES parent_$ (other))",
            "CREATE INDEX a1_$ ON child_$ (a)",
            "CREATE INDEX a2_$ ON child_$ (a)",
            "CREATE INDEX ab_$ ON child_$ (a, b)",
            "CREATE INDEX i1_$ ON child_$ (id)",
            "CREATE INDEX c1_$ ON child_$ (c)",
        ], &[
            "DROP TABLE child_$",
            "DROP TABLE parent_$",
        ]],
        &[
            "a2_$: repeats a1_$", "c1_$: repeats child_$_c_id_fkey", "i1_$: repeats child_$_id_pkey",
        ],
    )
    .await;
}

/// Only its indexes change once a table exists, apart from its columns.
#[tokio::test]
async fn compares_two_schemas() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    rowdeo_testkit::check_structure(
        &DuckDbDriver,
        "duckdb",
        [(&*session, &["$_a"]), (&*session, &["main"])],
        [&[
            "CREATE SCHEMA $_a",
            "CREATE SEQUENCE $_a.s_$",
            "CREATE TABLE $_a.a_$ (id int PRIMARY KEY, name text DEFAULT 'x')",
            "CREATE TABLE $_a.b_$ (id int, a bigint NOT NULL DEFAULT 3, n int, s int DEFAULT nextval('$_a.s_$'), CHECK (n > 0))",
            "CREATE TABLE $_a.c_$ (id int PRIMARY KEY, a int REFERENCES $_a.a_$ (id))",
            "CREATE INDEX c1_$ ON $_a.c_$ (a)",
            "CREATE TABLE $_a.d_$ (id int)",
            "CREATE INDEX d1_$ ON $_a.d_$ (id)",
            "CREATE INDEX d2_$ ON $_a.d_$ ((id + 1))",
        ], &[
            "CREATE TABLE a_$ (id int PRIMARY KEY, name text DEFAULT 'x')",
            "CREATE TABLE b_$ (id int, a int, old text)",
            "CREATE TABLE d_$ (id int)",
            "CREATE INDEX d2_$ ON d_$ ((id + 1))",
        ], &[]],
        &[
            "b_$ ~column a",
            "b_$ +column n",
            "b_$ +column s !",
            "b_$ -column old",
            "b_$ +check  !",
            "d_$ +index d1_$",
        ],
    )
    .await;
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let folder = Folder::new();
    let site = rowdeo_testkit::Site {
        config: config(&folder.path("test.duckdb"), false),
        parent: &["main"],
        prefix: "main.",
        table: "(id int PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_design(
        &DuckDbDriver,
        "duckdb",
        site,
        ["INTEGER", "BIGINT", "VARCHAR"],
    )
    .await;
}

/// What the review says of the views and the keys.
#[tokio::test]
async fn an_action_never_reaches_other_tables() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let mut execution = session.open().await.unwrap();
    for sql in [
        "CREATE TABLE act_parent (id int PRIMARY KEY)",
        "INSERT INTO act_parent VALUES (1)",
        "CREATE TABLE act_child (id int REFERENCES act_parent (id))",
        "INSERT INTO act_child VALUES (1)",
        "CREATE TABLE act_free (id int)",
        "CREATE VIEW act_seen AS SELECT id FROM act_free",
    ] {
        rowdeo_testkit::run(&mut execution, sql).await.unwrap();
    }
    let act = async |name: &str, action: &Action| {
        let path = ["main", name].map(String::from);
        let seen = action::review(&*session, &path, NodeKind::Table, action).await?;
        let (sql, state) = (&seen.plan.sql, &seen.state);
        action::run(&*session, &path, NodeKind::Table, action, sql, state).await
    };
    let rename = Action::Rename {
        name: "act_new".into(),
    };
    for action in [&Action::Empty, &Action::Drop] {
        act("act_parent", action).await.unwrap_err();
    }
    act("act_parent", &rename).await.unwrap_err();
    let index = "CREATE INDEX act_index ON act_child (id)";
    rowdeo_testkit::run(&mut execution, index).await.unwrap();
    act("act_child", &rename).await.unwrap_err();
    let sql = "SELECT count(*) FROM act_child";
    let rows = rowdeo_testkit::run(&mut execution, sql).await.unwrap().1;
    assert_eq!(rows[0][0].as_deref(), Some("1"));
    act(
        "act_free",
        &Action::Rename {
            name: "act_moved".into(),
        },
    )
    .await
    .unwrap();
    let seen = rowdeo_testkit::run(&mut execution, "SELECT * FROM act_seen").await;
    seen.unwrap_err();
}

#[tokio::test]
async fn a_plan_says_how_a_table_is_read() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    for sql in [
        "CREATE TABLE reads (id BIGINT PRIMARY KEY, x BIGINT)",
        "INSERT INTO reads SELECT n, n FROM range(500000) r(n)",
    ] {
        once(&session, sql).await.unwrap();
    }
    for (condition, how) in [
        ("x + id != 1", How::Table),
        // The server knows the least and the most of each group.
        ("x = 5", How::Part("1 of 5 row groups".into())),
        ("id = 5", How::Index),
    ] {
        let sql = format!("SELECT * FROM reads WHERE {condition}");
        let reads = rowdeo_testkit::reads(&*session, &sql, true).await;
        assert_eq!((reads.how, reads.index), (how, None), "{condition}");
    }
}
