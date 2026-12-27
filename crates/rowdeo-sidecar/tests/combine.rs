//! Joins and stacks of DuckDB with every database, by the real binary. Nothing is written.

mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Sidecar, config};

/// The columns of all the queries below.
const NAMES: [&str; 5] = ["id", "name", "price", "active", "moment"];

const DUCKDB: &str = "SELECT * FROM (VALUES
    (2::BIGINT, 'b', -0.001::DECIMAL(12,3), false, TIMESTAMP '1999-12-31 23:59:59'),
    (1, 'é🦀 ''q'' \\ ;', 1.500, true, TIMESTAMP '2024-02-29 01:02:03.5'),
    (NULL, 'none', NULL, NULL, NULL)) AS t(id, name, price, active, moment)";
const POSTGRES: &str = "SELECT * FROM (VALUES
    (2::int8, 'b', -0.001::numeric(12,3), false, timestamp '1999-12-31 23:59:59'),
    (1, 'é🦀 ''q'' \\ ;', 1.5, true, timestamp '2024-02-29 01:02:03.5'),
    (NULL, 'none', NULL, NULL, NULL)) AS t(id, name, price, active, moment)";
const MYSQL: &str =
    "SELECT CAST(2 AS SIGNED) AS id, 'b' AS name, CAST(-0.001 AS DECIMAL(12,3)) AS price,
        1 = 2 AS active, CAST('1999-12-31 23:59:59' AS DATETIME(6)) AS moment
    UNION ALL SELECT 1, 'é🦀 ''q'' \\\\ ;', 1.5, 1 = 1, CAST('2024-02-29 01:02:03.5' AS DATETIME(6))
    UNION ALL SELECT NULL, 'none', NULL, NULL, NULL";
const SQLITE: &str = "SELECT 2 AS id, 'b' AS name, -0.001 AS price, 0 AS active,
        '1999-12-31 23:59:59' AS moment
    UNION ALL SELECT 1, 'é🦀 ''q'' \\ ;', 1.5, 1, '2024-02-29 01:02:03.500'
    UNION ALL SELECT NULL, 'none', NULL, NULL, NULL";
const SQLSERVER: &str = "SELECT CAST(2 AS bigint) AS id, CAST(N'b' AS nvarchar(20)) AS name,
        CAST(-0.001 AS decimal(12,3)) AS price, CAST(0 AS bit) AS active,
        CAST('1999-12-31T23:59:59' AS datetime2(6)) AS moment
    UNION ALL SELECT 1, N'é🦀 ''q'' \\ ;', 1.5, CAST(1 AS bit), CAST('2024-02-29T01:02:03.5' AS datetime2(6))
    UNION ALL SELECT NULL, N'none', NULL, NULL, NULL";
const CLICKHOUSE: &str = "SELECT * FROM values('id Nullable(Int64), name String,
        price Nullable(Decimal(12, 3)), active Nullable(Bool), moment Nullable(DateTime64(6))',
    (2, 'b', -0.001, false, '1999-12-31 23:59:59'),
    (1, 'é🦀 \\'q\\' \\\\ ;', 1.5, true, '2024-02-29 01:02:03.5'),
    (NULL, 'none', NULL, NULL, NULL))";
const MONGODB: &str = r#"db.aggregate([{ $documents: [
    { id: NumberLong(2), name: 'b', price: NumberDecimal('-0.001'), active: false,
      moment: ISODate('1999-12-31T23:59:59Z') },
    { id: NumberLong(1), name: "é🦀 'q' \\ ;", price: NumberDecimal('1.5'), active: true,
      moment: ISODate('2024-02-29T01:02:03.5Z') },
    { id: null, name: 'none', price: null, active: null, moment: null },
] }])"#;

struct Combiner {
    sidecar: Sidecar,
    /// Of the DuckDB file. The other one is `1`.
    duckdb: Value,
    _folder: tempfile::TempDir,
}

impl Combiner {
    fn new(product: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let mut sidecar = Sidecar::connect(product);
        let file = folder.path().join("sample");
        fs::copy(config("duckdb")["file"].as_str().unwrap(), &file).unwrap();
        let params = json!({ "product": "duckdb", "config": { "file": file } });
        let duckdb = sidecar.ok("connect", params)["sessionId"].clone();
        Self {
            sidecar,
            duckdb,
            _folder: folder,
        }
    }

