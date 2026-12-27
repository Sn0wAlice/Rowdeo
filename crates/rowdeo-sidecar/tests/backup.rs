//! Backups of files, made here: no server is needed.

mod support;

use std::{fs, path::Path};

use serde_json::{Value, json};
use support::Sidecar;

fn files(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn part(sidecar: &mut Sidecar) -> Value {
    let reply = sidecar.receive();
    reply.get("error").unwrap_or(&reply["result"]).clone()
}

#[test]
fn backs_up_then_stops_cleanly() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("big.db");
    // An empty file is an empty database.
    fs::write(&file, "").unwrap();
    let config = json!({ "file": file, "readOnly": false });
    let mut sidecar = Sidecar::connect_with("sqlite", config);
    let session = json!("1");
    sidecar.run(&session, "CREATE TABLE big (b)");
    let rows = "WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 100)
        INSERT INTO big SELECT randomblob(2000000) FROM s";
    sidecar.run(&session, rows);

    let contents = sidecar.ok("contents", json!({ "sessionId": session }));
    assert_eq!(contents["holds"], json!(["1 table, with its rows"]));
    let to = |name: &str| folder.path().join(name);
    let backup = |name: &str| json!({ "queryId": name, "sessionId": session, "file": to(name) });
    let copied = sidecar.ok("backup", backup("copy.db"));
    assert_eq!(copied["damage"], Value::Null);
    let refused = sidecar.refused("backup", backup("copy.db"));
    assert!(refused.contains("never writes over"), "{refused}");

    // Cancelled: once both have answered, nothing is left of it.
    sidecar.send("backup", backup("stopped.db"));
    sidecar.send("cancel", json!({ "queryId": "stopped.db" }));
    let replies = [part(&mut sidecar), part(&mut sidecar)];
    assert!(
        replies.contains(&json!({ "cancelled": true })),
        "{replies:?}"
    );
    let cancelled = |reply: &Value| reply["data"]["kind"] == "cancelled";
    assert!(replies.iter().any(cancelled), "{replies:?}");
    assert_eq!(files(folder.path()), ["big.db", "copy.db"]);

    // VS Code closes.
    sidecar.send("backup", backup("closed.db"));
    sidecar.send("shutdown", Value::Null);
    while sidecar.receive()["result"] != Value::Null {}
    assert_eq!(files(folder.path()), ["big.db", "copy.db"]);
}
