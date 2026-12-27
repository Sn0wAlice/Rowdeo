//! The real binary, over real pipes.

mod support;

use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

use serde_json::json;

fn run(input: &str, close_stdin: bool) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rowdeo-sidecar"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    // Closed now, or kept open: the process must then exit by itself.
    let stdin = (!close_stdin).then_some(stdin);
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let code = child.wait().unwrap().code();
    drop(stdin);
    (code, output)
}

#[test]
fn exits_on_shutdown() {
    let shutdown = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"shutdown\"}\n";
    let (code, output) = run(shutdown, false);
    assert_eq!(code, Some(0));
    assert_eq!(output, "{\"id\":1,\"jsonrpc\":\"2.0\",\"result\":null}\n");
}

#[test]
fn exits_when_stdin_closes() {
    assert_eq!(run("", true), (Some(0), String::new()));
}

#[test]
fn a_read_only_connection_refuses_to_change_a_table() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.db");
    // An empty file is an empty database.
    std::fs::write(&file, "").unwrap();
    let config = |read_only: bool| json!({ "file": file, "readOnly": read_only });
    let mut sidecar = support::Sidecar::connect_with("sqlite", config(false));
    sidecar.run(&json!("1"), "CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let connect = json!({ "product": "sqlite", "config": config(true) });
    assert_eq!(sidecar.ok("connect", connect)["sessionId"], "2");

    let what = |session: &str| json!({ "sessionId": session, "path": ["t"], "kind": "table", "action": { "type": "drop" } });
    let review = sidecar.ok("reviewAction", what("1"));
    let act = |session: &str| {
        let mut params = what(session);
        params["sql"] = review["sql"].clone();
        params["state"] = review["state"].clone();
        params
    };
    let refused = sidecar.refused("reviewAction", what("2"));
    assert!(refused.contains("read-only"), "{refused}");
    let refused = sidecar.refused("act", act("2"));
    assert!(refused.contains("read-only"), "{refused}");
    // It is still there, and a script needs no right to write.
    let scripts = json!({ "sessionId": "2", "path": ["t"], "kind": "table" });
    let scripts = sidecar.ok("scripts", scripts);
    assert_eq!(scripts["scripts"][0]["name"], "CREATE");
    sidecar.ok("act", act("1"));
    let gone = sidecar.refused("act", act("1"));
    assert!(gone.contains("not there any more"), "{gone}");
}

#[test]
fn a_table_changes_as_it_was_reviewed_or_not_at_all() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.db");
    std::fs::write(&file, "").unwrap();
    let config = |read_only: bool| json!({ "file": file, "readOnly": read_only });
    let mut sidecar = support::Sidecar::connect_with("sqlite", config(false));
    sidecar.run(
        &json!("1"),
        "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT)",
    );
    let connect = json!({ "product": "sqlite", "config": config(true) });
    assert_eq!(sidecar.ok("connect", connect)["sessionId"], "2");

    let design = sidecar.ok("design", json!({ "sessionId": "1", "path": ["t"] }));
    let mut draft = json!({ "columns": design["columns"], "parts": design["parts"] });
    for list in ["columns", "parts"] {
        for (was, item) in draft[list].as_array_mut().unwrap().iter_mut().enumerate() {
            item["was"] = json!(was);
        }
    }
    draft["columns"][1]["name"] = json!("b");
    let order = |session: &str| json!({ "sessionId": session, "path": ["t"], "create": false, "draft": draft, "state": design["state"] });
    let refused = sidecar.refused("reviewDesign", order("2"));
    assert!(refused.contains("read-only"), "{refused}");
    let review = sidecar.ok("reviewDesign", order("1"));
    assert_eq!(
        review["statements"].as_array().unwrap().len(),
        1,
        "{review}"
    );

    let run = |session: &str, statements: &serde_json::Value| {
        let mut params = order(session);
        params["statements"] = statements.clone();
        params
    };
    let refused = sidecar.refused("reshape", run("2", &review["statements"]));
    assert!(refused.contains("read-only"), "{refused}");
    // Anything else than what was reviewed.
    sidecar.refused("reshape", run("1", &json!(["DROP TABLE t"])));
    let done = sidecar.ok("reshape", run("1", &review["statements"]));
    assert_eq!(done, json!({ "applied": 1, "error": null, "lost": false }));
    // The table is not the one that was read any more.
    sidecar.refused("reshape", run("1", &review["statements"]));
    let now = sidecar.ok("design", json!({ "sessionId": "1", "path": ["t"] }));
    assert_eq!(now["columns"][1]["name"], "b");
}
