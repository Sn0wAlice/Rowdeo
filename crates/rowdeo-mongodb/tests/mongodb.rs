//! Against the real servers of testdata/mongodb/compose.yml, which must be running.
//!
//! `check` of rowdeo-testkit writes SQL: what it asks of every database is asked here too, in the
//! language of MongoDB.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    ALL_ROWS, Action, Applied, Cell, Change, Column, ConnectConfig, Driver, Editing, Error, Node,
    NodeKind, READ_ONLY_REFUSAL, Result, Secret, Session, Sort, TableQuery, Tls, Values,
    access::{AccountKind, Who},
    action, diagram,
    filter::{self, Test},
    relations,
};
use rowdeo_mongodb::MongoDriver;
use rowdeo_testkit::{CONTRACT, connect, run};
use tokio::time::{sleep, timeout};

const REPLICA_SET: u16 = 56700;
const MONGODB_8: u16 = 56701;
const MONGODB_7: u16 = 56702;
const PERCONA: u16 = 56703;

const CONTRACT_QUERY: &str = "db.contract.find().sort({ _id: 1 })";
const SLOW: &str = "db.contract.find({ $where: 'while (true) {}' })";

fn config(port: u16, read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: "127.0.0.1".into(),
        port,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some("demo".into()),
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    }
}

async fn session(port: u16, read_only: bool) -> Arc<dyn Session> {
    connect(&MongoDriver, "mongodb", config(port, read_only))
        .await
        .expect("the databases of testdata/mongodb/compose.yml must be running")
}

async fn read(session: &Arc<dyn Session>, text: &str) -> Result<(Vec<String>, Vec<Vec<Cell>>)> {
    let mut execution = session.open().await?;
    let (columns, rows) = run(&mut execution, text).await?;
    Ok((headings(&columns), rows))
}

fn headings(columns: &[Column]) -> Vec<String> {
    let headings = columns
        .iter()
        .map(|column| format!("{} {}", column.name, column.type_name));
    headings.collect()
}

fn path(collection: &str) -> Vec<String> {
    ["demo", collection].map(Into::into).into()
}

fn page(collection: &str) -> TableQuery {
    TableQuery {
        path: path(collection),
        filter: String::new(),
        sort: None,
        limit: 1000,
        offset: 0,
    }
}

async fn table(session: &Arc<dyn Session>, query: &TableQuery) -> Result<Vec<Vec<Cell>>> {
    let (mut execution, statement) = session.open_table(query).await?;
    Ok(run(&mut execution, &statement).await?.1)
}

fn contract() -> Vec<Vec<Cell>> {
    let row = |(id, name): (&str, Option<&str>)| vec![Some(id.into()), name.map(Into::into)];
    CONTRACT.into_iter().map(row).collect()
}

fn some(text: &str) -> Cell {
    Some(text.into())
}

/// What every server must do.
async fn check(port: u16, version: &str) {
    let writable = session(port, false).await;
    assert!(
        writable.server_version().starts_with(version),
        "{}",
        writable.server_version()
    );
    assert_eq!(writable.location(), ["demo"]);
    browse(&writable).await;
    assert!(names(&writable, &["nowhere"]).await.is_empty());

    // Several statements on one connection, one of them refused.
    let mut execution = writable.open().await.unwrap();
    let (columns, rows) = run(&mut execution, CONTRACT_QUERY).await.unwrap();
    assert_eq!(headings(&columns), ["_id long", "name string"]);
    assert_eq!(rows, contract());
    for refused in ["this is not a statement", "db.contract.find({ $nope: 1 })"] {
        let refused = run(&mut execution, refused).await;
        assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");
    }
    let (_, rows) = run(&mut execution, CONTRACT_QUERY).await.unwrap();
    assert_eq!(rows, contract());

    tables(&writable).await;
    read_only(port).await;
    for read_only in [true, false] {
        cancel(&session(port, read_only).await).await;
    }

    let mut wrong = config(port, true);
    wrong.password = Secret::new("wrong-hunter2");
    let error = connect(&MongoDriver, "mongodb", wrong).await.err();
    let error = error.expect("a wrong password was accepted");
    assert!(!format!("{error} {error:?}").contains("hunter2"));
}

async fn names(session: &Arc<dyn Session>, path: &[&str]) -> Vec<Node> {
    let path: Vec<_> = path.iter().map(ToString::to_string).collect();
    session.introspect(&path).await.unwrap()
}

async fn browse(session: &Arc<dyn Session>) {
    let has = |nodes: &[Node], kind, name: &str, detail: Option<&str>| {
        let found = nodes.iter().find(|node| node.name == name);
        let found = found.unwrap_or_else(|| panic!("no {name} in {nodes:?}"));
        assert_eq!(
            (found.kind, found.detail.as_deref()),
            (kind, detail),
            "{name}"
        );
    };
    has(&names(session, &[]).await, NodeKind::Database, "demo", None);
    let collections = names(session, &["demo"]).await;
    has(&collections, NodeKind::Table, "contract", None);
    has(&collections, NodeKind::Table, "odd \"name\".x", None);
    has(
        &collections,
        NodeKind::Table,
        "metrics",
        Some("time series"),
    );
    has(&collections, NodeKind::View, "paid", None);
    assert!(
        collections
            .iter()
            .all(|node| !node.name.starts_with("system."))
    );
    let fields = names(session, &["demo", "orders"]).await;
    has(&fields, NodeKind::Column, "amount", Some("decimal"));
    has(
        &fields,
        NodeKind::Column,
        "note",
        Some("string, in 13 of the 100 read"),
    );
    assert!(names(session, &["demo", "empty"]).await.is_empty());
}

async fn tables(session: &Arc<dyn Session>) {
    let sort = |column: &str, descending| {
        Some(Sort {
            column: column.into(),
            descending,
        })
    };
    let mut query = page("contract");
    assert_eq!(table(session, &query).await.unwrap(), contract());
    (query.sort, query.limit, query.offset) = (sort("_id", true), 1, 1);
    // A full page has a last column for the fields that come after it.
    let mut second = contract()[1].clone();
    second.push(None);
    assert_eq!(table(session, &query).await.unwrap(), [second]);
    let mut query = page("contract");
    query.filter = "{ name: /^ada/i } // note".into();
    assert_eq!(table(session, &query).await.unwrap(), contract()[..1]);
    query.filter = "{ _id: NumberLong('9007199254740993') }".into();
    assert_eq!(table(session, &query).await.unwrap(), contract()[2..]);
    for odd in ["{ $nope: 1 }", "_id = 1", "{}).limit(1"] {
        query.filter = odd.into();
        let refused = table(session, &query).await;
        assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");
    }

    // Pages of rows that have the same value do not overlap.
    let mut query = page("orders");
    (query.sort, query.limit) = (sort("status", false), 700);
    let mut seen = std::collections::HashSet::new();
    loop {
        let rows = table(session, &query).await.unwrap();
        query.offset += 700;
        seen.extend(rows.iter().map(|row| row[0].clone()));
        if rows.len() < 700 {
            break;
        }
    }
    assert_eq!(seen.len(), 5000);
    let mut whole = page("orders");
    whole.limit = ALL_ROWS;
    assert_eq!(table(session, &whole).await.unwrap().len(), 5000);

    // The view has more rows than a page.
    for (collection, rows) in [
        ("paid", 1250),
        ("metrics", 2),
        ("odd \"name\".x", 1),
        ("empty", 0),
    ] {
        let found = table(session, &page(collection)).await.unwrap();
        assert_eq!(found.len(), rows.min(1000), "{collection}");
        let path = page(collection).path;
        let (mut execution, statement) = session.open_count(&path, "").await.unwrap();
        let counted = run(&mut execution, &statement).await.unwrap().1;
        assert_eq!(counted, [[Some(rows.to_string())]], "{collection}");
    }
}

