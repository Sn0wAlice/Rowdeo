//! Imports into the servers of testdata/mongodb/compose.yml, by the real binary. Nothing here can
//! drop a collection, so each run makes others in the database `imported`.

mod support;

use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use support::Sidecar;

const FILE: &str = "\
_id,code,price,active,day,at,note
1,007,12.50,true,31/12/2024,2024-12-31 23:59:58,\"\"
2,010,-0.1,false,01/02/2024,2024-02-01 00:00:00,
9007199254740993,120,1000000,true,29/02/2024,2024-02-29 12:34:56,\"é🦀 'q' \"\"d\"\" \\ ;
<b>\"
";

struct Server {
    sidecar: Sidecar,
    folder: tempfile::TempDir,
    run: u128,
}

fn config(port: u16) -> Value {
    let mut config = support::config("mongodb");
    config["port"] = json!(port);
    config
}

impl Server {
    fn new(port: u16) -> Self {
        Self {
            sidecar: Sidecar::connect_with("mongodb", config(port)),
            folder: tempfile::tempdir().unwrap(),
            run: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        }
    }

    /// Of a collection that no other run has.
    fn path(&self, name: &str) -> Value {
        json!(["imported", format!("{name} {}", self.run)])
    }

    fn names(&mut self) -> Vec<String> {
        let params = json!({ "sessionId": "1", "path": ["imported"] });
        let nodes = self.sidecar.ok("introspect", params);
        let nodes = nodes["nodes"].as_array().unwrap().iter();
        nodes
            .map(|node| node["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn has(&mut self, path: &Value) -> bool {
        let names = self.names();
        names.iter().any(|name| path[1] == **name)
    }

    /// A file, as `import` and the others need it.
    fn file(&mut self, text: &str) -> Value {
        let file = self.folder.path().join("rows.csv");
        fs::write(&file, text).unwrap();
        let opened = self.sidecar.ok("openFile", json!({ "file": file }));
        let table = &opened["tables"][0];
        let path = json!([table["name"]]);
        let (_, rows) = self.sidecar.rows_of(&opened["sessionId"], &path);
        json!({
            "product": opened["product"], "columns": table["columns"], "rows": rows,
            "from": [opened["sessionId"], path],
        })
    }

    fn types(&mut self, source: &Value) -> Vec<String> {
        let params = json!({ "sessionId": "1", "source": source });
        let types = self.sidecar.ok("importTypes", params);
        serde_json::from_value(types["types"].clone()).unwrap()
    }

    fn params(source: &Value, path: &Value, create: bool, types: &[&str]) -> Value {
        let columns = source["columns"].as_array().unwrap().iter().zip(types);
        let columns: Vec<_> = columns
            .map(|(column, name)| json!({ "name": column["name"], "typeName": name }))
            .collect();
        json!({
            "sessionId": "1", "queryId": "q", "source": source,
            "destination": {
                "from": (0..columns.len()).collect::<Vec<_>>(),
                "table": { "path": path, "create": create, "columns": columns },
                "emptyIsNull": false,
            },
        })
    }

    fn import(&mut self, source: &Value, path: &Value, create: bool, types: &[&str]) -> Value {
        self.run_import(Self::params(source, path, create, types))
    }

    fn run_import(&mut self, params: Value) -> Value {
        let from = &params["source"]["from"];
        self.sidecar.open_of(&from[0], &from[1]);
        self.sidecar.ok("import", params)
    }

    fn csv(&mut self, text: &str, path: &Value, create: bool, types: &[&str]) -> Value {
        let source = self.file(text);
        self.import(&source, path, create, types)
    }

    /// Each document as the grid shows it, by `_id`.
    fn rows(&mut self, path: &Value) -> Vec<Vec<Option<String>>> {
        let mut rows = self.sidecar.rows(path).1;
        rows.sort();
        rows
    }
}

fn error(result: &Value) -> &str {
    result["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{result}"))
}

fn check(port: u16) {
    let mut server = Server::new(port);
    file(&mut server);
    refusals(&mut server);
    odd_places(&mut server);
    documents(&mut server, port);
    late_types(&mut server);
    cancels(&mut server);
    loses_the_connection(port);
    let left = server.names();
    assert!(
        !left.iter().any(|name| name.starts_with("rowdeo_import_")),
        "{left:?}"
    );
}

fn file(server: &mut Server) {
    let source = server.file(FILE);
    let types = server.types(&source);
    assert_eq!(
        types,
        ["long", "string", "double", "bool", "date", "date", "string"]
    );
    let path = server.path("new");
    let mut types: Vec<_> = types.iter().map(|name| &**name).collect();
    // Digits stay as they are written.
    types[2] = "decimal";
    let params = Server::params(&source, &path, true, &types);
    let review = server.sidecar.ok("reviewImport", params.clone());
    println!("{}", review["sql"].as_str().unwrap());
    assert_eq!(review["allOrNothing"], true);
    let sql = review["sql"].as_str().unwrap();
    for part in [
        "createCollection(\"new ",
        "NumberLong(\"9007199254740993\")",
        "NumberDecimal(\"12.50\")",
        "note: null",
        "ISODate(\"2024-02-29T12:34:56Z\")",
        "is read as UTC",
    ] {
        assert!(sql.contains(part), "{part}");
    }
    assert!(!server.has(&path), "reviewing wrote");
    let imported = server.run_import(params);
    let done = json!({ "rows": 3, "error": null, "cancelled": false, "undone": false });
    assert_eq!(imported, done);
    let some = |text: &str| Some(text.to_owned());
    let rows = server.rows(&path);
    let first = [
        "1",
        "007",
        "12.50",
        "true",
        "2024-12-31 00:00:00+00",
        "2024-12-31 23:59:58+00",
        "",
    ];
    assert_eq!(rows[0], first.map(some));
    assert_eq!(
        (&rows[1][6], &rows[2][0]),
        (&None, &some("9007199254740993"))
    );

    // A name that is taken, whether it is before the import or during it.
    let refused = server.file(FILE);
    let params = Server::params(&refused, &path, true, &types);
    let taken = server.sidecar.refused("reviewImport", params.clone());
    assert!(taken.contains("already exists"), "{taken}");

    // The same documents again: the first one is refused, and none is replaced.
    let changed = FILE.replace(",007,", ",changed,");
    let again = server.csv(&changed, &path, false, &types);
    println!("{again}");
    assert!(error(&again).starts_with("Row 1: E11000"), "{again}");
    assert_eq!(
        (&again["rows"], &again["undone"]),
        (&json!(0), &json!(true))
    );
    assert_eq!(server.rows(&path), rows);
}

/// What stays is counted, in the middle of a command as at its end.
fn refusals(server: &mut Server) {
    let rows = |bad: &str| -> String {
        let good: String = (0..12_345).map(|n| format!("{n},x\n")).collect();
        format!("_id,v\n{good}{bad}\n20000,x\n")
    };
    let there = server.path("there");
    let made = server.csv("_id,v\n-1,x\n", &there, true, &["long", "string"]);
    assert_eq!(made["error"], Value::Null);
    let duplicate = server.csv(&rows("7,x"), &there, false, &["long", "string"]);
    println!("{duplicate}");
    assert!(error(&duplicate).starts_with("Row 12346: E11000"));
    let expected = (&json!(12_345), &json!(false), &json!(true));
    let found = (
        &duplicate["rows"],
        &duplicate["undone"],
        &duplicate["exact"],
    );
    assert_eq!(found, expected);
    assert_eq!(server.rows(&there).len(), 12_346);

    // A new collection leaves nothing, and neither does a value that does not fit.
    for (text, types, expected) in [
        (rows("7,x"), ["long", "string"], "Row 12346: E11000"),
        (rows("20001,"), ["long", "objectId"], "Row 1: Field \"v\""),
        (
            "_id,v\n1,3000000000\n".into(),
            ["long", "int"],
            "Row 1: Field \"v\": this does not fit in an int",
        ),
        (
            "_id,v\n1,2024-02-29 01:02:03.1234\n".into(),
            ["long", "date"],
            "Row 1: Field \"v\": a date stops",
        ),
        ("_id,v\n,1\n".into(), ["long", "int"], "Row 1: _id is NULL"),
    ] {
        let path = server.path("refused");
        let failed = server.csv(&text, &path, true, &types);
        assert!(error(&failed).starts_with(expected), "{failed}");
        assert_eq!(
            (&failed["rows"], &failed["undone"]),
            (&json!(0), &json!(true))
        );
        assert!(!server.has(&path));
    }
    let cut = server.path("cut");
    let text = "_id,v\n1,2024-02-29 01:02:03.1239\n";
    server.csv(text, &cut, true, &["long", "date(ms)"]);
    let date = Some("2024-02-29 01:02:03.123+00".to_owned());
    assert_eq!(server.rows(&cut)[0][1], date);
    for (name, type_name) in [
        ("a.b", "int"),
        ("$a", "int"),
        ("a", "number"),
        ("a", "varchar"),
    ] {
        let source = server.file(&format!("{name}\n1\n"));
        let params = Server::params(&source, &cut, false, &[type_name]);
        let refused = server.sidecar.refused("reviewImport", params);
        println!("{name} {type_name}: {refused}");
    }
}

/// Validators, unique indexes, time series, views and capped collections.
fn odd_places(server: &mut Server) {
    let demo = |name: &str| json!(["demo", name]);
    let run = server.run.to_string();
    server.sidecar.run(&json!("1"), "db.checked.deleteMany({})");
    let text = format!("name,n\nA{run},1\n,2\n");
    let failed = server.csv(&text, &demo("checked"), false, &["string", "int"]);
    println!("{failed}");
    assert!(error(&failed).starts_with("Row 2: Document failed validation"));
    assert_eq!(failed["rows"], 1);
    let text = format!("name,n\nB{run},1\nA{run},2\n");
    let failed = server.csv(&text, &demo("checked"), false, &["string", "int"]);
    assert!(error(&failed).contains("by name"), "{failed}");
    assert_eq!(failed["rows"], 1);

    let text = format!("at,host\n2025-01-01 00:00:00,{run}\n,{run}\n");
    let failed = server.csv(&text, &demo("imports"), false, &["date", "string"]);
    println!("{failed}");
    assert!(error(&failed).starts_with("Row 2:"));
    assert_eq!(failed["rows"], 1);
    let rows = server.rows(&demo("imports"));
    let mine = rows.iter().filter(|row| row.contains(&Some(run.clone())));
    assert_eq!(mine.count(), 1);

    let source = server.file("a\n1\n");
    for name in ["paid", "capped", "nowhere"] {
        let params = Server::params(&source, &demo(name), false, &["int"]);
        let refused = server.sidecar.refused("reviewImport", params);
        println!("{name}: {refused}");
    }
    for name in ["a$b", "system.views", "paid"] {
        let params = Server::params(&source, &demo(name), true, &["int"]);
        server.sidecar.refused("reviewImport", params);
    }
}

/// From a collection to another: every type, and the fields that only some have.
fn documents(server: &mut Server, port: u16) {
    let reading = json!({ "product": "mongodb", "config": config(port) });
    let session = server.sidecar.ok("connect", reading)["sessionId"].clone();
    for name in ["types", "orders", "contract", "varied"] {
        let from = json!(["demo", name]);
        // As the extension does: the columns of the first documents, then all of them.
        let table = json!({ "path": from, "filter": "", "sort": null, "limit": 1000, "offset": 0 });
        let params = json!({ "sessionId": session, "queryId": "s", "table": table });
        server.sidecar.ok("table", params);
        let sample = server
            .sidecar
            .ok("fetch", json!({ "queryId": "s", "maxRows": 1000 }));
        server.sidecar.send("cancel", json!({ "queryId": "s" }));
        server.sidecar.receive();
        let kept = sample["columns"].as_array().unwrap().iter().enumerate();
        let kept: Vec<_> = kept
            // The names that MongoDB cannot find.
            .filter(|(_, column)| {
                let name = column["name"].as_str().unwrap();
                !name.contains('.') && !name.starts_with('$')
            })
            .collect();
        let source = json!({
            "product": "mongodb", "columns": sample["columns"], "rows": sample["rows"],
            "missing": sample["missing"],
        });
        let types = server.types(&source);
        let columns: Vec<_> = kept
            .iter()
            .map(|(at, column)| json!({ "name": column["name"], "typeName": types[*at] }))
            .collect();
        let to = server.path(name);
        let params = json!({
            "sessionId": "1", "queryId": "q", "source": source,
            "destination": {
                "from": kept.iter().map(|(at, _)| at).collect::<Vec<_>>(),
                "table": { "path": to, "create": true, "columns": columns },
                "emptyIsNull": false,
            },
        });
        let review = server.sidecar.ok("reviewImport", params.clone());
        if name == "orders" {
            assert!(review["sql"].as_str().unwrap().contains("is left out"));
        }
        let mut table = table.clone();
        table["limit"] = json!(0);
        let all = json!({
            "sessionId": session, "queryId": "q", "table": table, "columns": sample["columns"],
        });
        server.sidecar.ok("table", all);
        let imported = server.sidecar.ok("import", params);
        assert_eq!(imported["error"], Value::Null, "{name}");
        // The numbers of a column of several types become decimals: only there.
        if name != "varied" {
            let compare = |server: &mut Server, path: &Value| {
                let (database, collection) = (&path[0], &path[1]);
                let text = format!(
                    "db.getSiblingDB({database}).getCollection({collection}).find().sort({{ _id: 1 }})"
                );
                let params = json!({ "sessionId": "1", "queryId": "r", "sql": text });
                server.sidecar.ok("query", params);
                let batch = server
                    .sidecar
                    .ok("fetch", json!({ "queryId": "r", "maxRows": 5000 }));
                server.sidecar.send("cancel", json!({ "queryId": "r" }));
                server.sidecar.receive();
                batch
            };
            let (one, other) = (compare(server, &from), compare(server, &to));
            // Each value with its type, without the fields that were not imported.
            let cells = |batch: &Value| -> Vec<Value> {
                let missing = batch["missing"].as_array().unwrap();
                let missing: HashSet<_> = missing.iter().map(ToString::to_string).collect();
                let columns = batch["columns"].as_array().unwrap();
                let rows = batch["rows"].as_array().unwrap().iter().enumerate();
                let cells = rows.flat_map(|(row, cells)| {
                    let kept = kept.iter().map(|(_, column)| &column["name"]);
                    let kept =
                        kept.filter_map(|name| columns.iter().position(|c| c["name"] == *name));
                    let missing = &missing;
                    kept.map(move |at| {
                        let is_missing = missing.contains(&json!([row, at]).to_string());
                        json!([columns[at], cells[at], is_missing])
                    })
                });
                cells.collect()
            };
            let (one, other) = (cells(&one), cells(&other));
            assert_eq!(one.len(), other.len(), "{name}");
            assert!(!one.is_empty());
            for (one, other) in one.iter().zip(&other) {
                assert_eq!(one, other, "{name}");
            }
        } else {
            // `s` is null in 3 and missing in 5.
            let text = format!(
                "db.getSiblingDB('imported').getCollection({}).find({{ s: {{ $exists: false }} }})",
                to[1]
            );
            let params = json!({ "sessionId": "1", "queryId": "r", "sql": text });
            server.sidecar.ok("query", params);
            let batch = server
                .sidecar
                .ok("fetch", json!({ "queryId": "r", "maxRows": 10 }));
            assert_eq!(batch["rows"].as_array().unwrap().len(), 1);
            assert_eq!(batch["rows"][0][0], "5");
        }
    }
}

/// A document that comes after the first thousand has other types: what the user left out or
/// renamed must not come back through `(other fields)`.
fn late_types(server: &mut Server) {
    let from = server.path("late");
    let rows: String = (0..1200).map(|n| format!("{n},p{n},a{n},n{n}\n")).collect();
    let text = format!("_id,password,age,note\n{rows}");
    let types = ["long", "string", "string", "string"];
    assert_eq!(server.csv(&text, &from, true, &types)["error"], Value::Null);
    let late = format!(
        "db.getSiblingDB({}).getCollection({}).insertOne({{ _id: 5000, password: {{ is: \"S3CRET\" }},
            age: NumberLong(\"9007199254740993\"), note: 7, big: NumberLong(\"9007199254740995\"),
            rate: NumberDecimal(\"0.10\"), at: ISODate(\"2024-02-29T01:02:03.500Z\") }})",
        from[0], from[1]
    );
    server.sidecar.run(&json!("1"), &late);

    let table = json!({ "path": from, "filter": "", "sort": null, "limit": 1000, "offset": 0 });
    let params = json!({ "sessionId": "1", "queryId": "s", "table": table });
    server.sidecar.ok("table", params);
    let sample = json!({ "queryId": "s", "maxRows": 1000 });
    let sample = server.sidecar.ok("fetch", sample);
    server.sidecar.send("cancel", json!({ "queryId": "s" }));
    server.sidecar.receive();
    let columns = &sample["columns"];
    assert_eq!(columns[4]["name"], "(other fields)");
    let source = json!({ "product": "mongodb", "columns": columns, "rows": sample["rows"] });

    let params = json!({ "product": "postgres", "config": support::config("postgres") });
    let postgres = server.sidecar.ok("connect", params)["sessionId"].clone();
    // The servers are tested at the same time.
    let name = format!("from mongodb {}", server.run);
    let table = json!(["rowdeo", "public", name]);
    let drop = format!("DROP TABLE IF EXISTS \"{name}\"");
    let collection = server.path("chosen");
    for (session, path) in [(&json!("1"), &collection), (&postgres, &table)] {
        // `password` is left out, and `age` becomes `years`.
        let mut import = |with_others: bool| {
            let types = json!({ "sessionId": session, "source": source });
            let types = server.sidecar.ok("importTypes", types)["types"].clone();
            let mut chosen = vec![(0, "_id"), (2, "years"), (3, "note")];
            if with_others {
                chosen.push((4, "(other fields)"));
            }
            let into = chosen.iter();
            let into: Vec<_> = into
                .map(|(at, name)| json!({ "name": name, "typeName": types[at] }))
                .collect();
            let params = json!({
                "sessionId": session, "queryId": "q", "source": source,
                "destination": {
                    "from": chosen.iter().map(|(at, _)| at).collect::<Vec<_>>(),
                    "table": { "path": path, "create": true, "columns": into },
                    "emptyIsNull": false,
                },
            });
            let review = server.sidecar.ok("reviewImport", params.clone());
            let says = review["sql"].as_str().unwrap().contains("never showed");
            assert_eq!(says, with_others);
            let table =
                json!({ "path": from, "filter": "", "sort": null, "limit": 0, "offset": 0 });
            let all =
                json!({ "sessionId": "1", "queryId": "q", "table": table, "columns": columns });
            server.sidecar.ok("table", all);
            server.sidecar.ok("import", params)
        };
        let refused = import(false);
        assert!(
            error(&refused).starts_with("Row 1201: Field \"age\""),
            "{refused}"
        );
        assert_eq!(refused["undone"], true);
        assert_eq!(import(true)["error"], Value::Null);
    }

    let (columns, rows) = server.sidecar.rows_of(&postgres, &table);
    server.sidecar.run(&postgres, &drop);
    assert_eq!(rows.len(), 1201);
    let everything = json!([columns, rows]).to_string();
    assert!(!everything.contains("S3CRET") && !everything.contains("password"));
    let late = rows.iter().find(|row| row[0].as_deref() == Some("5000"));
    let late = late.unwrap();
    assert_eq!((&late[1], &late[2]), (&None, &None));
    let others = r#"{"years":{"$numberLong":"9007199254740993"},"note":7,"big":{"$numberLong":"9007199254740995"},"rate":{"$numberDecimal":"0.10"},"at":{"$date":"2024-02-29T01:02:03.500Z"}}"#;
    assert_eq!(late[3].as_deref(), Some(others));

    let mut find = |filter: &str| {
        let text = format!(
            "db.getSiblingDB({}).getCollection({}).find({filter})",
            collection[0], collection[1]
        );
        let params = json!({ "sessionId": "1", "queryId": "r", "sql": text });
        server.sidecar.ok("query", params);
        let batch = json!({ "queryId": "r", "maxRows": 5000 });
        let batch = server.sidecar.ok("fetch", batch);
        server.sidecar.send("cancel", json!({ "queryId": "r" }));
        server.sidecar.receive();
        batch
    };
    let all = find("{}");
    assert_eq!(all["rows"].as_array().unwrap().len(), 1201);
    assert!(!all.to_string().contains("S3CRET") && !all.to_string().contains("password"));
    let left = find("{ $or: [{ password: { $exists: true } }, { age: { $exists: true } }] }");
    assert_eq!(left["rows"], json!([]));
    let late = find("{ _id: 5000 }");
    let names = late["columns"].as_array().unwrap().iter();
    let names: Vec<_> = names
        .map(|c| (c["name"].as_str().unwrap(), c["typeName"].as_str().unwrap()))
        .collect();
    let expected = [
        ("_id", "long"),
        ("years", "long"),
        ("note", "int"),
        ("big", "long"),
        ("rate", "decimal"),
        ("at", "date"),
    ];
    assert_eq!(names, expected);
    let values = json!([
        "5000",
        "9007199254740993",
        "7",
        "9007199254740995",
        "0.10",
        "2024-02-29 01:02:03.500+00"
    ]);
    assert_eq!(late["rows"][0], values);
}

fn cancels(server: &mut Server) {
    let text: String = (0..400_000).map(|n| format!("{n},some text\n")).collect();
    let text = format!("_id,v\n{text}");
    for create in [true, false] {
        let path = server.path(if create { "cancelled" } else { "stopped" });
        if !create {
            server.csv("_id,v\n-1,x\n", &path, true, &["long", "string"]);
        }
        let source = server.file(&text);
        let mut params = Server::params(&source, &path, create, &["long", "string"]);
        params["source"]["rows"] = json!([]);
        let from = &source["from"];
        server.sidecar.open_of(&from[0], &from[1]);
        server.sidecar.send("import", params);
        thread::sleep(Duration::from_millis(700));
        server.sidecar.send("cancel", json!({ "queryId": "q" }));
        let replies = [server.sidecar.receive(), server.sidecar.receive()];
        let result = replies
            .iter()
            .find(|reply| reply["result"]["rows"].is_number());
        let result = &result.unwrap_or_else(|| panic!("{replies:?}"))["result"];
        println!("{result}");
        assert_eq!(
            (&result["cancelled"], &result["exact"]),
            (&json!(true), &json!(true))
        );
        if create {
            assert_eq!(result["undone"], true);
            assert!(!server.has(&path));
        } else {
            let rows = server.rows(&path).len();
            assert_eq!(result["rows"], rows - 1);
        }
    }
}

/// Between Rowdeo and the server: closes everything when it has seen `most` bytes, and lets the
/// next connections go through when `then` says so.
fn relay(port: u16, most: usize) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let own = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let mut is_cut = false;
        for client in listener.incoming() {
            let (mut client, mut server) = (
                client.unwrap(),
                TcpStream::connect(("127.0.0.1", port)).unwrap(),
            );
            let (mut answers, mut back) =
                (server.try_clone().unwrap(), client.try_clone().unwrap());
            thread::spawn(move || {
                std::io::copy(&mut answers, &mut back).ok();
                back.shutdown(Shutdown::Both).ok();
            });
            if is_cut {
                thread::spawn(move || std::io::copy(&mut client, &mut server).ok());
                continue;
            }
            // One connection at a time until the long one is cut: enough for an import.
            let (sent, cut) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let (mut seen, mut buffer) = (0, vec![0; 1 << 16]);
                while let Ok(read @ 1..) = client.read(&mut buffer) {
                    seen += read;
                    if server.write_all(&buffer[..read]).is_err() || seen > most {
                        break;
                    }
                }
                sent.send(seen > most).ok();
                client.shutdown(Shutdown::Both).ok();
                server.shutdown(Shutdown::Both).ok();
            });
            is_cut = cut
                .recv_timeout(Duration::from_millis(400))
                .unwrap_or(false);
        }
    });
    own
}

