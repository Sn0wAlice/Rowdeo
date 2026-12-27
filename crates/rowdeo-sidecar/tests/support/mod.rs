//! The real binary, on the servers and files of `testdata`.

use std::{
    fs,
    io::{BufRead, BufReader, Lines, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use serde_json::{Value, json};

type Rows = (Vec<Value>, Vec<Vec<Option<String>>>);

// Each test file uses a part of it.
#[allow(dead_code)]
pub struct Sidecar {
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

#[allow(dead_code)]
impl Sidecar {
    pub fn connect(product: &str) -> Self {
        Self::connect_with(product, config(product))
    }

    pub fn connect_with(product: &str, config: Value) -> Self {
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
        let params = json!({ "product": product, "config": config });
        assert_eq!(sidecar.ok("connect", params)["sessionId"], "1");
        sidecar
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.send(method, params);
        self.receive()
    }

    pub fn send(&mut self, method: &str, params: Value) {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(self.input, "{request}").unwrap();
    }

    pub fn receive(&mut self) -> Value {
        let line = self.output.next().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    pub fn ok(&mut self, method: &str, params: Value) -> Value {
        let mut reply = self.ask(method, params);
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].take()
    }

    pub fn refused(&mut self, method: &str, params: Value) -> String {
        let reply = self.ask(method, params);
        let message = reply["error"]["message"].as_str();
        message
            .unwrap_or_else(|| panic!("{method}: {reply}"))
            .to_owned()
    }

    /// Opens the whole table, as the query `q`.
    pub fn open(&mut self, path: &Value) {
        self.open_of(&json!("1"), path);
    }

    pub fn open_of(&mut self, session: &Value, path: &Value) {
        self.open_as("q", session, path);
    }

    pub fn open_as(&mut self, query: &str, session: &Value, path: &Value) {
        let table = json!({ "path": path, "filter": "", "sort": null, "limit": 0, "offset": 0 });
        let params = json!({ "sessionId": session, "queryId": query, "table": table });
        self.ok("table", params);
    }

    /// Runs a statement to its end.
    pub fn run(&mut self, session: &Value, sql: &str) {
        let params = json!({ "sessionId": session, "queryId": "r", "sql": sql });
        self.ok("query", params);
        while self.ok("fetch", json!({ "queryId": "r", "maxRows": 1000 }))["done"] != true {}
    }

    pub fn rows(&mut self, path: &Value) -> Rows {
        self.rows_of(&json!("1"), path)
    }

    /// Columns, then rows.
    pub fn rows_of(&mut self, session: &Value, path: &Value) -> Rows {
        self.open_of(session, path);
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
pub fn config(product: &str) -> Value {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    for folder in [
        "clickhouse",
        "duckdb",
        "mongodb",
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