/// The server itself refuses to write, whatever the rights of the user.
async fn read_only(port: u16) {
    let session = session(port, true).await;
    for stage in [
        "{ $merge: 'contract' }",
        "{ $out: 'contract' }",
        "{ $merge: { into: { db: 'other', coll: 'written' } } }",
        "{ $out: { db: 'other', coll: 'written' } }",
    ] {
        let text = format!("db.orders.aggregate([{{ $limit: 1 }}, {stage}])");
        for text in [text.clone(), format!("{text}.explain('executionStats')")] {
            match read(&session, &text).await {
                Err(Error::Server { message, .. }) => {
                    assert!(message.starts_with(READ_ONLY_REFUSAL), "{text}: {message}");
                }
                other => panic!("a read-only connection could write: {other:?}"),
            }
        }
    }
    // Hidden in another stage.
    let nested = "db.orders.aggregate([{ $facet: { a: [{ $out: 'contract' }] } }])";
    assert!(read(&session, nested).await.is_err());
    refuses_every_write(&session).await;
    assert_eq!(read(&session, CONTRACT_QUERY).await.unwrap().1, contract());
    assert!(names(&session, &["other"]).await.is_empty());
    assert_eq!(
        session.editing(&path("contract")).await.unwrap(),
        Editing::default()
    );
    browse(&session).await;
    tables(&session).await;
    // The same holds in another database, which `db` then stands for.
    let elsewhere = ConnectConfig {
        database: Some("other".into()),
        ..config(port, true)
    };
    let session = connect(&MongoDriver, "mongodb", elsewhere).await.unwrap();
    assert_eq!(session.location(), ["other"]);
    let write = read(&session, "db.written.insertOne({})").await;
    assert!(
        matches!(write, Err(Error::Server { message, .. }) if message.starts_with(READ_ONLY_REFUSAL))
    );
    let demo = "db.getSiblingDB('demo').contract.find().sort({ _id: 1 })";
    assert_eq!(read(&session, demo).await.unwrap().1, contract());
}

/// Each one is sent, and refused by the server.
async fn refuses_every_write(session: &Arc<dyn Session>) {
    let set = "{ $set: { name: 'x' } }";
    for text in [
        "db.contract.insertOne({ name: 'x' })".to_owned(),
        "db.contract.insertMany([{ name: 'x' }], { ordered: false })".into(),
        "db.new_one.insertOne({})".into(),
        "db.metrics.insertOne({ at: ISODate(), host: 'x' })".into(),
        "db.metrics.deleteMany({ host: 'a' })".into(),
        "db.getSiblingDB('other').written.insertOne({})".into(),
        format!("db.contract.updateOne({{}}, {set})"),
        format!("db.contract.updateMany({{}}, {set})"),
        format!("db.contract.updateOne({{ _id: 77 }}, {set}, {{ upsert: true }})"),
        "db.contract.updateMany({}, [{ $set: { name: 'x' } }])".into(),
        "db.contract.replaceOne({}, { name: 'x' })".into(),
        "db.contract.deleteOne({})".into(),
        "db.contract.deleteMany({})".into(),
    ] {
        match read(session, &text).await {
            Err(Error::Server { message, .. }) => {
                assert!(message.starts_with(READ_ONLY_REFUSAL), "{text}: {message}");
            }
            other => panic!("a read-only connection could write: {text}: {other:?}"),
        }
    }
    let metrics = table(session, &page("metrics")).await.unwrap();
    assert_eq!(metrics.len(), 2);
    let columns = [Column {
        name: "name".into(),
        type_name: "string".into(),
    }];
    let insert = Change::Insert {
        values: vec![("name".into(), some("x"))],
    };
    let (path, changes) = (path("contract"), [insert]);
    let refused = session.apply_shown(&path, &columns, &changes).await;
    assert!(matches!(refused, Err(Error::Unsupported(_))));
}

/// The connections that the server still works for.
async fn is_running(session: &Arc<dyn Session>) -> bool {
    let text = "db.getSiblingDB('admin').aggregate([{ $currentOp: {} }, { $match: { active: true, 'command.filter.$where': { $exists: true } } }])";
    !read(session, text).await.unwrap().1.is_empty()
}

async fn cancel(session: &Arc<dyn Session>) {
    let mut execution = session.open().await.unwrap();
    let canceller = execution.canceller();
    let stop = async {
        sleep(Duration::from_secs(1)).await;
        canceller.cancel().await.unwrap();
    };
    let both = async { tokio::join!(run(&mut execution, SLOW), stop).0 };
    let ended = timeout(Duration::from_secs(5), both).await;
    let ended = ended.expect("the query went on after it was cancelled");
    assert!(ended.is_err(), "the slow query ended too soon: {ended:?}");
}

#[tokio::test]
async fn mongodb_9_in_a_replica_set() {
    check(REPLICA_SET, "MongoDB 9.0").await;
}

#[tokio::test]
async fn mongodb_8() {
    check(MONGODB_8, "MongoDB 8.0").await;
}

#[tokio::test]
async fn mongodb_7() {
    check(MONGODB_7, "MongoDB 7.0").await;
}

#[tokio::test]
async fn percona_9() {
    check(PERCONA, "Percona Server for MongoDB 9.0").await;
}

/// A test alone on its server, since it looks at everything that runs there.
#[tokio::test]
async fn stops_the_query_on_the_server_too() {
    let watcher = session(REPLICA_SET, false).await;
    let session = session(REPLICA_SET, true).await;
    let mut execution = session.open().await.unwrap();
    let canceller = execution.canceller();
    let text = "db.ready.find({ $where: 'while (true) {}' })";
    let slow = tokio::spawn(async move { run(&mut execution, text).await.is_err() });
    let wait = async |expected: bool| {
        let until = async {
            while is_running(&watcher).await != expected {
                sleep(Duration::from_millis(100)).await;
            }
        };
        timeout(Duration::from_secs(20), until)
            .await
            .expect("the server does not follow");
    };
    wait(true).await;
    canceller.cancel().await.unwrap();
    assert!(slow.await.unwrap());
    wait(false).await;
}

