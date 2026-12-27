//! Imports into every database, by the real binary: a file makes a table, the table gives back
//! what the file held, and a bad row leaves nothing behind.

mod support;

use std::{fs, path::Path};

use serde_json::{Value, json};
use support::Sidecar;

/// `code` keeps its zeros, `day` has the day first, and `note` has an empty text and a NULL.
const FILE: &str = "\
id,code,price,active,day,at,note
1,007,12.50,true,31/12/2024,2024-12-31 23:59:58,\"\"
2,010,-0.1,false,01/02/2024,2024-02-01 00:00:00,
9007199254740993,120,1000000,true,29/02/2024,2024-02-29 12:34:56,\"é🦀 'q' \"\"d\"\" \\ ` ;--
<b>\"
";

const NAME: &str = "rowdeo import `\"é";

struct Importer {
    sidecar: Sidecar,
    config: Value,
    folder: tempfile::TempDir,
    /// Where new tables go.
    parent: Vec<String>,
}

impl Importer {
    fn new(product: &str, parent: &[&str]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        // Files are made for the test: those of `testdata` stay as they are.
        let mut config = support::config(product);
        if product == "sqlite" || product == "duckdb" {
            let file = folder.path().join("test");
            match product {
                "sqlite" => fs::write(&file, "").unwrap(),
                _ => drop(fs::copy(config["file"].as_str().unwrap(), &file).unwrap()),
            }
            config = json!({ "file": file, "readOnly": false });
        }
        let sidecar = Sidecar::connect_with(product, config.clone());
        let parent = parent.iter().map(|name| name.to_string()).collect();
        Self {
            sidecar,
            config,
            folder,
            parent,
        }
    }

    fn path(&self, name: &str) -> Vec<String> {
        [&self.parent[..], &[name.to_owned()]].concat()
    }

    fn file(&self, name: &str, text: &str) -> String {
        let file = self.folder.path().join(name);
        fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_owned()
    }

    fn open(&mut self, file: &str) -> Value {
        self.sidecar.ok("openFile", json!({ "file": file }))
    }

    fn run(&mut self, sql: &str) {
        let params = json!({ "sessionId": "1", "queryId": "r", "sql": sql });
        self.sidecar.ok("query", params);
        loop {
            let batch = json!({ "queryId": "r", "maxRows": 1000 });
            if self.sidecar.ok("fetch", batch)["done"] == true {
                return;
            }
        }
    }

