//! The dashboard of a collection, on the real servers of testdata/mongodb/compose.yml.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    ConnectConfig, Exploration, ExploreQuery, Secret, Session, Tls, explore::Measure,
    explore::Scope,
};
use rowdeo_mongodb::MongoDriver;
use rowdeo_testkit::{Parts, check_filters, connect, part, read_exploration, run};
use tokio::time::{sleep, timeout};

const REPLICA_SET: u16 = 56700;

async fn session(port: u16, user: &str, read_only: bool) -> Arc<dyn Session> {
    let config = ConnectConfig {
        host: "127.0.0.1".into(),
        port,
        user: user.into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some("demo".into()),
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    };
    let session = connect(&MongoDriver, "mongodb", config).await;
    session.expect("the databases of testdata/mongodb/compose.yml must be running")
}

fn query(collection: &str, filter: &str) -> ExploreQuery {
    ExploreQuery {
        path: ["demo", collection].map(Into::into).into(),
        filter: filter.into(),
        whole: false,
    }
}

async fn explore(session: &Arc<dyn Session>, query: &ExploreQuery) -> (Exploration, Vec<Parts>) {
    read_exploration(&**session, query).await.unwrap()
}

/// `value count`, or what of them is there.
fn all(parts: &Parts, name: &str) -> Vec<String> {
    let parts = part(parts, name).into_iter().map(|part| {
        let some = [&part[0], &part[2]].into_iter().flatten().cloned();
        some.collect::<Vec<_>>().join(" ")
    });
    parts.collect()
}

fn of<'a>(found: &'a (Exploration, Vec<Parts>), name: &str) -> (&'a str, Measure, &'a Parts) {
    let at = found.0.columns.iter().position(|one| one.name == name);
    let at = at.unwrap_or_else(|| panic!("no {name} in {:?}", found.0.columns));
    let column = &found.0.columns[at];
    (&column.type_name, column.measure, &found.1[at])
}

async fn check(port: u16) {
    let session = session(port, "reader", true).await;
    vary(&session).await;
    orders(&session).await;
    bound(&session).await;

    // As they are made: a time series has no index on `_id`, and a view is another one read again.
    for (name, rows) in [("metrics", "2"), ("paid", "1250")] {
        let found = explore(&session, &query(name, "")).await;
        assert_eq!(found.0.scope, Scope::Whole);
        assert_eq!(all(&found.1[0], "rows"), [rows], "{name}");
        for parts in &found.1 {
            check_filters(&*session, &query(name, "").path, parts).await;
        }
    }
    for (name, columns) in [("empty", 0), ("types", 27)] {
        let found = explore(&session, &query(name, "")).await;
        assert_eq!(found.0.columns.len(), columns, "{name}");
        for (column, parts) in found.0.columns.iter().zip(&found.1) {
            assert_eq!(all(parts, "rows"), ["1"], "{column:?}");
            if column.name != "smallest" {
                check_filters(&*session, &query(name, "").path, parts).await;
            }
        }
    }
    // The 200 fields that both documents have, then what the first one has more.
    let wide = explore(&session, &query("wide", "")).await;
    assert_eq!(wide.0.columns.len(), 201);
    let (type_name, measure, others) = of(&wide, "(other fields)");
    assert_eq!((type_name, measure), ("object", Measure::Other));
    assert_eq!(all(others, "type"), ["missing 1", "object 1"]);
    for refused in ["{ a: ", "{ $nope: 1 }", "{}, {}"] {
        let refused = session.explore(&query("orders", refused)).await;
        assert!(refused.is_err());
    }
}

/// Missing, null and empty are three things, and so are the types of a field.
async fn vary(session: &Arc<dyn Session>) {
    let found = explore(session, &query("varied", "")).await;
    let names: Vec<_> = found.0.columns.iter().map(|one| &*one.name).collect();
    assert_eq!(names[..2], ["_id", "s"]);
    assert_eq!((names.len(), found.0.total), (9, Some(5)));

    let (type_name, measure, s) = of(&found, "s");
    assert_eq!((type_name, measure), ("string", Measure::Value));
    assert_eq!(all(s, "type"), ["string 3", "missing 1", "null 1"]);
    assert_eq!(
        (all(s, "filled"), all(s, "empty")),
        (vec!["3".into()], vec!["1".into()])
    );
    assert_eq!(
        (all(s, "value"), all(s, "distinct")),
        (vec!["a 2".into(), " 1".into()], vec!["2".into()])
    );

    // 1 and 1.0 are one value, of two types.
    let (type_name, measure, n) = of(&found, "n");
    assert_eq!((type_name, measure), ("number", Measure::Number));
    assert_eq!(all(n, "type"), ["double 2", "decimal 1", "int 1", "long 1"]);
    assert_eq!(all(n, "distinct"), ["4"]);
    // The one that comes first gives its type.
    assert!(["1 2", "1.0 2"].contains(&&*all(n, "value")[0]));
    assert_eq!(
        (all(n, "min"), all(n, "max")),
        (vec!["-7.0".into()], vec!["40.5".into()])
    );
    assert_eq!(all(n, "mean")[0].parse(), Ok(7.7));

    // NaN is a value, and no bar holds it.
    let w = of(&found, "w").2;
    assert_eq!(all(w, "max")[0].parse(), Ok(1.0));
    assert_eq!(all(w, "distinct"), ["5"]);
    let count = |parts: &Parts| -> i64 {
        let bins = part(parts, "bin").into_iter();
        bins.map(|bin| bin[2].as_ref().unwrap().parse::<i64>().unwrap())
            .sum()
    };
    assert_eq!((count(w), count(n)), (4, 5));

    let (type_name, measure, d) = of(&found, "d");
    assert_eq!((type_name, measure, count(d)), ("date", Measure::Time, 3));
    assert_eq!(
        part(d, "bin")[0][0].as_deref(),
        Some("2024-01-01 00:00:00+00")
    );

    let (type_name, measure, l) = of(&found, "l");
    assert_eq!((type_name, measure), ("mixed", Measure::Other));
    assert_eq!(
        all(l, "type"),
        ["array 2", "null 1", "object 1", "string 1"]
    );
    assert_eq!(
        (all(l, "empty"), all(l, "distinct")),
        (vec!["3".into()], vec![])
    );
    let (type_name, measure, m) = of(&found, "m");
    assert_eq!((type_name, measure), ("mixed", Measure::Value));
    assert_eq!(all(m, "value"), ["1 1", "\"1\" 1", "true 1"]);

    // They are read, but no filter can name them.
    for (name, type_name) in [("a.b", "int"), ("$c", "string")] {
        let (found, _, parts) = of(&found, name);
        assert_eq!((found, all(parts, "filled")), (type_name, vec!["1".into()]));
        assert!(parts.iter().all(|row| row[4].is_none()));
    }
    for parts in &found.1 {
        check_filters(&**session, &query("varied", "").path, parts).await;
    }
}

