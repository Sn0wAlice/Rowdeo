//! Comparisons between a DuckDB file and every database, by the real binary: what a table lacks is
//! found, written with bound values, and nothing differs any more.

mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Sidecar, config};

const NAME: &str = "rowdeo compare";

/// Every row has what one database writes unlike the others.
const ROWS: &str = r#"INSERT INTO source VALUES
    (1, 'é🦀 ''q'' "d" \ ` ;-- $1 ? {a:b}', 1.500, true, '2024-02-29', '2024-02-29 01:02:03.5',
        '2024-02-29 01:02:03.123456+05:30', '\x00\xFFab'::BLOB),
    (2, '', -0.001, false, '1999-12-31', '1999-12-31 23:59:59', '2024-07-01 00:00:00-08', ''::BLOB),
    (3, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
    (9007199254740993, ' b ', 123456789.125, true, '2000-01-01', '2000-01-01 00:00:00',
        '2000-01-01 00:00:00+00', '\x01'::BLOB)"#;

struct Comparer {
    sidecar: Sidecar,
    /// Of the DuckDB file, on the left. The other one is `1`.
    source: Value,
    path: Vec<String>,
    /// How many to compare. Rowdeo cannot write bytes in ClickHouse, where they would be the last.
    columns: usize,
    _folder: tempfile::TempDir,
}

impl Comparer {
    fn new(product: &str, parent: &[&str]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let sample = config("duckdb");
        let sample = sample["file"].as_str().unwrap();
        let mut target = config(product);
        if target.get("file").is_some() {
            let file = folder.path().join("target");
            match product {
                "sqlite" => fs::write(&file, "").unwrap(),
                _ => drop(fs::copy(sample, &file).unwrap()),
            }
            target = json!({ "file": file, "readOnly": false });
        }
        let mut sidecar = Sidecar::connect_with(product, target);
        let file = folder.path().join("source");
        fs::copy(sample, &file).unwrap();
        let params = json!({ "product": "duckdb", "config": { "file": file, "readOnly": false } });
        let source = sidecar.ok("connect", params)["sessionId"].clone();
        let path = parent.iter().chain([&NAME]).map(ToString::to_string);
        let mut comparer = Self {
            sidecar,
            source,
            path: path.collect(),
            columns: if product == "clickhouse" { 7 } else { 8 },
            _folder: folder,
        };
        comparer.run_on_source(
            "CREATE TABLE source (id BIGINT PRIMARY KEY, name VARCHAR, price DECIMAL(12,3),
                active BOOLEAN, day DATE, moment TIMESTAMP, seen TIMESTAMPTZ, data BLOB)",
        );
        comparer.run_on_source(ROWS);
        comparer
    }

    fn run_on_source(&mut self, sql: &str) {
        let session = self.source.clone();
        self.sidecar.run(&session, sql);
    }

    fn run(&mut self, sql: &str) {
        self.sidecar.run(&json!("1"), sql);
    }

    /// The source on the left. The columns of `key` tell the rows.
    fn compare(&mut self, key: &[usize]) -> Value {
        let source = self.source.clone();
        let sides = [
            (source, json!(["main", "source"])),
            (json!("1"), json!(self.path)),
        ];
        let sides: Vec<_> = sides
            .into_iter()
            .enumerate()
            .map(|(index, (session, path))| {
                let (columns, _) = self.sidecar.rows_of(&session, &path);
                let id = format!("side {index}");
                self.sidecar.open_as(&id, &session, &path);
                json!({ "queryId": id, "columns": columns })
            })
            .collect();
        let pairs: Vec<_> = (0..self.columns)
            .map(|n| json!({ "left": n, "right": n, "key": key.contains(&n) }))
            .collect();
        self.sidecar
            .ok("closeComparison", json!({ "compareId": "c" }));
        self.sidecar.ok(
            "compare",
            json!({ "compareId": "c", "left": sides[0], "right": sides[1], "pairs": pairs }),
        )
    }

    fn sync(&self, to: &str, delete_and_update: bool) -> Value {
        let (session, path) = match to {
            "left" => (self.source.clone(), json!(["main", "source"])),
            _ => (json!("1"), json!(self.path)),
        };
        json!({
            "compareId": "c", "sessionId": session, "path": path, "to": to,
            "insert": true, "update": delete_and_update, "delete": delete_and_update,
        })
    }

    fn differences(&mut self, kind: &str) -> Vec<Value> {
        let params = json!({ "compareId": "c", "kind": kind, "offset": 0 });
        let found = self.sidecar.ok("differences", params);
        found["rows"].as_array().unwrap().clone()
    }

    fn drop_table(&mut self, table: &str) {
        self.run(&format!("DROP TABLE IF EXISTS {table}"));
    }
}

