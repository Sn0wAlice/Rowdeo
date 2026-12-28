//! On real files, built from testdata/sqlite/init.sql.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use rowdeo_core::{
    Action, Batch, Canceller, Cell, Change, Column, ConnectConfig, Driver, Editing, Error,
    Execution, Exploration, ExploreQuery, NodeKind, READ_ONLY_REFUSAL, Secret, Session, Sort,
    TableQuery, Tls, action,
    backup::{Copied, Copying},
    explore::{Measure, Scope},
};
use rowdeo_sqlite::SqliteDriver;
use rowdeo_testkit::{Parts, Sample, check_filters, part, read_exploration};
use tokio::time::timeout;

/// A folder of its own for each test, with a copy of the test data.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        static TEMPLATE: OnceLock<Vec<u8>> = OnceLock::new();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("rowdeo-sqlite-{}-{id}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        fs::create_dir(&folder.0).unwrap();
        let template = TEMPLATE.get_or_init(|| {
            let file = folder.0.join("template.db");
            let connection = rusqlite::Connection::open(&file).unwrap();
            let sql = include_str!("../../../testdata/sqlite/init.sql");
            connection
                .execute_batch(&format!("BEGIN; {sql} COMMIT;"))
                .unwrap();
            drop(connection);
            let bytes = fs::read(&file).unwrap();
            fs::remove_file(file).unwrap();
            bytes
        });
        fs::write(folder.0.join("test.db"), template).unwrap();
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
        connect(&self.path("test.db"), read_only).await.unwrap()
    }

    /// Another program that uses the same file.
    fn other(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.path("test.db")).unwrap()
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

async fn connect(file: &str, read_only: bool) -> Result<Arc<dyn Session>, Error> {
    rowdeo_testkit::connect(&SqliteDriver, "sqlite", config(file, read_only)).await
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

fn row(cells: &[Option<&str>]) -> Vec<Cell> {
    cells.iter().map(|cell| cell.map(str::to_owned)).collect()
}

fn code(error: &Error) -> &str {
    match error {
        Error::Server { code, .. } => code.as_deref().unwrap(),
        other => panic!("not refused by SQLite: {other:?}"),
    }
}

fn query(table: &str) -> TableQuery {
    TableQuery {
        path: vec![table.into()],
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
    let applied = session.apply(&[table.into()], &[change]).await?;
    assert!(applied.count == 1 && applied.error.is_none());
    Ok(())
}

#[tokio::test]
async fn keeps_the_common_contract() {
    let folder = Folder::new();
    rowdeo_testkit::check(Sample {
        driver: &SqliteDriver,
        product: "sqlite",
        config: config(&folder.path("test.db"), false),
        table: &["contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some(ENDLESS),
    })
    .await;
}

const ENDLESS: &str =
    "WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s) SELECT count(*) FROM s";

#[tokio::test]
async fn browses_tables_views_and_columns() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    assert!(session.server_version().starts_with("SQLite 3."));
    let nodes = session.introspect(&[]).await.unwrap();
    let views: Vec<_> = nodes.iter().filter(|n| n.kind == NodeKind::View).collect();
    assert!(matches!(&*views, [view] if view.name == "customer_totals"));
    let names: Vec<_> = nodes.iter().map(|node| &*node.name).collect();
    for name in ["customers", "notes", "select <b>\"x\"</b>", "translations"] {
        assert!(names.contains(&name), "{name}");
    }
    let hidden = |name: &&str| name.starts_with("notes_") || name.starts_with("sqlite_");
    assert!(!names.iter().any(hidden), "{names:?}");

    let columns = async |table: &str| {
        let nodes = session.introspect(&[table.to_owned()]).await.unwrap();
        let named = |node: rowdeo_core::Node| (node.name, node.detail.unwrap_or_default());
        nodes.into_iter().map(named).collect::<Vec<_>>()
    };
    assert_eq!(
        columns("customers").await[1],
        ("name".into(), "TEXT not null".into())
    );
    assert_eq!(columns("types").await[6], ("u".into(), String::new()));
    assert_eq!(columns("select <b>\"x\"</b>").await[0].0, "a \"b\" c");
    assert_eq!(columns("customer_totals").await.len(), 4);
    assert_eq!(columns("notes").await.len(), 2);
}

#[tokio::test]
async fn shows_every_value_as_it_is() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let mut execution = session.open().await.unwrap();
    let sql = "SELECT *, id + 1 FROM types ORDER BY id";
    let (columns, rows, affected) = run(&mut execution, sql).await.unwrap();
    assert_eq!(affected, None);
    let types: Vec<_> = columns.iter().map(|column| &*column.type_name).collect();
    let expected = [
        "INTEGER", "INTEGER", "REAL", "NUMERIC", "TEXT", "BLOB", "any", "any",
    ];
    assert_eq!(types, expected);
    let expected = [
        row(&[
            Some("1"),
            Some("9223372036854775807"),
            Some("0.1"),
            Some("1.5"),
            Some("tab\t quote' newline\n é 🦀"),
            Some("X'00FF10'"),
            Some("1"),
            Some("2"),
        ]),
        row(&[
            Some("2"),
            Some("-9223372036854775808"),
            Some("Infinity"),
            Some("not a number"),
            Some(""),
            Some("X''"),
            Some("1"),
            Some("3"),
        ]),
        row(&[
            Some("3"),
            Some("text"),
            Some("0.30000000000000004"),
            Some("X'01'"),
            Some("X'02'"),
            Some("text"),
            Some("1.0"),
            Some("4"),
        ]),
        row(&[Some("4"), None, None, None, None, None, None, Some("5")]),
    ];
    assert_eq!(rows, expected);
    // SQLite itself does not check that a text is UTF-8.
    let rows = once(
        &session,
        "SELECT CAST(X'61FF' AS TEXT), 'a' || char(0) || 'b'",
    )
    .await;
    assert_eq!(rows.unwrap(), [row(&[Some("a\u{fffd}"), Some("a\0b")])]);
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let folder = Folder::new();
    for mode in ["delete", "wal"] {
        let other = folder.other();
        let set = other.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |row| {
            row.get::<_, String>(0)
        });
        assert_eq!(set.unwrap(), mode);
        drop(other);
        let before = fs::read(folder.path("test.db")).unwrap();
        let session = folder.connect(true).await;
        let (file, new) = (folder.path("test.db"), folder.path("new.db"));
        let write = "INSERT INTO contract VALUES (5, 'escaped')";
        for sql in [
            write.to_owned(),
            "CREATE TABLE escaped (a)".into(),
            "DROP TABLE orders".into(),
            "PRAGMA user_version = 5".into(),
            "VACUUM".into(),
            // The one thing SQLite lets a read-only connection write.
            format!("VACUUM INTO '{new}'"),
        ] {
            let error = once(&session, &sql).await.unwrap_err();
            assert!(
                error.to_string().starts_with(READ_ONLY_REFUSAL),
                "{sql}: {error}"
            );
        }
        for sql in [
            format!("ATTACH '{new}' AS other"),
            format!("ATTACH 'file:{new}?mode=rwc' AS other"),
            format!("ATTACH 'file:{file}?mode=rw' AS other"),
            "SELECT load_extension('/nowhere')".into(),
        ] {
            assert!(once(&session, &sql).await.is_err(), "{sql}");
        }
        // Accepted, but none may open the way to the next statement.
        for sql in [
            "PRAGMA query_only = OFF".to_owned(),
            "PRAGMA writable_schema = ON".into(),
            "PRAGMA wal_checkpoint(TRUNCATE)".into(),
            "PRAGMA journal_mode = DELETE".into(),
            "BEGIN IMMEDIATE".into(),
            format!("ATTACH '{file}' AS other"),
            format!("VACUUM INTO '{new}'"),
        ] {
            let mut execution = session.open().await.unwrap();
            run(&mut execution, &sql).await.ok();
            let attached = "INSERT INTO other.contract VALUES (5, 'escaped')";
            for sql in [write, attached, "UPDATE sqlite_schema SET sql = ''"] {
                assert!(run(&mut execution, sql).await.is_err(), "{sql}");
            }
            let sql = format!("ATTACH '{new}' AS another");
            assert!(run(&mut execution, &sql).await.is_err());
        }
        // Another file can still be read.
        let mut execution = session.open().await.unwrap();
        run(&mut execution, &format!("ATTACH '{file}' AS other"))
            .await
            .unwrap();
        let sql = "SELECT count(*) FROM other.contract";
        let (_, rows, _) = run(&mut execution, sql).await.unwrap();
        assert_eq!(rows, [row(&[Some("3")])]);
        let insert = Change::Insert {
            values: values(&[("id", Some("5"))]),
        };
        let error = apply(&session, "contract", insert).await.unwrap_err();
        assert!(error.to_string().starts_with(READ_ONLY_REFUSAL), "{error}");
        assert!(!folder.files().contains(&"new.db".to_owned()));
        assert!(
            before == fs::read(&file).unwrap(),
            "the file changed in {mode} mode"
        );
    }
}

