//! Exports from every database, by the real binary. A Parquet file is read again, and must hold
//! what the grid shows. The servers and files are those of `testdata`.

use std::{
    fs,
    io::{BufRead, BufReader, Lines, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use chrono::{DateTime, NaiveDate, TimeDelta};
use parquet::{
    file::reader::{FileReader, SerializedFileReader},
    record::Field,
};
use serde_json::{Value, json};

struct Sidecar {
    process: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

impl Sidecar {
    fn connect(product: &str) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_rowdeo-sidecar"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap()).lines();
        let mut sidecar = Self {
            process,
            input,
            output,
        };
        sidecar.ok("initialize", json!({ "protocolVersion": 2 }));
        let params = json!({ "product": product, "config": config(product) });
        assert_eq!(sidecar.ok("connect", params)["sessionId"], "1");
        sidecar
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(self.input, "{request}").unwrap();
        let line = self.output.next().unwrap().unwrap();
        let mut reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].take()
    }

    /// Opens the whole table, as the query `q`.
    fn open(&mut self, path: &Value) {
        let table = json!({ "path": path, "filter": "", "sort": null, "limit": 0, "offset": 0 });
        let params = json!({ "sessionId": "1", "queryId": "q", "table": table });
        self.ok("table", params);
    }

    fn export(&mut self, path: &Value, format: &str, file: &Path) -> Value {
        self.open(path);
        let params = json!({
            "queryId": "q", "file": file, "format": format, "title": "Rows", "path": path,
        });
        self.ok("export", params)
    }

    fn rows(&mut self, path: &Value) -> (Vec<Value>, Vec<Vec<Option<String>>>) {
        self.open(path);
        let (mut columns, mut rows) = (vec![], vec![]);
        loop {
            let mut batch = self.ok("fetch", json!({ "queryId": "q", "maxRows": 10_000 }));
            if let Some(found) = batch["columns"].as_array() {
                columns = found.clone();
            }
            let part: Vec<_> = serde_json::from_value(batch["rows"].take()).unwrap();
            rows.extend(part);
            if batch["done"] == true {
                return (columns, rows);
            }
        }
    }
}

/// The test servers, as the debug extension connects to them.
fn config(product: &str) -> Value {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    for folder in [
        "clickhouse",
        "duckdb",
        "mysql",
        "postgres",
        "sqlite",
        "sqlserver",
    ] {
        let folder = testdata.join(folder);
        let text = fs::read_to_string(folder.join("connections.json")).unwrap();
        let connections: Vec<Value> = serde_json::from_str(&text).unwrap();
        for connection in connections {
            if connection["driver"] != product {
                continue;
            }
            if let Some(file) = connection["file"].as_str() {
                let read_only = !matches!(product, "csv" | "parquet");
                return json!({ "file": folder.join(file), "readOnly": read_only });
            }
            let user = connection["user"].as_str().unwrap_or("rowdeo");
            return json!({
                "host": "127.0.0.1", "port": connection["port"], "user": user,
                "password": "rowdeo_dev", "database": connection["database"],
                "tls": "disable", "readOnly": false,
            });
        }
    }
    panic!("{product} is not in testdata");
}

/// What the grid shows, for a value read from the file.
fn text(field: &Field) -> Option<String> {
    Some(match field {
        Field::Null => return None,
        Field::Date(days) => (NaiveDate::default() + TimeDelta::days(i64::from(*days))).to_string(),
        Field::TimestampMicros(micros) => {
            let at = DateTime::from_timestamp_micros(*micros).unwrap();
            at.naive_utc().to_string()
        }
        Field::Str(text) => text.clone(),
        Field::Bool(value) => value.to_string(),
        Field::Long(value) => value.to_string(),
        Field::Double(value) => value.to_string(),
        Field::Decimal(_) => field.to_string(),
        other => panic!("unexpected {other:?}"),
    })
}

fn is_same(field: &Field, cell: &Option<String>) -> bool {
    let (Some(found), Some(cell)) = (text(field), cell) else {
        return matches!(field, Field::Null) && cell.is_none();
    };
    let shortest = |text: &str| match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text.to_owned(),
    };
    match field {
        Field::Bool(_) => found.starts_with(cell.as_str()),
        Field::Double(value) => cell
            .parse()
            .is_ok_and(|cell: f64| cell == *value || cell.is_nan() && value.is_nan()),
        Field::Decimal(_) => shortest(&found) == shortest(cell),
        // The servers answer in UTC.
        Field::TimestampMicros(_) => {
            let cell = cell.strip_suffix("+00").unwrap_or(cell);
            shortest(&found) == shortest(cell)
        }
        _ => found == *cell,
    }
}