fn counts(only_left: u64, only_right: u64, changed: u64, same: u64) -> Value {
    json!({ "onlyLeft": only_left, "onlyRight": only_right, "changed": changed, "same": same })
}

fn compares(product: &str, parent: &[&str], table: &str, columns: &str) {
    let mut comparer = Comparer::new(product, parent);
    // Left by a run that was stopped.
    comparer.drop_table(table);
    comparer.run(&format!("CREATE TABLE {table} {columns}"));

    // Everything is missing.
    assert_eq!(comparer.compare(&[0]), counts(4, 0, 0, 0));
    let review = comparer
        .sidecar
        .ok("reviewSync", comparer.sync("right", false));
    println!("{product}: {}", review["sql"].as_str().unwrap());
    assert_eq!(review["inserts"], 4);
    assert_eq!(
        comparer.compare(&[0]),
        counts(4, 0, 0, 0),
        "reviewing wrote"
    );
    let done = comparer.sidecar.ok("sync", comparer.sync("right", false));
    assert_eq!(
        (&done["applied"], &done["error"]),
        (&json!(4), &Value::Null)
    );
    let compared = comparer.compare(&[0]);
    let changed = comparer.differences("changed");
    assert_eq!(compared, counts(0, 0, 0, 4), "{product}: {changed:?}");
    // Without a key too.
    assert_eq!(comparer.compare(&[]), counts(0, 0, 0, 4));

    // The source changes: a row is new, another one gone, and a third one is not the same.
    comparer.run_on_source("INSERT INTO source (id, name) VALUES (5, 'new')");
    comparer.run_on_source("DELETE FROM source WHERE id = 1");
    comparer.run_on_source(
        "UPDATE source SET name = 'x''); DROP TABLE source; --', active = true WHERE id = 2",
    );
    assert_eq!(comparer.compare(&[0]), counts(1, 1, 1, 2));
    assert_eq!(comparer.differences("changed")[0]["changed"], json!([1, 3]));
    assert_eq!(comparer.differences("onlyLeft")[0]["left"][0], "5");
    assert_eq!(comparer.differences("onlyRight")[0]["right"][0], "1");
    assert_eq!(comparer.compare(&[]), counts(2, 2, 0, 2));

    comparer.compare(&[0]);
    if product == "clickhouse" {
        let refused = comparer
            .sidecar
            .refused("reviewSync", comparer.sync("right", true));
        assert!(refused.contains("primary key"), "{refused}");
        // Many rows go in blocks.
        comparer.run_on_source(
            "INSERT INTO source (id, name, price) SELECT id, 'n' || id, id / 8 FROM range(100, 2600) t(id)",
        );
        assert_eq!(comparer.compare(&[0]), counts(2501, 1, 1, 2));
        comparer
            .sidecar
            .ok("reviewSync", comparer.sync("right", false));
        let done = comparer.sidecar.ok("sync", comparer.sync("right", false));
        assert_eq!(
            (&done["applied"], &done["error"]),
            (&json!(2501), &Value::Null)
        );
        assert_eq!(comparer.compare(&[0]), counts(0, 1, 1, 2503));
    } else {
        let review = comparer
            .sidecar
            .ok("reviewSync", comparer.sync("right", true));
        println!("{product}: {}", review["sql"].as_str().unwrap());
        let done = comparer.sidecar.ok("sync", comparer.sync("right", true));
        for (part, expected) in [
            ("inserts", 1),
            ("updates", 1),
            ("deletes", 1),
            ("applied", 3),
            ("remaining", 0),
        ] {
            assert_eq!(done[part], expected, "{product}: {part}");
        }
        assert_eq!(comparer.compare(&[0]), counts(0, 0, 0, 4));

        // The other way.
        comparer.run(&format!("DELETE FROM {table} WHERE id = 5"));
        comparer.run(&format!("UPDATE {table} SET name = 'back' WHERE id = 3"));
        assert_eq!(comparer.compare(&[0]), counts(1, 0, 1, 2));

        // Somebody changes the row after the comparison: nothing is written.
        comparer.run_on_source("UPDATE source SET price = 7 WHERE id = 3");
        let refused = comparer
            .sidecar
            .refused("sync", comparer.sync("left", true));
        println!("{product}: {refused}");
        comparer.run_on_source("UPDATE source SET price = NULL WHERE id = 3");
        assert_eq!(comparer.compare(&[0]), counts(1, 0, 1, 2));

        comparer.sidecar.ok("sync", comparer.sync("left", true));
        assert_eq!(comparer.compare(&[0]), counts(0, 0, 0, 3));
        // Into an empty table, with the values as this database shows them.
        comparer.run_on_source("DELETE FROM source");
        assert_eq!(comparer.compare(&[0]), counts(0, 3, 0, 0));
        comparer.sidecar.ok("sync", comparer.sync("left", false));
        assert_eq!(comparer.compare(&[0]), counts(0, 0, 0, 3));
    }
    comparer.drop_table(table);
}