#[tokio::test]
async fn reads_what_another_program_just_wrote() {
    let folder = Folder::new();
    let other = folder.other();
    other
        .execute_batch("PRAGMA journal_mode = WAL; INSERT INTO contract VALUES (7, 'new')")
        .unwrap();
    let count = "SELECT count(*) FROM contract";
    let session = folder.connect(true).await;
    assert_eq!(once(&session, count).await.unwrap(), [row(&[Some("4")])]);
    // The last program to use it crashed: its last writes are only in the -wal file.
    for suffix in ["", "-wal"] {
        let name = |file: &str| folder.path(&format!("{file}{suffix}"));
        fs::copy(name("test.db"), name("crashed.db")).unwrap();
    }
    let wal = || fs::read(folder.path("crashed.db-wal")).unwrap();
    let before = wal();
    let crashed = connect(&folder.path("crashed.db"), true).await.unwrap();
    assert_eq!(once(&crashed, count).await.unwrap(), [row(&[Some("4")])]);
    assert!(before == wal(), "a read-only connection wrote in the log");
}

#[tokio::test]
async fn a_wrong_file_is_a_clear_error() {
    let folder = Folder::new();
    fs::write(
        folder.path("text.db"),
        "This is a text, and not a database.",
    )
    .unwrap();
    let before = folder.files();
    for read_only in [true, false] {
        for (file, expected) in [
            (folder.path("missing.db"), "unable to open"),
            (folder.path(""), ""),
            (folder.path("text.db"), "not a database"),
            ("test.db".into(), "full path"),
            (":memory:".into(), "full path"),
            (
                format!("file:{}?mode=rwc", folder.path("new.db")),
                "full path",
            ),
            (String::new(), "full path"),
        ] {
            let error = connect(&file, read_only).await.err().unwrap();
            assert!(error.to_string().contains(expected), "{file}: {error}");
        }
    }
    let session = folder.connect(false).await;
    let sql = format!("ATTACH '{}' AS typo", folder.path("typo.db"));
    assert!(once(&session, &sql).await.is_err());
    assert_eq!(folder.files(), before, "a file was created");
}

#[cfg(unix)]
#[tokio::test]
async fn says_when_permissions_are_in_the_way() {
    use std::os::unix::fs::PermissionsExt;
    let allow = |path: &str, mode| fs::set_permissions(path, PermissionsExt::from_mode(mode));
    let folder = Folder::new();
    folder
        .other()
        .execute_batch("PRAGMA journal_mode = WAL")
        .unwrap();
    let (file, parent) = (
        folder.path("test.db"),
        folder.0.to_str().unwrap().to_owned(),
    );
    allow(&file, 0o444).unwrap();
    if fs::OpenOptions::new().write(true).open(&file).is_ok() {
        return; // Nothing stops root.
    }
    let error = connect(&file, false).await.err().unwrap();
    assert!(error.to_string().contains("cannot be written"), "{error}");
    allow(&parent, 0o555).unwrap();
    let error = connect(&file, true).await.err();
    allow(&parent, 0o755).unwrap();
    let error = error.unwrap().to_string();
    assert!(error.contains("copy the file"), "{error}");
}

#[tokio::test]
async fn waits_a_little_for_a_lock() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let other = folder.other();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let started = Instant::now();
    let error = once(&session, "SELECT * FROM contract").await.unwrap_err();
    assert!(started.elapsed() > Duration::from_secs(1));
    assert_eq!(code(&error), "5");
    assert!(error.to_string().contains("Another program"), "{error}");
    // The other one ends in time.
    let released = tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(500));
        other.execute_batch("COMMIT").unwrap();
    });
    let insert = Change::Insert {
        values: values(&[("id", Some("5"))]),
    };
    apply(&session, "contract", insert).await.unwrap();
    released.await.unwrap();
}

/// On a runtime with a single thread: a blocking call would stop everything else.
#[tokio::test]
async fn a_long_query_blocks_nothing_and_stops_when_asked_to() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    for cancelled in [true, false] {
        let mut execution = session.open().await.unwrap();
        let canceller = execution.canceller();
        let slow = async { run(&mut execution, ENDLESS).await };
        let ended = timeout(Duration::from_millis(300), slow).await;
        assert!(ended.is_err(), "it did not run in the background");
        if cancelled {
            canceller.cancel().await.unwrap();
            let next = timeout(Duration::from_secs(5), run(&mut execution, "SELECT 1")).await;
            assert!(matches!(next.unwrap(), Err(Error::Cancelled)));
        }
        // Dropping it is enough too. Its thread ends, and with it its use of the file.
        drop(execution);
    }
    // Asked for before the statement starts.
    let mut execution = session.open().await.unwrap();
    execution.canceller().cancel().await.unwrap();
    let ended = timeout(Duration::from_secs(5), run(&mut execution, ENDLESS)).await;
    assert!(matches!(ended.unwrap(), Err(Error::Cancelled)));
}

#[tokio::test]
async fn reads_a_million_rows_by_batches() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let mut execution = session.open().await.unwrap();
    execution.start("SELECT * FROM million").await.unwrap();
    let (mut count, mut done) = (0, false);
    while !done {
        let batch = execution.next_batch(1000).await.unwrap();
        assert!(batch.rows.len() <= 1000);
        (count, done) = (count + batch.rows.len(), batch.done);
    }
    assert_eq!(count, 1_000_000);
    // Large values end a batch early.
    let sql = "SELECT zeroblob(600000) FROM million";
    execution.start(sql).await.unwrap();
    assert_eq!(execution.next_batch(1000).await.unwrap().rows.len(), 1);
}

