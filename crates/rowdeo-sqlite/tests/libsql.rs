//! Against the real server of testdata/sqlite/compose.yml, which must be running.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Cell, Change, ConnectConfig, Error, ExploreQuery, Secret, Session, TableQuery, Tls, Values,
    explore::Scope,
};
use rowdeo_sqlite::SqliteDriver;
use rowdeo_testkit::{Sample, part, read_exploration, run};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
    time::{sleep, timeout},
};

const ENDLESS: &str =
    "WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s) SELECT count(*) FROM s";

fn config() -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port: 55608,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: None,
        tls: Tls::Disable,
        read_only: false,
        cluster: Default::default(),
    }
}

/// Held by the tests that write: the server gives up at once when another one is writing.
static WRITING: Mutex<()> = Mutex::const_new(());

async fn connect(config: ConnectConfig) -> Result<Arc<dyn Session>, Error> {
    rowdeo_testkit::connect(&SqliteDriver, "libsql", config).await
}

async fn once(session: &Arc<dyn Session>, sql: &str) -> Result<Vec<Vec<Cell>>, Error> {
    let mut execution = session.open().await?;
    Ok(run(&mut execution, sql).await?.1)
}

/// A table of its own for each test.
async fn scratch(name: &str, columns: &str) -> (Arc<dyn Session>, [String; 1]) {
    let session = connect(config()).await.unwrap();
    for sql in [
        format!("DROP TABLE IF EXISTS {name}"),
        format!("CREATE TABLE {name} ({columns})"),
    ] {
        once(&session, &sql).await.unwrap();
    }
    (session, [name.to_owned()])
}