const POSTGRES: &str = "(id int8 PRIMARY KEY, name text, price numeric(12,3), active bool,
    day date, moment timestamp, seen timestamptz, data bytea)";
const MYSQL: &str = "(id bigint PRIMARY KEY, name varchar(200) CHARACTER SET utf8mb4,
    price decimal(12,3), active boolean, day date, moment datetime(6), seen datetime(6),
    data varbinary(20))";
const SQLITE: &str = "(id INTEGER PRIMARY KEY, name TEXT, price NUMERIC, active BOOLEAN, day DATE,
    moment DATETIME, seen TIMESTAMP, data BLOB)";
const DUCKDB: &str = "(id BIGINT PRIMARY KEY, name VARCHAR, price DECIMAL(18,3), active BOOLEAN,
    day DATE, moment TIMESTAMP, seen TIMESTAMPTZ, data BLOB)";
const SQLSERVER: &str =
    "(id bigint PRIMARY KEY, name nvarchar(200), price decimal(12,3), active bit,
    day date, moment datetime2(6), seen datetimeoffset(6), data varbinary(20))";
const CLICKHOUSE: &str = "(id Int64, name Nullable(String), price Nullable(Decimal(12, 3)),
    active Nullable(Bool), day Nullable(Date32), moment Nullable(DateTime64(6)),
    seen Nullable(DateTime64(6, 'UTC')), data Nullable(String)) ENGINE = MergeTree ORDER BY id";

