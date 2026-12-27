//! Transactions that outlive a run, by the real binary on the servers of `testdata`.

mod support;

use std::{thread::sleep, time::Duration};

use serde_json::{Value, json};
use support::{Sidecar, config};

fn query(id: &str, sql: &str) -> Value {
    json!({ "sessionId": "1", "queryId": id, "sql": sql, "manualCommit": true })
}

/// Runs a script with auto-commit off. Its last rows, or the error.
fn run(sidecar: &mut Sidecar, sql: &str) -> Result<Value, String> {
    sidecar.ok("query", query("m", sql));
    loop {
        sidecar.send("fetch", json!({ "queryId": "m", "maxRows": 100 }));
        let mut reply = sidecar.receive();
        if let Some(message) = reply["error"]["message"].as_str() {
            return Err(message.to_owned());
        }
        if reply["result"]["done"] == true {
            return Ok(reply["result"]["rows"].take());
        }
    }
}

fn state(sidecar: &mut Sidecar) -> Value {
    sidecar.ok("transaction", json!({ "sessionId": "1" }))["state"].take()
}

fn end(commit: bool) -> Value {
    json!({ "sessionId": "1", "commit": commit })
}

fn table(sidecar: &mut Sidecar, name: &str) {
    let session = json!("1");
    sidecar.run(&session, &format!("DROP TABLE IF EXISTS {name}"));
    sidecar.run(&session, &format!("CREATE TABLE {name} (id int)"));
}

fn keeps_or_undoes(product: &str, slow: &str) {
    let mut sidecar = Sidecar::connect(product);
    table(&mut sidecar, "kept_by_sidecar");
    let count = "SELECT count(*) FROM kept_by_sidecar";
    let insert = "INSERT INTO kept_by_sidecar VALUES (1)";
    // Each in a run of its own.
    run(&mut sidecar, insert).unwrap();
    assert_eq!(run(&mut sidecar, count).unwrap(), json!([["1"]]));
    assert_eq!(state(&mut sidecar), "open");
    sidecar.ok("endTransaction", end(false));
    assert_eq!(run(&mut sidecar, count).unwrap(), json!([["0"]]));
    run(&mut sidecar, insert).unwrap();
    sidecar.ok("endTransaction", end(true));
    assert_eq!(run(&mut sidecar, count).unwrap(), json!([["1"]]));

    // Cancelling undoes all of it, and says so by its state.
    run(&mut sidecar, insert).unwrap();
    sidecar.ok("query", query("slow", slow));
    sidecar.send("fetch", json!({ "queryId": "slow", "maxRows": 1 }));
    sleep(Duration::from_millis(300));
    sidecar.send("cancel", json!({ "queryId": "slow" }));
    let replies = [sidecar.receive(), sidecar.receive()];
    assert!(replies.iter().any(|r| r["result"]["cancelled"] == true));
    assert_eq!(state(&mut sidecar), "none");
    assert_eq!(run(&mut sidecar, count).unwrap(), json!([["1"]]));

    // So does the end of the session, though a connection was waiting.
    run(&mut sidecar, insert).unwrap();
    sidecar.ok("disconnect", json!({ "sessionId": "1" }));
    drop(sidecar);
    let mut sidecar = Sidecar::connect(product);
    assert_eq!(run(&mut sidecar, count).unwrap(), json!([["1"]]));
    sidecar.ok("endTransaction", end(false));
    sidecar.run(&json!("1"), "DROP TABLE kept_by_sidecar");
}

#[test]
fn postgres_keeps_or_undoes() {
    keeps_or_undoes("postgres", "SELECT pg_sleep(20)");
}

#[test]
fn mysql_keeps_or_undoes() {
    keeps_or_undoes("mysql", "SELECT SLEEP(20)");
}

#[test]
fn sqlserver_keeps_or_undoes() {
    keeps_or_undoes("sqlserver", "WAITFOR DELAY '00:00:20'");
}

#[test]
fn says_what_became_of_a_lost_connection_and_of_a_refused_commit() {
    let mut sidecar = Sidecar::connect("postgres");
    table(&mut sidecar, "lost_by_sidecar");
    let insert = "INSERT INTO lost_by_sidecar VALUES (1)";
    let ends = "SELECT pg_terminate_backend(pg_backend_pid())";
    run(&mut sidecar, insert).unwrap();
    let lost = run(&mut sidecar, ends).unwrap_err();
    assert!(lost.contains("nothing of it was saved"), "{lost}");
    assert_eq!(state(&mut sidecar), "none");

    // While nothing was running: the next action says it, and does not start again on its own.
    run(&mut sidecar, insert).unwrap();
    let pid = run(&mut sidecar, "SELECT pg_backend_pid()").unwrap();
    let kill = format!(
        "SELECT pg_terminate_backend({})",
        pid[0][0].as_str().unwrap()
    );
    sidecar.run(&json!("1"), &kill);
    let lost = run(&mut sidecar, insert).unwrap_err();
    assert!(lost.contains("nothing of it was saved"), "{lost}");
    assert_eq!(state(&mut sidecar), "none");

    let session = json!("1");
    sidecar.run(
        &session,
        "ALTER TABLE lost_by_sidecar ADD CONSTRAINT one UNIQUE (id) DEFERRABLE INITIALLY DEFERRED",
    );
    run(&mut sidecar, insert).unwrap();
    run(&mut sidecar, insert).unwrap();
    let refused = sidecar.refused("endTransaction", end(true));
    assert!(refused.contains("rolled back"), "{refused}");
    assert_eq!(state(&mut sidecar), "none");
    let count = run(&mut sidecar, "SELECT count(*) FROM lost_by_sidecar");
    assert_eq!(count.unwrap(), json!([["0"]]));
    sidecar.ok("endTransaction", end(false));
    sidecar.run(&session, "DROP TABLE lost_by_sidecar");
}

#[test]
fn a_read_only_connection_never_leaves_its_guard() {
    let mut read_only = config("postgres");
    read_only["readOnly"] = json!(true);
    let mut sidecar = Sidecar::connect_with("postgres", read_only);
    let refused = sidecar.refused("query", query("q", "SELECT 1"));
    assert!(refused.contains("auto-commit"), "{refused}");
    let mut sidecar = Sidecar::connect("clickhouse");
    let refused = sidecar.refused("query", query("q", "SELECT 1"));
    assert!(refused.contains("auto-commit"), "{refused}");
}