async fn read(session: &Arc<dyn Session>, path: &[String]) -> Vec<Values> {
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

fn values(values: &[(&str, Option<&str>)]) -> Values {
    let owned = |(name, value): &(&str, Option<&str>)| (name.to_string(), value.map(str::to_owned));
    values.iter().map(owned).collect()
}

#[tokio::test]
async fn keeps_the_common_contract() {
    let _writing = WRITING.lock().await;
    rowdeo_testkit::check(Sample {
        driver: &SqliteDriver,
        product: "libsql",
        config: config(),
        table: &["contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some(ENDLESS),
    })
    .await;
}

#[tokio::test]
async fn values_travel_without_loss() {
    let _writing = WRITING.lock().await;
    let columns = "id INTEGER PRIMARY KEY, r REAL, t TEXT, b BLOB, u";
    let (session, path) = scratch("travel", columns).await;
    let row = values(&[
        ("id", Some("-9223372036854775808")),
        ("r", Some("0.30000000000000004")),
        ("t", Some("tab\t quote' \\ \u{2028} newline\n é 🦀")),
        ("b", Some("X'00FF10'")),
        ("u", Some("1.0")),
    ]);
    let insert = Change::Insert {
        values: row.clone(),
    };
    session.apply(&path, &[insert]).await.unwrap();
    assert_eq!(read(&session, &path).await, std::slice::from_ref(&row));
    let types = "SELECT typeof(r), typeof(t), typeof(b), typeof(u) FROM travel";
    let types = once(&session, types).await.unwrap().remove(0);
    assert_eq!(
        types.into_iter().flatten().collect::<String>(),
        "realtextblobreal"
    );
    let update = Change::Update {
        row: row.clone(),
        values: values(&[("u", None), ("t", Some(""))]),
    };
    session.apply(&path, &[update]).await.unwrap();
    let after = &read(&session, &path).await[0];
    assert_eq!((after[2].1.as_deref(), &after[4].1), (Some(""), &None));
    let mut execution = session.open().await.unwrap();
    execution.start("DELETE FROM travel").await.unwrap();
    assert_eq!(execution.next_batch(10).await.unwrap().affected, Some(1));
    // The JSON of the protocol has no infinity.
    let rows = once(&session, "SELECT 9e999, X''").await.unwrap();
    assert_eq!(
        rows,
        [["±Infinity", "X''"].map(|text| Some(text.to_owned()))]
    );
}

#[tokio::test]
async fn a_failed_change_undoes_the_others_and_frees_the_lock() {
    let _writing = WRITING.lock().await;
    let (session, path) = scratch("undo", "id INTEGER PRIMARY KEY, name TEXT NOT NULL").await;
    let insert = |id, name| Change::Insert {
        values: values(&[("id", Some(id)), ("name", name)]),
    };
    let changes = [insert("1", Some("a")), insert("2", None)];
    let error = session.apply(&path, &changes).await.unwrap_err();
    assert!(error.to_string().starts_with("Change 2 of 2: "), "{error}");
    assert!(read(&session, &path).await.is_empty());
    let write = session.apply(&path, &changes[..1]);
    let written = timeout(Duration::from_secs(2), write).await;
    assert_eq!(written.expect("the lock was kept").unwrap().count, 1);
}

/// A statement that writes holds the lock of the database until it ends.
#[tokio::test]
async fn cancelling_stops_the_statement_on_the_server() {
    let _writing = WRITING.lock().await;
    let (session, _) = scratch("endless", "i").await;
    let mut execution = session.open().await.unwrap();
    let canceller = execution.canceller();
    let sql = "INSERT INTO endless WITH RECURSIVE s (i) AS
        (SELECT 1 UNION ALL SELECT i + 1 FROM s) SELECT count(*) FROM s";
    let running = tokio::spawn(async move { run(&mut execution, sql).await.map(|_| ()) });
    sleep(Duration::from_secs(1)).await;
    let write = async || once(&session, "INSERT INTO endless VALUES (0)").await;
    let blocked = timeout(Duration::from_millis(500), write()).await;
    assert!(!matches!(blocked, Ok(Ok(_))), "nothing was running");
    canceller.cancel().await.unwrap();
    assert!(running.await.unwrap().is_err());
    let freed = async {
        while write().await.is_err() {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(3), freed)
        .await
        .expect("the statement goes on on the server");
}

#[tokio::test]
async fn reads_a_large_result_as_it_comes() {
    let session = connect(config()).await.unwrap();
    let mut execution = session.open().await.unwrap();
    // The server sends about 20 000 rows per second, and forgets a connection whose last request
    // is more than 10 seconds old.
    let sql = "SELECT * FROM million LIMIT 50000";
    execution.start(sql).await.unwrap();
    let (mut count, mut done) = (0, false);
    while !done {
        let batch = execution.next_batch(1000).await.unwrap();
        (count, done) = (count + batch.rows.len(), batch.done);
    }
    assert_eq!(count, 50_000);
    // The same connection goes on with the next statement.
    let (_, rows) = run(&mut execution, "SELECT 1").await.unwrap();
    assert_eq!(rows, [[Some("1".to_owned())]]);
}

#[tokio::test]
async fn gives_its_connections_back() {
    // The server has 128 for everyone, and takes 10 seconds to forget one.
    let session = connect(config()).await.unwrap();
    for _ in 0..300 {
        once(&session, "SELECT 1").await.unwrap();
    }
}

#[tokio::test]
async fn errors_are_clear_and_hold_no_secret() {
    let mut wrong = config();
    wrong.password = Secret::new("hunter2\n");
    let error = connect(wrong).await.err().unwrap();
    assert!(!format!("{error:?}").contains("hunter2"));
    assert!(error.to_string().contains("Unauthorized"), "{error}");
    // An access token, on a server that wants a password.
    let mut token = config();
    (token.user, token.password) = (String::new(), Secret::new("hunter2"));
    let error = connect(token).await.err().unwrap();
    assert!(!format!("{error:?}").contains("hunter2"));
    let mut database = config();
    database.database = Some("other".into());
    assert!(connect(database).await.is_err());
    // Falling back to plaintext would leak the password.
    let mut secure = config();
    secure.tls = Tls::Verify;
    let error = connect(secure).await.err().unwrap();
    assert!(error.to_string().contains("TLS"), "{error}");
}

/// Answers one request with `answer`, and returns the request.
async fn fake_server(answer: String) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let request = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 4096];
        let length = stream.read(&mut request).await.unwrap();
        stream.write_all(answer.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&request[..length]).into_owned()
    });
    (port, request)
}

#[tokio::test]
async fn sends_the_token_to_the_chosen_address_only() {
    let line = r#"{"baton":"b","base_url":"http://127.0.0.1:1"}"#;
    let ok = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{line}",
        line.len()
    );
    for (answer, expected) in [
        (ok, "another address"),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi".into(),
            "libSQL",
        ),
        (
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".into(),
            "no libSQL server",
        ),
    ] {
        let (port, request) = fake_server(answer).await;
        let mut token = config();
        (token.port, token.user, token.password) = (port, String::new(), Secret::new("a.b.c"));
        let error = connect(token).await.err().unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        let request = request.await.unwrap().to_lowercase();
        assert!(
            request.contains("authorization: bearer a.b.c\r\n"),
            "{request}"
        );
        assert!(
            request.contains(&format!("host: 127.0.0.1:{port}\r\n")),
            "{request}"
        );
    }
}