/// What is known is said, nothing is sent again, and a new collection is removed.
fn loses_the_connection(port: u16) {
    let long: String = (0..60_000)
        .map(|n| format!("{n},{}\n", "x".repeat(200)))
        .collect();
    let text = format!("_id,v\n{long}");
    let types = ["long", "string"];
    let mut watcher = Server::new(port);
    let there = watcher.path("lost");
    watcher.csv("_id,v\n-1,x\n", &there, true, &types);
    for (path, create) in [(there.clone(), false), (watcher.path("lost and new"), true)] {
        let mut config = config(port);
        config["port"] = json!(relay(port, 5 << 20));
        let mut server = Server {
            sidecar: Sidecar::connect_with("mongodb", config),
            folder: tempfile::tempdir().unwrap(),
            run: 0,
        };
        let lost = server.csv(&text, &path, create, &types);
        println!("{lost}");
        assert_eq!(lost["undone"], create);
        assert_eq!(lost["exact"], create);
        if create {
            assert!(!watcher.has(&path));
            continue;
        }
        assert!(error(&lost).contains("Nothing was sent again"));
        thread::sleep(Duration::from_millis(500));
        let rows = watcher.rows(&path).len() - 1;
        let known = usize::try_from(lost["rows"].as_u64().unwrap()).unwrap();
        assert!((known..=known + 1000).contains(&rows), "{known} {rows}");
    }
}

