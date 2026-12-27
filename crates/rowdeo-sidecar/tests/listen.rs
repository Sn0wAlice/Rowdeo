//! `listen` by the real binary, on the server of testdata/postgres/compose.yml.

mod support;

use serde_json::json;
use support::Sidecar;

#[test]
fn messages_come_until_the_listening_is_cancelled() {
    let mut sidecar = Sidecar::connect("postgres");
    let listen = json!({
        "sessionId": "1", "queryId": "live", "path": ["rowdeo"], "channels": ["Rowdeo sidecar"],
    });
    let fetch = json!({ "queryId": "live", "maxRows": 10 });
    sidecar.ok("listen", listen.clone());
    let notify = "SELECT pg_notify('Rowdeo sidecar', 'é')";
    sidecar.run(&json!("1"), notify);
    let batch = sidecar.ok("fetch", fetch.clone());
    assert_eq!(batch["columns"][0]["name"], "number");
    assert_eq!(
        batch["rows"][0].as_array().unwrap()[..3],
        ["1", "Rowdeo sidecar", "é"]
    );
    assert_eq!(batch["done"], false);
    // Nothing is waiting: only the cancellation answers.
    sidecar.send("fetch", fetch);
    sidecar.send("cancel", json!({ "queryId": "live" }));
    let replies = [sidecar.receive(), sidecar.receive()];
    let kinds = replies.map(|reply| reply["error"]["data"]["kind"].clone());
    assert!(kinds.contains(&json!("cancelled")), "{kinds:?}");
    // The id is free again.
    sidecar.ok("listen", listen);
}