    fn read(&mut self, query: &str) -> (Vec<Value>, Vec<Value>) {
        let (mut columns, mut rows) = (vec![], vec![]);
        loop {
            let params = json!({ "queryId": query, "maxRows": 1000 });
            let batch = self.sidecar.ok("fetch", params);
            if let Some(found) = batch["columns"].as_array() {
                columns.clone_from(found);
            }
            rows.extend(batch["rows"].as_array().unwrap().iter().cloned());
            if batch["done"] == true {
                return (columns, rows);
            }
        }
    }

    fn open(&mut self, sources: &[(Value, &str)]) -> Vec<Value> {
        let mut opened = vec![];
        for (at, (session, sql)) in sources.iter().enumerate() {
            let params = json!({ "sessionId": session, "queryId": "look", "sql": sql });
            self.sidecar.ok("query", params);
            let (columns, _) = self.read("look");
            let id = format!("source {at}");
            let params = json!({ "sessionId": session, "queryId": id, "sql": sql });
            self.sidecar.ok("query", params);
            opened.push(json!({ "queryId": id, "name": format!("from {at}"), "columns": columns }));
        }
        opened
    }

    fn combine(&mut self, sources: &[(Value, &str)], how: &Value) -> (Vec<Value>, Vec<Value>) {
        let sources = self.open(sources);
        let params = json!({ "queryId": "all", "sources": sources, "how": how });
        self.sidecar.ok("combine", params);
        self.read("all")
    }
}

fn join(keep: &str, on: &[usize]) -> Value {
    let on: Vec<_> = on
        .iter()
        .map(|n| json!({ "left": n, "right": n }))
        .collect();
    json!({ "type": "join", "keep": keep, "on": on, "columns": [
        { "name": "left", "source": 0, "column": 0 }, { "name": "right", "source": 1, "column": 1 }] })
}

fn stack(distinct: bool, origin: Option<&str>, sources: usize) -> Value {
    let columns = NAMES.iter().enumerate();
    let columns: Vec<_> = columns
        .map(|(at, name)| json!({ "name": name, "from": vec![at; sources] }))
        .collect();
    json!({ "type": "stack", "columns": columns, "distinct": distinct, "origin": origin })
}

/// `typed`: the columns of such a query have types.
fn combines(product: &str, sql: &str, typed: bool) {
    let mut combiner = Combiner::new(product);
    let sources = [(combiner.duckdb.clone(), DUCKDB), (json!("1"), sql)];
    // Every column tells that the rows are the same, but NULL is like nothing.
    let all = [0, 1, 2, 3, 4];
    let (_, rows) = combiner.combine(&sources, &join("matched", &all));
    let same = [json!(["2", "b"]), json!(["1", "é🦀 'q' \\ ;"])];
    assert_eq!(rows, same, "{product}");
    let (_, rows) = combiner.combine(&sources, &join("all", &all));
    let alone = [json!([null, null]), json!([null, "none"])];
    assert_eq!(rows, [&same[..], &alone].concat(), "{product}");

    let (columns, rows) = combiner.combine(&sources, &stack(false, Some("source"), 2));
    println!("{product}: {columns:?} {rows:?}");
    assert_eq!(rows.len(), 6, "{product}");
    assert_eq!(
        (&rows[0][0], &rows[5][0]),
        (&json!("from 0"), &json!("from 1"))
    );
    if typed {
        let (_, rows) = combiner.combine(&sources, &stack(true, None, 2));
        assert_eq!(rows.len(), 3, "{product}: {rows:?}");
        let types: Vec<_> = columns.iter().map(|column| &column["typeName"]).collect();
        let boolean = if types[4] == "BOOLEAN" {
            "BOOLEAN"
        } else {
            "BIGINT"
        };
        // Its dates are moments in UTC, and say so.
        let moment = match product {
            "mongodb" => "TIMESTAMP WITH TIME ZONE",
            _ => "TIMESTAMP",
        };
        let expected = [
            "VARCHAR",
            "BIGINT",
            "VARCHAR",
            "DECIMAL(38,3)",
            boolean,
            moment,
        ];
        assert_eq!(types, expected, "{product}");
    }
}

