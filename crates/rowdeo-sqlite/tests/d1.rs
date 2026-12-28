//! Cloudflare D1. The tests of its SQL are for the emulator of Cloudflare, and ignored by default:
//!
//! ```bash
//! cd testdata/sqlite/d1 && wrangler dev --ip 127.0.0.1 --port 55609
//! cargo test -p rowdeo-sqlite --test d1 -- --include-ignored
//! ```
//!
//! The others have a server of their own, for what the emulator does not have: accounts and tokens.

use std::sync::{Arc, LazyLock};

use rowdeo_core::{
    Cell, Change, Column, ConnectConfig, Dialect, Driver, Error, ExploreQuery, ImportTable, Kind,
    Product, Result, Secret, Session, TableQuery, Tls, Values, async_trait, explore::Scope,
};
use rowdeo_sqlite::{SqliteDriver, connect_d1};
use rowdeo_testkit::{Sample, part, read_exploration, run};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};

const ROOT: &str = "/cdn-cgi/local/explorer/api/d1/database";

fn at(port: u16, token: &str) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port,
        user: String::new(),
        file: None,
        password: Secret::new(token),
        database: None,
        tls: Tls::Disable,
        read_only: false,
        cluster: Default::default(),
    }
}

fn config() -> ConnectConfig {
    let mut config = at(55609, "any");
    config.database = Some("main".into());
    config
}

/// The driver, on the emulator.
struct Emulated;

#[async_trait]
impl Driver for Emulated {
    /// The emulator has no tokens, so it keeps nobody from writing.
    fn products(&self) -> &'static [Product] {
        static D1: LazyLock<[Product; 1]> = LazyLock::new(|| {
            let found = SqliteDriver.products().iter().find(|one| one.id == "d1");
            let mut product = *found.unwrap();
            product.read_only = false;
            [product]
        });
        &*D1
    }
    fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
        SqliteDriver.split(text)
    }
    fn dialect(&self) -> Dialect {
        SqliteDriver.dialect()
    }
    fn headings_are_text(&self) -> bool {
        SqliteDriver.headings_are_text()
    }
    fn kind(&self, type_name: &str) -> Kind {
        SqliteDriver.kind(type_name)
    }
    fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
        SqliteDriver.literal(type_name, value)
    }
    async fn connect(
        &self,
        _: &'static Product,
        config: ConnectConfig,
    ) -> Result<Arc<dyn Session>> {
        let (read_only, database) = (config.read_only, config.database.clone());
        connect_d1(config, "", "", Some(ROOT), read_only, database).await
    }
}

/// Held by all: the emulator has one database for everyone.
static ALONE: Mutex<()> = Mutex::const_new(());

async fn connect() -> Arc<dyn Session> {
    let session = rowdeo_testkit::connect(&Emulated, "d1", config()).await;
    session.expect("the emulator must be running")
}

async fn once(session: &Arc<dyn Session>, sql: &str) -> Result<Vec<Vec<Cell>>> {
    let mut execution = session.open().await?;
    Ok(run(&mut execution, sql).await?.1)
}

async fn scratch(name: &str, columns: &str) -> (Arc<dyn Session>, [String; 2]) {
    let session = connect().await;
    for sql in [
        format!("DROP TABLE IF EXISTS {name}"),
        format!("CREATE TABLE {name} ({columns})"),
    ] {
        once(&session, &sql).await.unwrap();
    }
    (session, ["main".into(), name.into()])
}

