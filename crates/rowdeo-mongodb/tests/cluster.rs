//! Against a replica set of three members with TLS: `testdata/mongodb/linux.sh` starts it and runs
//! these tests next to it, one at a time.

use std::{process::Command, sync::Arc, time::Duration};

use rowdeo_core::{
    Applied, Cell, Change, Column, ConnectConfig, Error, Execution, Result, Secret, Session, Tls,
    Values, cluster::Records,
};
use rowdeo_mongodb::MongoDriver;
use rowdeo_testkit::{connect, run};
use tokio::time::{Instant, sleep};

const COUNT: &str = "db.items.countDocuments({})";

fn config(host: &str, read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: host.into(),
        port: 27017,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some("demo".into()),
        tls: Tls::Verify,
        read_only,
        cluster: Default::default(),
    }
}

/// Any member, with the name of the set.
fn set(host: &str, read_only: bool) -> ConnectConfig {
    let mut config = config(host, read_only);
    config.cluster.replica_set = "rs".into();
    config
}

async fn open(config: ConnectConfig) -> Result<Arc<dyn Session>> {
    connect(&MongoDriver, "mongodb", config).await
}

async fn refused(config: ConnectConfig) -> String {
    let error = open(config).await.err().expect("a refusal");
    let error = format!("{error}\n{error:?}");
    assert!(
        !error.contains("rowdeo_dev") && !error.contains("hunter2"),
        "{error}"
    );
    error
}

async fn ask(session: &Arc<dyn Session>, text: &str) -> Result<Vec<Vec<Cell>>> {
    let mut execution = session.open().await?;
    Ok(run(&mut execution, text).await?.1)
}

/// The server, not Rowdeo, says no.
async fn cannot_write(session: &Arc<dyn Session>) {
    for text in [
        "db.items.insertOne({ sneaked: 1 })",
        "db.items.aggregate([{ $out: 'sneaked' }])",
    ] {
        let error = ask(session, text).await.unwrap_err();
        assert!(matches!(error, Error::Server { .. }), "{error:?}");
    }
}

/// Runs in the shell of MongoDB, on one member.
fn shell(address: &str, script: &str) -> String {
    let output = Command::new("mongosh")
        .args(["--quiet", "-u", "rowdeo", "-p", "rowdeo_dev"])
        .args([
            &format!("mongodb://{address}/admin?directConnection=true"),
            "--eval",
            script,
        ])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn signal(name: &str, signal: &str) {
    let pid = std::fs::read_to_string(format!("/set/{name}/mongod.lock")).unwrap();
    let done = Command::new("kill").args([signal, pid.trim()]).status();
    assert!(done.unwrap().success());
}

/// Members that say nothing, until the end of the test.
struct Frozen(&'static [&'static str]);

impl Frozen {
    fn new(names: &'static [&'static str]) -> Self {
        names.iter().for_each(|name| signal(name, "-STOP"));
        Self(names)
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        self.0.iter().for_each(|name| signal(name, "-CONT"));
    }
}

/// `a` has the highest priority: it is the primary again once all is well.
async fn settled() {
    let end = Instant::now() + Duration::from_secs(60);
    while shell("127.0.0.1", "db.hello().isWritablePrimary") != "true" {
        assert!(Instant::now() < end, "a is not the primary again");
        sleep(Duration::from_millis(500)).await;
    }
}