#[tokio::test]
async fn reads_every_type() {
    let session = session(REPLICA_SET, true).await;
    let (columns, rows) = read(&session, "db.types.find()").await.unwrap();
    let found: Vec<_> = columns.iter().zip(&rows[0]).collect();
    let expected = [
        ("_id objectId", "65a000000000000000000001"),
        ("int int", "7"),
        ("long long", "9223372036854775807"),
        ("double double", "0.1"),
        ("whole double", "7.0"),
        ("large double", "1e300"),
        ("nan double", "NaN"),
        ("infinite double", "-Infinity"),
        ("zero double", "-0.0"),
        ("decimal decimal", "1.10"),
        (
            "digits decimal",
            "9.999999999999999999999999999999999E+6144",
        ),
        ("text string", "é🦀\n\"q\""),
        ("empty string", ""),
        ("yes bool", "true"),
        ("nothing null", ""),
        ("date date", "2024-02-29 12:34:56.123+00"),
        ("second date", "1950-01-01 00:00:00+00"),
        (
            "far date",
            r#"{"$date":{"$numberLong":"8640000000000000"}}"#,
        ),
        (
            "binary binData",
            r#"{"$binary":{"base64":"AP8=","subType":"00"}}"#,
        ),
        ("uuid uuid", "00112233-4455-6677-8899-aabbccddeeff"),
        ("timestamp timestamp", r#"{"$timestamp":{"t":5,"i":6}}"#),
        (
            "regex regex",
            r#"{"$regularExpression":{"pattern":"^a\"b","options":"i"}}"#,
        ),
        ("smallest minKey", r#"{"$minKey":1}"#),
        (
            "list array",
            r#"[1,{"$numberLong":"2"},7.5,"a",null,{"b":2.0}]"#,
        ),
        ("nested object", r#"{"a":{"b.c":{"$numberDecimal":"1.0"}}}"#),
        ("dot.ted int", "1"),
        ("$dollar int", "2"),
    ];
    assert_eq!(found.len(), expected.len());
    for ((column, cell), (heading, text)) in found.into_iter().zip(expected) {
        let text = (heading != "nothing null").then(|| text.to_owned());
        assert_eq!((&**column, cell), (heading, &text));
    }
}

#[tokio::test]
async fn shows_the_fields_that_come_later() {
    let session = session(REPLICA_SET, true).await;
    let (columns, rows) = read(&session, "db.mixed.find().sort({ _id: 1 })")
        .await
        .unwrap();
    assert_eq!(
        columns,
        ["_id int", "v mixed", "n number", "(other fields) object"]
    );
    assert_eq!(rows.len(), 1505);
    assert_eq!(rows[0], [some("1"), some("1"), some("1"), None]);
    assert_eq!(rows[1], [some("2"), some("\"1\""), some("2.5"), None]);
    assert_eq!(rows[2], [some("3"), some("[1]"), some("3.10"), None]);
    assert_eq!(
        rows[1503],
        [some("2000"), None, some("5"), some(r#"{"late":"é"}"#)]
    );
    assert_eq!(
        rows[1504],
        [some("2001"), None, None, some(r#"{"n":"text"}"#)]
    );
}

#[tokio::test]
async fn runs_what_it_says_it_runs() {
    let session = session(REPLICA_SET, true).await;
    for (text, columns, first, count) in [
        (
            "db.orders.countDocuments({ status: 'paid' })",
            &["count long"][..],
            &["1250"][..],
            1,
        ),
        (
            "db.orders.estimatedDocumentCount()",
            &["count long"],
            &["5000"],
            1,
        ),
        ("db.nowhere.countDocuments()", &["count long"], &["0"], 1),
        ("db.nowhere.find()", &[], &[], 0),
        (
            "db.orders.find().skip(4990).count()",
            &["count long"],
            &["10"],
            1,
        ),
        (
            "db.orders.distinct('status')",
            &["status string"],
            &["cancelled"],
            4,
        ),
        (
            "db.orders.findOne({ _id: 2 }, { status: 1 })",
            &["_id int", "status string"],
            &["2", "cancelled"],
            1,
        ),
        (
            "db.orders.find({ at: { $gte: ISODate('2025-07-01'), $lt: new Date('2025-07-02') } }, { _id: 1 })\n  .sort({ _id: -1 }).limit(3).hint({ _id: 1 }).comment('c').allowDiskUse()",
            &["_id int"],
            &["4368"],
            3,
        ),
        (
            "db.orders.aggregate([\n  { $group: { _id: '$status', total: { $sum: '$amount' }, n: { $sum: 1 } } },\n  { $sort: { _id: 1 } },\n], { allowDiskUse: true })",
            &["_id string", "total decimal", "n int"],
            &["cancelled", "624762.50", "1250"],
            4,
        ),
        (
            "db.aggregate([{ $documents: [{ a: 1 }] }])",
            &["a int"],
            &["1"],
            1,
        ),
        (
            "db.getSiblingDB('demo').ready.find()",
            &["_id int"],
            &["1"],
            1,
        ),
        (
            "db['odd \"name\".x'].find()",
            &["_id int", "Été bool"],
            &["1", "true"],
            1,
        ),
    ] {
        let (headings, rows) = read(&session, text)
            .await
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(headings, columns, "{text}");
        assert_eq!(rows.len(), count, "{text}");
        if let Some(row) = rows.first() {
            let row: Vec<_> = row.iter().flatten().collect();
            assert_eq!(row, first, "{text}");
        }
    }
    for text in [
        "db.orders.find({ _id: 1 }).explain('executionStats')",
        "db.orders.explain().aggregate([{ $match: { _id: 1 } }])",
        "db.orders.explain().countDocuments({})",
        "db.orders.explain().distinct('status')",
    ] {
        let (columns, rows) = read(&session, text)
            .await
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(rows.len(), 1);
        assert!(
            columns.contains(&"queryPlanner object".into()),
            "{text}: {columns:?}"
        );
    }
}

#[tokio::test]
async fn says_where_the_mistake_is() {
    let session = session(REPLICA_SET, true).await;
    let text = "db.orders.find({\n  status: paid\n})";
    let Err(Error::Server { line, message, .. }) = read(&session, text).await else {
        panic!("no error");
    };
    assert_eq!(line, Some(2), "{message}");
}

/// Users who can only read one database, with an account there or in `admin`.
#[tokio::test]
async fn works_for_a_user_with_few_rights() {
    for user in ["reader", "local"] {
        let mut config = config(REPLICA_SET, true);
        config.user = user.into();
        let session = connect(&MongoDriver, "mongodb", config).await.unwrap();
        browse(&session).await;
        assert_eq!(read(&session, CONTRACT_QUERY).await.unwrap().1, contract());
    }
}

#[tokio::test]
async fn never_goes_on_in_plaintext() {
    let mut config = config(REPLICA_SET, true);
    config.tls = Tls::Verify;
    let refused = connect(&MongoDriver, "mongodb", config).await;
    assert!(matches!(refused, Err(Error::Connection(_))));
}

#[test]
fn every_product_can_enforce_read_only() {
    assert!(
        MongoDriver
            .products()
            .iter()
            .all(|product| product.read_only)
    );
}

async fn filtered(session: &Arc<dyn Session>, collection: &str, filter: String) -> Vec<Vec<Cell>> {
    let mut query = page(collection);
    query.filter = filter;
    let found = table(session, &query).await;
    found.unwrap_or_else(|error| panic!("{error}: {}", query.filter))
}

/// What every server must find.
async fn check_finding(port: u16) {
    let session = session(port, true).await;
    filters(&session).await;
    search(&session).await;
    links(&session).await;
    defines(&session).await;
}

async fn filters(session: &Arc<dyn Session>) {
    let contract_path = path("contract");
    let equal = |value: &str| Test::Equal {
        value: value.into(),
    };
    let contains = |text: &str| Test::Contains { text: text.into() };
    let (large, name) = (CONTRACT[2].0, CONTRACT[2].1.unwrap());
    for (column, test, expected) in [
        ("_id", equal(large), &[2][..]),
        (
            "_id",
            Test::Between {
                from: Some("2".into()),
                to: Some(large.into()),
            },
            &[1, 2],
        ),
        ("name", equal(name), &[2]),
        ("name", Test::Different { value: name.into() }, &[0, 1]),
        ("name", contains("aDA"), &[0]),
        ("name", contains(name), &[2]),
        ("name", contains("."), &[]),
        ("name", Test::Null, &[1]),
        ("name", Test::Filled, &[0, 2]),
    ] {
        let one = filter::condition(&MongoDriver, &**session, &contract_path, column, &test);
        let one = one.await.unwrap();
        // Alone, and next to another one, as in the interface.
        for filter in [
            one.clone(),
            format!("{{ $and: [{{ _id: {{ $gt: 0 }} }}, {one}] }}"),
        ] {
            let found = filtered(session, "contract", filter.clone()).await;
            let expected: Vec<_> = expected
                .iter()
                .map(|row| contract()[*row].clone())
                .collect();
            assert_eq!(found, expected, "{filter}");
        }
    }

    // Each value of any type is found by the filters of its column.
    for collection in ["types", "mixed", "books", "metrics"] {
        let mut query = page(collection);
        query.limit = 4;
        let (mut execution, statement) = session.open_table(&query).await.unwrap();
        let (columns, rows) = run(&mut execution, &statement).await.unwrap();
        query.limit = 100;
        let place = path(collection);
        let (subjects, days) = filter::describe(&**session, &place).await.unwrap();
        assert!(days);
        for (index, column) in columns.iter().enumerate() {
            let Some(subject) = subjects.iter().find(|one| one.name == column.name) else {
                assert!(
                    ["dot.ted", "$dollar", "(other fields)"].contains(&&*column.name),
                    "{}",
                    column.name
                );
                continue;
            };
            let mut tests = vec![];
            for row in &rows {
                match row[index].clone() {
                    None => tests.extend([(Test::Null, row, true), (Test::Filled, row, false)]),
                    Some(value) => {
                        tests.extend([(Test::Null, row, false), (Test::Filled, row, true)]);
                        if subject.equals {
                            let same = value.clone();
                            tests.push((Test::Equal { value: same }, row, true));
                            tests.push((Test::Different { value }, row, false));
                        }
                    }
                }
            }
            for (test, row, expected) in tests {
                let written =
                    filter::condition(&MongoDriver, &**session, &place, &column.name, &test);
                query.filter = written.await.unwrap();
                let found = table(session, &query).await.unwrap();
                // The rows may show other columns once they are fewer: their key is enough.
                let found = found.iter().any(|one| one[0] == row[0]);
                assert_eq!(found, expected, "{} {}", column.name, query.filter);
            }
        }
    }

    let at = path("orders");
    let period = |from: &str, before: &str| Test::Period {
        from: Some(from.into()),
        before: Some(before.into()),
    };
    let count = async |column: &str, test: Test| {
        let filter = filter::condition(&MongoDriver, &**session, &at, column, &test);
        let filter = filter.await.unwrap();
        filtered(session, "orders", filter).await.len()
    };
    assert_eq!(count("at", period("2025-01-02", "2025-01-04")).await, 48);
    let far = Test::Days {
        from: 36_000,
        before: 36_001,
    };
    assert_eq!(count("at", far).await, 0);
    let long_ago = Test::Days {
        from: -36_000,
        before: 1,
    };
    assert_eq!(count("at", long_ago).await, 1000);
    // In a list, a text is found without its quotes.
    let (books, test) = (path("books"), equal("red"));
    let red = filter::condition(&MongoDriver, &**session, &books, "tags", &test);
    let red = filtered(session, "books", red.await.unwrap()).await;
    assert_eq!(red.len(), 1);
}

async fn search(session: &Arc<dyn Session>) {
    let version = session.server_version();
    let major: u32 = version
        .rsplit(' ')
        .next()
        .and_then(|version| version.split('.').next()?.parse().ok())
        .unwrap();
    // The last one is after the documents that give the columns.
    for (collection, text, expected) in [
        ("contract", "aDA", 1),
        ("contract", "É🦀</b> 'Q' \"d\" \\ ` ;--", 1),
        ("contract", "4740993", 1),
        ("contract", ".*", 0),
        ("contract", "$name", 0),
        ("types", "65a000000000000000000001", 1),
        ("types", "2024-02-29 12:34:56.123+00", 1),
        ("types", "1950-01-01 00:00:00+00", 1),
        ("types", "02-29 12:3", 1),
        ("types", "1e300", 1),
        ("types", "7.0", 1),
        ("types", "1.10", 1),
        ("types", "é🦀\n\"Q\"", 1),
        ("types", "00112233-4455", usize::from(major >= 8)),
        ("types", "b.c", usize::from(major >= 9)),
        ("books", "BLUE", usize::from(major >= 9)),
        ("mixed", "\u{c9}", 1),
    ] {
        let search = session.search(&path(collection), text).await.unwrap();
        let filter = search.filter.unwrap();
        let found = filtered(session, collection, filter.clone()).await;
        assert_eq!(found.len(), expected, "{text}: {filter}");
    }
    let unread = session.search(&path("types"), "x").await.unwrap().unread;
    let nested = unread.iter().any(|name| name == "nested");
    assert_eq!(nested, major < 9);
    assert_eq!(unread.iter().any(|name| name == "uuid"), major < 8);
    let empty = session.search(&path("empty"), "x").await.unwrap();
    assert_eq!(empty.filter, None);
}

async fn links(session: &Arc<dyn Session>) {
    let mut found = vec![];
    for collection in ["books", "authors", "countries", "reviews", "contract"] {
        for relation in session.relations(&path(collection)).await.unwrap() {
            assert!(relation.guessed);
            found.push(format!(
                "{collection}.{} {} {}.{}",
                relation.columns[0],
                if relation.incoming { "<" } else { ">" },
                relation.path[1],
                relation.others[0]
            ));
        }
    }
    assert_eq!(
        found,
        [
            "books.author > authors._id",
            "books._id < reviews.book_id",
            "authors.countryId > countries._id",
            "authors._id < books.author",
            "countries._id < authors.countryId",
            "reviews.book_id > books._id",
        ]
    );
    let parent = path("books")[..1].to_vec();
    let diagram = diagram::draw(&parent, session.overview(&parent).await.unwrap());
    assert!(diagram.sampled && diagram.unread.is_empty());
    let named = |at: usize| &*diagram.tables[at].path[1];
    let mut drawn: Vec<_> = diagram
        .links
        .iter()
        .map(|link| {
            assert!(link.guessed);
            let (from, to) = (named(link.from), named(link.to));
            format!("{from}.{} > {to}.{}", link.columns[0], link.others[0])
        })
        .collect();
    drawn.sort();
    assert_eq!(
        drawn,
        [
            "authors.countryId > countries._id",
            "books.author > authors._id",
            "reviews.book_id > books._id",
        ]
    );
    let authors = diagram
        .tables
        .iter()
        .find(|table| table.path[1] == "authors");
    let first = &authors.unwrap().columns[0];
    assert_eq!(
        (&*first.name, &*first.type_name, first.key),
        ("_id", "objectId", true)
    );
    assert!(diagram.tables.iter().any(|table| table.path[1] == "empty"));
    let author = Column {
        name: "_id".into(),
        type_name: "objectId".into(),
    };
    let filter = relations::condition(&MongoDriver, &[author], &[some("65a0000000000000000000a1")]);
    let ada = filtered(session, "authors", filter.unwrap()).await;
    assert_eq!(ada.len(), 1);
}

async fn defines(session: &Arc<dyn Session>) {
    let define = async |name: &str| session.definition(&path(name)).await.unwrap();
    assert_eq!(define("nowhere").await, None);
    assert_eq!(
        define("odd \"name\".x").await.unwrap(),
        "db.createCollection(\"odd \\\"name\\\".x\")\n"
    );
    assert_eq!(
        define("paid").await.unwrap(),
        "db.createView(\"paid\", \"orders\", [{\"$match\":{\"status\":\"paid\"}}])\n"
    );
    // Values as the shell reads them: it takes `{"$date": …}` for an ordinary object.
    let recent = define("recent").await.unwrap();
    for part in [
        "ISODate(\"2025-01-02T00:00:00Z\")",
        "RegExp(\"^CAN\", \"i\")",
    ] {
        assert!(recent.contains(part), "no {part} in {recent}");
    }
    let checked = define("checked").await.unwrap();
    for part in [
        "\"validationLevel\": \"moderate\"",
        "\"bsonType\":\"string\"",
        "createIndex({\"name\":1,\"at\":-1}, {\"name\":\"by name\",\"unique\":true})",
        "\"weights\": {\"note\":1}",
    ] {
        assert!(checked.contains(part), "no {part} in {checked}");
    }
    assert!(define("metrics").await.unwrap().contains("\"timeField\":"));
}

#[tokio::test]
async fn finds_in_mongodb_9() {
    check_finding(REPLICA_SET).await;
}

#[tokio::test]
async fn finds_in_mongodb_8() {
    check_finding(MONGODB_8).await;
}

#[tokio::test]
async fn finds_in_mongodb_7() {
    check_finding(MONGODB_7).await;
}

#[tokio::test]
async fn finds_in_percona_9() {
    check_finding(PERCONA).await;
}

/// What a page shows: its columns, and each row without the fields that are not there.
async fn shown(session: &Arc<dyn Session>, collection: &str) -> (Vec<Column>, Vec<Values>) {
    let query = page(collection);
    let (mut execution, statement) = session.open_table(&query).await.unwrap();
    let columns = execution.start(&statement).await.unwrap();
    let mut all = vec![];
    loop {
        let batch = execution.next_batch(100).await.unwrap();
        for (index, cells) in batch.rows.into_iter().enumerate() {
            let there = cells.into_iter().enumerate();
            let there = there.filter(|(column, _)| !batch.missing.contains(&(index, *column)));
            let named = there.map(|(column, cell)| (columns[column].name.clone(), cell));
            all.push(named.collect());
        }
        if batch.done {
            return (columns, all);
        }
    }
}

struct Page {
    session: Arc<dyn Session>,
    collection: String,
    columns: Vec<Column>,
    rows: Vec<Values>,
}

impl Page {
    async fn of(session: &Arc<dyn Session>, collection: &str) -> Self {
        let (columns, rows) = shown(session, collection).await;
        Self {
            session: session.clone(),
            collection: collection.into(),
            columns,
            rows,
        }
    }

    fn update(&self, row: usize, name: &str, cell: Option<&str>) -> Change {
        Change::Update {
            row: self.rows[row].clone(),
            values: vec![(name.into(), cell.map(Into::into))],
        }
    }

    fn delete(&self, row: usize) -> Change {
        Change::Delete {
            row: self.rows[row].clone(),
        }
    }

    async fn preview(&self, changes: &[Change]) -> Result<String> {
        let path = path(&self.collection);
        let session = &self.session;
        session.preview_shown(&path, &self.columns, changes).await
    }

    async fn apply(&self, changes: &[Change]) -> Result<Applied> {
        let path = path(&self.collection);
        let session = &self.session;
        session.apply_shown(&path, &self.columns, changes).await
    }

    async fn saves(&self, changes: &[Change]) {
        let applied = self.apply(changes).await.unwrap();
        assert!(applied.error.is_none(), "{:?}", applied.error);
        assert_eq!(applied.count, changes.len());
    }
}

fn insert(values: &[(&str, Option<&str>)]) -> Change {
    let values = values.iter();
    let values = values.map(|(name, cell)| ((*name).into(), cell.map(Into::into)));
    Change::Insert {
        values: values.collect(),
    }
}

/// The whole collection as JSON, which says the type of each value.
async fn json_of(session: &Arc<dyn Session>, collection: &str) -> String {
    let text = format!(
        "db.{collection}.aggregate([{{ $sort: {{ _id: 1 }} }}, {{ $group: {{ _id: 0, all: {{ $push: '$$ROOT' }} }} }}])"
    );
    let (_, rows) = read(session, &text).await.unwrap();
    rows.first()
        .and_then(|row| row[1].clone())
        .unwrap_or_default()
}

/// Runs a statement that writes, and says how many documents it wrote.
async fn write(session: &Arc<dyn Session>, text: &str) -> Result<u64> {
    let mut execution = session.open().await?;
    let columns = execution.start(text).await?;
    assert!(columns.is_empty());
    let batch = execution.next_batch(10).await?;
    assert!(batch.done && batch.rows.is_empty());
    Ok(batch.affected.expect("no count"))
}

fn message(error: Error) -> String {
    error.to_string()
}

/// Each server has its own collections, which `write_*` empties first: nothing here can drop one.
async fn check_writing(port: u16) {
    let session = session(port, false).await;
    let is_replica = port == REPLICA_SET;
    write_statements(&session).await;
    edit_documents(&session, is_replica).await;
    edit_several(&session, is_replica).await;
    edit_odd_collections(&session).await;
    load_the_next_page(&session).await;
}

async fn write_statements(session: &Arc<dyn Session>) {
    let count = async |text: &str| write(session, text).await.unwrap();
    count("db.w1.deleteMany({})").await;
    assert_eq!(count("db.w1.insertOne({ _id: 1, x: 1 })").await, 1);
    let many =
        "db.w1.insertMany([{ _id: 2, x: NumberLong(2) }, { _id: 3, x: 't' }, { _id: 4, x: 4 }])";
    assert_eq!(count(many).await, 3);
    assert_eq!(count("db.w1.updateOne({}, { $set: { y: 1 } })").await, 1);
    assert_eq!(
        count("db.w1.updateOne({ _id: 1 }, { $set: { y: 1 } })").await,
        0
    );
    let filtered =
        "db.w1.updateMany({ 'x': { $type: 'number' } }, [{ $set: { x: { $add: ['$x', 1] } } }])";
    assert_eq!(count(filtered).await, 3);
    let upsert = "db.w1.updateOne({ _id: 5 }, { $set: { x: 5 } }, { upsert: true })";
    assert_eq!(count(upsert).await, 1);
    assert_eq!(count("db.w1.replaceOne({ _id: 4 }, { z: null })").await, 1);
    assert_eq!(count("db.w1.deleteOne({ x: 5 })").await, 1);
    assert_eq!(
        json_of(session, "w1").await,
        r#"[{"_id":1,"x":2,"y":1},{"_id":2,"x":{"$numberLong":"3"}},{"_id":3,"x":"t"},{"_id":4,"z":null}]"#
    );
    let error = async |text: &str| message(write(session, text).await.unwrap_err());
    let twice = error("db.w1.insertMany([{ _id: 8 }, { _id: 1 }, { _id: 9 }])").await;
    assert!(twice.contains("E11000") && twice.ends_with("1 document was inserted, and stays."));
    // The first ones are changed, and the server does not say it.
    let half = error("db.w1.updateMany({}, { $inc: { x: 1 } })").await;
    assert!(
        half.contains("Some documents may already be written"),
        "{half}"
    );
    let unknown = error("db.w1.updateMany({}, { $nope: { x: 1 } })").await;
    assert!(!unknown.contains("may already"), "{unknown}");
    let invalid = error("db.checked.insertOne({ name: 7 })").await;
    assert!(
        invalid.contains("failed validation") && invalid.contains("bsonType"),
        "{invalid}"
    );
    assert!(error("db.paid.insertOne({})").await.contains("is a view"));
    assert_eq!(count("db.w1.deleteMany({})").await, 5);
    // On a connection that can write, they do.
    let out = "db.contract.aggregate([{ $match: { _id: 1 } }, { $out: 'w1' }])";
    read(session, out).await.unwrap();
    assert_eq!(count("db.w1.deleteMany({})").await, 1);
}

const DOCUMENTS: &str = "db.w2.insertMany([
  { _id: 1, i: 5, l: NumberLong(5), d: 5.0, m: NumberDecimal('5.10'), s: 'a', b: true, n: 5,
    o: { a: [1, NumberLong(1), 1.0], 'x.y': null }, at: ISODate('2025-01-01T00:00:00.123Z'), v: 1 },
  { _id: 2, s: null, n: NumberLong(5), v: '1' },
  { _id: 3, s: '', n: 5.5 },
  { _id: 4, n: NumberDecimal('5.50') }])";

async fn edit_documents(session: &Arc<dyn Session>, is_replica: bool) {
    write(session, "db.w2.deleteMany({})").await.unwrap();
    write(session, DOCUMENTS).await.unwrap();
    let editing = session.editing(&path("w2")).await.unwrap();
    assert!(editing.insert);
    assert_eq!(
        (editing.key, editing.automatic),
        (vec!["_id".into()], vec!["_id".into()])
    );
    assert_eq!(editing.all_or_nothing, is_replica);
    assert!(!editing.types.contains(&"mixed") && editing.types.contains(&"decimal"));

    let page = Page::of(session, "w2").await;
    // Null, empty and not there are three things.
    let s = |row: usize| page.rows[row].iter().find(|(name, _)| name == "s");
    assert_eq!(s(1).unwrap().1, None);
    assert_eq!(s(2).unwrap().1, some(""));
    assert_eq!(s(3), None);

    let changes = [
        page.update(0, "l", Some("6")),
        page.update(1, "n", Some("6")),
        page.update(2, "s", None),
        page.update(3, "s", Some("")),
    ];
    let text = page.preview(&changes).await.unwrap();
    let first = if is_replica {
        "// In one transaction"
    } else {
        "// Not all or nothing here"
    };
    assert!(text.starts_with(first), "{text}");
    for line in [
        r#".updateOne({ _id: 1 }, { $set: { l: NumberLong("6") } });"#,
        r#".updateOne({ _id: 2 }, { $set: { n: NumberLong("6") } });"#,
        ".updateOne({ _id: 3 }, { $set: { s: null } });",
        r#".updateOne({ _id: 4 }, { $set: { s: "" } });"#,
    ] {
        assert!(text.contains(line), "{line} is not in {text}");
    }
    // Nothing is written yet.
    assert_eq!(shown(session, "w2").await.1, page.rows);
    page.saves(&changes).await;
    let page = Page::of(session, "w2").await;
    let all = Change::Update {
        row: page.rows[0].clone(),
        values: [
            ("i", "-7"),
            ("d", "8"),
            ("m", "8.100"),
            ("b", "false"),
            ("n", "7"),
            ("o", r#"{"a":[2,{"$numberLong":"1"},1.0],"x.y":null}"#),
            ("at", "2025-01-02 00:00:00.5+00"),
        ]
        .map(|(name, text)| (name.to_owned(), some(text)))
        .into(),
    };
    page.saves(&[all]).await;
    assert_eq!(
        json_of(session, "w2").await,
        concat!(
            r#"[{"_id":1,"i":-7,"l":{"$numberLong":"6"},"d":8.0,"m":{"$numberDecimal":"8.100"},"s":"a","b":false,"n":7,"#,
            r#""o":{"a":[2,{"$numberLong":"1"},1.0],"x.y":null},"at":{"$date":"2025-01-02T00:00:00.500Z"},"v":1},"#,
            r#"{"_id":2,"s":null,"n":{"$numberLong":"6"},"v":"1"},{"_id":3,"s":null,"n":5.5},"#,
            r#"{"_id":4,"n":{"$numberDecimal":"5.50"},"s":""}]"#
        )
    );

    // What was read before is stale now, whatever changed: a value, its type, null or nothing.
    for (row, meanwhile) in [
        (0, "db.w2.updateOne({ _id: 1 }, { $set: { b: true } })"),
        (1, "db.w2.updateOne({ _id: 2 }, { $unset: { s: 1 } })"),
        (1, "db.w2.updateOne({ _id: 2 }, { $set: { unseen: 1 } })"),
        (2, "db.w2.deleteOne({ _id: 3 })"),
    ] {
        let page = Page::of(session, "w2").await;
        write(session, meanwhile).await.unwrap();
        let before = json_of(session, "w2").await;
        for change in [page.update(row, "n", Some("1")), page.delete(row)] {
            let refused = message(page.apply(&[change]).await.unwrap_err());
            assert!(refused.contains("changed or deleted"), "{refused}");
        }
        assert_eq!(json_of(session, "w2").await, before, "{meanwhile}");
    }

    let page = Page::of(session, "w2").await;
    for (name, cell) in [("v", "2"), ("_id", "9"), ("n", "1.5"), ("i", "x")] {
        let refused = page.preview(&[page.update(0, name, Some(cell))]).await;
        let refused = message(refused.unwrap_err());
        assert!(refused.contains(&format!("Field \"{name}\"")), "{refused}");
    }
    // The grid cannot see that only the type of a number changed. It is kept as it is now.
    let retyped = "db.w2.updateOne({ _id: 1 }, { $set: { i: NumberLong(-7) } })";
    write(session, retyped).await.unwrap();
    let change = page.update(0, "i", Some("-8"));
    let text = page.preview(std::slice::from_ref(&change)).await.unwrap();
    assert!(text.contains(r#"{ i: NumberLong("-8") }"#), "{text}");
    page.saves(&[change]).await;
    let page = Page::of(session, "w2").await;
    // A copy without its `_id` gives the same document, down to the types.
    let copied = |row: usize| {
        let values = page.rows[row].iter();
        let values = values.filter(|(name, _)| name != "_id" && name != "n");
        Change::Insert {
            values: values.cloned().collect(),
        }
    };
    page.saves(&[copied(0)]).await;
    let same = "db.w2.aggregate([{ $unset: ['_id', 'n'] }, { $group: { _id: '$$ROOT', n: { $sum: 1 } } }, { $match: { n: 2 } }])";
    assert_eq!(read(session, same).await.unwrap().1.len(), 1);
}

async fn edit_several(session: &Arc<dyn Session>, is_replica: bool) {
    write(session, "db.w3.deleteMany({})").await.unwrap();
    let start = "db.w3.insertMany([{ _id: 1, x: 1 }, { _id: 2, x: 2 }, { _id: 3, x: 3 }])";
    write(session, start).await.unwrap();
    let before = json_of(session, "w3").await;
    let page = Page::of(session, "w3").await;
    // The third one takes an `_id` that is already there.
    let changes = [
        page.delete(0),
        page.update(1, "x", Some("20")),
        insert(&[("_id", Some("3")), ("x", Some("4"))]),
        insert(&[("x", Some("5"))]),
    ];
    let applied = page.apply(&changes).await;
    if is_replica {
        let error = message(applied.unwrap_err());
        assert!(
            error.contains("Change 3 of 4") && error.contains("E11000"),
            "{error}"
        );
        assert_eq!(json_of(session, "w3").await, before);
    } else {
        let applied = applied.unwrap();
        assert_eq!(applied.count, 2);
        let error = message(applied.error.unwrap());
        assert!(error.contains("Change 3 of 4"), "{error}");
        assert!(
            error.ends_with(
                "Already written, and not undone: 1 deleted, 1 changed. Not written: 2."
            ),
            "{error}"
        );
        assert_eq!(
            json_of(session, "w3").await,
            r#"[{"_id":2,"x":20},{"_id":3,"x":3}]"#
        );
    }
    let page = Page::of(session, "w3").await;
    let last = page.rows.len() - 1;
    page.saves(&[
        page.delete(last),
        insert(&[("_id", Some("3")), ("x", None)]),
    ])
    .await;
    assert!(
        json_of(session, "w3")
            .await
            .ends_with(r#"{"_id":3,"x":null}]"#)
    );
}

async fn edit_odd_collections(session: &Arc<dyn Session>) {
    let editing = async |name: &str| session.editing(&path(name)).await.unwrap();
    assert_eq!(editing("paid").await, Editing::default());
    assert_eq!(editing("nowhere").await, Editing::default());
    let view = Page::of(session, "paid").await;
    assert!(view.apply(&[view.delete(0)]).await.is_err());

    let series = editing("series").await;
    assert!(series.insert && series.key.is_empty() && !series.all_or_nothing);
    write(session, "db.series.deleteMany({ host: 'a' })")
        .await
        .unwrap();
    let add = "db.series.insertOne({ at: ISODate('2025-01-01T00:00:00Z'), host: 'a', load: 0.5 })";
    write(session, add).await.unwrap();
    let page = Page::of(session, "series").await;
    let add = insert(&[("at", Some("2025-01-01 00:01:00+00")), ("host", Some("a"))]);
    page.saves(&[add.clone(), add]).await;
    assert_eq!(shown(session, "series").await.1.len(), 3);
    for change in [page.delete(0), page.update(0, "load", Some("1"))] {
        let refused = message(page.apply(&[change]).await.unwrap_err());
        assert!(refused.contains("time series"), "{refused}");
    }

    let capped = editing("capped").await;
    assert!(capped.insert && !capped.key.is_empty() && !capped.all_or_nothing);
    let page = Page::of(session, "capped").await;
    page.saves(
        &[
            page.update(0, "x", Some("2")),
            page.update(0, "x", Some("2")),
        ][..1],
    )
    .await;
    let page = Page::of(session, "capped").await;
    page.saves(&[page.update(0, "x", Some("1"))]).await;

    // `a` and `A` are the same there, but not for a document that somebody changed.
    write(session, "db.folded.deleteMany({})").await.unwrap();
    write(session, "db.folded.insertOne({ _id: 'k', x: 'v' })")
        .await
        .unwrap();
    let page = Page::of(session, "folded").await;
    page.saves(&[page.update(0, "x", Some("V"))]).await;
    let refused = page.apply(&[page.update(0, "x", Some("w"))]).await;
    assert!(refused.is_err());
}

/// The second page of `mixed` has a field that the first one does not know.
async fn load_the_next_page(session: &Arc<dyn Session>) {
    let mut query = page("mixed");
    let (mut execution, statement) = session.open_table(&query).await.unwrap();
    let (columns, first) = run(&mut execution, &statement).await.unwrap();
    assert_eq!(first.len(), 1000);
    assert_eq!(
        headings(&columns),
        ["_id int", "v mixed", "n number", "(other fields) object"]
    );
    query.offset = 1000;
    let (mut execution, statement) = session.open_next(&query, &columns).await.unwrap();
    let (again, rows) = run(&mut execution, &statement).await.unwrap();
    assert_eq!(again, columns);
    assert_eq!(
        rows[rows.len() - 2..],
        [
            vec![some("2000"), None, some("5"), some(r#"{"late":"é"}"#)],
            vec![some("2001"), None, None, some(r#"{"n":"text"}"#)],
        ]
    );
}

#[tokio::test]
async fn writes_in_a_replica_set() {
    check_writing(REPLICA_SET).await;
}

#[tokio::test]
async fn writes_on_mongodb_8() {
    check_writing(MONGODB_8).await;
}

#[tokio::test]
async fn writes_on_mongodb_7() {
    check_writing(MONGODB_7).await;
}

#[tokio::test]
async fn writes_on_percona() {
    check_writing(PERCONA).await;
}

/// `check_actions` of rowdeo-testkit, in the language of MongoDB.
async fn check_actions(port: u16) {
    let session = session(port, false).await;
    let name = |what: &str| format!("{what} é'\"` {}", std::process::id());
    let (first, second, view) = (name("act"), name("acted"), name("act view"));
    let mut client = session.open().await.unwrap();
    let quoted = |name: &str| format!("db.getCollection({})", serde_json::json!(name));
    let insert = |id: u8| format!("{}.insertOne({{ _id: {id} }})", quoted(&first));
    run(&mut client, &insert(1)).await.unwrap();

    let act = async |name: &str, kind, action: &Action| {
        let seen = action::review(&*session, &path(name), kind, action).await?;
        let (sql, state) = (&seen.plan.sql, &seen.state);
        action::run(&*session, &path(name), kind, action, sql, state).await
    };
    let exists = async |name: &str| {
        let nodes = session.introspect(&["demo".into()]).await.unwrap();
        nodes.iter().any(|node| node.name == name)
    };

    // A new document is not a change of the collection.
    let empty = &Action::Empty;
    let seen = action::review(&*session, &path(&first), NodeKind::Table, empty).await;
    let seen = seen.unwrap();
    run(&mut client, &insert(2)).await.unwrap();
    let (sql, state) = (&seen.plan.sql, &seen.state);
    let done = action::run(&*session, &path(&first), NodeKind::Table, empty, sql, state).await;
    done.unwrap();
    assert!(table(&session, &page(&first)).await.unwrap().is_empty());
    assert!(exists(&first).await);

    // Its definition is part of what was reviewed.
    let (drop, target) = (&Action::Drop, path(&first));
    let seen = action::review(&*session, &target, NodeKind::Table, drop).await;
    let sql = seen.unwrap().plan.sql;
    let stale = action::run(&*session, &target, NodeKind::Table, drop, &sql, "other");
    let stale = stale.await.unwrap_err().to_string();
    assert!(stale.contains("changed since"), "{stale}");

    run(&mut client, &insert(1)).await.unwrap();
    let rename = Action::Rename {
        name: second.clone(),
    };
    act(&first, NodeKind::Table, &rename).await.unwrap();
    assert!(!exists(&first).await && exists(&second).await);
    // The name is taken.
    run(&mut client, &insert(1)).await.unwrap();
    act(&first, NodeKind::Table, &rename).await.unwrap_err();
    assert!(exists(&first).await);

    let reader = self::session(port, true).await;
    for action in [
        &Action::Empty,
        &Action::Drop,
        &Action::Rename { name: view.clone() },
    ] {
        reader.act(&path(&second), action, "").await.unwrap_err();
    }
    assert_eq!(table(&session, &page(&second)).await.unwrap().len(), 1);

    for name in [&first, &second] {
        act(name, NodeKind::Table, &Action::Drop).await.unwrap();
        assert!(!exists(name).await);
        act(name, NodeKind::Table, &Action::Drop).await.unwrap_err();
    }
}

#[tokio::test]
async fn renames_empties_and_drops() {
    check_actions(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_8_renames_empties_and_drops() {
    check_actions(MONGODB_8).await;
}

#[tokio::test]
async fn mongodb_7_renames_empties_and_drops() {
    check_actions(MONGODB_7).await;
}

#[tokio::test]
async fn percona_renames_empties_and_drops() {
    check_actions(PERCONA).await;
}

/// Indexes and the validation rule, on a collection that is there, then on a new one.
/// What the server read is counted, and a unique index is never of no use.
async fn check_indexes(port: u16) {
    use rowdeo_core::{
        Part, PartKind,
        design::{Drafted, Sorted},
        indexes::{self, Counters, Fix, Why},
    };
    let writer = session(port, false).await;
    let reader = session(port, true).await;
    let name = format!("indexes_{}", std::process::id());
    let mut execution = writer.open().await.unwrap();
    let sql = format!("db.{name}.insertOne({{ a: 1 }})");
    run(&mut execution, &sql).await.unwrap();
    let mut order = rowdeo_testkit::order(&*writer, &path(&name)).await.unwrap();
    for (title, columns, unique) in [
        ("a", &["a"][..], false),
        ("ab", &["a", "b"], false),
        ("b", &["b"], false),
        ("c", &["c"], true),
        ("f", &["f"], false),
    ] {
        let mut now = Part::new(PartKind::Index);
        now.name = title.into();
        now.unique = unique;
        now.columns.extend(columns.iter().map(|&name| Sorted {
            name: name.into(),
            descending: false,
        }));
        order.draft.parts.push(Drafted { was: None, now });
    }
    let done = rowdeo_testkit::reshape(&MongoDriver, "mongodb", &*writer, &order).await;
    assert!(done.unwrap().1.error.is_none());
    let sql = format!("db.{name}.find({{ f: 1 }})");
    run(&mut execution, &sql).await.unwrap();
    let parent = path(&name)[..1].to_vec();
    let find = async || {
        let checked = indexes::check(reader.indexes(&parent).await.unwrap());
        assert!(matches!(checked.counters, Counters::Known { .. }));
        let own = checked.findings.into_iter().filter(|f| f.path[1] == name);
        own.collect::<Vec<_>>()
    };
    let found = find().await;
    let names: Vec<_> = found.iter().map(|finding| &*finding.name).collect();
    assert_eq!(names, ["a", "ab", "b"]);
    assert!(matches!(&found[0].why, Why::Repeats { other, .. } if other == "ab"));
    assert!(found[1..].iter().all(|finding| finding.why == Why::Unused));
    let since = found[1].since.as_ref().unwrap();
    assert!(since.len() == 23 && since.ends_with(" UTC"), "{since}");
    let fix = Fix::Drop { name: "a".into() };
    let work = indexes::plan(&*reader, None, &path(&name), fix)
        .await
        .unwrap();
    assert!(work.statements[0].contains("dropIndex"), "{work:?}");
    // Its rights do not go that far.
    let mut config = config(port, true);
    config.user = "reader".into();
    let reader = connect(&MongoDriver, "mongodb", config).await.unwrap();
    let checked = indexes::check(reader.indexes(&parent).await.unwrap());
    assert!(
        matches!(&checked.counters, Counters::Unknown { reason } if reason.contains("clusterMonitor"))
    );
    assert!(
        checked
            .findings
            .iter()
            .any(|f| f.path[1] == name && f.name == "a")
    );
    writer.act(&path(&name), &Action::Drop, "").await.unwrap();
}

async fn check_activity(port: u16) {
    let (session, reader) = (session(port, false).await, session(port, true).await);
    let busy = rowdeo_testkit::Busy {
        hold: &[],
        wait: &["db.ready.find({ $where: 'const NAME = 1; while (true) {}' })"],
    };
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_activity(&MongoDriver, "mongodb", sessions, busy).await;
}

#[tokio::test]
async fn shows_and_ends_what_runs() {
    check_activity(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_7_shows_and_ends_what_runs() {
    check_activity(MONGODB_7).await;
}

#[tokio::test]
async fn mongodb_8_shows_and_ends_what_runs() {
    check_activity(MONGODB_8).await;
}

#[tokio::test]
async fn percona_shows_and_ends_what_runs() {
    check_activity(PERCONA).await;
}

async fn check_access(port: u16) {
    rowdeo_testkit::check_access(rowdeo_testkit::Door {
        driver: &MongoDriver,
        product: "mongodb",
        config: config(port, false),
        place: Some("admin"),
        select: "db.contract.find()",
        table: &["demo", "contract"],
        role: Some(Who::new(AccountKind::Role, "read", Some("demo".into()))),
    })
    .await;
}

#[tokio::test]
async fn makes_and_drops_accounts() {
    check_access(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_7_makes_and_drops_accounts() {
    check_access(MONGODB_7).await;
}

#[tokio::test]
async fn mongodb_8_makes_and_drops_accounts() {
    check_access(MONGODB_8).await;
}

#[tokio::test]
async fn percona_makes_and_drops_accounts() {
    check_access(PERCONA).await;
}

/// Rowdeo cannot turn the profiler on. To see it count: `db.setProfilingLevel(2)` in `demo`.
async fn check_heaviest(port: u16) {
    let (session, reader) = (session(port, false).await, session(port, true).await);
    let found = reader.heaviest().await.unwrap();
    assert!(
        found
            .notes
            .iter()
            .any(|note| note.contains("setProfilingLevel"))
    );
    if found.statements.is_empty() {
        println!("no profiler on {port}");
        return;
    }
    let sql = "db.ready.find({ $where: 'const NAME = 1; sleep(2000); return true' })";
    let sessions = [&*session, &*reader];
    rowdeo_testkit::check_heaviest(&MongoDriver, "mongodb", sessions, &[], sql, None).await;
}

#[tokio::test]
async fn counts_the_heaviest_operations() {
    check_heaviest(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_7_counts_the_heaviest_operations() {
    check_heaviest(MONGODB_7).await;
}

#[tokio::test]
async fn checks_the_indexes() {
    check_indexes(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_7_checks_the_indexes() {
    check_indexes(MONGODB_7).await;
}

#[tokio::test]
async fn mongodb_8_checks_the_indexes() {
    check_indexes(MONGODB_8).await;
}

#[tokio::test]
async fn percona_checks_the_indexes() {
    check_indexes(PERCONA).await;
}

async fn check_structure(port: u16) {
    use rowdeo_core::{
        Action, Part, PartKind,
        design::{Draft, Drafted, Order, Sorted},
    };
    let session = session(port, false).await;
    let id = format!("st{}", std::process::id());
    let parents = [format!("{id}_a"), path("")[0].clone()];
    let index = |name: &str, columns: &[(&str, bool)], unique: bool| {
        let columns = columns.iter().map(|&(name, descending)| Sorted {
            name: name.into(),
            descending,
        });
        Part {
            name: name.into(),
            columns: columns.collect(),
            unique,
            ..Part::new(PartKind::Index)
        }
    };
    let rule = |text: &str| Part {
        expression: text.into(),
        ..Part::new(PartKind::Check)
    };
    let make = async |parent: &String, name: &str, parts: Vec<Part>| {
        let parts = parts.into_iter().map(|now| Drafted { was: None, now });
        let order = Order {
            path: vec![parent.clone(), format!("{name}_{id}")],
            create: true,
            draft: Draft {
                columns: vec![],
                parts: parts.collect(),
            },
            state: String::new(),
        };
        let done = rowdeo_testkit::reshape(&MongoDriver, "mongodb", &*session, &order).await;
        assert!(done.unwrap().1.error.is_none());
    };
    let both = [("a", false), ("b", true)];
    let first = vec![
        rule("{ a: { $gt: 0 } }"),
        index("same", &[("s", false)], false),
        index("ab", &both, false),
        index("one", &[("c", false)], true),
    ];
    make(&parents[0], "x", first).await;
    make(&parents[0], "y", vec![index("k", &[("k", false)], true)]).await;
    let second = vec![
        rule("{ a: { $gt: 1 } }"),
        index("another_name", &[("s", false)], false),
        index("ab", &[("a", false)], false),
        index("old", &[("o", false)], false),
    ];
    make(&parents[1], "x", second).await;
    let [source, target] = parents.each_ref().map(|parent| [parent.as_str()]);
    rowdeo_testkit::check_structure(
        &MongoDriver,
        "mongodb",
        [(&*session, &source), (&*session, &target)],
        [&[], &[], &[]],
        &[
            "x_$ ~check ",
            "x_$ ~index ab",
            "x_$ +index one",
            "x_$ -index old",
        ],
    )
    .await;
    for parent in &parents {
        for name in ["x", "y"] {
            let path = [parent.clone(), format!("{name}_{id}")];
            session.act(&path, &Action::Drop, "").await.unwrap();
        }
    }
}

#[tokio::test]
async fn compares_two_databases() {
    check_structure(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_7_compares_two_databases() {
    check_structure(MONGODB_7).await;
}

#[tokio::test]
async fn mongodb_8_compares_two_databases() {
    check_structure(MONGODB_8).await;
}

#[tokio::test]
async fn percona_compares_two_databases() {
    check_structure(PERCONA).await;
}

async fn check_design(port: u16) {
    use rowdeo_core::{
        PartKind,
        design::{self, Draft, Drafted, Order, Sorted},
    };
    let session = session(port, false).await;
    let name = |what: &str| format!("{what} é'\"` {}", std::process::id());
    let (first, second) = (name("shape"), name("made"));
    let quoted = |name: &str| format!("db.getCollection({})", serde_json::json!(name));
    let mut client = session.open().await.unwrap();
    let insert = format!("{}.insertOne({{ _id: 1, a: 1 }})", quoted(&first));
    run(&mut client, &insert).await.unwrap();
    let editor = MongoDriver.products()[0].capabilities.editor.as_ref();
    let editor = editor.unwrap();
    let order = async |name: &str| rowdeo_testkit::order(&*session, &path(name)).await.unwrap();
    let review = async |order: &Order| design::review(&MongoDriver, editor, &*session, order).await;
    let does = async |order: &Order| {
        let work = review(order).await.unwrap();
        // The history and the editor read them too.
        for statement in &work.statements {
            assert_eq!(MongoDriver.split(statement), [&**statement]);
        }
        let sql = &work.statements;
        design::run(&MongoDriver, editor, &*session, order, sql)
            .await
            .unwrap()
    };
    let part = |kind, name: &str, columns: &[&str]| {
        let mut part = design::Part::new(kind);
        part.name = name.into();
        part.columns = columns
            .iter()
            .map(|name| Sorted {
                name: (*name).into(),
                descending: *name == "b",
            })
            .collect();
        Drafted {
            was: None,
            now: part,
        }
    };
    let rule = |text: &str| {
        let mut rule = part(PartKind::Check, "", &[]);
        rule.now.expression = text.into();
        rule
    };

    // What the form cannot show stays as it is.
    let shown = order("checked").await.draft.parts;
    let shown: Vec<_> = shown
        .iter()
        .map(|part| (&*part.now.name, part.now.fixed.is_some()))
        .collect();
    assert_eq!(
        shown,
        [("", false), ("by name", false), ("note_text", true)]
    );
    rowdeo_testkit::order(&*session, &path("metrics"))
        .await
        .map(drop)
        .unwrap_err();
    let mut wanted = order(&first).await;
    assert!(wanted.draft.parts.is_empty());
    let nothing = review(&wanted).await.unwrap_err().to_string();
    assert_eq!(nothing, "Nothing changed.");
    wanted.draft.parts.push(rule("{ a: { $gt: 0 } }"));
    let mut unique = part(PartKind::Index, "", &["a", "b.c"]);
    unique.now.unique = true;
    wanted.draft.parts.push(unique);
    let done = does(&wanted).await;
    assert!(done.error.is_none() && done.count == 2, "{done:?}");
    let refused = format!("{}.insertOne({{ a: -1 }})", quoted(&first));
    run(&mut client, &refused).await.unwrap_err();

    let mut wanted = order(&first).await;
    let parts = &mut wanted.draft.parts;
    let own = parts
        .iter_mut()
        .find(|part| part.now.kind == PartKind::Check);
    own.unwrap().now.expression = "{ a: { $gte: 0 } }".into();
    let index = parts.iter().find(|part| part.now.name == "a_1_b.c_1");
    assert!(index.unwrap().now.unique);
    let done = does(&wanted).await;
    assert!(done.error.is_none(), "{done:?}");

    // What was done before an error stays, and is counted.
    run(
        &mut client,
        &format!("{}.insertOne({{ _id: 2, a: 3, d: 1 }})", quoted(&first)),
    )
    .await
    .unwrap();
    run(
        &mut client,
        &format!("{}.insertOne({{ _id: 3, a: 4, d: 1 }})", quoted(&first)),
    )
    .await
    .ok();
    let mut wanted = order(&first).await;
    wanted
        .draft
        .parts
        .retain(|part| part.now.kind != PartKind::Check);
    let mut unique = part(PartKind::Index, "only", &["d"]);
    unique.now.unique = true;
    wanted.draft.parts.push(unique);
    let work = review(&wanted).await.unwrap();
    assert!(!work.all_or_nothing);
    let done = does(&wanted).await;
    assert!(done.error.is_some() && done.count == 1, "{done:?}");
    let left = order(&first).await.draft.parts;
    assert!(left.iter().all(|part| part.now.kind != PartKind::Check));

    for bad in ["{}", "{ a: 1 }) db.x.drop(", "1", "{ a: { $nope: 1 } }"] {
        let mut wanted = order(&first).await;
        wanted.draft.parts.push(rule(bad));
        match review(&wanted).await {
            Err(_) => {}
            // Only the server knows its operators.
            Ok(_) => assert!(does(&wanted).await.error.is_some(), "{bad}"),
        }
    }

    // A guarded connection refuses.
    let mut wanted = order(&first).await;
    wanted.draft.parts.push(part(PartKind::Index, "no", &["b"]));
    let work = review(&wanted).await.unwrap();
    let reader = self::session(port, true).await;
    let done = design::run(&MongoDriver, editor, &*reader, &wanted, &work.statements).await;
    assert!(done.unwrap().error.is_some());
    assert_eq!(order(&first).await.state, wanted.state);

    let wanted = Order {
        path: path(&second),
        create: true,
        draft: Draft {
            columns: vec![],
            parts: vec![
                rule("{ a: { $type: \"int\" } }"),
                part(PartKind::Index, "both", &["a", "b"]),
            ],
        },
        state: String::new(),
    };
    let done = does(&wanted).await;
    assert!(done.error.is_none() && done.count == 2, "{done:?}");
    let made = order(&second).await.draft.parts;
    assert_eq!(
        made[1]
            .now
            .columns
            .iter()
            .map(|c| c.descending)
            .collect::<Vec<_>>(),
        [false, true]
    );
    review(&wanted).await.unwrap_err();
    for name in [&first, &second] {
        session.act(&path(name), &Action::Drop, "").await.unwrap();
    }
}

#[tokio::test]
async fn changes_and_makes_collections() {
    check_design(REPLICA_SET).await;
}

#[tokio::test]
async fn mongodb_8_changes_and_makes_collections() {
    check_design(MONGODB_8).await;
}

#[tokio::test]
async fn mongodb_7_changes_and_makes_collections() {
    check_design(MONGODB_7).await;
}

#[tokio::test]
async fn percona_changes_and_makes_collections() {
    check_design(PERCONA).await;
}