macro_rules! combines {
    ($($(#[$attribute:meta])* $product:ident: $sql:expr, $typed:expr;)*) => { $(
        #[test]
        $(#[$attribute])*
        fn $product() {
            combines(stringify!($product), $sql, $typed);
        }
    )* };
}

combines! {
    sqlite: SQLITE, false;
    libsql: SQLITE, false;
    duckdb: DUCKDB, true;
    postgres: POSTGRES, true;
    clickhouse: CLICKHOUSE, true;
    mongodb: MONGODB, true;
    mysql: MYSQL, true;
    mariadb: MYSQL, true;
    sqlserver: SQLSERVER, true;
    tidb: MYSQL, true;
    #[ignore = "its server is not started by default"]
    timescaledb: POSTGRES, true;
    #[ignore = "its server is not started by default"]
    cockroachdb: POSTGRES, true;
    #[ignore = "its server is not started by default"]
    yugabytedb: POSTGRES, true;
}

/// The result is a query like any other: it can be written to a file.
#[test]
fn exports_what_was_combined() {
    let mut combiner = Combiner::new("sqlite");
    let sources = [(combiner.duckdb.clone(), DUCKDB), (json!("1"), SQLITE)];
    let sources = combiner.open(&sources);
    let params = json!({ "queryId": "all", "sources": sources, "how": stack(false, None, 2) });
    combiner.sidecar.ok("combine", params);
    let file = combiner._folder.path().join("all.csv");
    let params =
        json!({ "queryId": "all", "file": file, "format": "csv", "path": null, "title": "all" });
    let done = combiner.sidecar.ok("export", params);
    assert_eq!(done["rows"], 6);
    assert_eq!(fs::read_to_string(file).unwrap().lines().count(), 7);
}

#[test]
fn says_what_is_wrong() {
    let mut combiner = Combiner::new("sqlite");
    let duckdb = combiner.duckdb.clone();
    for (sql, expected) in [
        ("SELECT 1 AS id, 2 AS other", "columns changed"),
        ("SELECT 1; SELECT 1", "several results"),
        ("SELECT nothing", "nothing"),
    ] {
        let mut sources = combiner.open(&[(duckdb.clone(), DUCKDB), (duckdb.clone(), DUCKDB)]);
        let params = json!({ "sessionId": duckdb, "queryId": "bad", "sql": sql });
        combiner.sidecar.ok("query", params);
        combiner
            .sidecar
            .ok("cancel", json!({ "queryId": "source 1" }));
        sources[1]["queryId"] = json!("bad");
        if expected == "several results" {
            sources[1]["columns"].as_array_mut().unwrap().truncate(1);
            sources[1]["columns"][0]["name"] = json!("1");
        }
        let mut how = join("all", &[0]);
        how["columns"][1]["column"] = json!(0);
        let params = json!({ "queryId": "all", "sources": sources, "how": how });
        let error = combiner.sidecar.refused("combine", params);
        assert!(error.contains(expected), "{error}");
        // All of it is over.
        for id in ["all", "source 0", "bad"] {
            let done = combiner.sidecar.ok("cancel", json!({ "queryId": id }));
            assert_eq!(done["cancelled"], false, "{id}");
        }
    }
}

/// More rows than fit in memory at once, that no server gives in the same order.
#[test]
fn goes_through_long_tables() {
    let mut combiner = Combiner::new("sqlite");
    let left = "SELECT id, 'some text that takes room ' || id AS name FROM range(200000) t(id)";
    let right =
        "WITH RECURSIVE n(id) AS (SELECT 249999 UNION ALL SELECT id - 1 FROM n WHERE id > 100000)
        SELECT id, 'other ' || id AS name FROM n";
    let sources = [(combiner.duckdb.clone(), left), (json!("1"), right)];
    let (_, rows) = combiner.combine(&sources, &join("matched", &[0]));
    assert_eq!(rows.len(), 100_000);
    assert_eq!(rows[0], json!(["100000", "other 100000"]));
    assert_eq!(rows[99_999], json!(["199999", "other 199999"]));
    let (_, rows) = combiner.combine(&sources, &join("all", &[0]));
    assert_eq!(rows.len(), 250_000);
    let ids = rows
        .iter()
        .map(|row| row[0].as_str().map_or(i64::MAX, |id| id.parse().unwrap()));
    assert!(ids.is_sorted(), "the rows of the left are not in order");
    assert_eq!(rows[0], json!(["0", null]));
    assert_eq!(rows[200_000], json!([null, "other 249999"]));
}
