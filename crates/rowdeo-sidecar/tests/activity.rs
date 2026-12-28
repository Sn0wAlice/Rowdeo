//! What the server does now, through the real binary.

mod support;

use serde_json::json;
use support::{Sidecar, config};

/// Only the sidecar knows that the connection is read-only: PostgreSQL ends sessions in a read-only
/// transaction.
#[test]
fn a_read_only_connection_ends_nothing() {
    let mut config = config("postgres");
    config["readOnly"] = json!(false);
    let mut other = Sidecar::connect_with("postgres", config.clone());
    config["readOnly"] = json!(true);
    let mut reader = Sidecar::connect_with("postgres", config);
    let word = format!("activity{}", std::process::id());
    let sql = format!("SELECT pg_sleep(20) AS {word}");
    other.ok(
        "query",
        json!({ "sessionId": "1", "queryId": "q", "sql": sql }),
    );
    // It starts here.
    other.send("fetch", json!({ "queryId": "q", "maxRows": 1 }));
    let id = (0..100).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let activity = reader.ok("activity", json!({ "sessionId": "1" }));
        let sessions = activity["sessions"].as_array().unwrap();
        let ours = sessions.iter().find(|one| {
            one["state"] == "running" && one["statement"].as_str().unwrap().contains(&word)
        });
        ours.map(|one| one["id"].clone())
    });
    let id = id.expect("the statement is not shown");
    // It only reads, whether this server counts or says why it does not.
    let heaviest = reader.ok("heaviest", json!({ "sessionId": "1" }));
    let [statements, notes] = ["statements", "notes"].map(|name| heaviest[name].as_array());
    assert!(!statements.unwrap().is_empty() || !notes.unwrap().is_empty());
    let mut ask = json!({ "sessionId": "1", "id": id, "end": "session" });
    let refused = reader.refused("reviewEnd", ask.clone());
    assert!(refused.contains("read-only"), "{refused}");
    ask["sql"] = json!(format!(
        "SELECT pg_terminate_backend({})",
        id.as_str().unwrap()
    ));
    ask["seen"] = json!({ "began": "", "statement": null, "seconds": null });
    let refused = reader.refused("end", ask);
    assert!(refused.contains("read-only"), "{refused}");
}