    /// The names of the tables that are there.
    fn tables(&mut self) -> Vec<String> {
        let params = json!({ "sessionId": "1", "path": self.parent });
        let nodes = self.sidecar.ok("introspect", params);
        let nodes = nodes["nodes"].as_array().unwrap().iter();
        nodes
            .map(|node| node["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The first table of an open file, as what `import` and the others take.
    fn source(&mut self, opened: &Value) -> Value {
        let table = &opened["tables"][0];
        let (_, rows) = self
            .sidecar
            .rows_of(&opened["sessionId"], &json!([table["name"]]));
        json!({ "product": opened["product"], "columns": table["columns"], "rows": rows })
    }

    /// A new table with every column of the source.
    fn destination(&mut self, source: &Value, path: &[String]) -> Value {
        let params = json!({ "sessionId": "1", "source": source });
        let types = self.sidecar.ok("importTypes", params);
        let columns = source["columns"].as_array().unwrap().iter();
        let columns: Vec<_> = columns
            .zip(types["types"].as_array().unwrap())
            .map(|(column, name)| json!({ "name": column["name"], "typeName": name }))
            .collect();
        json!({
            "from": (0..columns.len()).collect::<Vec<_>>(),
            "table": { "path": path, "create": true, "columns": columns },
            "emptyIsNull": false,
        })
    }

    /// Everything in a table of another server.
    fn pass(
        &mut self,
        product: &str,
        config: Value,
        from: &Value,
        to: &[String],
        create: bool,
    ) -> Value {
        let params = json!({ "product": product, "config": config });
        let session = self.sidecar.ok("connect", params)["sessionId"].clone();
        let (columns, rows) = self.sidecar.rows_of(&session, from);
        let source = json!({ "product": product, "columns": columns, "rows": rows });
        let mut destination = self.destination(&source, to);
        if !create {
            destination["table"]["create"] = json!(false);
            let (columns, _) = self.sidecar.rows(&json!(to));
            destination["table"]["columns"] = json!(columns);
        }
        let opened = json!({ "sessionId": session, "tables": [{ "name": from }] });
        self.import(&opened, &source, &destination)
    }

    fn import(&mut self, opened: &Value, source: &Value, destination: &Value) -> Value {
        let name = &opened["tables"][0]["name"];
        let path = if name.is_array() {
            name.clone()
        } else {
            json!([name])
        };
        self.sidecar.open_of(&opened["sessionId"], &path);
        let source = json!({ "product": source["product"], "columns": source["columns"] });
        let params = json!({
            "sessionId": "1", "queryId": "q", "source": source, "destination": destination,
        });
        self.sidecar.ok("import", params)
    }
}

/// The same value, however the database shows it.
fn is_same(column: usize, cell: &Option<String>, expected: &str) -> bool {
    let cell = cell.as_deref().unwrap_or("NULL");
    match column {
        2 => cell.parse::<f64>().unwrap() == expected.parse::<f64>().unwrap(),
        3 => matches!(
            (cell, expected),
            ("t" | "true" | "1", "true") | ("f" | "false" | "0", "false")
        ),
        // Decimals of the seconds.
        5 => {
            cell.starts_with(expected) && cell[expected.len()..].trim_matches(['.', '0']).is_empty()
        }
        _ => cell == expected,
    }
}

fn imports(product: &str, parent: &[&str], drop: impl Fn(&[String]) -> String) {
    // SingleStore takes no other names.
    let name = if product == "singlestore" {
        "rowdeo import"
    } else {
        NAME
    };
    let mut importer = Importer::new(product, parent);
    let path = importer.path(name);
    let file = importer.file("rows.csv", FILE);
    if importer.tables().contains(&name.to_owned()) {
        // Left by a run that was stopped.
        importer.run(&drop(&path));
    }

    let opened = importer.open(&file);
    assert_eq!(opened["header"], true);
    let source = importer.source(&opened);
    let mut destination = importer.destination(&source, &path);
    if product == "sqlite" || product == "libsql" {
        // A text can go in any other column.
        let strict = "INTEGER CHECK (typeof(id) = 'integer')";
        destination["table"]["columns"][0]["typeName"] = json!(strict);
    }
    let review = importer.sidecar.ok(
        "reviewImport",
        json!({ "sessionId": "1", "source": source, "destination": destination }),
    );
    println!("{product}: {}", review["sql"].as_str().unwrap());
    assert_eq!(review["allOrNothing"], true);
    assert!(
        !importer.tables().contains(&name.to_owned()),
        "reviewing wrote"
    );

    // A new table, then more rows in it.
    let imported = importer.import(&opened, &source, &destination);
    assert_eq!(
        imported,
        json!({ "rows": 3, "error": null, "cancelled": false, "undone": false })
    );
    let mut again = destination.clone();
    again["table"]["create"] = json!(false);
    let (columns, _) = importer.sidecar.rows(&json!(path));
    again["table"]["columns"] = json!(columns);
    let review = importer.sidecar.ok(
        "reviewImport",
        json!({ "sessionId": "1", "source": source, "destination": again }),
    );
    let all_or_nothing = review["allOrNothing"] == true;
    assert_eq!(all_or_nothing, product != "clickhouse");
    assert_eq!(
        importer.import(&opened, &source, &again)["error"],
        Value::Null
    );
    let (_, mut rows) = importer.sidecar.rows(&json!(path));
    rows.sort();
    let note = "é🦀 'q' \"d\" \\ ` ;--\n<b>";
    let expected = [
        [
            "1",
            "007",
            "12.5",
            "true",
            "2024-12-31",
            "2024-12-31 23:59:58",
            "",
        ],
        [
            "2",
            "010",
            "-0.1",
            "false",
            "2024-02-01",
            "2024-02-01 00:00:00",
            "NULL",
        ],
        [
            "9007199254740993",
            "120",
            "1e6",
            "true",
            "2024-02-29",
            "2024-02-29 12:34:56",
            note,
        ],
    ];
    assert_eq!(rows.len(), 6);
    for (row, expected) in rows.iter().zip(expected.iter().flat_map(|row| [row, row])) {
        for (column, (cell, expected)) in row.iter().zip(expected).enumerate() {
            assert!(
                is_same(column, cell, expected),
                "{product}: {cell:?}, not {expected}"
            );
        }
    }

    // The last row does not fit: none stays, not even those of the batches before.
    let bad: String = (0..12_000)
        .map(|n| format!("{n},1,1,true,31/12/2024,2024-12-31 23:59:58,x\n"))
        .collect();
    let header = FILE.lines().next().unwrap();
    let bad = importer.file(
        "bad.csv",
        &format!("{header}\n{bad}x,1,1,true,31/12/2024,2024-12-31 23:59:58,x\n"),
    );
    let bad = importer.open(&bad);
    let mut bad_source = source.clone();
    bad_source["columns"] = bad["tables"][0]["columns"].clone();
    let failed = importer.import(&bad, &bad_source, &again);
    println!("{product}: {}", failed["error"]);
    assert!(failed["error"].as_str().unwrap().starts_with("Row"));
    let kept = if all_or_nothing { 0 } else { 10_000 };
    assert_eq!(failed["rows"], kept);
    assert_eq!(failed["undone"], all_or_nothing);
    assert_eq!(importer.sidecar.rows(&json!(path)).1.len(), 6 + kept);

    // Neither does a new table.
    importer.run(&drop(&path));
    let failed = importer.import(&bad, &bad_source, &destination);
    assert_eq!(failed["rows"], 0);
    assert!(failed["error"].is_string());
    assert!(
        !importer.tables().contains(&name.to_owned()),
        "a table was left"
    );
}

fn quoted(path: &[String], quote: char, escape: &str) -> String {
    let escaped = |name: &String| name.replace(quote, escape);
    let names: Vec<_> = path
        .iter()
        .map(|name| format!("{quote}{}{quote}", escaped(name)))
        .collect();
    names.join(".")
}

macro_rules! imports {
    ($($(#[$attribute:meta])* $product:ident: $parent:expr, $drop:expr;)*) => { $(
        #[test]
        $(#[$attribute])*
        fn $product() {
            imports(stringify!($product), $parent, $drop);
        }
    )* };
}

fn standard(path: &[String]) -> String {
    format!("DROP TABLE {}", quoted(path, '"', "\"\""))
}

fn postgres_table(path: &[String]) -> String {
    standard(&path[1..])
}

fn mysql_table(path: &[String]) -> String {
    format!("DROP TABLE {}", quoted(path, '`', "``"))
}

fn clickhouse_table(path: &[String]) -> String {
    format!("DROP TABLE {}", quoted(path, '`', "\\`"))
}

imports! {
    sqlite: &[], standard;
    libsql: &[], standard;
    duckdb: &["main"], standard;
    postgres: &["rowdeo", "public"], postgres_table;
    clickhouse: &["default"], clickhouse_table;
    mysql: &["scratch"], mysql_table;
    mariadb: &["scratch"], mysql_table;
    tidb: &["scratch"], mysql_table;
    #[ignore = "its server is not started by default"]
    timescaledb: &["rowdeo", "public"], postgres_table;
    #[ignore = "its server is not started by default"]
    cockroachdb: &["rowdeo", "public"], postgres_table;
    #[ignore = "its server is not started by default"]
    yugabytedb: &["rowdeo", "public"], postgres_table;
    #[ignore = "its server is not started by default"]
    greenplum: &["rowdeo", "public"], postgres_table;
    #[ignore = "its server is not started by default"]
    singlestore: &["scratch"], mysql_table;
}

/// From PostgreSQL to another database and back: booleans, bytes and times are written differently
/// there, and must come back as they were.
#[test]
#[ignore = "needs every server that is started by default"]
fn comes_back_the_same() {
    type Drop = fn(&[String]) -> String;
    let through: [(&str, &[&str], Drop); 5] = [
        ("mysql", &["scratch"], mysql_table),
        ("mariadb", &["scratch"], mysql_table),
        ("clickhouse", &["default"], clickhouse_table),
        ("sqlite", &[], standard),
        ("duckdb", &["main"], standard),
    ];
    for (product, parent, drop) in through {
        let mut home = Importer::new("postgres", &["rowdeo", "public"]);
        let mut away = Importer::new(product, parent);
        let name = format!("rowdeo through {product}");
        let (path, away_path) = (home.path(&name), away.path(&name));
        home.run(&format!("DROP TABLE IF EXISTS \"{name}\""));
        home.run(&format!(
            r#"CREATE TABLE "{name}" (id int8, yes bool, n numeric, day date, at timestamp,
                instant timestamptz, note text)"#
        ));
        home.run(&format!(
            r#"INSERT INTO "{name}" VALUES
                (1, true, 1.50, '2024-02-29', '2024-02-29 01:02:03.5', '2024-02-29 01:02:03.123456+05:30', ''),
                (2, false, -123456789012.25, '1999-12-31', '1999-12-31 23:59:59', '2024-07-01 00:00:00-08', ' é
\'),
                (3, NULL, NULL, NULL, NULL, NULL, NULL)"#
        ));
        if away.tables().contains(&name) {
            away.run(&drop(&away_path));
        }
        let (columns, rows) = home.sidecar.rows(&json!(path));
        let there = away.pass(
            "postgres",
            support::config("postgres"),
            &json!(path),
            &away_path,
            true,
        );
        assert_eq!(there["error"], Value::Null, "{product}");
        let back = home.pass(
            product,
            away.config.clone(),
            &json!(away_path),
            &path,
            false,
        );
        println!("{product}: {there} {back}");
        let (_, mut stored) = home.sidecar.rows(&json!(path));
        away.run(&drop(&away_path));
        home.run(&format!("DROP TABLE \"{name}\""));
        assert_eq!(back["error"], Value::Null, "{product}");
        stored.sort();
        assert_eq!(stored.len(), 2 * rows.len());
        for (index, row) in stored.iter().enumerate() {
            for ((column, value), expected) in columns.iter().zip(row).zip(&rows[index / 2]) {
                let number = |cell: &Option<String>| {
                    cell.as_ref()
                        .map(|text| text.trim_end_matches('0').to_owned())
                };
                let same = match column["name"] == "n" {
                    true => number(value) == number(expected),
                    false => value == expected,
                };
                assert!(
                    same,
                    "{product}, {}: {value:?}, not {expected:?}",
                    column["name"]
                );
            }
        }
    }
}

/// The widest types of one database, in a new table of another: every row, or a refusal that says
/// why and leaves nothing. MySQL has dates that no other knows, SQLite no integer of 128 bits.
#[test]
#[ignore = "needs every server that is started by default"]
fn takes_the_types_of_every_database() {
    type Drop = fn(&[String]) -> String;
    let sources: [(&str, &[&str]); 5] = [
        ("postgres", &["rowdeo", "public", "types"]),
        ("mysql", &["demo", "types"]),
        ("clickhouse", &["demo", "types"]),
        ("sqlite", &["types"]),
        ("duckdb", &["main", "types"]),
    ];
    let targets: [(&str, &[&str], Drop); 5] = [
        ("postgres", &["rowdeo", "public"], postgres_table),
        ("mysql", &["scratch"], mysql_table),
        ("clickhouse", &["default"], clickhouse_table),
        ("sqlite", &[], standard),
        ("duckdb", &["main"], standard),
    ];
    for (target, parent, drop) in targets {
        let mut importer = Importer::new(target, parent);
        for (product, from) in sources {
            let name = format!("rowdeo types {product}");
            let path = importer.path(&name);
            if importer.tables().contains(&name) {
                importer.run(&drop(&path));
            }
            let config = support::config(product);
            let imported = importer.pass(product, config, &json!(from), &path, true);
            println!("{product} to {target}: {imported}");
            match imported["error"].as_str() {
                Some(error) => {
                    assert!(!error.is_empty() && imported["rows"] == 0);
                    assert!(!importer.tables().contains(&name), "{product} to {target}");
                }
                None => {
                    let (_, stored) = importer.sidecar.rows(&json!(path));
                    assert_eq!(imported["rows"], stored.len(), "{product} to {target}");
                    assert!(!stored.is_empty());
                    importer.run(&drop(&path));
                }
            }
        }
    }
}

/// Read and written at once, the same file must not lock itself out.
#[test]
fn copies_a_long_table_next_to_itself_or_nothing() {
    for (product, parent) in [("sqlite", &[][..]), ("duckdb", &["main"])] {
        let mut importer = Importer::new(product, parent);
        importer.run(
            "CREATE TABLE long AS WITH RECURSIVE n(id) AS
                (SELECT 1 UNION ALL SELECT id + 1 FROM n WHERE id < 300000)
            SELECT id, 'some text that fills the pages of the file ' || id AS label FROM n",
        );
        let (from, to) = (importer.path("long"), importer.path("copy"));
        let columns = json!([
            { "name": "id", "typeName": "INTEGER" }, { "name": "label", "typeName": "VARCHAR" },
        ]);
        let params = json!({
            "sessionId": "1", "queryId": "q",
            "source": { "product": product, "columns": columns },
            "destination": {
                "from": [0, 1], "emptyIsNull": false,
                "table": { "path": to, "create": true, "columns": columns },
            },
        });

        importer.sidecar.open(&json!(from));
        importer.sidecar.send("import", params.clone());
        // Once some rows are written.
        std::thread::sleep(std::time::Duration::from_millis(300));
        importer.sidecar.send("cancel", json!({ "queryId": "q" }));
        let replies = [importer.sidecar.receive(), importer.sidecar.receive()];
        let cancelled = replies
            .iter()
            .find(|reply| reply["result"]["rows"].is_number());
        assert_eq!(
            cancelled.unwrap()["result"]["cancelled"],
            true,
            "{replies:?}"
        );
        assert_eq!(cancelled.unwrap()["result"]["rows"], 0);
        assert!(!importer.tables().contains(&"copy".to_owned()));

        importer.sidecar.open(&json!(from));
        let imported = importer.sidecar.ok("import", params);
        assert_eq!(
            imported,
            json!({ "rows": 300_000, "error": null, "cancelled": false, "undone": false }),
            "{product}"
        );
    }
}

#[test]
fn reads_the_files_of_every_format() {
    let mut importer = Importer::new("sqlite", &[]);
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/duckdb");
    for name in ["csv", "parquet", "excel", "avro", "arrow"] {
        let config = support::config(name);
        let file = config["file"].as_str().unwrap();
        assert!(Path::new(file).starts_with(&folder));
        let opened = importer.open(file);
        assert_eq!(opened["product"], name);
        let source = importer.source(&opened);
        let path = importer.path(name);
        let destination = importer.destination(&source, &path);
        let imported = importer.import(&opened, &source, &destination);
        assert_eq!(imported["error"], Value::Null, "{name}");
        assert_eq!(
            imported["rows"],
            source["rows"].as_array().unwrap().len(),
            "{name}"
        );
    }
}

#[test]
fn refuses_broken_files() {
    let mut importer = Importer::new("sqlite", &[]);
    for (name, text) in [
        ("a.parquet", "PAR1 not really"),
        ("a.xlsx", "PK\u{3}\u{4} not really"),
        ("a.avro", "Obj\u{1}"),
        ("a.arrow", "ARROW1"),
        ("a.exe", "MZ"),
    ] {
        let file = importer.file(name, text);
        let error = importer
            .sidecar
            .refused("openFile", json!({ "file": file }));
        println!("{name}: {error}");
        assert!(!error.is_empty());
    }
    // Still there after all that.
    assert!(importer.tables().is_empty());
}