/// What is written next to the filter of the user finds the rows that both ask for.
async fn orders(session: &Arc<dyn Session>) {
    let query = query("orders", "{ status: 'paid' } // mine");
    let found = explore(session, &query).await;
    assert_eq!((found.0.scope, found.0.total), (Scope::Whole, Some(5000)));
    let (_, _, status) = of(&found, "status");
    assert_eq!(all(status, "value"), ["paid 1250"]);
    let (type_name, _, note) = of(&found, "note");
    assert_eq!(type_name, "string");
    assert_eq!(all(note, "type"), ["missing 625", "string 625"]);
    for name in ["amount", "at"] {
        let bins = part(of(&found, name).2, "bin").len();
        assert!((10..=32).contains(&bins), "{name}: {bins}");
    }
    for parts in &found.1 {
        check_filters(&**session, &query.path, parts).await;
    }
}

/// Never all of a big collection, unless the user asks.
async fn bound(session: &Arc<dyn Session>) {
    let found = explore(session, &query("many", "")).await;
    assert_eq!(found.0.scope, Scope::Sample { rows: 10_000 });
    assert_eq!(found.0.total, Some(300_000));
    assert_eq!(all(of(&found, "n").2, "rows"), ["10000"]);
    let some = explore(session, &query("many", "{ status: 'paid' }")).await;
    let rows: i64 = all(&some.1[0], "rows")[0].parse().unwrap();
    assert!((2000..3000).contains(&rows), "{rows}");

    let first = explore(session, &query("every", "")).await;
    assert_eq!(
        (first.0.scope, first.0.total),
        (Scope::First { rows: 100_000 }, None)
    );
    assert_eq!(all(&first.1[0], "rows"), ["100000"]);
    // Its only document comes after the first ones.
    let last = explore(session, &query("every", "{ n: 299999 }")).await;
    assert_eq!(last.0.scope, Scope::Among { rows: 100_000 });

    let whole = ExploreQuery {
        whole: true,
        ..query("every", "")
    };
    let found = explore(session, &whole).await;
    assert_eq!(found.0.scope, Scope::Whole);
    let n = of(&found, "n").2;
    assert_eq!(
        (all(n, "rows"), all(n, "distinct")),
        (vec!["300000".into()], vec!["300000".into()])
    );
}

#[tokio::test]
async fn explores_mongodb_9() {
    check(REPLICA_SET).await;
}

#[tokio::test]
async fn explores_mongodb_8() {
    check(56701).await;
}

#[tokio::test]
async fn explores_mongodb_7() {
    check(56702).await;
}

#[tokio::test]
async fn explores_percona_9() {
    check(56703).await;
}

/// Both while the fields are looked for and while one is measured.
#[tokio::test]
async fn stops_on_the_server() {
    let watcher = session(REPLICA_SET, "rowdeo", false).await;
    let session = session(REPLICA_SET, "rowdeo", true).await;
    // Alone in its filter, to be told from what the other tests run.
    let slow = "{ $expr: { $function: { body: 'function () { while (true) {} }', args: [], lang: 'js' } } }";
    let slow = query("ready", slow);
    let running = async || {
        let text = "db.getSiblingDB('admin').aggregate([{ $currentOp: {} }, { $match: { ns: 'demo.ready', op: 'command' } }])";
        let mut execution = watcher.open().await.unwrap();
        run(&mut execution, text).await.unwrap().1.len()
    };
    let exploring = tokio::spawn(async move { session.explore(&slow).await.map(drop) });
    let wait = async |expected: usize| {
        let until = async {
            while running().await != expected {
                sleep(Duration::from_millis(100)).await;
            }
        };
        timeout(Duration::from_secs(10), until).await.unwrap();
    };
    wait(1).await;
    // As the sidecar does when the user cancels.
    exploring.abort();
    wait(0).await;
}