#[test]
fn mongodb_9() {
    check(56700);
}

#[test]
fn mongodb_8() {
    check(56701);
}

#[test]
fn mongodb_7() {
    check(56702);
}

#[test]
fn percona_9() {
    check(56703);
}

/// Bytes and times are written in another way there, and must mean the same.
#[test]
fn takes_the_types_of_postgresql() {
    let mut server = Server::new(56700);
    let params = json!({ "product": "postgres", "config": support::config("postgres") });
    let session = server.sidecar.ok("connect", params)["sessionId"].clone();
    server
        .sidecar
        .run(&session, "DROP TABLE IF EXISTS \"to mongodb\"");
    server.sidecar.run(
        &session,
        "CREATE TABLE \"to mongodb\" AS SELECT 1::int8 AS _id, true AS yes, 1.50::numeric AS n,
            '\\x00ff'::bytea AS b, '2024-02-29 01:02:03.5+05:30'::timestamptz AS at,
            '2024-02-29'::date AS day, 12345678901234567890123456789012345678::numeric(38) AS big",
    );
    let from = json!(["rowdeo", "public", "to mongodb"]);
    let (columns, rows) = server.sidecar.rows_of(&session, &from);
    let source = json!({
        "product": "postgres", "columns": columns, "rows": rows, "from": [session, from],
    });
    let types = server.types(&source);
    assert_eq!(
        types,
        [
            "long", "bool", "decimal", "binData", "date", "date", "decimal"
        ]
    );
    let path = server.path("postgres");
    let mut types: Vec<_> = types.iter().map(|name| &**name).collect();
    // PostgreSQL does not say how wide a column is: the value is refused, and never rounded.
    let refused = server.import(&source, &path, true, &types);
    assert!(
        error(&refused).starts_with("Row 1: Field \"big\""),
        "{refused}"
    );
    types[6] = "string";
    let imported = server.import(&source, &path, true, &types);
    server.sidecar.run(&session, "DROP TABLE \"to mongodb\"");
    assert_eq!(imported["error"], Value::Null);
    let expected = [
        "1",
        "true",
        "1.50",
        r#"{"$binary":{"base64":"AP8=","subType":"00"}}"#,
        "2024-02-28 19:32:03.500+00",
        "2024-02-29 00:00:00+00",
        "12345678901234567890123456789012345678",
    ];
    assert_eq!(
        server.rows(&path)[0],
        expected.map(|text| Some(text.to_owned()))
    );
}