/// The next commands of this name fail on `a`.
fn fail(commands: &str, how: &str) {
    let script = format!(
        "db.adminCommand({{ configureFailPoint: 'failCommand', mode: {{ times: 1 }}, data: {{ failCommands: ['{commands}'], {how} }} }}).ok"
    );
    assert_eq!(shell("127.0.0.1", &script), "1");
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn finds_the_primary() {
    settled().await;
    // From a secondary, from the wrong end of a list, and past a host that does not exist.
    for host in [
        "b.cluster.test",
        "b.cluster.test,a.cluster.test",
        "nowhere.test,b.cluster.test:27017",
    ] {
        let session = open(set(host, false)).await.unwrap();
        ask(&session, "db.found.insertOne({})").await.unwrap();
    }
    let unnamed = open(config("b.cluster.test,a.cluster.test", false))
        .await
        .unwrap();
    ask(&unnamed, "db.found.insertOne({})").await.unwrap();
    let guarded = open(set("b.cluster.test", true)).await.unwrap();
    assert_eq!(
        ask(&guarded, COUNT).await.unwrap()[0][0].as_deref(),
        Some("5000")
    );
    cannot_write(&guarded).await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn talks_to_one_member_when_asked() {
    settled().await;
    let error = refused(config("b.cluster.test", false)).await;
    assert!(error.contains("secondary of the replica set rs"), "{error}");
    assert!(error.contains("primary is a.cluster.test:27017"), "{error}");
    let secondary = open(config("b.cluster.test", true)).await.unwrap();
    assert_eq!(
        ask(&secondary, COUNT).await.unwrap()[0][0].as_deref(),
        Some("5000")
    );
    // The tree too.
    assert!(
        !secondary
            .introspect(&["demo".into()])
            .await
            .unwrap()
            .is_empty()
    );
    cannot_write(&secondary).await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn checks_every_server() {
    settled().await;
    // The certificate of `c` is for another name, whoever told of it.
    let start = Instant::now();
    for config in [config("c.cluster.test", true), set("c.cluster.test", true)] {
        let error = refused(config).await;
        assert!(error.contains("certificate"), "{error}");
    }
    // Reached by an address that is not in its certificate.
    assert!(
        refused(config("127.0.0.1", true))
            .await
            .contains("certificate")
    );
    let mut other = set("a.cluster.test,b.cluster.test", false);
    other.cluster.replica_set = "other".into();
    let error = refused(other).await;
    assert!(
        error.contains("it is in the replica set rs, not other"),
        "{error}"
    );
    // Nothing there will change by waiting.
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn follows_the_dns_only_in_its_domain() {
    settled().await;
    let records = |hosts: &[&str], texts: &[&str]| {
        let mut config = config("db.cluster.test", false);
        config.port = 0;
        config.cluster.records = Some(Records {
            servers: hosts.iter().map(|host| ((*host).into(), 27017)).collect(),
            texts: texts.iter().map(|text| (*text).into()).collect(),
        });
        config
    };
    let good = records(
        &["b.cluster.test", "c.cluster.test"],
        &["replicaSet=rs&authSource=admin"],
    );
    let session = open(good.clone()).await.unwrap();
    ask(&session, "db.found.insertOne({})").await.unwrap();
    // One server only: the others are still looked for.
    open(records(&["b.cluster.test"], &[])).await.unwrap();
    // This name leads to `a`, which must never hear of it.
    let evil = refused(records(&["a.cluster.test", "sub.evil.test"], &[])).await;
    assert!(evil.contains("not in the domain cluster.test"), "{evil}");
    let weak = refused(records(&["a.cluster.test"], &["tlsInsecure=true"])).await;
    assert!(weak.contains("DNS answer refused"), "{weak}");
    let plain = ConnectConfig {
        tls: Tls::Disable,
        ..good
    };
    assert!(refused(plain).await.contains("only reached with TLS"));
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn signs_in_with_a_certificate() {
    settled().await;
    let with = |file: &str, passphrase: &str| {
        let mut config = set("b.cluster.test", false);
        config.user = String::new();
        config.password = Secret::new(passphrase);
        config.cluster.certificate = format!("/set/{file}.pem");
        config
    };
    for (file, passphrase) in [("person", ""), ("sealed", "open-hunter2")] {
        let session = open(with(file, passphrase)).await.unwrap();
        ask(&session, "db.found.insertOne({})").await.unwrap();
        // The rights are those of this account.
        assert!(
            ask(&session, "db.getSiblingDB('other').x.insertOne({})")
                .await
                .is_err()
        );
    }
    for (file, passphrase, why) in [
        ("sealed", "", "needs a passphrase"),
        ("sealed", "wrong-hunter2", "does not open its key"),
        ("mixed", "", "does not go with it"),
        ("missing", "", "cannot be read"),
        ("ca", "", "cannot be read"),
    ] {
        let error = refused(with(file, passphrase)).await;
        assert!(error.contains(why), "{file}: {error}");
    }
    // Known to the authority but not to the server, then to neither.
    let unknown = open(with("nobody", "")).await.err().unwrap();
    assert!(matches!(unknown, Error::Server { .. }), "{unknown:?}");
    refused(with("stranger", "")).await;
    let plain = ConnectConfig {
        tls: Tls::Disable,
        ..with("person", "")
    };
    assert!(refused(plain).await.contains("only works with TLS"));
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn signs_in_old_accounts() {
    settled().await;
    let old = |host: &str, tls: Tls| {
        let mut config = set(host, false);
        (config.user, config.tls) = ("old".into(), tls);
        config
    };
    let session = open(old("a.cluster.test", Tls::Verify)).await.unwrap();
    ask(&session, "db.found.insertOne({})").await.unwrap();
    let mut wrong = old("a.cluster.test", Tls::Verify);
    wrong.password = Secret::new("wrong-hunter2");
    refused(wrong).await;
    // Without encryption, who is in the middle could ask for it.
    let error = refused(old("a.cluster.test", Tls::Disable)).await;
    assert!(error.contains("SCRAM-SHA-1"), "{error}");
    let mut near = old("127.0.0.1", Tls::Disable);
    near.cluster.replica_set.clear();
    open(near).await.unwrap();
    // The account of a database, found and then named.
    for database in ["", "demo"] {
        let mut config = set("a.cluster.test", false);
        config.user = "local".into();
        config.cluster.auth_database = database.into();
        open(config).await.unwrap();
    }
    let mut elsewhere = set("a.cluster.test", false);
    elsewhere.user = "local".into();
    elsewhere.cluster.auth_database = "admin".into();
    refused(elsewhere).await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn survives_an_election() {
    settled().await;
    let hosts = "a.cluster.test,b.cluster.test";
    let session = open(set(hosts, false)).await.unwrap();
    let guarded = open(set(hosts, true)).await.unwrap();
    session.introspect(&[]).await.unwrap();

    // A statement that writes when the primary dies.
    let mut execution: Box<dyn Execution> = session.open().await.unwrap();
    let slow = "db.items.updateMany({ $where: 'sleep(5); return true' }, { $inc: { n: 1 } })";
    let (written, ()) = tokio::join!(run(&mut execution, slow), async {
        sleep(Duration::from_secs(2)).await;
        signal("a", "-KILL");
    });
    let error = written.unwrap_err().to_string();
    assert!(
        error.contains("may be written: look before you run it again"),
        "{error}"
    );
    // Rowdeo waits for the new primary, and never sent the statement again.
    ask(&session, "db.found.insertOne({})").await.unwrap();
    assert_eq!(shell("127.0.0.2", "db.hello().isWritablePrimary"), "true");
    let twice = ask(&session, "db.items.countDocuments({ n: { $gt: 1 } })")
        .await
        .unwrap();
    assert_eq!(twice[0][0].as_deref(), Some("0"));
    // The other member, checked again.
    assert_eq!(
        ask(&guarded, COUNT).await.unwrap()[0][0].as_deref(),
        Some("5000")
    );
    cannot_write(&guarded).await;

    let started = Command::new("bash")
        .args(["/set/start", "a", "127.0.0.1"])
        .output();
    assert!(started.unwrap().status.success());
    settled().await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn says_when_the_primary_steps_down() {
    settled().await;
    let session = open(set("b.cluster.test", false)).await.unwrap();
    let mut reading = session.open().await.unwrap();
    reading.start("db.items.find()").await.unwrap();
    reading.next_batch(10).await.unwrap();
    shell(
        "127.0.0.1",
        "db.adminCommand({ replSetStepDown: 20, force: true })",
    );
    // Whatever becomes of the rows, the next run finds the new primary.
    let mut left = Ok(());
    while let Ok(batch) = reading
        .next_batch(1000)
        .await
        .map_err(|error| left = Err(error))
    {
        if batch.done {
            break;
        }
    }
    assert!(
        matches!(left, Ok(()) | Err(Error::Connection(_))),
        "{left:?}"
    );
    ask(&session, "db.found.insertOne({})").await.unwrap();
    settled().await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn says_when_there_is_no_primary() {
    settled().await;
    let frozen = Frozen::new(&["b", "c"]);
    // `a` gives up by itself, since it sees no majority.
    let end = Instant::now() + Duration::from_secs(30);
    while shell("127.0.0.1", "db.hello().isWritablePrimary") == "true" && Instant::now() < end {
        sleep(Duration::from_millis(500)).await;
    }
    let error = refused(set("a.cluster.test,b.cluster.test", false)).await;
    let guarded = open(set("a.cluster.test,b.cluster.test", true))
        .await
        .unwrap();
    assert_eq!(
        ask(&guarded, COUNT).await.unwrap()[0][0].as_deref(),
        Some("5000")
    );
    assert!(
        !guarded
            .introspect(&["demo".into()])
            .await
            .unwrap()
            .is_empty()
    );
    cannot_write(&guarded).await;
    drop(frozen);
    assert!(
        error.contains("has no primary that Rowdeo can reach"),
        "{error}"
    );
    assert!(error.contains("a.cluster.test:27017: secondary"), "{error}");
    assert!(
        error.contains("b.cluster.test:27017: no answer in time"),
        "{error}"
    );
    settled().await;
}

#[tokio::test]
#[ignore = "needs testdata/mongodb/linux.sh"]
async fn never_saves_an_edit_twice() {
    settled().await;
    let session = open(set("a.cluster.test", false)).await.unwrap();
    let path = ["demo".to_owned(), "edited".to_owned()];
    ask(&session, "db.edited.insertOne({ _id: 'kept', n: 'x' })")
        .await
        .unwrap();
    let columns = ["_id", "n"].map(|name| Column {
        name: name.into(),
        type_name: "string".into(),
    });
    let insert = |id: &str| Change::Insert {
        values: Values::from_iter([
            ("_id".into(), Some(id.into())),
            ("n".into(), Some("y".into())),
        ]),
    };
    let count = || async {
        let rows = ask(&session, "db.edited.countDocuments({})").await.unwrap();
        rows[0][0].clone().unwrap()
    };
    let lost = "refresh to see what was written";
    let apply = |changes: Vec<Change>| {
        let (session, path, columns) = (session.clone(), path.clone(), columns.clone());
        async move { session.apply_shown(&path, &columns, &changes).await }
    };
    // All or nothing: the election comes before the end, then during it.
    fail("insert", "errorCode: 10107, closeConnection: false");
    let error = apply(vec![insert("1"), insert("2")]).await.unwrap_err();
    assert!(
        error.to_string().contains("no longer the primary"),
        "{error}"
    );
    assert_eq!(count().await, "1");
    for how in [
        "closeConnection: true",
        "errorCode: 11602, closeConnection: false",
    ] {
        fail("commitTransaction", how);
        // Others each time: the server forgets a failed transaction, but not at once.
        let error = apply(vec![insert(how), insert(&how[1..])])
            .await
            .unwrap_err();
        assert!(error.to_string().contains(lost), "{error}");
        assert_eq!(count().await, "1");
    }
    // Alone, it needs no transaction.
    fail("insert", "closeConnection: true");
    let error = apply(vec![insert("alone")]).await.unwrap_err();
    assert!(error.to_string().contains(lost), "{error}");
    assert_eq!(count().await, "1");
    let Applied {
        count: saved,
        error,
    } = apply(vec![insert("3"), insert("4")]).await.unwrap();
    assert!(saved == 2 && error.is_none());
    assert_eq!(count().await, "3");
}