#[tokio::test]
async fn runs_a_script_on_one_connection() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let script = "CREATE TEMP TABLE w (a);
        CREATE TEMP TRIGGER t AFTER INSERT ON w WHEN new.a < 10 BEGIN
            INSERT INTO w VALUES (CASE new.a WHEN 1 THEN 11 ELSE 12 END);
            DELETE FROM w WHERE a = 12;
        END;
        INSERT INTO w VALUES (1), (2);
        CREATE INDEX temp.i ON w (a);
        UPDATE w SET a = 0 WHERE a = 99;
        SELECT group_concat(a) FROM w";
    let statements = SqliteDriver.split(script);
    assert_eq!(statements.len(), 6);
    let mut execution = session.open().await.unwrap();
    let mut results = vec![];
    for sql in statements {
        let (_, rows, affected) = run(&mut execution, sql).await.unwrap();
        results.push((rows, affected));
    }
    let affected: Vec<_> = results.iter().map(|(_, affected)| *affected).collect();
    assert_eq!(
        affected,
        [Some(0), Some(0), Some(2), Some(0), Some(0), None]
    );
    assert_eq!(results[5].0, [row(&[Some("1,11,2")])]);
    let error = run(&mut execution, "SELECT ?1").await.unwrap_err();
    assert!(error.to_string().contains("parameters"), "{error}");
    let (_, rows, affected) = run(&mut execution, "DELETE FROM w WHERE a = 1 RETURNING a")
        .await
        .unwrap();
    assert_eq!((rows, affected), (vec![row(&[Some("1")])], None));
}

#[tokio::test]
async fn pages_and_sorts_tables_of_every_kind() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    // Without a key, the number SQLite gives to each row is shown, and sorts them.
    let mut million = query("million");
    (million.limit, million.offset) = (1, 500_000);
    let page = read(&session, &million).await;
    let expected = [
        ("rowid", Some("500001")),
        ("id", Some("500001")),
        ("label", Some("row 500001")),
    ];
    assert_eq!(page, [values(&expected)]);
    million.offset = 0;
    million.filter = "rowid < 10 AND id > 2 -- note".into();
    million.sort = Some(Sort {
        column: "rowid".into(),
        descending: true,
    });
    assert_eq!(read(&session, &million).await[0][0].1.as_deref(), Some("9"));

    let first = async |table: &str| read(&session, &query(table)).await[0].clone();
    assert_eq!(first("translations").await[0].1.as_deref(), Some("en"));
    assert_eq!(first("customer_totals").await[0].0, "id");
    assert_eq!(first("notes").await[0].0, "title");
    assert_eq!(first("select <b>\"x\"</b>").await[1].0, "a \"b\" c");
    let mut missing = query("orders");
    missing.filter = "1); DELETE FROM orders WHERE (1".into();
    let (mut execution, sql) = session.open_table(&missing).await.unwrap();
    assert!(run(&mut execution, &sql).await.is_err());
    assert!(session.open_table(&query("nowhere")).await.is_err());
}

#[tokio::test]
async fn knows_what_each_table_accepts() {
    let folder = Folder::new();
    folder
        .other()
        .execute_batch(
            "CREATE TABLE descending (id INTEGER PRIMARY KEY DESC);
            CREATE TABLE stolen (rowid TEXT, _rowid_ TEXT);
            CREATE TABLE all_stolen (rowid TEXT, _ROWID_ TEXT, oid TEXT);
            CREATE TABLE made (id TEXT PRIMARY KEY DEFAULT 'x', a, b AS (a + 1), c AS (a) STORED)",
        )
        .unwrap();
    let session = folder.connect(false).await;
    for (table, key, automatic) in [
        ("customers", &["id"][..], &["id"][..]),
        ("translations", &["lang", "code"], &[]),
        ("no_key", &["rowid"], &["rowid"]),
        // Not the row number, whatever it looks like: SQLite does not fill it in.
        ("descending", &["id"], &[]),
        ("stolen", &["oid"], &["oid"]),
        ("all_stolen", &[], &[]),
        ("made", &["id"], &["id", "b", "c"]),
    ] {
        let editing = session.editing(&[table.into()]).await.unwrap();
        assert!(editing.insert);
        assert_eq!(
            (editing.key, editing.automatic),
            (
                key.iter().map(|k| k.to_string()).collect(),
                automatic.iter().map(|k| k.to_string()).collect()
            ),
            "{table}"
        );
    }
    for table in ["customer_totals", "notes"] {
        let editing = session.editing(&[table.into()]).await.unwrap();
        assert_eq!(editing, Editing::default(), "{table}");
    }
    let row = values(&[("rowid", Some("a"))]);
    let error = apply(&session, "all_stolen", Change::Delete { row })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("primary key"), "{error}");
    let read_only = folder.connect(true).await;
    let editing = read_only.editing(&["customers".into()]).await.unwrap();
    assert_eq!(editing, Editing::default());
}