macro_rules! compares {
    ($($(#[$attribute:meta])* $product:ident: $parent:expr, $table:expr, $columns:expr;)*) => { $(
        #[test]
        $(#[$attribute])*
        fn $product() {
            compares(stringify!($product), $parent, $table, $columns);
        }
    )* };
}

compares! {
    sqlite: &[], "\"rowdeo compare\"", SQLITE;
    libsql: &[], "\"rowdeo compare\"", SQLITE;
    duckdb: &["main"], "\"rowdeo compare\"", DUCKDB;
    postgres: &["rowdeo", "public"], "\"rowdeo compare\"", POSTGRES;
    clickhouse: &["default"], "default.`rowdeo compare`", CLICKHOUSE;
    mysql: &["scratch"], "scratch.`rowdeo compare`", MYSQL;
    mariadb: &["scratch"], "scratch.`rowdeo compare`", MYSQL;
    sqlserver: &["demo", "scratch"], "scratch.[rowdeo compare]", SQLSERVER;
    tidb: &["scratch"], "scratch.`rowdeo compare`", MYSQL;
    #[ignore = "its server is not started by default"]
    timescaledb: &["rowdeo", "public"], "\"rowdeo compare\"", POSTGRES;
    #[ignore = "its server is not started by default"]
    cockroachdb: &["rowdeo", "public"], "\"rowdeo compare\"", POSTGRES;
    #[ignore = "its server is not started by default"]
    yugabytedb: &["rowdeo", "public"], "\"rowdeo compare\"", POSTGRES;
}

/// Every type of a database is equal to itself, or the column is named.
#[test]
#[ignore = "needs every server that is started by default"]
fn a_table_is_like_itself() {
    let tables: [(&str, &[&str]); 6] = [
        ("postgres", &["rowdeo", "public", "types"]),
        ("mysql", &["demo", "types"]),
        ("clickhouse", &["demo", "types"]),
        ("mongodb", &["demo", "types"]),
        ("sqlite", &["types"]),
        ("duckdb", &["main", "types"]),
    ];
    for (product, path) in tables {
        let mut sidecar = Sidecar::connect(product);
        let (columns, rows) = sidecar.rows(&json!(path));
        let side = |sidecar: &mut Sidecar, id: &str| {
            sidecar.open_as(id, &json!("1"), &json!(path));
            json!({ "queryId": id, "columns": columns })
        };
        let mut left_out = vec![];
        loop {
            let sides = [side(&mut sidecar, "a"), side(&mut sidecar, "b")];
            let pairs = (0..columns.len()).filter(|n| !left_out.contains(n));
            let pairs: Vec<_> = pairs
                .map(|n| json!({ "left": n, "right": n, "key": false }))
                .collect();
            let params =
                json!({ "compareId": "c", "left": sides[0], "right": sides[1], "pairs": pairs });
            sidecar.send("compare", params);
            let reply = sidecar.receive();
            if let Some(error) = reply["error"]["message"].as_str() {
                println!("{product}: {error}");
                let named = columns.iter().position(|column| {
                    let name = column["name"].as_str().unwrap();
                    error.starts_with(&format!("Column \"{name}\""))
                });
                left_out.push(named.unwrap());
                continue;
            }
            assert_eq!(reply["result"], counts(0, 0, 0, rows.len() as u64));
            break;
        }
        assert!(left_out.len() < columns.len() / 2, "{product}");
    }
}

#[test]
fn says_what_is_wrong() {
    let mut comparer = Comparer::new("sqlite", &[]);
    comparer.run(&format!("CREATE TABLE \"{NAME}\" {SQLITE}"));
    comparer.run_on_source("UPDATE source SET name = 'twice' WHERE id < 3");
    let (columns, _) = comparer
        .sidecar
        .rows_of(&comparer.source, &json!(["main", "source"]));
    let source = comparer.source.clone();
    let mut refused = |sql: &str, columns: &[Value], pairs: Value| {
        let sidecar = &mut comparer.sidecar;
        for id in ["a", "b"] {
            let params = json!({ "sessionId": source, "queryId": id, "sql": sql });
            sidecar.ok("query", params);
        }
        let side = |id: &str| json!({ "queryId": id, "columns": columns });
        sidecar.refused(
            "compare",
            json!({ "compareId": "c", "left": side("a"), "right": side("b"), "pairs": pairs }),
        )
    };
    let by_name = json!([{ "left": 1, "right": 1, "key": true }]);
    let all = "SELECT * FROM source";
    let error = refused(all, &columns, by_name.clone());
    assert!(
        error.contains("on the left") && error.contains("name = twice"),
        "{error}"
    );
    let error = refused(all, &columns, json!([]));
    assert!(error.contains("at least one column"), "{error}");
    let error = refused("SELECT 1 AS id, 2 AS other", &columns, by_name.clone());
    assert!(error.contains("columns changed"), "{error}");
    let error = refused(&format!("{all}; {all}"), &columns, by_name.clone());
    assert!(error.contains("several results"), "{error}");
    let error = refused("SELECT nothing", &columns, by_name);
    assert!(error.contains("nothing"), "{error}");
    // All of it is over, on both sides.
    let error = comparer.sidecar.refused(
        "differences",
        json!({ "compareId": "c", "kind": "changed", "offset": 0 }),
    );
    assert!(error.contains("closed"), "{error}");
}

/// More rows than fit in a batch, and more changes than are written at once.
#[test]
fn goes_through_a_long_table() {
    let mut comparer = Comparer::new("sqlite", &[]);
    comparer.run(&format!(
        "CREATE TABLE \"{NAME}\" (id INTEGER PRIMARY KEY, name, price, active, day, moment, seen, data)"
    ));
    comparer.run_on_source("DELETE FROM source");
    comparer.run_on_source(
        "INSERT INTO source (id, name)
            SELECT id, 'some text that takes room ' || id FROM range(200000) t(id)",
    );
    // Not in the same order, and without the last ones.
    comparer.run(&format!(
        "INSERT INTO \"{NAME}\" (id, name) WITH RECURSIVE n(id) AS
            (SELECT 193999 UNION ALL SELECT id - 1 FROM n WHERE id > 0)
        SELECT id, 'some text that takes room ' || id FROM n"
    ));
    assert_eq!(comparer.compare(&[0]), counts(6000, 0, 0, 194_000));
    let done = comparer.sidecar.ok("sync", comparer.sync("right", true));
    assert_eq!(
        (&done["applied"], &done["remaining"]),
        (&json!(5000), &json!(1000))
    );
    assert_eq!(comparer.compare(&[0]), counts(1000, 0, 0, 199_000));
    comparer.sidecar.ok("sync", comparer.sync("right", true));
    assert_eq!(comparer.compare(&[0]), counts(0, 0, 0, 200_000));
}