#[tokio::test]
async fn explores_a_million_rows() {
    let session = connect(config()).await.unwrap();
    let query = ExploreQuery {
        path: vec!["million".into()],
        filter: String::new(),
        whole: false,
    };
    let (plan, parts) = read_exploration(session.as_ref(), &query).await.unwrap();
    assert_eq!(plan.scope, Scope::Whole);
    for parts in &parts {
        assert_eq!(part(parts, "distinct")[0][2].as_deref(), Some("1000000"));
    }
}

#[tokio::test]
async fn finds_lists_of_values() {
    let _writing = WRITING.lock().await;
    let types = ["integer", "decimal(20, 2)", "date", "datetime", "text"];
    rowdeo_testkit::check_lists(&SqliteDriver, "libsql", config(), types, "").await;
}

#[tokio::test]
async fn follows_relations() {
    let _writing = WRITING.lock().await;
    let create = str::to_owned;
    rowdeo_testkit::check_relations(&SqliteDriver, "libsql", config(), &[], create).await;
}

#[tokio::test]
async fn shows_definitions() {
    let _writing = WRITING.lock().await;
    let session = connect(config()).await.unwrap();
    let table = "CREATE TABLE def_table (id INTEGER PRIMARY KEY, a text DEFAULT 'b;');
        CREATE INDEX def_a ON def_table (a);";
    let drop = "DROP TABLE IF EXISTS def_table";
    let check = rowdeo_testkit::check_definition;
    check(&SqliteDriver, session.as_ref(), &["def_table"], table, drop).await;
}

#[tokio::test]
async fn explains_statements() {
    let _writing = WRITING.lock().await;
    let config = config();
    let (session, _) = scratch("plans", "id INTEGER PRIMARY KEY, name TEXT").await;
    let mut execution = session.open().await.unwrap();
    let fill = "INSERT INTO plans VALUES (1, 'a'), (2, 'b'), (3, 'c')";
    run(&mut execution, fill).await.unwrap();
    let plans = rowdeo_testkit::check_plans(&SqliteDriver, "libsql", config, "plans", ":id").await;
    let [plan] = &*plans else {
        panic!("only estimated");
    };
    // SQLite gives no number at all.
    assert_eq!(plan.weight, None);
    assert!(plan.steps[0].name.contains("plans"), "{plan:?}");
}

#[tokio::test]
async fn renames_empties_and_drops() {
    let _writing = WRITING.lock().await;
    let site = rowdeo_testkit::Site {
        config: config(),
        parent: &[],
        prefix: "",
        table: "(id INTEGER PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_actions(&SqliteDriver, "libsql", site).await;
}

#[tokio::test]
async fn reads_the_migrations() {
    let _writing = WRITING.lock().await;
    let session = connect(config()).await.unwrap();
    rowdeo_testkit::check_migrations(
        &SqliteDriver,
        "libsql",
        [&*session, &*session],
        &[],
        "",
        ["text", "int", "boolean"],
        "",
    )
    .await;
}

#[tokio::test]
async fn checks_the_indexes() {
    let _writing = WRITING.lock().await;
    let session = connect(config()).await.unwrap();
    rowdeo_testkit::check_indexes(
        &SqliteDriver,
        "libsql",
        [&*session, &*session],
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

/// The other side is a file: only one libSQL server runs here.
#[tokio::test]
async fn compares_with_a_file() {
    let _writing = WRITING.lock().await;
    let target = connect(config()).await.unwrap();
    let file = std::env::temp_dir().join(format!("rowdeo-structure-{}.db", std::process::id()));
    std::fs::write(&file, "").unwrap();
    let mut source = config();
    source.file = Some(file.display().to_string());
    let source = rowdeo_testkit::connect(&SqliteDriver, "sqlite", source);
    let source = source.await.unwrap();
    rowdeo_testkit::check_structure(
        &SqliteDriver,
        "libsql",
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
        ], &["DROP TABLE b_$", "DROP TABLE c_$", "DROP TABLE a_$"]],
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
    std::fs::remove_file(&file).unwrap();
}

#[tokio::test]
async fn changes_and_makes_tables() {
    let _writing = WRITING.lock().await;
    let site = rowdeo_testkit::Site {
        config: config(),
        parent: &[],
        prefix: "",
        table: "(id INTEGER PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_design(
        &SqliteDriver,
        "libsql",
        site,
        ["INTEGER", "NUMERIC", "TEXT"],
    )
    .await;
}