fn exports(product: &str, tables: &[&[&str]]) {
    let mut sidecar = Sidecar::connect(product);
    let folder = tempfile::tempdir().unwrap();
    // To look at them with other programs.
    let kept = std::env::var("ROWDEO_KEEP_EXPORTS").ok();
    let folder = kept.as_deref().map_or(folder.path(), Path::new);
    for path in tables {
        let path = json!(path);
        let (columns, rows) = sidecar.rows(&path);
        let name = path.as_array().unwrap().last().unwrap().as_str().unwrap();
        for (format, extension) in [
            ("csv", "csv"),
            ("json", "json"),
            ("markdown", "md"),
            ("page", "html"),
            ("excel", "xlsx"),
            ("parquet", "parquet"),
        ] {
            let file = folder.join(format!("{product} {name}.{extension}"));
            let reply = sidecar.export(&path, format, &file);
            assert_eq!(reply["rows"], rows.len(), "{product} {name} {format}");
        }

        let file = |extension| folder.join(format!("{product} {name}.{extension}"));
        let json: Vec<Value> =
            serde_json::from_reader(BufReader::new(fs::File::open(file("json")).unwrap())).unwrap();
        assert_eq!(json.len(), rows.len());

        let reader = SerializedFileReader::new(fs::File::open(file("parquet")).unwrap()).unwrap();
        let types = reader.metadata().file_metadata().schema_descr();
        for (column, stored) in columns.iter().zip(types.columns()) {
            let (physical, logical) = (stored.physical_type(), stored.logical_type_ref());
            println!("{product} {name} {column}: {physical} {logical:?}");
        }
        let mut wanted: Vec<_> = rows.iter().collect();
        let mut found: Vec<_> = reader
            .get_row_iter(None)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(found.len(), wanted.len());
        // Without an order, a server may give the rows in another one each time.
        let first = |cell: &Option<String>| cell.clone().unwrap_or_default();
        wanted.sort_by_key(|row| first(&row[0]));
        found.sort_by_key(|row| first(&text(row.get_column_iter().next().unwrap().1)));
        for (found, wanted) in found.iter().zip(wanted) {
            for ((name, field), cell) in found.get_column_iter().zip(wanted) {
                assert!(is_same(field, cell), "{product} {name}: {field:?} {cell:?}");
            }
        }
    }
}

macro_rules! exports {
    ($($(#[$attribute:meta])* $product:ident: $paths:expr;)*) => { $(
        #[test]
        $(#[$attribute])*
        fn $product() {
            exports(stringify!($product), $paths);
        }
    )* };
}

exports! {
    sqlite: &[&["types"], &["orders"], &["customers"]];
    pocketbase: &[&["_collections"]];
    libsql: &[&["types"]];
    duckdb: &[&["main", "types"], &["main", "no_key"], &["main", "orders"], &["sales", "regions"]];
    csv: &[&["customers"]];
    parquet: &[&["orders"]];
    excel: &[&["customers"]];
    avro: &[&["orders"]];
    arrow: &[&["orders"]];
    postgres: &[&["rowdeo", "public", "types"], &["rowdeo", "public", "contract"], &["rowdeo", "shop", "orders"]];
    clickhouse: &[&["demo", "types"], &["demo", "contract"], &["demo", "events"]];
    mysql: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    mariadb: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    tidb: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    sqlserver: &[&["demo", "dbo", "types"], &["demo", "dbo", "contract"], &["demo", "shop", "orders"]];
    #[ignore = "its server is not started by default"]
    timescaledb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    cockroachdb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    yugabytedb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    greenplum: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    risingwave: &[&["dev", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    questdb: &[&["qdb", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    h2: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    singlestore: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    #[ignore = "its server is not started by default"]
    doris: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    #[ignore = "its server is not started by default"]
    starrocks: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
}