#[tokio::test]
async fn edits_rows_of_every_kind_of_key() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    // Two rows with the same values: only one of them changes.
    let twins = read(&session, &query("no_key")).await;
    apply(&session, "no_key", update(&twins[1], "b", Some("other")))
        .await
        .unwrap();
    let after = read(&session, &query("no_key")).await;
    assert_eq!(after[0], twins[0]);
    assert_eq!(after[1][2].1.as_deref(), Some("other"));
    let before = update(&twins[1], "b", None);
    let error = apply(&session, "no_key", before).await.unwrap_err();
    assert!(error.to_string().contains("changed or deleted"), "{error}");
    let insert = Change::Insert {
        values: values(&[("b", Some("new"))]),
    };
    apply(&session, "no_key", insert).await.unwrap();
    apply(&session, "no_key", Change::Insert { values: vec![] })
        .await
        .unwrap();
    assert_eq!(read(&session, &query("no_key")).await.len(), 5);

    let rows = read(&session, &query("translations")).await;
    apply(
        &session,
        "translations",
        update(&rows[1], "code", Some("hi")),
    )
    .await
    .unwrap();
    apply(
        &session,
        "translations",
        Change::Delete {
            row: rows[0].clone(),
        },
    )
    .await
    .unwrap();
    let rows = read(&session, &query("translations")).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][1].1.as_deref(), Some("hi"));

    // 1 and '1' are two keys that look the same: their other values tell them apart.
    let rows = read(&session, &query("strict_any")).await;
    let text = rows
        .iter()
        .find(|row| row[1].1.as_deref() == Some("text"))
        .unwrap();
    apply(&session, "strict_any", update(text, "v", Some("integer")))
        .await
        .unwrap();
    let sql = "SELECT typeof(k), v FROM strict_any ORDER BY 1";
    let same = [
        row(&[Some("integer"), Some("integer")]),
        row(&[Some("text"), Some("integer")]),
    ];
    assert_eq!(once(&session, sql).await.unwrap(), same);
    let rows = read(&session, &query("strict_any")).await;
    assert!(
        apply(&session, "strict_any", update(&rows[0], "v", None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn never_changes_a_type_silently() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let types = async |id: usize| {
        let sql = format!(
            "SELECT typeof(i), typeof(r), typeof(n), typeof(t), typeof(b), typeof(u) FROM types WHERE id = {id}"
        );
        let row = once(&session, &sql).await.unwrap().remove(0);
        row.into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    let rows = async || read(&session, &query("types")).await;
    // Every value can be written back, one by one, and stays what it was.
    let before = [types(1).await, types(2).await, types(3).await];
    for (index, row) in rows().await.iter().take(3).enumerate() {
        for (name, value) in &row[1..] {
            let change = update(row, name, value.as_deref());
            apply(&session, "types", change)
                .await
                .unwrap_or_else(|e| panic!("{name} {value:?}: {e}"));
        }
        assert_eq!(types(index + 1).await, before[index]);
    }
    // Nor does a new value change the type of what it replaces, where the column takes any.
    for (id, column, value, expected) in [
        (1, "u", "2", "integer real real text blob integer"),
        (2, "u", "2", "integer real text text blob text"),
        (1, "b", "X'0A'", "integer real real text blob integer"),
        (3, "t", "X'0A'", "text real blob blob text real"),
        (1, "r", "5", "integer real real text blob integer"),
        (1, "n", "12.50", "integer real real text blob integer"),
    ] {
        let row = &rows().await[id - 1];
        apply(&session, "types", update(row, column, Some(value)))
            .await
            .unwrap();
        assert_eq!(types(id).await, expected, "{column} = {value}");
    }
    // What SQLite would silently store as something else.
    let before = rows().await;
    for (column, value, stored) in [
        ("i", "007", "7"),
        ("i", "9223372036854775808", "9.223372036854776e18"),
        ("i", "1e3", "1000"),
        ("r", "9007199254740993", "9007199254740992.0"),
        ("n", "0.12345678901234567890", "0.12345678901234568"),
        ("i", " 5", "5"),
    ] {
        for change in [
            update(&before[0], column, Some(value)),
            Change::Insert {
                values: values(&[(column, Some(value))]),
            },
        ] {
            let error = apply(&session, "types", change)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("would store {stored}, not")),
                "{error}"
            );
        }
    }
    assert_eq!(rows().await, before);
}

#[tokio::test]
async fn shows_the_sql_first_with_the_type_of_each_value() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let types = ["types".to_owned()];
    let rows = read(&session, &query("types")).await;
    let changes = [
        Change::Delete {
            row: rows[3].clone(),
        },
        update(&rows[0], "u", Some("5")),
        update(&rows[1], "u", Some("5")),
        update(&rows[2], "t", Some("X'0A'")),
        update(&rows[2], "i", None),
        Change::Insert {
            values: values(&[("t", Some("'); --")), ("r", Some("-Infinity"))]),
        },
        Change::Insert { values: vec![] },
    ];
    let sql = session.preview(&types, &changes).await.unwrap();
    let expected = r#"BEGIN IMMEDIATE;
DELETE FROM "types" WHERE "id" = 4;
UPDATE "types" SET "u" = 5 WHERE "id" = 1;
UPDATE "types" SET "u" = '5' WHERE "id" = 2;
UPDATE "types" SET "t" = X'0A' WHERE "id" = 3;
UPDATE "types" SET "i" = NULL WHERE "id" = 3;
INSERT INTO "types" ("t", "r") VALUES ('''); --', -9e999);
INSERT INTO "types" DEFAULT VALUES;
COMMIT;
"#;
    assert_eq!(sql, expected);
    assert_eq!(
        read(&session, &query("types")).await,
        rows,
        "the review writes nothing"
    );
    // What was reviewed does the same thing when run by hand.
    let mut execution = session.open().await.unwrap();
    for statement in SqliteDriver.split(&sql) {
        run(&mut execution, statement).await.unwrap();
    }
    assert_eq!(read(&session, &query("types")).await.len(), 5);
    let twins = read(&session, &query("no_key")).await;
    let row = twins[1].clone();
    let delete = [Change::Delete { row }];
    let sql = session.preview(&["no_key".into()], &delete).await.unwrap();
    assert!(sql.contains(r#"DELETE FROM "no_key" WHERE rowid = 2;"#));
}

#[tokio::test]
async fn a_failed_change_undoes_the_others() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let customers = ["customers".to_owned()];
    let before = read(&session, &query("customers")).await;
    let insert = |v: &[(&str, Option<&str>)]| Change::Insert { values: values(v) };
    for bad in [
        insert(&[("name", None)]),
        insert(&[("id", Some("1")), ("name", Some("x"))]),
        insert(&[("id", Some("one")), ("name", Some("x"))]),
        // Its orders would lose their customer.
        Change::Delete {
            row: before[0].clone(),
        },
        update(&before[0], "name", Some("a\u{fffd}")),
    ] {
        let changes = [update(&before[1], "name", Some("changed")), bad];
        let error = session.apply(&customers, &changes).await.unwrap_err();
        assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
        assert_eq!(read(&session, &query("customers")).await, before);
    }
    // A trigger runs as usual.
    apply(
        &session,
        "customers",
        update(&before[0], "name", Some("Ada")),
    )
    .await
    .unwrap();
    let journal = once(&session, "SELECT message FROM journal").await.unwrap();
    assert_eq!(journal, [row(&[Some("Customer 1 is now Ada")])]);
}

#[tokio::test]
async fn copies_every_type_as_sql() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    for (from, columns) in [
        (
            "types",
            "id INTEGER PRIMARY KEY, i INTEGER, r REAL, n NUMERIC, t TEXT, b BLOB, u",
        ),
        // The rows are told apart by their `rowid`.
        ("no_key", "a INTEGER, b TEXT"),
    ] {
        let create = format!("DROP TABLE IF EXISTS copied; CREATE TABLE copied ({columns})");
        let (from, to) = ([from.to_owned()], ["copied".to_owned()]);
        rowdeo_testkit::copy_types(&SqliteDriver, session.as_ref(), &from, (&to, &create)).await;
    }
}

async fn explore(
    session: &Arc<dyn Session>,
    table: &str,
    filter: &str,
    whole: bool,
) -> (Exploration, Vec<Parts>) {
    let query = ExploreQuery {
        path: vec![table.into()],
        filter: filter.into(),
        whole,
    };
    let read = read_exploration(session.as_ref(), &query).await;
    read.unwrap_or_else(|error| panic!("{table}: {error}"))
}

/// One column, by its name.
fn column<'a>((plan, parts): &'a (Exploration, Vec<Parts>), name: &str) -> &'a Parts {
    let index = plan.columns.iter().position(|column| column.name == name);
    &parts[index.unwrap()]
}

/// Lower bounds.
fn bins(parts: &Parts) -> Vec<&str> {
    let bins = part(parts, "bin").into_iter();
    bins.map(|bin| bin[0].as_deref().unwrap()).collect()
}

#[tokio::test]
async fn explores_every_table_and_view() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    for node in session.introspect(&[]).await.unwrap() {
        if node.name == "million" {
            continue;
        }
        let explored = explore(&session, &node.name, "", false).await;
        for (column, parts) in explored.0.columns.iter().zip(&explored.1) {
            assert!(!part(parts, "rows").is_empty(), "{} {column:?}", node.name);
            check_filters(session.as_ref(), std::slice::from_ref(&node.name), parts).await;
        }
    }
    let types = explore(&session, "types", "", false).await;
    let measures: Vec<_> = types.0.columns.iter().map(|c| c.measure).collect();
    use Measure::*;
    // What is in a column decides, not its type.
    assert_eq!(
        measures,
        [Number, Value, Number, Value, Value, Value, Value]
    );
    assert_eq!(
        part(column(&types, "u"), "distinct")[0][2].as_deref(),
        Some("2")
    );
    let orders = explore(&session, "orders", "", false).await;
    assert_eq!(orders.0.columns[3].measure, Time);
    assert_eq!(
        bins(column(&orders, "created_at"))[..2],
        ["2023-12-31", "2024-01-02"]
    );
}

#[tokio::test]
async fn explores_numbers_by_round_steps_and_dates_by_the_calendar() {
    let folder = Folder::new();
    folder
        .other()
        .execute_batch(
            "CREATE TABLE steps (a, b, c, d, e, f);
            WITH RECURSIVE s (i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM s WHERE i < 999)
            INSERT INTO steps SELECT i / 10.0 - 50, i * 9007199254740993, i * 1e-20, i * 1e290 - 1e292,
                CASE WHEN i % 2 THEN date('2020-01-15', '+' || i || ' days')
                    ELSE strftime('%Y-%m-%dT%H:%M:%SZ', '2020-01-15', '+' || i || ' days') END,
                CASE i WHEN 0 THEN '0001-05-05' WHEN 1 THEN '9999-12-31' ELSE '2000-01-01' END FROM s;",
        )
        .unwrap();
    let session = folder.connect(true).await;
    let steps = explore(&session, "steps", "", false).await;
    let path = ["steps".to_owned()];
    for parts in &steps.1[..6] {
        let bins = bins(parts);
        assert!((5..=31).contains(&bins.len()), "{bins:?}");
        check_filters(session.as_ref(), &path, parts).await;
        let counts = part(parts, "bin").into_iter();
        let counts = counts.map(|bin| bin[2].as_deref().unwrap().parse::<u32>().unwrap());
        assert_eq!(counts.sum::<u32>(), 1000, "{bins:?}");
    }
    assert_eq!(bins(column(&steps, "a"))[..3], ["-50", "-45", "-40"]);
    assert_eq!(bins(column(&steps, "e"))[..2], ["2020-01-01", "2020-04-01"]);
    // `a`, `b`, `c` and `d` all rise together.
    let correlation: f64 = steps.1[6][0][3].as_deref().unwrap().parse().unwrap();
    assert!((correlation - 1.0).abs() < 1e-9, "{correlation}");

    let some = explore(&session, "steps", "a < 0 -- note", false).await;
    assert_eq!(part(&some.1[0], "rows")[0][2].as_deref(), Some("500"));
}

#[tokio::test]
async fn explores_the_first_rows_of_a_big_table() {
    let folder = Folder::new();
    folder
        .other()
        .execute_batch("INSERT INTO million VALUES (NULL, 'one more')")
        .unwrap();
    let session = folder.connect(true).await;
    let started = Instant::now();
    let some = explore(&session, "million", "", false).await;
    assert_eq!(some.0.scope, Scope::First { rows: 100_000 });
    assert_eq!(part(&some.1[0], "max")[0][0].as_deref(), Some("100000"));
    assert!(started.elapsed() < Duration::from_secs(5));
    let all = explore(&session, "million", "", true).await;
    assert_eq!(all.0.scope, Scope::Whole);
    assert_eq!(part(&all.1[0], "rows")[0][2].as_deref(), Some("1000001"));
    let view = explore(&session, "customer_totals", "", false).await;
    assert_eq!(view.0.scope, Scope::First { rows: 100_000 });
}

#[tokio::test]
async fn finds_lists_of_values() {
    let folder = Folder::new();
    let config = config(&folder.path("test.db"), false);
    let types = ["integer", "decimal(20, 2)", "date", "datetime", "text"];
    rowdeo_testkit::check_lists(&SqliteDriver, "sqlite", config, types, "").await;
}

#[tokio::test]
async fn follows_relations() {
    let folder = Folder::new();
    let config = config(&folder.path("test.db"), false);
    let create = str::to_owned;
    rowdeo_testkit::check_relations(&SqliteDriver, "sqlite", config, &[], create).await;
}

/// Only Cloudflare D1 keeps such names for itself.
#[tokio::test]
async fn draws_tables_with_the_names_of_cloudflare() {
    let folder = Folder::new();
    let sql = "CREATE TABLE _cf_notes (id INTEGER PRIMARY KEY, up REFERENCES _cf_notes)";
    folder.other().execute_batch(sql).unwrap();
    let session = folder.connect(true).await;
    let name = vec!["_cf_notes".to_owned()];
    let found = session.overview(&[]).await.unwrap();
    assert!(found.tables.iter().any(|table| table.path == name));
    assert!(found.keys.iter().any(|key| key.from == name));
    let found = session.relations(&name).await.unwrap();
    assert!(found.iter().any(|one| one.path == name && !one.guessed));
}

/// SQLite takes keys that name no column, that use another case, and that lead nowhere.
#[tokio::test]
async fn reads_loose_foreign_keys() {
    let folder = Folder::new();
    let sql = "CREATE TABLE Pairs (a, b, PRIMARY KEY (b, a));
        CREATE TABLE users_x (ID INTEGER PRIMARY KEY);
        CREATE TABLE loose (x REFERENCES USERS_X (id), y, z, w REFERENCES nowhere, v,
            FOREIGN KEY (y, z) REFERENCES pairs, FOREIGN KEY (v) REFERENCES pairs (nope));";
    folder.other().execute_batch(sql).unwrap();
    let session = folder.connect(true).await;
    let found = session.relations(&["loose".into()]).await.unwrap();
    let mut found: Vec<_> = found
        .into_iter()
        .map(|r| (r.path.concat(), r.columns.join(","), r.others.join(",")))
        .collect();
    found.sort();
    let owned = |(a, b, c): (&str, &str, &str)| (a.to_owned(), b.to_owned(), c.to_owned());
    let expected = [("Pairs", "y,z", "b,a"), ("users_x", "x", "ID")].map(owned);
    assert_eq!(found, expected);
}

#[tokio::test]
async fn a_query_laid_out_gives_the_same_rows() {
    let queries = [
        // The name of a column is the text of its expression.
        "select a+  1,count( * ) ,  ( 2 ),  a  from (select 1 as a) t group by a",
        "select [a+  1]  from (select a+  1 from (select 1 as a) t) u",
        r#"select '{"a":  1}'->>'a'  as b, x'ff' as c , 1==1 as d"#,
    ];
    let folder = Folder::new();
    let session = connect(&folder.path("test.db"), true).await.unwrap();
    rowdeo_testkit::check_layout(&SqliteDriver, session.as_ref(), &queries).await;
}

#[tokio::test]
async fn shows_definitions() {
    let folder = Folder::new();
    let session = connect(&folder.path("test.db"), false).await.unwrap();
    let table = r#"CREATE TABLE "def ""x""" (id INTEGER PRIMARY KEY,  -- the key
            a text DEFAULT 'b;');
        CREATE INDEX def_a ON "def ""x""" (a) WHERE a > '';"#;
    let drop = r#"DROP TABLE IF EXISTS "def ""x""""#;
    let check = rowdeo_testkit::check_definition;
    let path = [r#"def "x""#];
    let found = check(&SqliteDriver, session.as_ref(), &path, table, drop).await;
    // As it was written.
    assert!(found.contains("-- the key"), "{found}");
    assert!(found.contains("CREATE INDEX"), "{found}");
    let view = "CREATE VIEW def_view AS SELECT 1 AS a";
    let drop = "DROP VIEW IF EXISTS def_view";
    check(&SqliteDriver, session.as_ref(), &["def_view"], view, drop).await;
}

#[test]
fn lays_out_whole_scripts() {
    for script in [
        include_str!("../../../testdata/sqlite/init.sql"),
        include_str!("../../../testdata/samples/sqlite.sql"),
    ] {
        rowdeo_testkit::lay_out(&SqliteDriver, script);
    }
}

async fn back_up(session: &dyn Session, to: &str) -> rowdeo_core::Result<Copied> {
    session
        .backup(&Default::default(), Path::new(to), Arc::default())
        .await
}

fn dump(file: &str) -> Vec<String> {
    let connection = rusqlite::Connection::open(file).unwrap();
    let mut all = vec![];
    let list = "SELECT name, coalesce(sql, '') FROM sqlite_schema ORDER BY 1";
    let mut list = connection.prepare(list).unwrap();
    let names = list.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    for (name, sql) in names.unwrap().map(|row| row.unwrap()) {
        let (name, sql): (String, String) = (name, sql);
        if sql.starts_with("CREATE TABLE") {
            let name = name.replace('"', "\"\"");
            let rows = format!("SELECT rowid, * FROM \"{name}\"");
            // Without a rowid.
            let mut rows = connection
                .prepare(&rows)
                .or_else(|_| connection.prepare(&format!("SELECT * FROM \"{name}\"")))
                .unwrap();
            let width = rows.column_count();
            let mut rows = rows.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let cells = (0..width).map(|at| format!("{:?}", row.get_ref(at).unwrap()));
                all.push(cells.collect::<Vec<_>>().join("|"));
            }
        }
        all.push(sql);
    }
    all
}

#[tokio::test]
async fn backs_up_and_restores() {
    let folder = Folder::new();
    let other = folder.other();
    // Rows whose number has a gap, and settings of the file: a copy of the rows alone loses both.
    let sql = "PRAGMA journal_mode = WAL; PRAGMA user_version = 42; PRAGMA application_id = 7;
        CREATE TABLE gaps (t); INSERT INTO gaps VALUES (1), (2), (3); DELETE FROM gaps WHERE t = 2;
        CREATE INDEX gaps_t ON gaps (t);
        CREATE TRIGGER log AFTER INSERT ON gaps BEGIN SELECT 1; END;
        CREATE VIRTUAL TABLE words USING fts5(word); INSERT INTO words VALUES ('lasso');
        BEGIN; INSERT INTO gaps VALUES ('not committed');";
    other.execute_batch(sql).unwrap();

    let session = folder.connect(true).await;
    let contents = session.contents(&Default::default()).await.unwrap();
    assert!(contents.holds[0].ends_with("tables, with their rows"));
    assert!(contents.holds.iter().any(|part| part.contains("trigger")));
    assert!(contents.bytes > 0);
    let copy = folder.path("backup.db");
    let copied = back_up(&*session, &copy).await.unwrap();
    assert_eq!((&copied.holds, &copied.damage), (&contents.holds, &None));
    assert_eq!(copied.bytes, fs::metadata(&copy).unwrap().len());
    assert!(
        !folder
            .files()
            .iter()
            .any(|name| name.starts_with(".rowdeo"))
    );
    assert!(!folder.files().contains(&"backup.db-wal".to_owned()));
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(dump(&copy), dump(&folder.path("test.db")));

    // Restored: the same again, from the copy.
    let from = connect(&copy, true).await.unwrap();
    let restored = folder.path("restored.db");
    back_up(&*from, &restored).await.unwrap();
    assert_eq!(dump(&restored), dump(&copy));
    let restored = rusqlite::Connection::open(restored).unwrap();
    let get = |sql| restored.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!(get("PRAGMA user_version"), Ok(42));
    assert_eq!(get("PRAGMA application_id"), Ok(7));
    assert_eq!(get("SELECT rowid FROM gaps WHERE t = 3"), Ok(3));
    assert_eq!(
        get("SELECT count(*) FROM words WHERE words MATCH 'lasso'"),
        Ok(1)
    );

    // Never over a file, and never next to one that SQLite would mix with it.
    let before = fs::read(&copy).unwrap();
    let refused = back_up(&*session, &copy).await.unwrap_err().to_string();
    assert!(refused.contains("never writes over"), "{refused}");
    assert_eq!(fs::read(&copy).unwrap(), before);
    fs::write(folder.path("free.db-journal"), "old").unwrap();
    assert!(back_up(&*session, &folder.path("free.db")).await.is_err());
    assert!(!folder.files().contains(&"free.db".to_owned()));
    assert!(
        back_up(&*session, &folder.path("no/such.db"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn backs_up_one_moment_while_others_write() {
    let folder = Folder::new();
    let other = folder.other();
    let sql = "PRAGMA journal_mode = WAL; CREATE TABLE a (n); CREATE TABLE b (n, pad);
        INSERT INTO a VALUES (0); INSERT INTO b VALUES (0, NULL);
        INSERT INTO b SELECT 0, randomblob(4000) FROM generate_series(1, 20000);";
    other.execute_batch(sql).unwrap_or_else(|_| {
        let rows = "WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 20000)
            INSERT INTO b SELECT 0, randomblob(4000) FROM s";
        other.execute_batch(rows).unwrap();
    });
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = over.clone();
    let writing = std::thread::spawn(move || {
        let mut writes = 0;
        while !stop.load(Ordering::Relaxed) {
            let sql = "BEGIN; UPDATE a SET n = n + 1; UPDATE b SET n = n + 1 WHERE rowid IN (1, 19999); COMMIT";
            other.execute_batch(sql).unwrap();
            writes += 1;
        }
        writes
    });
    let session = folder.connect(true).await;
    let copy = folder.path("copy.db");
    let copied = timeout(Duration::from_secs(60), back_up(&*session, &copy)).await;
    over.store(true, Ordering::Relaxed);
    assert!(writing.join().unwrap() > 1);
    assert_eq!(copied.unwrap().unwrap().damage, None);
    let copy = rusqlite::Connection::open(copy).unwrap();
    let same = "SELECT (SELECT n FROM a) = (SELECT n FROM b WHERE rowid = 1)
        AND (SELECT n FROM a) = (SELECT n FROM b WHERE rowid = 19999)";
    assert!(
        copy.query_row(same, [], |row| row.get::<_, bool>(0))
            .unwrap()
    );
}

#[tokio::test]
async fn a_backup_that_stops_leaves_nothing() {
    let folder = Folder::new();
    let session = folder.connect(true).await;
    let copying = Arc::new(Copying::default());
    copying.cancel().await.unwrap();
    let to = folder.path("copy.db");
    let stopped = session
        .backup(&Default::default(), Path::new(&to), copying)
        .await;
    assert!(matches!(stopped, Err(Error::Cancelled)), "{stopped:?}");
    assert_eq!(folder.files(), ["test.db"]);
}

#[tokio::test]
async fn says_that_the_copy_is_damaged_too() {
    let folder = Folder::new();
    let sql = "CREATE TABLE big (t); CREATE INDEX big_t ON big (t);
        WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 3000)
        INSERT INTO big SELECT hex(randomblob(50)) FROM s;";
    let other = folder.other();
    other.execute_batch(sql).unwrap();
    let root = "SELECT rootpage FROM sqlite_schema WHERE name = 'big'";
    let root: usize = other
        .query_row(root, [], |row| row.get::<_, i64>(0))
        .unwrap() as usize;
    drop(other);
    let file = folder.path("test.db");
    let mut bytes = fs::read(&file).unwrap();
    let size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
    bytes[(root - 1) * size..root * size].fill(0xA5);
    fs::write(&file, bytes).unwrap();
    let session = folder.connect(true).await;
    let copied = back_up(&*session, &folder.path("copy.db")).await.unwrap();
    assert!(copied.damage.is_some());
}

#[tokio::test]
async fn explains_statements() {
    let folder = Folder::new();
    let config = config(&folder.path("test.db"), false);
    let session = folder.connect(false).await;
    for sql in [
        "CREATE TABLE plans (id INTEGER PRIMARY KEY, name TEXT)",
        "INSERT INTO plans VALUES (1, 'a'), (2, 'b'), (3, 'c')",
    ] {
        once(&session, sql).await.unwrap();
    }
    let plans = rowdeo_testkit::check_plans(&SqliteDriver, "sqlite", config, "plans", ":id").await;
    let [plan] = &*plans else {
        panic!("only estimated");
    };
    // SQLite gives no number at all.
    assert_eq!(plan.weight, None);
    assert!(plan.steps[0].name.contains("plans"), "{plan:?}");
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let folder = Folder::new();
    let site = rowdeo_testkit::Site {
        config: config(&folder.path("test.db"), false),
        parent: &[],
        prefix: "",
        table: "(id INTEGER PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_actions(&SqliteDriver, "sqlite", site).await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let reader = folder.connect(true).await;
    rowdeo_testkit::check_migrations(
        &SqliteDriver,
        "sqlite",
        [&*session, &*reader],
        &[],
        "",
        ["text", "int", "boolean"],
        "",
    )
    .await;
}

/// The number of a row needs no index.
#[tokio::test]
async fn checks_the_indexes() {
    let folder = Folder::new();
    let session = folder.connect(false).await;
    let reader = folder.connect(true).await;
    rowdeo_testkit::check_indexes(
        &SqliteDriver,
        "sqlite",
        [&*session, &*reader],
        &[],
        [&[
            "CREATE TABLE parent_$ (id int PRIMARY KEY, other int UNIQUE)",
            "CREATE TABLE child_$ (id int PRIMARY KEY, a int, b int, c int REFERENCES parent_$ (id), d int REFERENCES parent_$ (other))",
            "CREATE INDEX a1_$ ON child_$ (a)",
            "CREATE INDEX ab_$ ON child_$ (a, b)",
            "CREATE INDEX an_$ ON child_$ (a COLLATE NOCASE)",
            "CREATE INDEX part_$ ON child_$ (b) WHERE a > 0",
            "CREATE INDEX expr_$ ON child_$ (a + b)",
            "CREATE UNIQUE INDEX uniq_$ ON child_$ (b)",
            "CREATE INDEX b1_$ ON child_$ (b)",
            "CREATE INDEX cc_$ ON child_$ (c, a)",
            "CREATE TABLE same_$ (id INTEGER PRIMARY KEY REFERENCES parent_$)",
        ], &[
            "DROP TABLE same_$",
            "DROP TABLE child_$",
            "DROP TABLE parent_$",
        ]],
        &[
            "a1_$: repeats ab_$",
            "b1_$: repeats uniq_$",
            "child_$ (d): needs child_$_d_idx",
        ],
    )
    .await;
}

#[tokio::test]
async fn compares_two_files() {
    let folders = [Folder::new(), Folder::new()];
    let source = folders[0].connect(false).await;
    let target = folders[1].connect(false).await;
    rowdeo_testkit::check_structure(
        &SqliteDriver,
        "sqlite",
        [(&*source, &[]), (&*target, &[])],
        [&[
            "CREATE TABLE a_$ (id INTEGER PRIMARY KEY, name text DEFAULT 'x')",
            "CREATE TABLE b_$ (id INTEGER PRIMARY KEY, a int NOT NULL DEFAULT 3 CHECK (a > 0), n text COLLATE NOCASE, twice int AS (a * 2), p int REFERENCES a_$ (id) ON DELETE CASCADE)",
            "CREATE INDEX by_a_$ ON b_$ (a DESC)",
            "CREATE INDEX part_$ ON b_$ (a) WHERE p > 0",
            "CREATE TABLE c_$ (id INTEGER PRIMARY KEY, a int UNIQUE REFERENCES a_$ (id))",
        ], &[
            "CREATE TABLE a_$ (id INTEGER PRIMARY KEY, name text DEFAULT 'x')",
            "CREATE TABLE b_$ (id INTEGER PRIMARY KEY, a text, old int, p int)",
            "CREATE INDEX by_old_$ ON b_$ (old)",
        ], &[]],
        &[
            "b_$ ~column a",
            "b_$ +column n",
            "b_$ +column twice !",
            "b_$ -column old",
            "b_$ +check ",
            "b_$ +foreign ",
            "b_$ +index by_a_$",
            "b_$ +index part_$ !",
            "b_$ -index by_old_$",
        ],
    )
    .await;
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let folder = Folder::new();
    let site = rowdeo_testkit::Site {
        config: config(&folder.path("test.db"), false),
        parent: &[],
        prefix: "",
        table: "(id INTEGER PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_design(
        &SqliteDriver,
        "sqlite",
        site,
        ["INTEGER", "NUMERIC", "TEXT"],
    )
    .await;
}

/// SQLite deletes the rows of a table before it drops it, and the keys then do what they say.
#[tokio::test]
async fn an_action_never_reaches_other_tables() {
    let folder = Folder::new();
    let other = folder.other();
    let create = |on_delete: &str| {
        let sql = format!(
            "DROP TABLE IF EXISTS child; DROP TABLE IF EXISTS parent;
            CREATE TABLE parent (id INTEGER PRIMARY KEY); INSERT INTO parent VALUES (1);
            CREATE TABLE child (id REFERENCES Parent {on_delete}); INSERT INTO child VALUES (1);"
        );
        other.execute_batch(&sql).unwrap();
    };
    let session = folder.connect(false).await;
    let act = async |action: &Action| {
        let path = ["parent".to_owned()];
        let seen = action::review(&*session, &path, NodeKind::Table, action).await?;
        let (sql, state) = (&seen.plan.sql, &seen.state);
        action::run(&*session, &path, NodeKind::Table, action, sql, state).await
    };
    for on_delete in ["ON DELETE CASCADE", "ON DELETE SET NULL", ""] {
        create(on_delete);
        for action in [Action::Empty, Action::Drop] {
            act(&action).await.unwrap_err();
            let sql = "SELECT count(*) FROM child JOIN parent USING (id)";
            let left: i64 = other.query_row(sql, [], |row| row.get(0)).unwrap();
            assert_eq!(left, 1, "{action:?} {on_delete}");
        }
    }
}

/// What the review says of the views.
#[tokio::test]
async fn views_follow_a_new_name_but_not_a_drop() {
    let folder = Folder::new();
    let other = folder.other();
    let sql = "CREATE TABLE old (id INTEGER PRIMARY KEY); INSERT INTO old VALUES (1);
        CREATE TABLE child (id REFERENCES old); CREATE VIEW seen AS SELECT id FROM old;";
    other.execute_batch(sql).unwrap();
    let session = folder.connect(false).await;
    let act = async |name: &str, action: &Action| {
        let path = [name.to_owned()];
        let seen = action::review(&*session, &path, NodeKind::Table, action).await?;
        let (sql, state) = (&seen.plan.sql, &seen.state);
        action::run(&*session, &path, NodeKind::Table, action, sql, state).await
    };
    let count = |sql: &str| other.query_row(sql, [], |row| row.get::<_, i64>(0));
    let rename = Action::Rename { name: "new".into() };
    act("old", &rename).await.unwrap();
    assert_eq!(count("SELECT count(*) FROM seen").unwrap(), 1);
    let keys = "SELECT count(*) FROM pragma_foreign_key_list('child') WHERE \"table\" = 'new'";
    assert_eq!(count(keys).unwrap(), 1);
    act("new", &Action::Drop).await.unwrap();
    count("SELECT count(*) FROM seen").unwrap_err();
}

/// What `ALTER TABLE` cannot do goes through a new table. Nothing around it may be lost.
#[tokio::test]
async fn makes_a_table_again_and_loses_nothing() {
    let folder = Folder::new();
    let other = folder.other();
    let sql = "
        PRAGMA foreign_keys = OFF;
        CREATE TABLE parent (
            id INTEGER PRIMARY KEY AUTOINCREMENT, -- the key
            name TEXT COLLATE NOCASE, /* kept */
            size INT CHECK (size > 0),
            twice AS (size * 2) STORED,
            note -- no type
        );
        INSERT INTO parent (id, name, size, note) VALUES (1, 'a', 1, x'00ff'), (7, 'B', 2, 1.5);
        DELETE FROM parent WHERE id = 7;
        INSERT INTO parent (id, name, size) VALUES (3, 'c', 3);
        CREATE TABLE child (id REFERENCES parent ON DELETE CASCADE);
        INSERT INTO child VALUES (1), (3);
        CREATE TABLE log (text);
        CREATE INDEX by_name ON parent (name) WHERE size > 1;
        CREATE TRIGGER told AFTER INSERT ON parent BEGIN INSERT INTO log VALUES (new.name); END;
        CREATE VIEW seen AS SELECT id, twice FROM parent;
        CREATE TABLE plain (a, b); INSERT INTO plain (rowid, a) VALUES (5, 'x');
        CREATE TABLE gone (id REFERENCES missing (id)); INSERT INTO gone VALUES (1);";
    other.execute_batch(sql).unwrap();
    let session = folder.connect(false).await;
    let session = &*session;
    let order = async |name: &str| {
        let path = [name.to_owned()];
        rowdeo_testkit::order(session, &path).await.unwrap()
    };
    let apply =
        async |order| rowdeo_testkit::reshape(&SqliteDriver, "sqlite", session, order).await;
    let get = |sql: &str| {
        other
            .query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };

    let mut wanted = order("parent").await;
    let name = &mut wanted.draft.columns[1].now;
    assert_eq!(name.type_name, "TEXT COLLATE NOCASE");
    (name.nullable, name.default) = (false, Some("upper('x')".into()));
    let (work, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_none(), "{done:?} {work:#?}");
    assert!(work.notes[0].contains("its 2 rows"), "{:?}", work.notes);
    let rows = "SELECT group_concat(id || name || size || twice || ifnull(hex(note), '-') || typeof(note)) FROM parent";
    assert_eq!(get(rows), "1a1200FFblob,3c36null");
    // Nothing was deleted elsewhere, and the view, the trigger and the index work.
    assert_eq!(
        get("SELECT '' || count(*) FROM child JOIN parent USING (id)"),
        "2"
    );
    assert_eq!(get("SELECT '' || count(*) FROM seen"), "2");
    other
        .execute_batch("INSERT INTO parent (size) VALUES (4)")
        .unwrap();
    assert_eq!(get("SELECT text FROM log ORDER BY rowid DESC LIMIT 1"), "X");
    // Not 4: that number was used.
    assert_eq!(get("SELECT '' || max(id) FROM parent"), "8");
    let made = get("SELECT sql FROM sqlite_schema WHERE name = 'parent'");
    for kept in [
        "-- the key",
        "/* kept */",
        "-- no type",
        "CHECK (size > 0)",
        "AUTOINCREMENT",
    ] {
        // A line that changes is written again, without its comments.
        assert!(
            made.contains(kept) || kept.contains("kept"),
            "{kept}: {made}"
        );
    }
    assert!(get("SELECT sql FROM sqlite_schema WHERE name = 'by_name'").contains("size > 1"));
    let target = get("SELECT \"table\" FROM pragma_foreign_key_list('child')");
    assert_eq!(target, "parent");
    let file: String = get("PRAGMA integrity_check");
    assert_eq!(file, "ok");

    // A row without a key keeps its number.
    let mut wanted = order("plain").await;
    wanted.draft.columns[1].now.type_name = "INT".into();
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_none(), "{done:?}");
    assert_eq!(get("SELECT rowid || a FROM plain"), "5x");

    // A value that breaks the new table: all is as it was.
    let mut wanted = order("plain").await;
    wanted.draft.columns[1].now.nullable = false;
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_some() && done.count == 0);
    assert_eq!(order("plain").await.state, wanted.state);
    assert_eq!(get("SELECT rowid || a FROM plain"), "5x");

    // A key that others refer to.
    let mut wanted = order("parent").await;
    wanted.draft.columns.remove(0);
    wanted
        .draft
        .parts
        .retain(|part| part.now.columns.iter().all(|c| c.name != "id"));
    let (_, done) = apply(&wanted).await.unwrap();
    assert!(done.error.is_some());
    assert_eq!(order("parent").await.state, wanted.state);

    // A new name and a rebuild at once would lose what the views call the column.
    let mut wanted = order("plain").await;
    wanted.draft.columns[0].now.name = "z".into();
    wanted.draft.columns[0].now.type_name = "INT".into();
    apply(&wanted).await.unwrap_err();
    let names = "SELECT '' || count(*) FROM sqlite_schema WHERE name LIKE 'rowdeo%'";
    assert_eq!(get(names), "0");
}