async fn read(session: &Arc<dyn Session>, path: &[String], limit: u32) -> Vec<Values> {
    let query = TableQuery {
        path: path.to_vec(),
        filter: String::new(),
        sort: None,
        limit,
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
#[ignore = "needs the emulator"]
async fn keeps_the_common_contract() {
    let _alone = ALONE.lock().await;
    let (session, _) = scratch("contract", "id INTEGER PRIMARY KEY, name TEXT").await;
    let fill = r#"INSERT INTO contract VALUES (1, 'Ada'), (2, NULL),
        (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--')"#;
    once(&session, fill).await.unwrap();
    rowdeo_testkit::check(Sample {
        driver: &Emulated,
        product: "d1",
        config: config(),
        table: &["main", "contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: None,
    })
    .await;
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn a_table_keeps_every_value() {
    let _alone = ALONE.lock().await;
    let columns = "id INTEGER PRIMARY KEY, r REAL, t TEXT, b BLOB, u, f REAL";
    let (session, path) = scratch("travel", columns).await;
    let row = values(&[
        ("id", Some("-9223372036854775808")),
        ("r", Some("0.30000000000000004")),
        ("t", Some("tab\t quote' \\ \u{2028} newline\n é 🦀")),
        ("b", Some("X'00FF10'")),
        ("u", Some("1.0")),
        ("f", Some("-Infinity")),
    ]);
    let insert = Change::Insert {
        values: row.clone(),
    };
    session.apply(&path, &[insert]).await.unwrap();
    for limit in [100, 0] {
        assert_eq!(
            read(&session, &path, limit).await,
            std::slice::from_ref(&row)
        );
    }
    let types = "SELECT typeof(r) || typeof(t) || typeof(b) || typeof(u) FROM travel";
    let types = once(&session, types).await.unwrap();
    assert_eq!(types, [[Some("realtextblobreal".to_owned())]]);
    // A query of the user goes through the numbers of JavaScript, and says so.
    let seen = once(&session, "SELECT id, b, u, 1 AS u FROM travel")
        .await
        .unwrap();
    let expected = ["≈-9223372036854775808", "X'00FF10'", "1", "1"];
    assert_eq!(seen, [expected.map(|text| Some(text.to_owned()))]);
    assert!(Emulated.literal("any", &seen[0][0]).is_err());
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn changes_are_all_or_nothing() {
    let _alone = ALONE.lock().await;
    let columns = "id INTEGER PRIMARY KEY, name TEXT NOT NULL, n INTEGER";
    let (session, path) = scratch("undo", columns).await;
    let insert = |id, name, n| Change::Insert {
        values: values(&[("id", Some(id)), ("name", name), ("n", n)]),
    };
    let row = values(&[("id", Some("1")), ("name", Some("a")), ("n", Some("5"))]);
    session
        .apply(&path, &[insert("1", Some("a"), Some("5"))])
        .await
        .unwrap();
    // The server refuses the second one.
    let changes = [insert("2", Some("b"), None), insert("3", None, None)];
    assert!(session.apply(&path, &changes).await.is_err());
    // It would store 7.
    let changes = [
        insert("2", Some("b"), None),
        insert("3", Some("c"), Some("007")),
    ];
    let error = session
        .apply(&path, &changes)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("Change 2 of 2: Column \"n\": "),
        "{error}"
    );
    // The first change takes the row of the second one away.
    let gone = Change::Delete { row: row.clone() };
    let update = Change::Update {
        row: row.clone(),
        values: values(&[("name", Some("z"))]),
    };
    let error = session.apply(&path, &[gone, update]).await.unwrap_err();
    assert!(error.to_string().contains("changed or deleted"), "{error}");
    assert_eq!(read(&session, &path, 100).await, [row]);
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn reads_a_whole_table_by_pages() {
    let _alone = ALONE.lock().await;
    let (session, path) = scratch("pages", "name TEXT").await;
    let fill = "INSERT INTO pages WITH RECURSIVE s (i) AS
        (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 12000) SELECT i FROM s";
    once(&session, fill).await.unwrap();
    let query = |filter: &str| TableQuery {
        path: path.to_vec(),
        filter: filter.into(),
        sort: None,
        limit: 0,
        offset: 0,
    };
    for (filter, count) in [("", 12_000), ("name % 2 = 0 -- even", 6_000), ("0", 0)] {
        let (mut execution, sql) = session.open_table(&query(filter)).await.unwrap();
        let (columns, rows) = run(&mut execution, &sql).await.unwrap();
        assert_eq!(columns.len(), 1);
        let mut names: Vec<_> = rows.into_iter().map(|mut row| row.remove(0)).collect();
        names.dedup();
        assert_eq!(names.len(), count, "{filter}");
    }
    let (mut execution, sql) = session.open_table(&query("nope = 1")).await.unwrap();
    let refused = run(&mut execution, &sql).await;
    assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn explores_a_part_of_a_large_table() {
    let _alone = ALONE.lock().await;
    let columns = "id INTEGER PRIMARY KEY, big INTEGER, x REAL, at TEXT, t TEXT";
    let (session, path) = scratch("seen", columns).await;
    let fill = "INSERT INTO seen WITH RECURSIVE s (i) AS
        (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 10001)
        SELECT i, 9007199254740993 + i, i * 0.5, datetime('2024-01-01', i || ' hours'), i % 7 FROM s";
    once(&session, fill).await.unwrap();
    let query = |whole| ExploreQuery {
        path: path.to_vec(),
        filter: String::new(),
        whole,
    };
    let (plan, parts) = read_exploration(session.as_ref(), &query(false))
        .await
        .unwrap();
    assert_eq!(plan.scope, Scope::First { rows: 10_000 });
    let least = part(&parts[1], "min")[0][0].as_deref();
    assert_eq!(least, Some("9007199254740994"));
    for (index, parts) in parts[..4].iter().enumerate() {
        assert!(!part(parts, "bin").is_empty(), "{index}");
    }
    let (plan, parts) = read_exploration(session.as_ref(), &query(true))
        .await
        .unwrap();
    assert_eq!(plan.scope, Scope::Whole);
    assert_eq!(part(&parts[0], "rows")[0][2].as_deref(), Some("10001"));
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn imports_say_what_stays() {
    let _alone = ALONE.lock().await;
    let (session, path) = scratch("taken", "id INTEGER PRIMARY KEY, n INTEGER").await;
    let table = |path: &[String], create| ImportTable {
        path: path.to_vec(),
        create,
        columns: ["id", "n"]
            .map(|name| Column {
                name: name.into(),
                type_name: "INTEGER".into(),
            })
            .into(),
    };
    let rows = |from: i64, to| -> Vec<Vec<Cell>> {
        let large = |id| vec![Some(i64::to_string(&id)), Some((i64::MAX - id).to_string())];
        (from..to).map(large).collect()
    };
    let (mut import, plan) = session.import(&table(&path, false)).await.unwrap();
    assert!(!plan.all_or_nothing);
    import.begin().await.unwrap();
    import.write(&rows(1, 451), 1).await.unwrap();
    // The last row is there already: those before it, in the same request, go too.
    let last = [rows(451, 453), rows(1, 2)].concat();
    assert!(import.write(&last, 451).await.is_err());
    import.undo().await.unwrap();
    let left = import.left().unwrap();
    assert_eq!((left.rows, left.is_exact), (450, true));
    let kept = read(&session, &path, 0).await;
    assert_eq!(kept.len(), 450);
    assert_eq!(kept[0][1].1, Some((i64::MAX - 1).to_string()));

    // The name of a new table is taken: that table is not the one to remove.
    let (mut import, _) = session.import(&table(&path, true)).await.unwrap();
    assert!(import.begin().await.is_err());
    import.undo().await.unwrap();
    assert!(import.left().unwrap().is_exact);
    assert_eq!(read(&session, &path, 0).await.len(), 450);

    once(&session, "DROP TABLE IF EXISTS made").await.unwrap();
    let path = ["main".to_owned(), "made".to_owned()];
    let (mut import, plan) = session.import(&table(&path, true)).await.unwrap();
    assert!(plan.all_or_nothing);
    import.begin().await.unwrap();
    let odd = vec![vec![Some("1".to_owned()), Some("007".to_owned())]];
    let error = import.write(&odd, 1).await.unwrap_err().to_string();
    assert!(error.starts_with("Row 1: Column \"n\": "), "{error}");
    import.undo().await.unwrap();
    let nodes = session.introspect(&path[..1]).await.unwrap();
    assert!(nodes.iter().all(|node| node.name != "made"));
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn has_the_databases_of_the_account() {
    let _alone = ALONE.lock().await;
    let mut all = config();
    all.database = None;
    let session = rowdeo_testkit::connect(&Emulated, "d1", all).await.unwrap();
    let nodes = session.introspect(&[]).await.unwrap();
    let names: Vec<_> = nodes.iter().map(|node| &*node.name).collect();
    assert_eq!(names, ["main", "other"]);
    assert!(session.location().is_empty());
    let error = session.open().await.err().unwrap();
    assert!(error.to_string().contains("choose it first"), "{error}");
    let gone = session.introspect(&["gone".into()]).await.unwrap_err();
    assert!(gone.to_string().contains("any more"), "{gone}");
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn a_token_that_can_write_is_not_read_only() {
    let _alone = ALONE.lock().await;
    let main = Some("main".into());
    // The emulator lets everyone write.
    let session = connect_d1(config(), "", "", Some(ROOT), true, main).await;
    let error = session.err().unwrap();
    assert!(error.to_string().contains("D1 Read"), "{error}");
    // What it asked for is undone.
    let (session, _) = scratch("unchanged", "id INTEGER").await;
    let left = "SELECT count(*) FROM sqlite_master WHERE name LIKE 'rowdeo:%'";
    assert_eq!(once(&session, left).await.unwrap(), [[Some("0".into())]]);
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn follows_relations() {
    let _alone = ALONE.lock().await;
    // A query runs in one database, and cannot name it.
    let adapt = |sql: &str| sql.replace("\"main\".", "");
    rowdeo_testkit::check_relations(&Emulated, "d1", config(), &["main"], adapt).await;
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn draws_the_database_that_was_chosen() {
    let _alone = ALONE.lock().await;
    for (database, table) in [("main", "drawn_here"), ("other", "drawn_there")] {
        let mut one = config();
        one.database = Some(database.into());
        let session = rowdeo_testkit::connect(&Emulated, "d1", one).await.unwrap();
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, up INTEGER REFERENCES {table})"),
        ] {
            once(&session, &sql).await.unwrap();
        }
    }
    // The connection has a default database: main.
    let session = connect().await;
    for (database, table, absent) in [
        ("main", "drawn_here", "drawn_there"),
        ("other", "drawn_there", "drawn_here"),
    ] {
        let found = session.overview(&[database.into()]).await.unwrap();
        let path = |name: &str| vec![database.to_owned(), name.to_owned()];
        assert!(found.tables.iter().all(|one| one.path[0] == database));
        assert!(found.tables.iter().any(|one| one.path == path(table)));
        assert!(!found.tables.iter().any(|one| one.path == path(absent)));
        let hidden = |one: &rowdeo_core::diagram::Table| one.path[1].starts_with("_cf_");
        assert!(!found.tables.iter().any(hidden));
        let key = found.keys.iter().find(|key| key.from == path(table));
        assert_eq!(key.unwrap().to, path(table));
    }
    assert!(session.overview(&[]).await.is_err());
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn explains_statements() {
    let _alone = ALONE.lock().await;
    let (session, _) = scratch("plans", "id INTEGER PRIMARY KEY, name TEXT").await;
    let fill = "INSERT INTO plans VALUES (1, 'a'), (2, 'b'), (3, 'c')";
    once(&session, fill).await.unwrap();
    rowdeo_testkit::check_plans(&Emulated, "d1", config(), "plans", ":id").await;
}

#[tokio::test]
#[ignore = "needs the emulator"]
async fn renames_empties_and_drops() {
    let _alone = ALONE.lock().await;
    let site = rowdeo_testkit::Site {
        config: config(),
        parent: &["main"],
        prefix: "",
        table: "(id INTEGER PRIMARY KEY, name text)",
    };
    rowdeo_testkit::check_actions(&Emulated, "d1", site).await;
}

/// Gives each answer in turn, each on a connection of its own, and returns the requests.
async fn fake(answers: Vec<String>) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = tokio::spawn(async move {
        let mut requests = vec![];
        for answer in answers {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let length = stream.read(&mut request).await.unwrap();
            stream.write_all(answer.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
            requests.push(String::from_utf8_lossy(&request[..length]).into_owned());
        }
        requests
    });
    (port, requests)
}

fn answer(status: &str, body: &str) -> String {
    let length = body.len();
    format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n{body}")
}

// What Cloudflare answers to a write, with a token that only has "D1 Read".
const REFUSED: &str = r#"{"success":false,"errors":[{"code":7500,"message":"You do not have permission to perform this operation."}]}"#;
const ONE: &str = "0123456789abcdef0123456789abcdef";

async fn open(port: u16, id: &str) -> Result<Arc<dyn Session>> {
    let server = at(port, "secret-token");
    connect_d1(server, id, "/client/v4", None, true, None).await
}

#[tokio::test]
async fn never_drops_a_table_that_it_may_not_have_made() {
    let list = r#"{"result":[{"name":"a","uuid":"00000000-0000-0000-0000-000000000001"}]}"#;
    // The second request, `CREATE TABLE`, gets no answer. Nothing listens after it.
    let (port, requests) = fake(vec![answer("200 OK", list), String::new()]).await;
    let server = at(port, "secret-token");
    let session = connect_d1(server, ONE, "/client/v4", None, false, None)
        .await
        .unwrap();
    let table = ImportTable {
        path: vec!["a".into(), "t".into()],
        create: true,
        columns: vec![Column {
            name: "id".into(),
            type_name: "INTEGER".into(),
        }],
    };
    let (mut import, _) = session.import(&table).await.unwrap();
    let error = import.begin().await.unwrap_err();
    assert!(matches!(error, Error::Connection(_)), "{error}");
    assert!(requests.await.unwrap()[1].contains("CREATE TABLE"));
    // Sending anything would fail here.
    import.undo().await.unwrap();
    let left = import.left().unwrap();
    assert_eq!((left.rows, left.is_exact), (0, false));
}

#[tokio::test]
async fn finds_the_account_of_a_token() {
    let account = format!(r#"{{"success":true,"result":[{{"id":"{ONE}","name":"Mine"}}]}}"#);
    let page = |name: &str, id: u8| {
        let uuid = format!("00000000-0000-0000-0000-00000000000{id}");
        let one = format!(r#"[{{"name":"{name}","uuid":"{uuid}"}}]"#);
        let info = r#"{"count":1,"total_count":2}"#;
        answer(
            "200 OK",
            &format!(r#"{{"result":{one},"result_info":{info}}}"#),
        )
    };
    let answers = vec![
        answer("200 OK", &account),
        page("b", 1),
        page("a", 2),
        answer("400 Bad Request", REFUSED),
    ];
    let (port, requests) = fake(answers).await;
    let session = open(port, "").await.unwrap();
    assert_eq!(session.server_version(), "Cloudflare D1 (2 databases)");
    let requests = requests.await.unwrap();
    let paths: Vec<_> = requests
        .iter()
        .map(|r| r.split(' ').nth(1).unwrap())
        .collect();
    let list = format!("/client/v4/accounts/{ONE}/d1/database");
    let (first, second) = (
        format!("{list}?page=1&per_page=1000"),
        format!("{list}?page=2&per_page=1000"),
    );
    let probe = format!("{list}/00000000-0000-0000-0000-000000000002/raw");
    let accounts = "/client/v4/accounts?per_page=50";
    assert_eq!(paths, [accounts, &first, &second, &probe]);
    for request in requests {
        let request = request.to_lowercase();
        assert!(request.contains("authorization: bearer secret-token\r\n"));
    }
}

#[tokio::test]
async fn asks_for_the_account_when_the_token_does_not_say() {
    let several = format!(
        r#"{{"result":[{{"id":"{ONE}","name":"Mine"}},{{"id":"{}","name":"Theirs"}}]}}"#,
        ONE.replace('0', "f")
    );
    let refused = r#"{"success":false,"errors":[{"code":10000,"message":"Authentication error"}]}"#;
    for (answer, expected) in [
        (answer("200 OK", &several), "Theirs"),
        (answer("200 OK", r#"{"result":[]}"#), "account ID"),
        (answer("403 Forbidden", refused), "account ID"),
        (
            answer("429 Too Many Requests\r\nRetry-After: 12", ""),
            "in 12 seconds",
        ),
        (
            answer("302 Found\r\nLocation: http://127.0.0.1:1/", ""),
            "another address",
        ),
        (answer("200 OK", "<html>"), "did not answer like"),
    ] {
        let (port, _requests) = fake(vec![answer]).await;
        let error = open(port, "").await.err().unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(!format!("{error} {error:?}").contains("secret-token"));
    }
    // Nothing is sent for what could lead to another path.
    for id in ["../user", "0123", "0123456789abcdef0123456789abcde/"] {
        let error = open(1, id).await.err().unwrap();
        assert!(error.to_string().contains("32"), "{error}");
    }
    assert!(
        connect_d1(at(1, " "), ONE, "", None, true, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_token_that_cannot_write_is_read_only() {
    let list = r#"{"result":[{"name":"a","uuid":"00000000-0000-0000-0000-000000000001"}]}"#;
    let busy = r#"{"success":false,"errors":[{"code":7429,"message":"overloaded"}]}"#;
    let ok = r#"{"result":[{"results":{"columns":["1"],"rows":[[1]]},"meta":{}}]}"#;
    let answers = vec![
        answer("200 OK", list),
        answer("400 Bad Request", REFUSED),
        answer("200 OK", ok),
        answer("400 Bad Request", REFUSED),
    ];
    let (port, requests) = fake(answers).await;
    let session = open(port, ONE).await.unwrap();
    assert_eq!(
        once(&session, "SELECT 1").await.unwrap(),
        [[Some("1".to_owned())]]
    );
    let error = once(&session, "DELETE FROM t")
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with(rowdeo_core::READ_ONLY_REFUSAL), "{error}");
    assert!(requests.await.unwrap()[1].contains("CREATE TABLE"));

    // Any other answer proves nothing.
    let missing = r#"{"success":false,"errors":[{"code":7500,"message":"no such table: rowdeo: no such table: SQLITE_ERROR"}]}"#;
    let other = r#"{"success":false,"errors":[{"code":7500,"message":"no such table: You do not have permission"}]}"#;
    for (status, body, expected) in [
        ("503 Unavailable", busy, "overloaded"),
        ("400 Bad Request", missing, "lets this token write"),
        ("400 Bad Request", other, "no such table"),
        ("200 OK", ok, "lets this token write"),
    ] {
        let answers = vec![answer("200 OK", list), answer(status, body)];
        let (port, _requests) = fake(answers).await;
        let error = open(port, ONE).await.err().unwrap();
        assert!(error.to_string().contains(expected), "{error}");
    }
}
