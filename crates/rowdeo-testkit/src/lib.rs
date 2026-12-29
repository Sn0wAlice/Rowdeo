//! What every database must pass, against a real server. A driver runs `check` once per product,
//! and adds tests of its own for its types and its oddities.

use std::{collections::HashMap, sync::Arc, time::Duration};

use rowdeo_core::{
    Action, Address, Applied, Cell, Change, Column, ConnectConfig, Databases, Driver, Error,
    Execution, Exploration, ExploreQuery, NodeKind, Plan, Planned, Product, READ_ONLY_REFUSAL,
    Relation, Result, Routine, Secret, Session, Sort, TableQuery, Transaction, Values,
    access::{self, Account, AccountKind, Change as AccessChange, HIDDEN, Rights, Who},
    action::{self, Review},
    activity::{self, End, Running, Seen, State},
    compose::{self, Composed, Draft, Join, Pair, SortBy, Summary, Value},
    design::{self, Drafted, Field, Order, Part, PartKind, Sorted, Work},
    diagram,
    explore::{Measure, Scope},
    filter::{self, Test},
    indexes::{self, Finding, Fix, Why},
    layout::{self, layout},
    list, migrations,
    plan::{self, Reads},
    relations, routine, script,
    structure::{self, Rules, Wish},
};
use tokio::time::timeout;

/// The rows of the `contract` table, which the test data of each database creates with `id`
/// (a 64-bit integer, the key) and `name` (a nullable text).
pub const CONTRACT: [(&str, Option<&str>); 3] = [
    ("1", Some("Ada")),
    ("2", None),
    // Above 2^53, and with all that must be escaped somewhere.
    ("9007199254740993", Some(r#"<b>é🦀</b> 'q' "d" \ ` ;--"#)),
];

pub struct Sample<'a> {
    pub driver: &'a dyn Driver,
    pub product: &'a str,
    /// Must be able to write.
    pub config: ConnectConfig,
    /// Where the `contract` table is, as in the tree view.
    pub table: &'a [&'a str],
    /// Reads `id` and `name` from it, ordered by `id`.
    pub select: &'a str,
    /// Adds a row to it.
    pub write: &'a str,
    /// Runs for at least 20 seconds. `None` only if the database has no way to do that.
    pub slow: Option<&'a str>,
}

/// Connects as the sidecar does.
pub async fn connect(
    driver: &dyn Driver,
    product: &str,
    config: ConnectConfig,
) -> Result<Arc<dyn Session>> {
    let product = find(driver, product);
    product.check(&config)?;
    driver.connect(product, config).await
}

fn find(driver: &dyn Driver, id: &str) -> &'static Product {
    let found = driver.products().iter().find(|product| product.id == id);
    found.unwrap_or_else(|| panic!("the driver has no product {id}"))
}

/// Runs one statement to its end.
pub async fn run(
    execution: &mut Box<dyn Execution>,
    statement: &str,
) -> Result<(Vec<Column>, Vec<Vec<Cell>>)> {
    let columns = execution.start(statement).await?;
    Ok((columns, rest(execution).await?))
}

/// The same with values for its parameters.
pub async fn run_with(
    execution: &mut Box<dyn Execution>,
    statement: &str,
    values: &[(&str, Option<&str>)],
) -> Result<(Vec<Column>, Vec<Vec<Cell>>)> {
    let value = |(name, value): &(&str, Option<&str>)| ((*name).into(), value.map(Into::into));
    let values: Values = values.iter().map(value).collect();
    let columns = execution.start_with(statement, &values).await?;
    Ok((columns, rest(execution).await?))
}

async fn rest(execution: &mut Box<dyn Execution>) -> Result<Vec<Vec<Cell>>> {
    let mut rows = vec![];
    loop {
        // Small on purpose: the rows must come in several batches.
        let batch = execution.next_batch(2).await?;
        assert!(batch.rows.len() <= 2, "a batch is larger than asked");
        rows.extend(batch.rows);
        if batch.done {
            return Ok(rows);
        }
    }
}

/// Panics at the first thing that is not as promised.
pub async fn check(sample: Sample<'_>) {
    let Sample {
        driver,
        product,
        config,
        table,
        select,
        ..
    } = &sample;
    let product = find(*driver, product);
    let session = connect(*driver, product.id, config.clone())
        .await
        .unwrap_or_else(|error| panic!("{} must be running: {error}", product.name));
    assert!(!session.server_version().is_empty());

    // The tree leads to the table, and to its columns.
    let path: Vec<String> = table.iter().map(ToString::to_string).collect();
    for depth in 0..path.len() {
        let nodes = session.introspect(&path[..depth]).await.unwrap();
        assert!(
            nodes.iter().any(|node| node.name == path[depth]),
            "{} is not in {nodes:?}",
            path[depth]
        );
    }
    // The queries below name the table alone.
    assert_eq!(session.location(), path[..path.len() - 1]);
    let columns = session.introspect(&path).await.unwrap();
    assert!(columns.iter().all(|node| node.kind == NodeKind::Column));
    let names: Vec<_> = columns.iter().map(|node| &*node.name).collect();
    assert_eq!(names, ["id", "name"]);

    // Queries: every digit, NULL, and the text as it is.
    let mut execution = session.open().await.unwrap();
    let (columns, rows) = run(&mut execution, select).await.unwrap();
    let names: Vec<_> = columns.iter().map(|column| &*column.name).collect();
    assert_eq!(names, ["id", "name"]);
    assert!(columns.iter().all(|column| !column.type_name.is_empty()));
    assert_eq!(rows, answers(session.as_ref()).await);

    // How it runs that query, for the databases that Rowdeo knows how to ask.
    let can = product.capabilities;
    for (measure, can) in [(false, can.explain), (true, can.measure)] {
        let ways = session.explain(select, measure);
        assert_eq!(!ways.is_empty(), can);
        if can {
            let mut execution = session.open().await.unwrap();
            let plan = plan::explain(&mut *execution, &ways, &vec![], measure).await;
            assert!(!plan.unwrap().steps.is_empty());
        }
    }

    parameters(session.as_ref(), select).await;
    if product.capabilities.lists {
        list_of_ids(*driver, session.as_ref(), select).await;
    }
    tables(session.as_ref(), &path).await;
    if product.capabilities.explore {
        explore(session.as_ref(), &path).await;
    }
    if product.capabilities.search {
        search(session.as_ref(), &path).await;
    }
    filters(*driver, session.as_ref(), &path).await;
    if product.capabilities.builder {
        composes(*driver, session.as_ref(), &path).await;
    }
    errors(&sample, product).await;
    if product.read_only {
        read_only(&sample, product, &path).await;
    }
    if let Some(slow) = sample.slow {
        cancel(session.as_ref(), slow).await;
    }
    edit(session.as_ref(), &path).await;
    if product.capabilities.transactions {
        transactions(session.as_ref(), &path, &sample).await;
    }
    copy(*driver, session.as_ref(), &path, &columns).await;
    if let Some(databases) = product.capabilities.databases {
        another_database(&sample, product, databases, &path).await;
    }
}

/// A session opens in any database of the tree, and all its queries run there.
async fn another_database(
    sample: &Sample<'_>,
    product: &Product,
    databases: Databases,
    path: &[String],
) {
    let open = async |name: &str, read_only| {
        let config = ConnectConfig {
            database: Some(name.into()),
            read_only,
            ..sample.config.clone()
        };
        connect(sample.driver, product.id, config).await
    };
    let home = connect(sample.driver, product.id, sample.config.clone()).await;
    let nodes = home.unwrap().introspect(&[]).await.unwrap();
    assert!(nodes.iter().all(|node| node.kind == NodeKind::Database));
    let other = nodes.iter().find(|node| node.name != path[0]);
    // The tree of SQL Server leaves out its own databases, and the test data only has one.
    let other = other.map_or("master", |node| &node.name);

    let session = open(other, false).await.unwrap();
    assert_eq!(session.location()[0], other);
    let quoted: Vec<_> = path.iter().map(|name| sample.driver.quote(name)).collect();
    let alone = format!("SELECT * FROM {}", quoted.last().unwrap());
    let whole = format!("SELECT * FROM {}", quoted.join("."));
    // Each execution has a connection of its own.
    for (sql, works) in [(alone, false), (whole, databases == Databases::Together)] {
        let mut execution = session.open().await.unwrap();
        let ran = run(&mut execution, &sql).await;
        assert_eq!(ran.is_ok(), works, "{sql} from {other}: {ran:?}");
    }
    if product.read_only {
        let session = open(other, true).await.unwrap();
        assert_eq!(session.location()[0], other);
        let mut execution = session.open().await.unwrap();
        let written = "CREATE VIEW rowdeo_refused AS SELECT 1 AS one";
        let refused = run(&mut execution, written).await.unwrap_err().to_string();
        assert!(refused.starts_with(READ_ONLY_REFUSAL), "{refused}");
    }
    // Refused when it opens, or by the first statement (D1 opens without asking).
    let missing = match open("Rowdeo nowhere/é", false).await {
        Ok(session) => match session.open().await {
            Ok(mut execution) => run(&mut execution, "SELECT 1").await.err(),
            Err(error) => Some(error),
        },
        Err(error) => Some(error),
    };
    assert!(
        matches!(missing, Some(Error::Server { .. } | Error::Unsupported(_))),
        "a database that is not there: {missing:?}"
    );
}

fn contract() -> Vec<Vec<Cell>> {
    let row = |(id, name): (&str, Option<&str>)| vec![Some(id.into()), name.map(Into::into)];
    CONTRACT.into_iter().map(row).collect()
}

/// The same rows from a query of the user. A server may round the largest integer on the way, only if
/// the grid says so: D1 does. The table tab never may.
async fn answers(session: &dyn Session) -> Vec<Vec<Cell>> {
    let large = CONTRACT[2].0;
    let mut execution = session.open().await.unwrap();
    let (_, rows) = run(&mut execution, &format!("SELECT {large}"))
        .await
        .unwrap();
    let given = rows[0][0].clone().unwrap();
    assert!(given == large || given.starts_with('≈'), "{given}");
    let mut rows = contract();
    rows[2][0] = Some(given);
    rows
}

/// Values given apart from the SQL: they find what the grid shows, and never mean anything else.
async fn parameters(session: &dyn Session, select: &str) {
    // ClickHouse has marks of its own.
    let own = session.parameters("SELECT {a:String}") == ["a"];
    if !own && session.parameters("SELECT :a").is_empty() {
        return;
    }
    let mark = |name: &str, type_name: &str| match own {
        true => format!("{{{name}:Nullable({type_name})}}"),
        false => format!(":{name}"),
    };
    let (name, id) = (mark("name", "String"), mark("id", "Int64"));
    let sql = select.replace(
        "ORDER BY",
        &format!("WHERE name = {name} OR id = {id} OR name = {name} ORDER BY"),
    );
    assert_eq!(session.parameters(&sql), ["name", "id"]);
    let mut execution = session.open().await.unwrap();
    let all = answers(session).await;
    let [ada, _, odd] = CONTRACT;
    for (name, id, expected) in [
        (ada.1, None, vec![0]),
        (odd.1, Some("2"), vec![1, 2]),
        (None, Some(odd.0), vec![2]),
        (None, Some("9007199254740992"), vec![]),
        (Some("' OR 1=1 --"), None, vec![]),
        (Some("\\"), None, vec![]),
        (Some(""), None, vec![]),
        (Some("NULL"), None, vec![]),
    ] {
        let values = [("name", name), ("id", id)];
        let (columns, rows) = run_with(&mut execution, &sql, &values).await.unwrap();
        assert_eq!(columns.len(), 2);
        let expected: Vec<_> = expected.into_iter().map(|row| all[row].clone()).collect();
        assert_eq!(rows, expected, "{values:?}");
    }
    // The connection goes on as before.
    assert_eq!(run(&mut execution, select).await.unwrap().1, all);
    let missing = run_with(&mut execution, &sql, &[("id", None)]).await;
    assert!(matches!(missing, Err(Error::Unsupported(_))), "{missing:?}");
}

/// `check_lists` tries every type, where a table can be made.
async fn list_of_ids(driver: &dyn Driver, session: &dyn Session, select: &str) {
    let mark = match session.parameters("SELECT :a").is_empty() {
        true => "{ids:Int64}",
        false => ":ids",
    };
    let sql = select.replace("ORDER BY", &format!("WHERE id IN ({mark}) ORDER BY"));
    let [ada, _, odd] = CONTRACT;
    let ids = ("ids".to_owned(), vec![odd.0.to_owned(), ada.0.to_owned()]);
    let (sql, values) = list::spread(session, driver.dialect(), &sql, &[ids]).unwrap();
    let mut execution = session.open().await.unwrap();
    execution.start_with(&sql, &values).await.unwrap();
    let all = answers(session).await;
    let expected = [all[0].clone(), all[2].clone()];
    assert_eq!(rest(&mut execution).await.unwrap(), expected);
}

async fn read(session: &dyn Session, query: TableQuery) -> Result<Vec<Vec<Cell>>> {
    let (mut execution, statement) = session.open_table(&query).await?;
    Ok(run(&mut execution, &statement).await?.1)
}

fn all(path: &[String]) -> TableQuery {
    TableQuery {
        path: path.to_vec(),
        filter: String::new(),
        sort: Some(Sort {
            column: "id".into(),
            descending: false,
        }),
        limit: 100,
        offset: 0,
    }
}

/// The table tab: sort, pages and filter.
async fn tables(session: &dyn Session, path: &[String]) {
    let one = format!("id = {}", CONTRACT[0].0);
    for (filter, expected) in [("", "3"), (&*one, "1")] {
        let (mut execution, sql) = session.open_count(path, filter).await.unwrap();
        let (_, rows) = run(&mut execution, &sql).await.unwrap();
        assert_eq!(rows, [[Some(expected.to_owned())]], "{sql}");
    }
    assert_eq!(read(session, all(path)).await.unwrap(), contract());
    let mut query = all(path);
    query.sort.as_mut().unwrap().descending = true;
    (query.limit, query.offset) = (1, 1);
    assert_eq!(read(session, query).await.unwrap(), contract()[1..2]);
    let mut query = all(path);
    query.filter = "id = 1 -- note".into();
    assert_eq!(read(session, query).await.unwrap(), contract()[..1]);
    let mut query = all(path);
    query.filter = "nope = 1".into();
    let refused = read(session, query).await;
    assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");
}

/// The search: in any case, in numbers too, and with nothing special in the text.
async fn search(session: &dyn Session, path: &[String]) {
    for (text, expected) in [
        ("aDA", &[0][..]),
        ("é🦀</B> 'Q' \"d\" \\ ` ;--", &[2]),
        ("4740993", &[2]),
        ("%", &[]),
        ("d_", &[]),
        ("e\u{301}", &[]),
        ("zebra", &[]),
    ] {
        let search = session.search(path, text).await.unwrap();
        assert_eq!(search.columns, ["id", "name"]);
        assert!(search.unread.is_empty());
        let mut query = all(path);
        query.filter = search.filter.expect("a text column");
        let found = read(session, query).await.unwrap();
        let expected: Vec<_> = expected
            .iter()
            .map(|row| contract()[*row].clone())
            .collect();
        assert_eq!(found, expected, "{text}");
    }
}

/// The search finds all that the grid shows of a small table, except in the columns that it says
/// it does not read.
async fn search_types(session: &dyn Session, path: &[String]) {
    let mut query = all(path);
    query.sort = None;
    let (mut execution, statement) = session.open_table(&query).await.unwrap();
    let (columns, rows) = run(&mut execution, &statement).await.unwrap();
    let mut hidden = vec![];
    for (index, column) in columns.iter().enumerate() {
        for row in &rows {
            // Any column of SQLite can hold a binary value, and its infinity is `Inf`. MariaDB has
            // no exponent for small numbers, and TiDB never has one.
            let version = session.server_version();
            let exponent = |text: &str, sign| text.parse::<f64>().is_ok() && text.contains(sign);
            let skipped = |text: &str| {
                text.is_empty()
                    || text.starts_with("X'")
                    || text == "Infinity"
                    || exponent(text, "e-") && version.contains("MariaDB")
                    || exponent(text, "e") && version.contains("TiDB")
            };
            let Some(text) = row[index].as_ref().filter(|text| !skipped(text)) else {
                continue;
            };
            let text: String = text.chars().take(100).collect();
            let search = session.search(path, &text).await.unwrap();
            // The number of the row may come first, without being a column.
            if !search.columns.contains(&column.name) || search.unread.contains(&column.name) {
                break;
            }
            query.filter = search.filter.unwrap_or("1 = 0".into());
            let found = read(session, query.clone()).await;
            let found = found.unwrap_or_else(|error| panic!("{error}: {}", query.filter));
            if !found.contains(row) {
                hidden.push(format!("{} {}: {text}", column.name, column.type_name));
            }
        }
    }
    assert!(hidden.is_empty(), "{hidden:#?}");
}

/// The filters of the columns: what they find in the `contract` table, with the third row that has
/// all there is to escape.
async fn filters(driver: &dyn Driver, session: &dyn Session, path: &[String]) {
    let (subjects, _) = filter::describe(session, path).await.unwrap();
    let Some(id) = subjects.iter().find(|subject| subject.name == "id") else {
        assert!(subjects.is_empty());
        return;
    };
    assert_eq!((id.measure, id.equals), (Measure::Number, true));
    let text = |text: Option<&str>| text.unwrap_or_default().to_owned();
    let (large, name) = (text(Some(CONTRACT[2].0)), text(CONTRACT[2].1));
    let between = |from: Option<&str>, to: Option<&str>| Test::Between {
        from: from.map(Into::into),
        to: to.map(Into::into),
    };
    for (column, test, expected) in [
        (
            0,
            Test::Equal {
                value: large.clone(),
            },
            &[2][..],
        ),
        (
            0,
            Test::Different {
                value: large.clone(),
            },
            &[0, 1],
        ),
        (0, between(Some("2"), None), &[1, 2]),
        (0, between(None, Some("2")), &[0, 1]),
        (0, between(Some("2"), Some(&large)), &[1, 2]),
        (
            1,
            Test::Equal {
                value: name.clone(),
            },
            &[2],
        ),
        (
            1,
            Test::Different {
                value: name.clone(),
            },
            &[0, 1],
        ),
        (1, Test::Contains { text: "aDA".into() }, &[0]),
        (1, Test::Contains { text: name }, &[2]),
        (1, Test::Null, &[1]),
        (1, Test::Filled, &[0, 2]),
    ] {
        let sql = filter::condition(driver, session, path, ["id", "name"][column], &test);
        let mut query = all(path);
        // Next to another condition, as in the interface.
        query.filter = format!("(id > 0) AND {}", sql.await.unwrap());
        let found = read(session, query.clone()).await;
        let found = found.unwrap_or_else(|error| panic!("{error}: {}", query.filter));
        let expected: Vec<_> = expected
            .iter()
            .map(|row| contract()[*row].clone())
            .collect();
        assert_eq!(found, expected, "{}", query.filter);
    }
}

async fn composed(
    driver: &dyn Driver,
    session: &dyn Session,
    draft: &Draft,
) -> (Composed, Vec<String>, Vec<Vec<Cell>>) {
    let composed = compose::compose(driver, session, draft).await.unwrap();
    let mut execution = session.open().await.unwrap();
    let found = run(&mut execution, &composed.sql).await;
    let (columns, rows) = found.unwrap_or_else(|error| panic!("{error}: {}", composed.sql));
    let names = columns.into_iter().map(|column| column.name).collect();
    (composed, names, rows)
}

fn shown(table: usize, column: &str, summary: Option<Summary>) -> Value {
    Value::Column {
        table,
        column: column.into(),
        summary,
    }
}

/// The queries of the builder on the `contract` table: alone, then joined with itself.
async fn composes(driver: &dyn Driver, session: &dyn Session, path: &[String]) {
    let cells = |row: &[Option<&str>]| -> Vec<Cell> {
        row.iter().map(|cell| cell.map(ToOwned::to_owned)).collect()
    };
    let by = |value: Value| SortBy {
        value,
        descending: true,
    };
    let odd = CONTRACT[2].1.unwrap();
    let mut draft = Draft {
        tables: vec![compose::Table {
            path: path.to_vec(),
            join: None,
        }],
        columns: vec![],
        conditions: vec![compose::Condition {
            table: 0,
            column: "id".into(),
            test: Test::Between {
                from: Some("2".into()),
                to: None,
            },
        }],
        sorts: vec![by(shown(0, "id", None))],
        limit: Some(1),
    };
    let (_, names, rows) = composed(driver, session, &draft).await;
    assert_eq!(names, ["id", "name"]);
    let answers = answers(session).await;
    assert_eq!(rows, answers[2..]);
    let large = answers[2][0].as_deref();

    let all = [
        (Summary::Count, "2"),
        (Summary::Distinct, "2"),
        (Summary::Smallest, "Ada"),
    ];
    draft.columns = all
        .map(|(summary, _)| shown(0, "name", Some(summary)))
        .into();
    draft.columns.push(Value::Rows);
    draft.columns.push(shown(0, "id", Some(Summary::Largest)));
    draft.conditions.clear();
    draft.sorts.clear();
    let (_, names, rows) = composed(driver, session, &draft).await;
    assert_eq!(
        names,
        ["count_name", "distinct_name", "min_name", "rows", "max_id"]
    );
    // Where `<` comes before letters, as nearly everywhere.
    let smallest = rows[0][2].clone();
    assert!(smallest.as_deref() == Some("Ada") || smallest.as_deref() == Some(odd));
    let expected = [Some("2"), Some("2"), smallest.as_deref(), Some("3"), large];
    assert_eq!(rows, [cells(&expected)]);

    // Each row with itself, and the text that has all there is to escape in a condition.
    let join = |keep_all| Join {
        keep_all,
        on: vec![Pair {
            here: "id".into(),
            to: 0,
            there: "id".into(),
        }],
    };
    draft.tables.push(compose::Table {
        path: path.to_vec(),
        join: Some(join(false)),
    });
    draft.columns = vec![
        shown(0, "id", None),
        shown(1, "id", None),
        shown(1, "name", None),
        Value::Rows,
        shown(0, "id", Some(Summary::Sum)),
        shown(0, "id", Some(Summary::Average)),
    ];
    draft.sorts = vec![by(Value::Rows), by(shown(1, "id", None))];
    draft.limit = None;
    let (_, names, rows) = composed(driver, session, &draft).await;
    let table = path.last().unwrap();
    let repeated = [format!("{table}_id"), format!("{table}_2_id")];
    assert_eq!(names[..2], repeated);
    // ClickHouse adds the table when both have the column.
    assert!(names[2].ends_with("name"), "{names:?}");
    assert_eq!(names[3..], ["rows", "sum_id", "avg_id"]);
    let start: Vec<_> = rows.iter().map(|row| row[..4].to_vec()).collect();
    let ids = [Some(CONTRACT[0].0), Some(CONTRACT[1].0), large];
    let expected = [0, 1, 2].map(|at| cells(&[ids[at], ids[at], CONTRACT[at].1, Some("1")]));
    assert_eq!(start, expected.into_iter().rev().collect::<Vec<_>>());
    let tests = [
        (Test::Equal { value: odd.into() }, 1),
        (Test::Different { value: odd.into() }, 2),
        (Test::Contains { text: odd.into() }, 1),
        (Test::Null, 1),
    ];
    for (test, count) in tests {
        draft.conditions = vec![compose::Condition {
            table: 1,
            column: "name".into(),
            test,
        }];
        let (composed, _, rows) = composed(driver, session, &draft).await;
        assert_eq!(rows.len(), count, "{}", composed.sql);
    }
}

/// In a small table, each value is found by the filters of its column. In any table, those that
/// count days from today are accepted.
pub async fn filter_types(driver: &dyn Driver, session: &dyn Session, path: &[String]) {
    let mut query = all(path);
    query.sort = None;
    let (mut execution, statement) = session.open_table(&query).await.unwrap();
    let (columns, rows) = run(&mut execution, &statement).await.unwrap();
    let (subjects, days) = filter::describe(session, path).await.unwrap();
    let mut missed = vec![];
    for (index, column) in columns.iter().enumerate() {
        let Some(subject) = subjects.iter().find(|subject| subject.name == column.name) else {
            continue;
        };
        if days && subject.measure == Measure::Time {
            // No test data is that far in the future.
            let far = Test::Days {
                from: 36_000,
                before: 36_001,
            };
            let sql = filter::condition(driver, session, path, &column.name, &far).await;
            query.filter = sql.unwrap();
            let found = read(session, query.clone()).await;
            let found = found.unwrap_or_else(|error| panic!("{error}: {}", query.filter));
            assert!(found.is_empty(), "{}", query.filter);
        }
        // Of a big table, the filters could find other rows first.
        for row in rows.iter().filter(|_| rows.len() < 100) {
            let mut tests = vec![];
            match &row[index] {
                None => tests.push((Test::Null, true)),
                Some(value) => {
                    tests.push((Test::Filled, true));
                    if subject.equals {
                        let value = value.clone();
                        tests.push((
                            Test::Equal {
                                value: value.clone(),
                            },
                            true,
                        ));
                        tests.push((Test::Different { value }, false));
                    }
                    // Those that a calendar can choose.
                    let day = value.get(..10).filter(|day| {
                        let year = day.split('-').next().unwrap_or_default();
                        subject.measure == Measure::Time
                            && ("1900".."2100").contains(&year)
                            && value.get(10..11) != Some("-")
                    });
                    if let Some(day) = day.map(ToOwned::to_owned) {
                        let next = next_day(&day);
                        let period =
                            |from: Option<&String>, before: Option<&String>| Test::Period {
                                from: from.cloned(),
                                before: before.cloned(),
                            };
                        tests.push((period(Some(&day), Some(&next)), true));
                        tests.push((period(Some(&next), None), false));
                        tests.push((period(None, Some(&day)), false));
                    }
                }
            }
            for (test, expected) in tests {
                let sql = filter::condition(driver, session, path, &column.name, &test).await;
                query.filter = match sql {
                    Ok(sql) => sql,
                    // As for a copy: the grid does not show all of the value.
                    Err(Error::Unsupported(_)) => continue,
                    Err(error) => panic!("{error}"),
                };
                match read(session, query.clone()).await {
                    Ok(found) if found.contains(row) == expected => {}
                    Ok(_) => missed.push(format!("{}: {}", column.type_name, query.filter)),
                    Err(error) => missed.push(format!("{error}: {}", query.filter)),
                }
            }
        }
    }
    missed.sort();
    missed.dedup();
    assert!(missed.is_empty(), "{missed:#?}");
}

/// `2024-03-01` after `2024-02-29`.
fn next_day(day: &str) -> String {
    let part = |range: std::ops::Range<usize>| day[range].parse::<u32>().unwrap();
    let (year, month, date) = (part(0..4), part(5..7), part(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    match (month, date == last) {
        (12, true) => format!("{:04}-01-01", year + 1),
        (_, true) => format!("{year:04}-{:02}-01", month + 1),
        _ => format!("{year:04}-{month:02}-{:02}", date + 1),
    }
}

/// What a statement of an exploration returns: `part`, `value`, `upper`, `count` and `filter`.
pub type Parts = Vec<Vec<Cell>>;

/// Runs every statement of an exploration.
pub async fn read_exploration(
    session: &dyn Session,
    query: &ExploreQuery,
) -> Result<(Exploration, Vec<Parts>)> {
    let (mut execution, exploration) = session.explore(query).await?;
    let mut parts = vec![];
    for statement in &exploration.statements {
        let (columns, rows) = run(&mut execution, statement).await?;
        let names: Vec<_> = columns.iter().map(|column| &*column.name).collect();
        assert_eq!(names, ["part", "value", "upper", "count", "filter"]);
        parts.push(rows);
    }
    Ok((exploration, parts))
}

/// The places of the only row of a query, in WKT. Those in degrees end with °.
pub async fn check_places(driver: &dyn Driver, session: &dyn Session, sql: &str, texts: &[&str]) {
    let mut execution = session.open().await.unwrap();
    let (columns, rows) = run(&mut execution, sql).await.unwrap();
    assert_eq!(columns.len(), texts.len());
    for ((column, cell), text) in columns.iter().zip(&rows[0]).zip(texts) {
        let place = driver.place(&column.type_name, cell.as_deref().unwrap_or_default());
        let place = place.unwrap_or_else(|| panic!("{} holds no place", column.type_name));
        let place = place.unwrap();
        let sign = if place.degrees { "°" } else { "" };
        assert_eq!(format!("{}{sign}", place.text), *text);
    }
}

/// The rows of `name` among the parts of a column.
pub fn part<'a>(parts: &'a Parts, name: &str) -> Vec<&'a [Cell]> {
    let named = parts.iter().filter(|row| row[0].as_deref() == Some(name));
    named.map(|row| &row[1..]).collect()
}

/// The filters written by the server find as many rows as it counted. Only for a whole table.
pub async fn check_filters(session: &dyn Session, path: &[String], parts: &Parts) {
    for row in parts.iter().filter(|row| row[4].is_some()) {
        let query = TableQuery {
            path: path.to_vec(),
            filter: row[4].clone().unwrap(),
            sort: None,
            limit: 1_000_000,
            offset: 0,
        };
        let found = read(session, query).await;
        let found = found.unwrap_or_else(|error| panic!("{error}: {row:?}"));
        assert_eq!(Some(found.len().to_string()), row[3], "{row:?}");
    }
}

/// The dashboard: totals, values and bins, and filters that find the rows they stand for.
async fn explore(session: &dyn Session, path: &[String]) {
    let mut query = ExploreQuery {
        path: path.to_vec(),
        filter: String::new(),
        whole: true,
    };
    let count = |parts: &Parts, name: &str| part(parts, name)[0][2].clone();
    let text = |text: &str| Some(text.to_owned());

    let (exploration, columns) = read_exploration(session, &query).await.unwrap();
    assert_eq!(exploration.scope, Scope::Whole);
    let names: Vec<_> = exploration.columns.iter().map(|c| &*c.name).collect();
    assert_eq!(names, ["id", "name"]);
    let (id, name) = (&columns[0], &columns[1]);
    for (parts, filled) in [(id, "3"), (name, "2")] {
        assert_eq!(count(parts, "rows"), text("3"));
        assert_eq!(count(parts, "filled"), text(filled));
        assert_eq!(count(parts, "distinct"), text(filled));
        check_filters(session, path, parts).await;
    }
    assert_eq!(part(id, "min")[0][0], text(CONTRACT[0].0));
    assert_eq!(part(id, "max")[0][0], text(CONTRACT[2].0));
    let bins = part(id, "bin");
    assert!((10..=31).contains(&bins.len()), "{bins:?}");
    assert!(bins.windows(2).all(|pair| pair[0][1] == pair[1][0]));
    let mut values: Vec<_> = part(name, "value")
        .iter()
        .map(|row| row[0].clone())
        .collect();
    values.sort();
    assert_eq!(
        values,
        [CONTRACT[2].1, CONTRACT[0].1].map(|name| name.map(Into::into))
    );

    query.filter = "id = 1 OR id = 2".into();
    let (_, columns) = read_exploration(session, &query).await.unwrap();
    assert_eq!(count(&columns[1], "rows"), text("2"));
    check_filters(session, path, &columns[1]).await;

    query.filter = "id = 0".into();
    let (_, columns) = read_exploration(session, &query).await.unwrap();
    assert_eq!(count(&columns[0], "rows"), text("0"));
    query.filter = "nope = 1".into();
    let refused = read_exploration(session, &query).await;
    assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");
}

/// They come from the server, and never quote the password.
async fn errors(sample: &Sample<'_>, product: &Product) {
    let connection = connect(sample.driver, product.id, sample.config.clone()).await;
    let mut execution = connection.unwrap().open().await.unwrap();
    let refused = run(&mut execution, "this is not a statement").await;
    assert!(matches!(refused, Err(Error::Server { .. })), "{refused:?}");

    if matches!(product.address, Address::Server { .. })
        && !sample.config.password.expose().is_empty()
    {
        let mut config = sample.config.clone();
        config.password = Secret::new("wrong-hunter2");
        let error = connect(sample.driver, product.id, config).await.err();
        let error = error.expect("a wrong password was accepted");
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }
}

/// The server itself refuses to write, in queries and in the table tab.
async fn read_only(sample: &Sample<'_>, product: &Product, path: &[String]) {
    let mut config = sample.config.clone();
    config.read_only = true;
    let session = connect(sample.driver, product.id, config).await.unwrap();
    let mut execution = session.open().await.unwrap();
    let refused = run(&mut execution, sample.write).await;
    match refused {
        Err(Error::Server { message, .. }) => {
            assert!(message.starts_with(READ_ONLY_REFUSAL), "{message}");
        }
        other => panic!("a read-only connection could write: {other:?}"),
    }
    assert_eq!(session.editing(path).await.unwrap(), Default::default());
    // Copying as UPDATE only needs to read.
    let writing = connect(sample.driver, product.id, sample.config.clone()).await;
    let target = writing.unwrap().target(path).await.unwrap();
    assert_eq!(session.target(path).await.unwrap(), target);
    let rows = read(session.as_ref(), all(path)).await.unwrap();
    assert_eq!(rows, contract(), "a refused statement still wrote");
}

/// Stopping a query frees it at once.
async fn cancel(session: &dyn Session, slow: &str) {
    let mut execution = session.open().await.unwrap();
    let canceller = execution.canceller();
    let stop = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        canceller.cancel().await.unwrap();
    };
    let both = async { tokio::join!(run(&mut execution, slow), stop).0 };
    let ended = timeout(Duration::from_secs(10), both).await;
    let ended = ended.expect("the query went on after it was cancelled");
    assert!(ended.is_err(), "the slow query ended too soon: {ended:?}");
}

/// Where rows have a key: add, change and delete one, and never overwrite somebody else's change.
async fn edit(session: &dyn Session, path: &[String]) {
    let editing = session.editing(path).await.unwrap();
    if !editing.insert || editing.key.is_empty() {
        return;
    }
    let row = |name: &str| -> Values {
        vec![
            ("id".into(), Some("100".into())),
            ("name".into(), Some(name.into())),
        ]
    };
    let hostile = r#"x'); DROP TABLE contract; -- \"#;
    let update = |from: &str, to: &str| Change::Update {
        row: row(from),
        values: vec![("name".into(), Some(to.into()))],
    };
    let apply = async |change: Change| {
        let changes = [change];
        assert!(!session.preview(path, &changes).await.unwrap().is_empty());
        let applied = session.apply(path, &changes).await?;
        applied.error.map_or(Ok(applied.count), Err)
    };
    // Left by a run that failed halfway.
    for name in ["a", hostile] {
        apply(Change::Delete { row: row(name) }).await.ok();
    }

    let insert = Change::Insert { values: row("a") };
    assert_eq!(apply(insert).await.unwrap(), 1);
    assert_eq!(apply(update("a", hostile)).await.unwrap(), 1);
    let rows = read(session, all(path)).await.unwrap();
    assert_eq!(rows[2], [Some("100".into()), Some(hostile.into())]);
    assert!(
        apply(update("a", "b")).await.is_err(),
        "a row changed meanwhile was overwritten"
    );
    let delete = Change::Delete { row: row(hostile) };
    assert_eq!(apply(delete).await.unwrap(), 1);
    assert_eq!(read(session, all(path)).await.unwrap(), contract());
}

/// The SQL that "Copy As" writes finds, adds and changes the very rows it was made from.
/// `columns` are those of the table, as a query returns them.
/// A transaction that stays open between two runs, and what the server says of it.
async fn transactions(session: &dyn Session, path: &[String], sample: &Sample<'_>) {
    let before = read(session, all(path)).await.unwrap();
    let mut execution = session.open().await.unwrap();
    assert_eq!(execution.transaction().await.unwrap(), Transaction::None);
    // Nothing is saved without a commit, whether asked for or because the connection ends.
    for rollback in [true, false] {
        execution.begin().await.unwrap();
        assert_eq!(execution.transaction().await.unwrap(), Transaction::Open);
        run(&mut execution, sample.write).await.unwrap();
        let inside = run(&mut execution, sample.select).await.unwrap().1;
        assert_eq!(inside.len(), before.len() + 1);
        assert_eq!(execution.transaction().await.unwrap(), Transaction::Open);
        if rollback {
            execution.end(false).await.unwrap();
            assert_eq!(execution.transaction().await.unwrap(), Transaction::None);
        } else {
            execution = session.open().await.unwrap();
        }
        assert_eq!(read(session, all(path)).await.unwrap(), before);
    }

    // After a mistake, a rollback is always possible.
    execution.begin().await.unwrap();
    run(&mut execution, sample.write).await.unwrap();
    assert!(
        run(&mut execution, "SELECT nope FROM contract")
            .await
            .is_err()
    );
    assert_ne!(execution.transaction().await.unwrap(), Transaction::None);
    execution.end(false).await.unwrap();
    assert_eq!(execution.transaction().await.unwrap(), Transaction::None);
    assert_eq!(read(session, all(path)).await.unwrap(), before);

    execution.begin().await.unwrap();
    run(&mut execution, sample.write).await.unwrap();
    execution.end(true).await.unwrap();
    assert_eq!(execution.transaction().await.unwrap(), Transaction::None);
    drop(execution);
    let after = read(session, all(path)).await.unwrap();
    let written: Vec<_> = after.iter().filter(|row| !before.contains(row)).collect();
    let [written] = written[..] else {
        panic!("not saved: {after:?}");
    };
    let names = ["id", "name"].map(str::to_owned);
    let row = names.into_iter().zip(written.clone()).collect();
    let applied = session
        .apply(path, &[Change::Delete { row }])
        .await
        .unwrap();
    assert_eq!(applied.count, 1);
    assert_eq!(read(session, all(path)).await.unwrap(), before);
}

/// Only that, for a server whose table has something else in it.
pub async fn check_transactions(sample: Sample<'_>) {
    let session = connect(sample.driver, sample.product, sample.config.clone()).await;
    let path: Vec<String> = sample.table.iter().map(ToString::to_string).collect();
    transactions(session.unwrap().as_ref(), &path, &sample).await;
}

async fn copy(driver: &dyn Driver, session: &dyn Session, path: &[String], columns: &[Column]) {
    let target = session.target(path).await.unwrap();
    let mut execution = session.open().await.unwrap();
    for index in 0..2 {
        let (column, rows) = (&columns[index..=index], contract());
        let values: Vec<_> = rows.iter().map(|row| vec![row[index].clone()]).collect();
        let list = script::list(driver, column, &values).unwrap();
        let name = driver.quote(&column[0].name);
        let sql = format!(
            "SELECT id, name FROM {} WHERE {name} IN {list} ORDER BY id",
            target.name
        );
        let found = run(&mut execution, &sql).await.unwrap().1;
        let expected = answers(session).await;
        let expected = expected.into_iter().filter(|row| row[index].is_some());
        assert_eq!(found, expected.collect::<Vec<_>>(), "{sql}");
    }

    let editing = session.editing(path).await.unwrap();
    if !editing.insert || editing.key.is_empty() {
        return;
    }
    assert_eq!(target.key, editing.key);
    let row = |id: &str, name: &str| vec![Some(id.to_owned()), Some(name.to_owned())];
    let clean = async || {
        let rows = read(session, all(path)).await.unwrap();
        for row in rows.into_iter().filter(|row| !contract().contains(row)) {
            let row = ["id", "name"].map(str::to_owned).into_iter().zip(row);
            let changes = [Change::Delete { row: row.collect() }];
            assert_eq!(session.apply(path, &changes).await.unwrap().count, 1);
        }
    };
    // Left by a run that failed halfway.
    clean().await;
    let hostile = CONTRACT[2].1.unwrap();
    let added = [row("101", "a"), row("102", hostile)];
    let insert = script::insert(driver, &target, columns, &added).unwrap();
    let changed = [row("101", hostile), row("102", "")];
    let update = script::update(driver, &target, columns, &changed).unwrap();
    for (sql, expected) in [(insert, added), (update, changed)] {
        for statement in driver.split(&sql) {
            run(&mut execution, statement).await.unwrap();
        }
        let rows = read(session, all(path)).await.unwrap();
        assert_eq!(rows[2..4], expected, "{sql}");
    }
    clean().await;
    assert_eq!(read(session, all(path)).await.unwrap(), contract());
}

/// Rows of every type go into the table `to` through the SQL that "Copy As" writes, and read the
/// same there. `create` makes this table, empty. The search finds them in `from` too.
pub async fn copy_types(
    driver: &dyn Driver,
    session: &dyn Session,
    from: &[String],
    (to, create): (&[String], &str),
) {
    let mut execution = session.open().await.unwrap();
    for statement in driver.split(create) {
        run(&mut execution, statement).await.unwrap();
    }
    search_types(session, from).await;
    filter_types(driver, session, from).await;
    let table = |path: &[String]| TableQuery {
        sort: None,
        ..all(path)
    };
    let (mut reading, sql) = session.open_table(&table(from)).await.unwrap();
    let (columns, mut rows) = run(&mut reading, &sql).await.unwrap();
    rows.sort();
    let target = session.target(to).await.unwrap();
    if !target.ambiguous.is_empty() {
        assert!(script::insert(driver, &target, &columns, &rows).is_err());
        for row in &mut rows {
            for (cell, column) in row.iter_mut().zip(&columns) {
                if target.ambiguous.contains(&column.name) {
                    *cell = None;
                }
            }
        }
        rows.sort();
    }
    let mut scripts = vec![(
        script::insert(driver, &target, &columns, &rows).unwrap(),
        rows.clone(),
    )];
    if let [key] = &target.key[..] {
        // Each row takes the values of the next one.
        let key = columns.iter().position(|column| column.name == *key);
        let mut moved = rows.clone();
        moved.rotate_left(1);
        for (row, old) in moved.iter_mut().zip(&rows) {
            row[key.unwrap()] = old[key.unwrap()].clone();
        }
        let update = script::update(driver, &target, &columns, &moved).unwrap();
        scripts.push((update, moved));
    }
    for (sql, mut expected) in scripts {
        for statement in driver.split(&sql) {
            let done = run(&mut execution, statement).await;
            done.unwrap_or_else(|error| panic!("{error}: {statement}"));
        }
        let mut found = read(session, table(to)).await.unwrap();
        found.sort();
        expected.sort();
        assert_eq!(found, expected, "{sql}");
    }
}

/// The links between tables, both ways, and the rows they lead to. Where the product has
/// `Capabilities::foreign_keys`, they are declared; anywhere, names suggest the others.
///
/// It makes its tables in `parent`, which must accept them, and drops them at the end. `adapt`
/// changes what writes (CREATE TABLE, INSERT, DROP TABLE) for the servers that differ from the
/// standard, and may add statements.
pub async fn check_relations(
    driver: &dyn Driver,
    product: &str,
    config: ConnectConfig,
    parent: &[&str],
    adapt: impl Fn(&str) -> String,
) {
    let product = find(driver, product);
    let declared = product.capabilities.foreign_keys;
    let session = connect(driver, product.id, config).await.unwrap();
    let mut execution = session.open().await.unwrap();
    let path = |table: &str| -> Vec<String> {
        let names = parent.iter().chain([&table]);
        names.map(ToString::to_string).collect()
    };
    let mut tables = vec![];
    for table in [
        "nav_shipments",
        "nav_orders",
        "nav_customers",
        "nav_batches",
    ] {
        tables.push((table, session.target(&path(table)).await.map(|t| t.name)));
    }
    let write = async |execution: &mut Box<dyn Execution>, sql: &str| {
        for statement in driver.split(&adapt(sql)) {
            let done = run(execution, statement).await;
            done.unwrap_or_else(|error| panic!("{error}: {statement}"));
        }
    };
    let drop = async |execution: &mut Box<dyn Execution>| {
        for (table, name) in &tables {
            // SQLite only names the tables that exist.
            let name = name.clone().unwrap_or_else(|_| driver.quote(table));
            write(execution, &format!("DROP TABLE IF EXISTS {name}")).await;
        }
    };
    // Left by a run that failed halfway.
    drop(&mut execution).await;

    let name = |table: &str| {
        let names: Vec<_> = path(table).iter().map(|name| driver.quote(name)).collect();
        // PostgreSQL cannot name a table with its database.
        names[names.len().saturating_sub(2)..].join(".")
    };
    let key = |columns: &str, table: &str, others: &str| {
        if declared {
            let table = name(table);
            format!(", FOREIGN KEY ({columns}) REFERENCES {table} ({others})")
        } else {
            String::new()
        }
    };
    for (table, columns, foreign_keys) in [
        (
            "nav_customers",
            "id bigint NOT NULL, sponsor_id bigint NULL, PRIMARY KEY (id)",
            key("sponsor_id", "nav_customers", "id"),
        ),
        (
            "nav_orders",
            "id bigint NOT NULL, nav_customer_id bigint NULL, PRIMARY KEY (id)",
            key("nav_customer_id", "nav_customers", "id"),
        ),
        (
            "nav_batches",
            "region bigint NOT NULL, code varchar(20) NOT NULL, PRIMARY KEY (region, code)",
            String::new(),
        ),
        // Its customer is never declared.
        (
            "nav_shipments",
            "id bigint NOT NULL, batch_region bigint NULL, batch_code varchar(20) NULL,
                nav_customer_id bigint NULL, PRIMARY KEY (id)",
            key("batch_region, batch_code", "nav_batches", "region, code"),
        ),
    ] {
        let sql = format!("CREATE TABLE {} ({columns}{foreign_keys})", name(table));
        write(&mut execution, &sql).await;
    }
    // Above 2^53, where a number that lost digits would find the other customer.
    for (table, rows) in [
        (
            "nav_customers",
            vec![
                "9007199254740992, NULL",
                "9007199254740993, 9007199254740992",
            ],
        ),
        (
            "nav_orders",
            vec![
                "1, 9007199254740993",
                "2, 9007199254740993",
                "3, 9007199254740992",
                "4, NULL",
            ],
        ),
        ("nav_batches", vec!["1, 'a''b'", "2, 'a''b'", "1, 'c'"]),
        (
            "nav_shipments",
            vec![
                "1, 1, 'a''b', 9007199254740993",
                "2, 1, 'a''b', NULL",
                "3, 2, 'a''b', NULL",
            ],
        ),
    ] {
        for row in rows {
            let sql = format!("INSERT INTO {} VALUES ({row})", name(table));
            write(&mut execution, &sql).await;
        }
    }

    let (out, into) = (false, true);
    let link = |table: &str, incoming, guessed, columns: &[&str], others: &[&str]| {
        let owned = |names: &[&str]| names.iter().map(ToString::to_string).collect();
        Relation {
            path: path(table),
            incoming,
            guessed,
            columns: owned(columns),
            others: owned(others),
        }
    };
    let customer = ["nav_customer_id"];
    let batch = ["batch_region", "batch_code"];
    let guessed = !declared;
    // Each with the row it is followed from, and how many it finds.
    let mut expected = vec![
        (
            "nav_orders",
            link("nav_customers", out, guessed, &customer, &["id"]),
            ("id = 1", 1),
        ),
        (
            "nav_customers",
            link("nav_orders", into, guessed, &["id"], &customer),
            ("id = 9007199254740993", 2),
        ),
        (
            "nav_shipments",
            link("nav_customers", out, true, &customer, &["id"]),
            ("id = 1", 1),
        ),
        (
            "nav_customers",
            link("nav_shipments", into, true, &["id"], &customer),
            ("id = 9007199254740993", 1),
        ),
    ];
    if declared {
        expected.extend([
            (
                "nav_customers",
                link("nav_customers", out, false, &["sponsor_id"], &["id"]),
                ("id = 9007199254740993", 1),
            ),
            (
                "nav_customers",
                link("nav_customers", into, false, &["id"], &["sponsor_id"]),
                ("id = 9007199254740992", 1),
            ),
            (
                "nav_shipments",
                link("nav_batches", out, false, &batch, &["region", "code"]),
                ("id = 1", 1),
            ),
            (
                "nav_batches",
                link("nav_shipments", into, false, &["region", "code"], &batch),
                ("region = 1 AND code = 'a''b'", 2),
            ),
        ]);
    }
    for (table, _) in &tables {
        let found = session.relations(&path(table)).await.unwrap();
        let wanted = expected.iter().filter(|(from, ..)| from == table);
        let wanted: Vec<_> = wanted.map(|(_, relation, _)| relation).collect();
        assert_eq!(found.len(), wanted.len(), "{table}: {found:?}");
        for relation in wanted {
            assert!(found.contains(relation), "{relation:?} not in {found:?}");
        }
        let first_guess = found.iter().position(|relation| relation.guessed);
        let guesses = &found[first_guess.unwrap_or(found.len())..];
        assert!(guesses.iter().all(|relation| relation.guessed), "{found:?}");
    }
    if product.capabilities.diagram.is_some() {
        let parent: Vec<_> = parent.iter().map(ToString::to_string).collect();
        let diagram = diagram::draw(&parent, session.overview(&parent).await.unwrap());
        let named = |at: usize| diagram.tables[at].path.last().unwrap().as_str();
        for (table, columns, key) in [
            ("nav_customers", vec!["id", "sponsor_id"], vec!["id"]),
            ("nav_orders", vec!["id", "nav_customer_id"], vec!["id"]),
            (
                "nav_batches",
                vec!["region", "code"],
                vec!["region", "code"],
            ),
        ] {
            let found = diagram.tables.iter().find(|one| one.path == path(table));
            let found = found.unwrap_or_else(|| panic!("no {table} in {diagram:?}"));
            let names: Vec<_> = found.columns.iter().map(|c| &*c.name).collect();
            let keys = found.columns.iter().filter(|c| c.key);
            let keys: Vec<_> = keys.map(|c| &*c.name).collect();
            assert!(!found.outside && found.columns.iter().all(|c| !c.type_name.is_empty()));
            assert_eq!((names, keys), (columns, key), "{table}");
        }
        let ours = diagram.links.iter().filter(|link| {
            let ours = |at| named(at).starts_with("nav_");
            ours(link.from) || ours(link.to)
        });
        let mut links = 0;
        for link in ours {
            let is = |(table, relation, _): &&(&str, Relation, _)| {
                !relation.incoming
                    && *table == named(link.from)
                    && relation.path == diagram.tables[link.to].path
                    && (&relation.columns, &relation.others) == (&link.columns, &link.others)
                    && relation.guessed == link.guessed
            };
            assert!(expected.iter().any(|one| is(&one)), "{link:?}");
            links += 1;
        }
        let outgoing = expected
            .iter()
            .filter(|(_, relation, _)| !relation.incoming);
        assert_eq!(links, outgoing.count());
    }
    for (table, relation, (row, count)) in &expected {
        let rows = |table: Vec<String>, filter: &str| TableQuery {
            path: table,
            filter: filter.into(),
            sort: None,
            limit: 100,
            offset: 0,
        };
        let (mut reading, sql) = session.open_table(&rows(path(table), row)).await.unwrap();
        let (columns, values) = run(&mut reading, &sql).await.unwrap();
        let mut values = values.into_iter();
        let (Some(row), None) = (values.next(), values.next()) else {
            panic!("{sql} must find one row");
        };
        let (named, values): (Vec<_>, Vec<_>) = relation
            .columns
            .iter()
            .zip(&relation.others)
            .map(|(column, other)| {
                let at = columns.iter().position(|c| c.name == *column).unwrap();
                let column = Column {
                    name: other.clone(),
                    type_name: columns[at].type_name.clone(),
                };
                (column, row[at].clone())
            })
            .unzip();
        let filter = relations::condition(driver, &named, &values).unwrap();
        let found = read(session.as_ref(), rows(relation.path.clone(), &filter)).await;
        let found = found.unwrap_or_else(|error| panic!("{error}: {filter}"));
        assert_eq!(found.len(), *count, "{table}: {filter}");
    }
    if product.capabilities.builder {
        for (table, relation, _) in &expected {
            let other = relation.path.last().unwrap();
            // The pairs of rows, then with the rows that match nothing.
            let (matched, all) = match (*table, &**other) {
                ("nav_orders", _) => (3, 4),
                ("nav_customers", "nav_orders") | ("nav_shipments", "nav_batches") => (3, 3),
                ("nav_shipments", _) => (1, 3),
                ("nav_batches", _) => (3, 4),
                _ => (1, 2),
            };
            for (keep_all, count) in [(false, matched), (true, all)] {
                let on = relation.columns.iter().zip(&relation.others);
                let join = Join {
                    keep_all,
                    on: on
                        .map(|(there, here)| Pair {
                            here: here.clone(),
                            to: 0,
                            there: there.clone(),
                        })
                        .collect(),
                };
                let draft = Draft {
                    tables: vec![
                        compose::Table {
                            path: path(table),
                            join: None,
                        },
                        compose::Table {
                            path: relation.path.clone(),
                            join: Some(join),
                        },
                    ],
                    columns: vec![Value::Rows],
                    conditions: vec![],
                    sorts: vec![],
                    limit: None,
                };
                let (composed, _, rows) = composed(driver, session.as_ref(), &draft).await;
                assert_eq!(rows, [[Some(count.to_string())]], "{}", composed.sql);
            }
        }
    }
    drop(&mut execution).await;
}

/// `notify` writes the statement that sends a text to a channel. Both go in quotes as they are.
pub async fn check_listen(
    session: &dyn Session,
    path: &[String],
    notify: impl Fn(&str, &str) -> String,
) {
    let mut sender = session.open().await.unwrap();
    let channels = ["Rowdeo \"é\"; --", "rowdeo_other"].map(String::from);
    let mut listening = session.listen(path, &channels).await.unwrap();
    let columns = listening.start("").await.unwrap();
    assert_eq!(columns[0].name, "number");
    assert_eq!(columns[1].name, "channel");
    // The case matters, and only what is asked for comes.
    let sent = [
        (&*channels[0], r#"{"id": 9007199254740993}"#),
        ("rowdeo \"é\"; --", "not this one"),
        (&*channels[1], ""),
        (&*channels[0], "é🦀 <b>"),
    ];
    for (channel, text) in sent {
        run(&mut sender, &notify(channel, text)).await.unwrap();
    }
    let mut rows = vec![];
    while rows.len() < 3 {
        let batch = timeout(Duration::from_secs(10), listening.next_batch(2)).await;
        let batch = batch.expect("no message came").unwrap();
        assert!(!batch.done && batch.rows.len() <= 2);
        rows.extend(batch.rows);
    }
    let sent = [sent[0], sent[2], sent[3]];
    for (index, (row, (channel, text))) in rows.iter().zip(sent).enumerate() {
        let expected = [&(index + 1).to_string(), channel, text];
        assert_eq!(row[..3], expected.map(|cell| Some(cell.to_owned())));
    }
    let more = timeout(Duration::from_millis(300), listening.next_batch(2)).await;
    assert!(more.is_err(), "nothing else was sent");
}

/// Runs each query as it is and once laid out: same names of columns, same rows. `own` are those
/// that only this server knows.
pub async fn check_layout(driver: &dyn Driver, session: &dyn Session, own: &[&str]) {
    const QUERIES: [&str; 5] = [
        "select  a,b from (select 1 as a,2 as b) t where a=1 and b>=2 and b<> 3 order by a",
        "select   1+  1 as c, 'a  b'  as d , ( 2 ) as e",
        "select a+  1 as b,a -  -1 as c from (select 1 as a) t",
        "with t as (select 1 as a union all select 2)
            select case when a>1 then 'x' else 'y' end as k, count(*) as n from t
            group by case when a>1 then 'x' else 'y' end order by k",
        "select 1 as a -- 'one
            , 2 /* two  ' */ as b",
    ];
    let mut execution = session.open().await.unwrap();
    for query in QUERIES.iter().chain(own) {
        let laid = layout(query, driver.dialect(), driver.headings_are_text(), "  ");
        assert_ne!(laid, *query, "it was left as it is");
        let before = run(&mut execution, query).await;
        let after = run(&mut execution, &laid).await;
        let before = before.unwrap_or_else(|error| panic!("{error}: {query}"));
        let after = after.unwrap_or_else(|error| panic!("{error}: {laid}"));
        assert_eq!(after, before, "{laid}");
    }
}

/// Makes the last thing of `path` with `create`, then again with its definition: the server must
/// give the same one. `drop` removes it, before and after.
pub async fn check_definition(
    driver: &dyn Driver,
    session: &dyn Session,
    path: &[&str],
    create: &str,
    drop: &str,
) -> String {
    let path: Vec<String> = path.iter().map(ToString::to_string).collect();
    let mut execution = session.open().await.unwrap();
    let mut write = async |sql: &str| {
        for statement in driver.split(sql) {
            let done = run(&mut execution, statement).await;
            done.unwrap_or_else(|error| panic!("{error}: {statement}"));
        }
    };
    write(drop).await;
    write(create).await;
    let definition = session.definition(&path).await.unwrap().unwrap();
    write(drop).await;
    write(&definition).await;
    let again = session.definition(&path).await.unwrap().unwrap();
    write(drop).await;
    assert_eq!(again, definition);
    definition
}

/// Where `check_actions` and `check_design` make their tables.
pub struct Site<'a> {
    pub config: ConnectConfig,
    /// As in the tree view.
    pub parent: &'a [&'a str],
    /// What goes before a name in SQL, with its dot.
    pub prefix: &'a str,
    /// After the name in `CREATE TABLE`: an integer `id`, its key, and a nullable text `name`.
    pub table: &'a str,
}

/// Renames, empties and drops a table and a view that it makes, whose names need quotes. Then
/// checks that nothing runs which was not reviewed, and runs the statements to start from.
pub async fn check_actions(driver: &dyn Driver, product: &str, site: Site<'_>) {
    let product = find(driver, product);
    let actions = product.capabilities.actions;
    let session = connect(driver, product.id, site.config.clone())
        .await
        .unwrap();
    let session = &*session;
    let name = |what: &str| format!("{what} é'\"`]; {}", std::process::id());
    let (table, renamed, view) = (name("act"), name("acted"), name("act view"));
    let sql = |name: &str| format!("{}{}", site.prefix, driver.quote(name));
    let path = |name: &str| -> Vec<String> {
        let parent = site.parent.iter().copied();
        parent.chain([name]).map(Into::into).collect()
    };
    let write = async |sql: String| {
        let mut execution = session.open().await.unwrap();
        let done = run(&mut execution, &sql).await;
        done.unwrap_or_else(|error| panic!("{error}: {sql}"));
    };
    let count = async |name: &str| {
        let mut execution = session.open().await.unwrap();
        let counted = format!("SELECT count(*) FROM {}", sql(name));
        let counted = run(&mut execution, &counted).await.unwrap().1;
        counted[0][0].clone().unwrap()
    };
    let kind = async |name: &str| {
        let nodes = session.introspect(&path(name)[..site.parent.len()]).await;
        let nodes = nodes.unwrap();
        nodes
            .iter()
            .find(|node| node.name == name)
            .map(|node| node.kind)
    };
    let review = async |name: &str, kind, action: &Action| {
        action::review(session, &path(name), kind, action).await
    };
    let act = async |name: &str, kind, action: &Action, seen: &Review| {
        let (sql, state) = (&seen.plan.sql, &seen.state);
        action::run(session, &path(name), kind, action, sql, state).await
    };
    let does = async |name: &str, kind, action: &Action| {
        let seen = review(name, kind, action).await.unwrap();
        assert_eq!(driver.split(&seen.plan.sql).len(), 1, "{}", seen.plan.sql);
        act(name, kind, action, &seen).await.unwrap();
    };
    let to = |name: &str| Action::Rename { name: name.into() };
    let insert = |id: u8| format!("INSERT INTO {} (id, name) VALUES ({id}, 'x')", sql(&table));

    write(format!("CREATE TABLE {} {}", sql(&table), site.table)).await;
    write(insert(1)).await;

    // The statements to start from: they run as they are, on one row.
    let starters = script::starters(driver, session, &path(&table), true).await;
    for starter in starters.unwrap() {
        if starter.name == "CREATE" || session.parameters("SELECT :a").is_empty() {
            continue;
        }
        let values = [("id", Some("2")), ("name", Some("y"))];
        let used = session.parameters(&starter.sql);
        let values: Vec<_> = values
            .into_iter()
            .filter(|(name, _)| used.iter().any(|used| used == name))
            .collect();
        let mut execution = session.open().await.unwrap();
        let statement = driver.split(&starter.sql)[0];
        let done = match values.is_empty() {
            true => run(&mut execution, statement).await,
            false => run_with(&mut execution, statement, &values).await,
        };
        done.unwrap_or_else(|error| panic!("{error}: {}", starter.sql));
        let expected = match starter.name {
            "INSERT" | "UPDATE" => "2",
            _ => "1",
        };
        assert_eq!(count(&table).await, expected, "{}", starter.sql);
        if starter.name == "INSERT" && session.target(&path(&table)).await.unwrap().key.is_empty() {
            // Nothing will delete it.
            does(&table, NodeKind::Table, &Action::Empty).await;
            write(insert(1)).await;
        }
    }

    // More rows are not a change of the table, and it keeps its shape once empty.
    let seen = review(&table, NodeKind::Table, &Action::Empty)
        .await
        .unwrap();
    write(insert(3)).await;
    act(&table, NodeKind::Table, &Action::Empty, &seen)
        .await
        .unwrap();
    assert_eq!(count(&table).await, "0");

    // Its new name is one name, whatever it holds.
    write(insert(1)).await;
    let taken = to(&renamed);
    does(&table, NodeKind::Table, &taken).await;
    assert_eq!(kind(&table).await, None);
    assert_eq!(kind(&renamed).await, Some(NodeKind::Table));
    assert_eq!(count(&renamed).await, "1");

    // A name that is taken, no name, and the same one.
    write(format!("CREATE TABLE {} {}", sql(&table), site.table)).await;
    let seen = review(&table, NodeKind::Table, &taken).await.unwrap();
    let refused = act(&table, NodeKind::Table, &taken, &seen).await;
    refused.unwrap_err();
    assert_eq!(count(&renamed).await, "1");
    for bad in ["", " ", &table] {
        review(&table, NodeKind::Table, &to(bad)).await.unwrap_err();
    }

    // Nothing runs that was not reviewed.
    let seen = review(&table, NodeKind::Table, &Action::Drop)
        .await
        .unwrap();
    let other = Review {
        state: seen.state.clone(),
        plan: Planned::new(format!("DROP TABLE {}", sql(&renamed)), &[]),
    };
    let refused = act(&table, NodeKind::Table, &Action::Drop, &other).await;
    refused.unwrap_err();
    write(format!("DROP TABLE {}", sql(&table))).await;
    let changed = site.table.replacen("name", "label", 1);
    write(format!("CREATE TABLE {} {changed}", sql(&table))).await;
    let refused = act(&table, NodeKind::Table, &Action::Drop, &seen).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("changed since"), "{refused}");
    assert_eq!(kind(&table).await, Some(NodeKind::Table));

    // A read-only connection refuses, even without the checks of the sidecar.
    if product.read_only {
        let config = ConnectConfig {
            read_only: true,
            ..site.config.clone()
        };
        let session = connect(driver, product.id, config).await.unwrap();
        let path = path(&renamed);
        for action in [Action::Drop, Action::Empty, to(&name("no"))] {
            let plan = session
                .plan_action(&path, NodeKind::Table, &action)
                .await
                .unwrap();
            let refused = session.act(&path, &action, &plan.sql).await;
            assert!(refused.is_err(), "{action:?}");
        }
        assert_eq!(count(&renamed).await, "1");
    }

    write(format!(
        "CREATE VIEW {} AS SELECT id FROM {}",
        sql(&view),
        sql(&renamed)
    ))
    .await;
    // The statement of a view never reaches a table.
    let wrong = review(&renamed, NodeKind::View, &Action::Drop)
        .await
        .unwrap();
    let refused = act(&renamed, NodeKind::View, &Action::Drop, &wrong).await;
    refused.unwrap_err();
    assert_eq!(count(&renamed).await, "1");
    let mut shown = view.clone();
    if actions.rename.contains(&NodeKind::View) {
        shown = name("acted view");
        does(&view, NodeKind::View, &to(&shown)).await;
        assert_eq!(kind(&view).await, None);
    }
    assert_eq!(kind(&shown).await, Some(NodeKind::View));
    does(&shown, NodeKind::View, &Action::Drop).await;
    assert_eq!(kind(&shown).await, None);

    for table in [&table, &renamed] {
        does(table, NodeKind::Table, &Action::Drop).await;
        assert_eq!(kind(table).await, None);
        let gone = review(table, NodeKind::Table, &Action::Drop).await;
        gone.unwrap_err();
    }
}

/// The script once laid out, as an editor would apply it. Doing it again must change nothing.
pub fn lay_out(driver: &dyn Driver, script: &str) -> String {
    let apply = |script: &str| {
        let mut units: Vec<u16> = script.encode_utf16().collect();
        let edits = layout::edits(script, driver, "  ").unwrap();
        for edit in edits.iter().rev() {
            units.splice(edit.start..edit.end, edit.text.encode_utf16());
        }
        String::from_utf16(&units).unwrap()
    };
    let laid = apply(script);
    assert_eq!(apply(&laid), laid, "the second time");
    laid
}

/// Statements that take a while, `NAME` being a word of this run.
#[derive(Clone, Copy)]
pub struct Busy<'a> {
    /// They leave a lock, and nothing runs after. Empty where a session is only a statement.
    pub hold: &'a [&'a str],
    /// The last one lasts until it is stopped: it waits for that lock.
    pub wait: &'a [&'a str],
}

/// For the products that have `Capabilities::activity`: what runs is shown, and ends once reviewed.
pub async fn check_activity(
    driver: &dyn Driver,
    product: &str,
    [writer, reader]: [&dyn Session; 2],
    busy: Busy<'_>,
) {
    assert!(find(driver, product).capabilities.activity);
    let word = format!("activity{}", std::process::id());
    let own = |statement: &str| statement.replace("NAME", &word);
    let locks = !busy.hold.is_empty();
    let mut holder = writer.open().await.unwrap();
    for statement in busy.hold {
        run(&mut holder, &own(statement)).await.unwrap();
    }
    let mut waiter = writer.open().await.unwrap();
    let (last, before) = busy.wait.split_last().unwrap();
    for statement in before {
        run(&mut waiter, &own(statement)).await.unwrap();
    }
    let last = own(last);
    let waiting = tokio::spawn(async move { run(&mut waiter, &last).await });

    let is_ours = |one: &Running| {
        let statement = one.statement.as_deref();
        // ClickHouse is asked for the columns first: that one is gone at once.
        let ours = |text: &str| text.contains(&word) && !text.starts_with("DESCRIBE");
        one.state == State::Running && statement.is_some_and(ours)
    };
    let mut found = None;
    for _ in 0..100 {
        let activity = reader.activity().await.unwrap();
        let ours = activity.sessions.iter().find(|one| is_ours(one)).cloned();
        let lock = ours.as_ref().and_then(|ours| {
            let mut locks = activity.locks.iter().flatten();
            locks.find(|lock| lock.waiting == ours.id).cloned()
        });
        if let Some(ours) = ours
            && (lock.is_some() || !locks)
        {
            found = Some((activity, ours, lock));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let Some((activity, ours, lock)) = found else {
        panic!("not shown: {:?}", reader.activity().await);
    };
    assert!(activity.figures.len() > 3, "{:?}", activity.figures);
    assert!(ours.seconds.is_some_and(|time| time < 60.0), "{ours:?}");
    assert!(ours.user.is_some(), "{ours:?}");

    // Only the one that was seen.
    let end = ours.ends[0];
    let review = activity::review(writer, &ours.id, end).await.unwrap();
    let other = Seen {
        began: "before".into(),
        ..review.seen.clone()
    };
    let sql = &review.plan.sql;
    for (sql, seen) in [(&**sql, &other), ("SELECT 1", &review.seen)] {
        let refused = activity::end(writer, &ours.id, end, sql, seen).await;
        assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
    }
    assert!(!waiting.is_finished());
    activity::end(writer, &ours.id, end, sql, &review.seen)
        .await
        .unwrap();
    let stopped = timeout(Duration::from_secs(20), waiting).await;
    let stopped = stopped.expect("the statement goes on").unwrap();
    assert!(stopped.is_err(), "{stopped:?}");

    if let Some(lock) = lock {
        let [held] = &*lock.by else {
            panic!("{lock:?}");
        };
        let sessions = &activity.sessions;
        let holds = sessions.iter().find(|one| one.id == *held).unwrap();
        assert_eq!(holds.state, State::Open, "{holds:?}");
        assert!(holds.transaction.is_some(), "{holds:?}");
        let end = End::Session;
        let review = activity::review(writer, held, end).await.unwrap();
        activity::end(writer, held, end, &review.plan.sql, &review.seen)
            .await
            .unwrap();
        let mut gone = false;
        for _ in 0..100 {
            let sessions = reader.activity().await.unwrap().sessions;
            gone = !sessions.iter().any(|one| one.id == *held);
            if gone {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(gone, "the session goes on");
        let again = activity::end(writer, held, end, &review.plan.sql, &review.seen).await;
        assert!(matches!(again, Err(Error::Unsupported(_))), "{again:?}");
        assert!(run(&mut holder, "SELECT 1").await.is_err());
    }
}

/// Where `check_access` works.
pub struct Door<'a> {
    pub driver: &'a dyn Driver,
    pub product: &'a str,
    /// Must be able to change the accounts.
    pub config: ConnectConfig,
    /// The place of the user that it makes.
    pub place: Option<&'a str>,
    /// Reads `table`, which a new user may not.
    pub select: &'a str,
    pub table: &'a [&'a str],
    /// A role that lets it read, where Rowdeo makes none.
    pub role: Option<Who>,
}

async fn account(session: &dyn Session, who: &Who) -> Option<Account> {
    let accounts = session.accounts().await.unwrap().accounts;
    accounts.into_iter().find(|account| account.who == *who)
}

/// For the products that have `Capabilities::access`: an account is made, may read a table, then may
/// not any more, by itself and through a role.
pub async fn check_access(door: Door<'_>) {
    let product = find(door.driver, door.product);
    let able = product.capabilities.access.unwrap();
    let open = |config: ConnectConfig| connect(door.driver, door.product, config);
    let mut config = door.config.clone();
    config.read_only = false;
    let session = open(config.clone()).await.unwrap();
    let session = &*session;
    let mut guarded = door.config.clone();
    guarded.read_only = true;
    let reader = open(guarded).await.unwrap();

    // Neither a name nor a password can get out of its quotes.
    let makes = |kind| able.makers.iter().any(|maker| maker.kind == kind);
    let odd = match makes(AccountKind::Login) {
        // SQL Server refuses a backslash: it comes after the domain of Windows.
        true => r#"'"`]; --é"#,
        false => r#"'"`]\; --é"#,
    };
    let named = |what: &str| format!("{what}{} {odd}", std::process::id());
    let passwords = [r#"Pa55'"`]\; --word"#, r#"0ther'"`]\; --word"#];
    let secret = |at: usize| Secret::new(passwords[at]);
    let place = || door.place.map(str::to_owned);
    // The account that logs in, and the one that has rights here.
    let login = match makes(AccountKind::Login) {
        true => Who::new(AccountKind::Login, named("login"), None),
        false => Who::new(AccountKind::User, named("user"), place()),
    };
    let user = match login.kind {
        AccountKind::Login => Who::new(AccountKind::User, named("user"), Some(login.name.clone())),
        _ => login.clone(),
    };

    let act = async |change: &AccessChange| -> Result<()> {
        let review = access::review(session, &able, change).await?;
        let sql = &review.plan.sql;
        assert_eq!(review.hides, sql.contains(HIDDEN), "{sql}");
        assert!(!sql.contains("--word"), "{sql}");
        for (sql, state) in [("SELECT 1", &*review.state), (sql, "before")] {
            let refused = access::run(session, &able, change, sql, state).await;
            assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
        }
        access::run(session, &able, change, sql, &review.state).await
    };
    let enter = async |at: usize| -> Result<()> {
        let mut config = config.clone();
        config.user = login.name.clone();
        config.password = secret(at);
        let session = open(config).await?;
        run(&mut session.open().await?, door.select).await.map(drop)
    };

    let create = AccessChange::Create {
        who: login.clone(),
        password: Some(secret(0)),
    };
    if product.read_only {
        let refused = reader.change_access(&create, None).await;
        assert!(refused.is_err(), "a read-only session made an account");
    }
    act(&create).await.unwrap();
    assert!(act(&create).await.is_err());
    if user != login {
        let create = AccessChange::Create {
            who: user.clone(),
            password: None,
        };
        act(&create).await.unwrap();
    }
    // SQL Server only shows afterwards which login a user has.
    let user = Who {
        place: match user == login {
            true => user.place,
            false => None,
        },
        ..user
    };
    let seen = account(session, &user)
        .await
        .expect("the new user is not shown");
    assert!(seen.fixed.is_none() && !seen.me, "{seen:?}");
    let refused = enter(0).await;
    assert!(refused.is_err(), "a new user may read: {refused:?}");

    let scope = able
        .scopes
        .iter()
        .find(|scope| scope.at.contains(&NodeKind::Table));
    let holds = |rights: &Rights| {
        rights.rights.iter().any(|right| {
            right.scope == Some("table")
                && right.path == door.table
                && right.privileges == ["SELECT"]
        })
    };
    if scope.is_some() {
        let words = |who: &Who| {
            let path: Vec<_> = door.table.iter().map(|&name| name.to_owned()).collect();
            (
                who.clone(),
                "table".to_owned(),
                path,
                vec!["SELECT".to_owned()],
            )
        };
        let grant = |who: &Who| {
            let (who, scope, path, privileges) = words(who);
            AccessChange::Grant {
                who,
                scope,
                path,
                privileges,
            }
        };
        let revoke = |who: &Who| {
            let (who, scope, path, privileges) = words(who);
            AccessChange::Revoke {
                who,
                scope,
                path,
                privileges,
            }
        };
        act(&grant(&user)).await.unwrap();
        let rights = session.rights(&user).await.unwrap();
        assert!(holds(&rights), "{rights:?}");
        enter(0).await.unwrap();
        // Done already: the server says nothing.
        assert!(act(&grant(&user)).await.is_err());
        act(&revoke(&user)).await.unwrap();
        let rights = session.rights(&user).await.unwrap();
        assert!(!holds(&rights), "{rights:?}");
        assert!(enter(0).await.is_err());
        if door.role.is_none() {
            let role = Who::new(AccountKind::Role, named("role"), None);
            let create = AccessChange::Create {
                who: role.clone(),
                password: None,
            };
            act(&create).await.unwrap();
            act(&grant(&role)).await.unwrap();
            assert!(holds(&session.rights(&role).await.unwrap()));
        }
    }

    let made = door.role.is_none();
    let role = door
        .role
        .unwrap_or_else(|| Who::new(AccountKind::Role, named("role"), None));
    let pair = || (user.clone(), role.clone());
    let (who, role) = pair();
    act(&AccessChange::Join { who, role }).await.unwrap();
    let seen = account(session, &user).await.unwrap();
    let joined = seen.roles.iter().find(|known| known.role == pair().1);
    if joined.unwrap_or_else(|| panic!("{seen:?}")).asleep {
        assert!(enter(0).await.is_err());
        let (who, role) = pair();
        act(&AccessChange::Wake { who, role }).await.unwrap();
        let seen = account(session, &user).await.unwrap();
        assert!(!seen.roles[0].asleep, "{seen:?}");
    }
    enter(0).await.unwrap();
    let (who, role) = pair();
    act(&AccessChange::Leave { who, role }).await.unwrap();
    assert!(enter(0).await.is_err());

    let change = AccessChange::Password {
        who: login.clone(),
        password: secret(1),
    };
    act(&change).await.unwrap();
    let (who, role) = pair();
    act(&AccessChange::Join { who, role }).await.unwrap();
    if account(session, &user).await.unwrap().roles[0].asleep {
        let (who, role) = pair();
        act(&AccessChange::Wake { who, role }).await.unwrap();
    }
    assert!(enter(0).await.is_err(), "the old password still works");
    enter(1).await.unwrap();

    let mut gone = vec![user.clone()];
    if user != login {
        gone.push(login.clone());
    }
    if made {
        gone.push(pair().1);
    }
    for who in gone {
        let drop = AccessChange::Drop { who: who.clone() };
        // A role of PostgreSQL that has a right somewhere cannot go.
        if who.kind == AccountKind::Role && act(&drop).await.is_err() {
            let revoke = AccessChange::Revoke {
                who: who.clone(),
                scope: "table".into(),
                path: door.table.iter().map(|&name| name.to_owned()).collect(),
                privileges: vec!["SELECT".into()],
            };
            act(&revoke).await.unwrap();
        }
        if account(session, &who).await.is_some() {
            act(&drop).await.unwrap();
        }
        assert!(account(session, &who).await.is_none());
    }
    assert!(enter(1).await.is_err());

    let accounts = session.accounts().await.unwrap().accounts;
    let me = accounts
        .iter()
        .find(|account| account.me)
        .expect("who am I?");
    let drop = AccessChange::Drop {
        who: me.who.clone(),
    };
    assert!(access::review(session, &able, &drop).await.is_err());
}

/// What ran is counted, `before` aside: `statement` lasts two seconds or more, and holds `NAME`
/// where the server keeps it. `off`: words of the note of a server that counts nothing, which must
/// then say so.
pub async fn check_heaviest(
    driver: &dyn Driver,
    product: &str,
    [writer, reader]: [&dyn Session; 2],
    before: &[&str],
    statement: &str,
    off: Option<&str>,
) {
    assert!(find(driver, product).capabilities.activity);
    // ClickHouse takes a name with digits for a value.
    let letter = |digit: char| (digit as u8 - b'0' + b'a') as char;
    let id = std::process::id().to_string();
    let word = format!("heavy_{}", id.chars().map(letter).collect::<String>());
    let mut execution = writer.open().await.unwrap();
    for statement in [before, &[statement; 2]].concat() {
        let statement = statement.replace("NAME", &word);
        run(&mut execution, &statement).await.unwrap();
    }
    for _ in 0..60 {
        let found = reader.heaviest().await.unwrap();
        if off.is_some_and(|off| found.notes.iter().any(|note| note.contains(off))) {
            assert!(found.statements.is_empty(), "{found:?}");
            println!("{product} counts nothing: {:?}", found.notes);
            return;
        }
        let ours = found
            .statements
            .iter()
            .find(|one| one.statement.contains(&word));
        let Some(ours) = ours.filter(|ours| ours.runs >= 2.0) else {
            // Some write it down a few seconds late, and a server used for long has heavier ones.
            tokio::time::sleep(Duration::from_millis(500)).await;
            if found.statements.len() == activity::HEAVIEST {
                let statement = statement.replace("NAME", &word);
                run(&mut execution, &statement).await.unwrap();
            }
            continue;
        };
        assert!(ours.seconds >= 2.0 * ours.runs, "{ours:?}");
        let slowest = ours.slowest.unwrap();
        assert!(slowest >= 2.0 && slowest < ours.seconds, "{ours:?}");
        assert!(ours.returned.is_some(), "{ours:?}");
        assert!(!found.covers.is_empty());
        let all = &found.statements;
        assert!(all.is_sorted_by(|a, b| a.seconds >= b.seconds));
        assert!(all.len() <= activity::HEAVIEST);
        return;
    }
    panic!("not counted: {:?}", reader.heaviest().await);
}

/// The tables of Flyway, Prisma and Rails, as each makes them, next to files. `types`: of a text, a
/// number and a boolean, all nullable. `end`: what follows the columns of a table.
pub async fn check_migrations(
    driver: &dyn Driver,
    product: &str,
    [writer, reader]: [&dyn Session; 2],
    parent: &[&str],
    prefix: &str,
    [text, number, boolean]: [&str; 3],
    end: &str,
) {
    assert!(find(driver, product).capabilities.migrations);
    let id = std::process::id();
    let named = |tool: &str| format!("{tool}_schema_migrations_{id}");
    let [flyway, prisma, rails] = ["flyway", "prisma", "rails"].map(named);
    let mut execution = writer.open().await.unwrap();
    let mut write = async |sql: String| {
        let done = run(&mut execution, &sql).await;
        done.unwrap_or_else(|error| panic!("{error}: {sql}"));
    };
    let columns = |list: &str| {
        let list = list.replace("TEXT", text).replace("INT", number);
        list.replace("BOOL", boolean)
    };
    for (table, list) in [
        (
            &flyway,
            "installed_rank INT, version TEXT, description TEXT, type TEXT, script TEXT, checksum INT, installed_by TEXT, installed_on TEXT, execution_time INT, success BOOL",
        ),
        (
            &prisma,
            "id TEXT, checksum TEXT, finished_at TEXT, migration_name TEXT, logs TEXT, rolled_back_at TEXT, started_at TEXT, applied_steps_count INT",
        ),
        (&rails, "version TEXT"),
    ] {
        write(format!(
            "CREATE TABLE {prefix}{table} ({}){end}",
            columns(list)
        ))
        .await;
    }
    let (yes, no) = if boolean == "BIT" {
        ("1", "0")
    } else {
        ("TRUE", "FALSE")
    };
    for (rank, version, kind, checksum, success) in [
        (1, "'1'", "SQL", "-873187034", yes),
        (2, "'2'", "SQL", "5", yes),
        (3, "'3'", "SQL", "NULL", no),
        (4, "NULL", "SQL", "5", yes),
    ] {
        write(format!("INSERT INTO {prefix}{flyway} VALUES ({rank}, {version}, 'a', '{kind}', 'x', {checksum}, 'me', '2026-01-01', 1, {success})")).await;
    }
    for (name, finished, logs) in [
        ("1_a", "'2026-01-01'", "NULL"),
        ("2_b", "NULL", "'refused'"),
    ] {
        write(format!("INSERT INTO {prefix}{prisma} VALUES ('{name}', '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824', {finished}, '{name}', {logs}, NULL, '{name}', 0)")).await;
    }
    write(format!("INSERT INTO {prefix}{rails} VALUES ('20260101')")).await;

    let folder = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("flyway/V1__a.sql", "123456789"),
        ("flyway/V2__a.sql", "x"),
        ("flyway/V4__a.sql", "x"),
        ("flyway/R__a.sql", "x"),
        ("prisma/1_a/migration.sql", "hello"),
        ("prisma/3_c/migration.sql", "x"),
        ("rails/20260101_a.rb", ""),
        ("rails/20260102_b.rb", ""),
    ] {
        let path = folder.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let folders = [(&flyway, "flyway"), (&prisma, "prisma"), (&rails, "rails")];
    let folders = folders.map(|(table, name)| (table.clone(), vec![folder.path().join(name)]));
    let parent: Vec<String> = parent.iter().map(|&name| name.into()).collect();
    let mut says = vec![];
    for folders in [HashMap::new(), HashMap::from(folders)] {
        let found = migrations::read(reader, &parent, folders).await.unwrap();
        for wanted in [&flyway, &prisma, &rails] {
            let history = found.iter().find(|history| history.table == *wanted);
            let history = history.unwrap();
            assert_eq!(history.error, None);
            let states = history
                .migrations
                .iter()
                .map(|one| format!("{:?}", one.state));
            says.push(states.collect::<Vec<_>>().join(" "));
        }
    }
    assert_eq!(
        says,
        [
            "Applied Applied Failed Applied",
            "Applied Failed",
            "Applied",
            "Applied Changed Failed Again Pending",
            "Applied Failed Pending",
            "Applied Pending",
        ]
    );
    for table in [flyway, prisma, rails] {
        write(format!("DROP TABLE {prefix}{table}")).await;
    }
}

/// Makes tables, whose names hold `$`, and checks what a read-only session says of their indexes, as
/// `index: repeats other`, `index: unused` or `table (columns): needs index`. Then does what is
/// proposed, which must leave nothing to say, and be what the form of the table writes.
pub async fn check_indexes(
    driver: &dyn Driver,
    product: &str,
    [writer, reader]: [&dyn Session; 2],
    parent: &[&str],
    [create, drop]: [&[&str]; 2],
    expected: &[&str],
) {
    let editor = find(driver, product).capabilities.editor.as_ref().unwrap();
    let id = format!("ix{}", std::process::id());
    let parent: Vec<String> = parent.iter().map(|&name| name.into()).collect();
    let mut execution = writer.open().await.unwrap();
    for sql in create {
        let sql = sql.replace('$', &id);
        let done = run(&mut execution, &sql).await;
        done.unwrap_or_else(|error| panic!("{error}: {sql}"));
    }
    let find = async || {
        let checked = indexes::check(reader.indexes(&parent).await.unwrap());
        let is_own = |finding: &Finding| finding.path.last().unwrap().contains(&id);
        let findings = checked.findings.into_iter().filter(is_own);
        findings.collect::<Vec<_>>()
    };
    let findings = find().await;
    let says = findings.iter().map(|finding| {
        let Finding { path, name, .. } = finding;
        let columns = finding.columns.join(", ");
        let says = match &finding.why {
            Why::Repeats { other, .. } => format!("{name}: repeats {other}"),
            Why::Unused => format!("{name}: unused"),
            Why::Key { index } => format!("{} ({columns}): needs {index}", path.last().unwrap()),
        };
        says.replace(&id, "$")
    });
    assert_eq!(says.collect::<Vec<_>>(), expected);
    for Finding {
        why,
        path,
        name,
        columns,
        ..
    } in findings
    {
        let mut wanted = order(writer, &path).await.unwrap();
        let parts = &mut wanted.draft.parts;
        let fix = if let Why::Key { index } = why {
            let sorted = columns.iter().map(|name| Sorted {
                name: name.clone(),
                descending: false,
            });
            let now = Part {
                method: editor.methods.first().copied().unwrap_or_default().into(),
                name: index.clone(),
                columns: sorted.collect(),
                ..Part::new(PartKind::Index)
            };
            parts.push(Drafted { was: None, now });
            Fix::Add {
                name: index,
                columns,
            }
        } else {
            parts.retain(|part| part.now.name != name);
            Fix::Drop { name }
        };
        let shown = indexes::plan(reader, Some(editor), &path, fix)
            .await
            .unwrap();
        let (work, done) = reshape(driver, product, writer, &wanted).await.unwrap();
        assert_eq!(shown.statements, work.statements);
        assert!(done.error.is_none(), "{:?}: {work:#?}", done.error);
    }
    assert_eq!(find().await, []);
    assert!(editor.alter.contains(&PartKind::Index));
    for sql in drop {
        run(&mut execution, &sql.replace('$', &id)).await.unwrap();
    }
}

/// Compares two nodes, the one to follow then the one to change, once the SQL of each side ran. `$`
/// is a name of this run, and `drop` runs on the second one. `expected` has a line for each difference: `+`, `-` or `~`,
/// what it is and its name, then `!` when Rowdeo does not write it. Then brings the second one to
/// the first through the form of the table, and only what Rowdeo does not write is left. Tables
/// that are not there are made in the order of their names.
pub async fn check_structure(
    driver: &dyn Driver,
    product: &str,
    [source, target]: [(&dyn Session, &[&str]); 2],
    [first, second, drop]: [&[&str]; 3],
    expected: &[&str],
) {
    let editor = find(driver, product).capabilities.editor.as_ref().unwrap();
    let rules = Rules { driver, editor };
    let id = format!("st{}", std::process::id());
    for (session, statements) in [(source.0, first), (target.0, second)] {
        let mut execution = session.open().await.unwrap();
        for sql in statements {
            let sql = sql.replace('$', &id);
            let done = run(&mut execution, &sql).await;
            done.unwrap_or_else(|error| panic!("{error}: {sql}"));
        }
    }
    let parents = [source.1, target.1].map(|parent| {
        let names = parent.iter().map(|name| name.replace('$', &id));
        names.collect::<Vec<_>>()
    });
    let tables = async |session: &dyn Session, parent: &[String]| -> Vec<String> {
        let nodes = session.introspect(parent).await.unwrap().into_iter();
        let names = nodes
            .map(|node| node.name)
            .filter(|name| name.contains(&id));
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    };
    let names = tables(source.0, &parents[0]).await;
    let paths = |name: &String| {
        let path = |parent: &Vec<String>| [&parent[..], std::slice::from_ref(name)].concat();
        [path(&parents[0]), path(&parents[1])]
    };
    let compare = async |name: &String, create: bool| {
        let [from, to] = paths(name);
        let places = [(source.0, &from), (target.0, &to)];
        let [a, b] = places.map(|(session, path)| structure::Place { session, path });
        structure::compare(rules, a, b, create).await
    };
    let mut says = vec![];
    let there = tables(target.0, &parents[1]).await;
    for name in &names {
        let create = !there.contains(name);
        let gap = compare(name, create).await.unwrap();
        assert_eq!(gap.reason, None);
        let mut chosen = vec![];
        for (at, found) in gap.differences.iter().enumerate() {
            let sign = match (&found.source, &found.target) {
                (Some(_), None) => '+',
                (None, _) => '-',
                _ => '~',
            };
            let what = format!("{:?}", found.what).to_lowercase();
            let what = what.trim_start_matches("part(").trim_end_matches(')');
            let not = if found.reason.is_some() { " !" } else { "" };
            says.push(format!("{name} {sign}{what} {}{not}", found.name).replace(&id, "$"));
            if found.reason.is_none() {
                chosen.push(at);
            }
        }
        if chosen.is_empty() && !create {
            continue;
        }
        let [from, to] = paths(name);
        let wish = Wish {
            create,
            chosen,
            without: vec![],
            state: gap.state.clone(),
        };
        let places = [(source.0, &from), (target.0, &to)];
        let [a, b] = places.map(|(session, path)| structure::Place { session, path });
        let shown = structure::align(rules, a, b, &wish).await.unwrap();
        let order = Order {
            path: to.clone(),
            create,
            draft: shown.draft,
            state: gap.state[1].clone(),
        };
        let (work, done) = reshape(driver, product, target.0, &order).await.unwrap();
        assert_eq!(shown.work.statements, work.statements);
        assert!(done.error.is_none(), "{:?}: {work:#?}", done.error);
        if !create {
            // The target is not as it was compared any more.
            structure::align(rules, a, b, &wish).await.unwrap_err();
        }
    }
    assert_eq!(says, expected);
    for name in &names {
        let left = compare(name, false).await.unwrap().differences;
        let left: Vec<_> = left.iter().filter(|left| left.reason.is_none()).collect();
        assert!(left.is_empty(), "{name}: {left:#?}");
    }
    let mut execution = target.0.open().await.unwrap();
    for sql in drop {
        run(&mut execution, &sql.replace('$', &id)).await.unwrap();
    }
}

/// How the plan of a statement says that it reads its only table.
pub async fn reads(session: &dyn Session, sql: &str, measure: bool) -> Reads {
    let mut execution = session.open().await.unwrap();
    let ways = session.explain(sql, measure);
    let plan = plan::explain(&mut *execution, &ways, &vec![], measure).await;
    let mut steps = plan.unwrap().steps;
    let mut found = vec![];
    while let Some(mut step) = steps.pop() {
        found.extend(step.reads.take());
        steps.append(&mut step.steps);
    }
    let [reads] = &*found else {
        panic!("one table: {found:?} in {sql}");
    };
    reads.clone()
}

/// `table` must have a number `id`, from 1 to 3, and a `name`; `value` is a parameter named `id`.
/// Gives the plan of a query on it, then the same measured when the database can.
pub async fn check_plans(
    driver: &dyn Driver,
    product: &str,
    config: ConnectConfig,
    table: &str,
    value: &str,
) -> Vec<Plan> {
    let capabilities = find(driver, product).capabilities;
    let session = connect(driver, product, config.clone()).await.unwrap();
    let query = format!(
        "SELECT name, count(*) AS n FROM {table} WHERE id >= {value} GROUP BY name ORDER BY n"
    );
    let write = format!("INSERT INTO {table} SELECT id + 100, name FROM {table} WHERE id = 1");
    if !capabilities.explain {
        assert!(session.explain(&query, false).is_empty());
        return vec![];
    }
    let values: Values = vec![("id".into(), Some("2".into()))];
    let explain = async |session: &dyn Session, sql: &str, measure| {
        let given = if sql == query { values.clone() } else { vec![] };
        let mut execution = session.open().await?;
        let ways = session.explain(sql, measure);
        plan::explain(&mut *execution, &ways, &given, measure).await
    };
    let count = async || {
        let mut execution = session.open().await.unwrap();
        let counted = run(&mut execution, &format!("SELECT count(*) FROM {table}")).await;
        counted.unwrap().1[0][0].clone().unwrap()
    };

    let estimated = explain(&*session, &query, false).await.unwrap();
    assert!(!estimated.steps.is_empty() && !estimated.text.is_empty());
    assert!(!estimated.measured);
    // Some databases only plan what reads. None may write.
    let planned = explain(&*session, &write, false).await;
    assert!(planned.is_ok_and(|plan| !plan.steps.is_empty()) || product == "clickhouse");
    assert_eq!(count().await, "3", "planning a statement ran it");
    // The error of a mistake is the one of the server.
    let wrong = explain(&*session, "SELECT * FROM no_such_table", false).await;
    assert!(matches!(wrong, Err(Error::Server { .. })), "{wrong:?}");
    if !capabilities.measure {
        return vec![estimated];
    }

    if find(driver, product).read_only {
        let read_only = ConnectConfig {
            read_only: true,
            ..config
        };
        let session = connect(driver, product, read_only).await.unwrap();
        let refused = explain(&*session, &write, true).await.unwrap_err();
        assert!(
            refused.to_string().starts_with(READ_ONLY_REFUSAL),
            "{refused}"
        );
        assert_eq!(count().await, "3");
        let read = explain(&*session, &query, true).await.unwrap();
        assert!(read.measured && !read.steps.is_empty());
    }
    let measured = explain(&*session, &query, true).await.unwrap();
    assert!(measured.measured && !measured.steps.is_empty());
    assert_eq!(count().await, "3");
    // As the interface says: it really runs, once, or the plan says that it did not write.
    let written = explain(&*session, &write, true).await.unwrap();
    assert!(!written.steps.is_empty());
    let expected = if written.writes_left_out { "3" } else { "4" };
    assert_eq!(count().await, expected, "a measured statement runs once");
    assert_eq!(written.writes_left_out, product == "mysql");
    vec![estimated, measured]
}

/// Lists of values, as the linked blocks of documents give them: what the grid shows of a value
/// finds its row again, and no other. `types` are those of a large integer, a decimal with two
/// digits after the point, a date, a time with microseconds and a text; `end` closes the table.
pub async fn check_lists(
    driver: &dyn Driver,
    product: &str,
    config: ConnectConfig,
    types: [&str; 5],
    end: &str,
) {
    let product = find(driver, product);
    assert!(product.capabilities.lists);
    let session = connect(driver, product.id, config).await.unwrap();
    let mut execution = session.open().await.unwrap();
    let names = ["big", "amount", "day", "moment", "word"];
    let own = session.parameters("SELECT :a").is_empty();
    let null = |type_name: &str| match own {
        true => format!("Nullable({type_name})"),
        false => type_name.to_owned(),
    };
    let columns: Vec<_> = names
        .iter()
        .zip(types)
        .map(|(name, type_name)| format!("{name} {}", null(type_name)))
        .collect();
    let drop = "DROP TABLE IF EXISTS linked_values";
    let texts = ["it's", "' OR 1=1 --", "a\\b \"é🦀\"", ""];
    let literal = |text: &str| driver.literal("text", &Some(text.into())).unwrap();
    let rows = [
        ("9007199254740993", "0.10", "2024-02-29", "12:34:56.123456"),
        (
            "9007199254740992",
            "90071992547409.93",
            "2024-03-01",
            "12:34:56.123457",
        ),
        ("0", "90071992547409.92", "1969-12-31", "00:00:00"),
        (
            "-9223372036854775807",
            "-0.01",
            "2024-03-10",
            "02:30:00.000001",
        ),
    ];
    let mut values: Vec<_> = rows
        .iter()
        .zip(texts)
        .enumerate()
        .map(|(n, ((big, amount, day, time), word))| {
            let word = literal(word);
            format!("({n}, {big}, {amount}, '{day}', '{day} {time}', {word})")
        })
        .collect();
    values.push("(4, NULL, NULL, NULL, NULL, NULL)".into());
    for sql in [
        drop.to_owned(),
        format!(
            "CREATE TABLE linked_values (id int, {}) {end}",
            columns.join(", ")
        ),
        format!("INSERT INTO linked_values VALUES {}", values.join(", ")),
    ] {
        run(&mut execution, &sql)
            .await
            .unwrap_or_else(|error| panic!("{error}: {sql}"));
    }
    let mut failed = vec![];
    for (name, type_name) in names.iter().zip(types) {
        let sql = format!("SELECT {name} FROM linked_values ORDER BY id");
        let (_, shown) = run(&mut execution, &sql).await.unwrap();
        let shown: Vec<_> = shown.iter().filter_map(|row| row[0].clone()).collect();
        assert_eq!(shown.len(), 4);
        let mark = match own {
            true => format!("{{ids:{type_name}}}"),
            false => ":ids".into(),
        };
        // A column, then an expression, whose type the server may see in another way.
        for left in [(*name).to_owned(), format!("coalesce({name}, {name})")] {
            let sql = format!("SELECT id FROM linked_values WHERE {left} IN ({mark}) ORDER BY id");
            for wanted in [
                vec![0],
                vec![1],
                vec![2],
                vec![3],
                vec![0, 2],
                vec![0, 1, 2, 3],
            ] {
                let list: Vec<_> = wanted.iter().map(|n: &usize| shown[*n].clone()).collect();
                let given = [("ids".to_owned(), list)];
                let (spread, given) =
                    list::spread(session.as_ref(), driver.dialect(), &sql, &given).unwrap();
                let started = execution.start_with(&spread, &given).await;
                let found = match started {
                    Ok(_) => rest(&mut execution).await,
                    Err(error) => Err(error),
                };
                let expected: Vec<_> = wanted.iter().map(|n| vec![Some(n.to_string())]).collect();
                if !matches!(&found, Ok(found) if *found == expected) {
                    failed.push(format!("{left} {given:?}: {found:?}"));
                }
            }
        }
    }
    // As many as there can be.
    let many: Vec<_> = (0..list::MAX_VALUES).map(|n| n.to_string()).collect();
    let mark = if own {
        format!("{{ids:{}}}", types[0])
    } else {
        ":ids".into()
    };
    let sql = format!("SELECT id FROM linked_values WHERE big IN ({mark})");
    let (spread, given) = list::spread(
        session.as_ref(),
        driver.dialect(),
        &sql,
        &[("ids".into(), many)],
    )
    .unwrap();
    execution.start_with(&spread, &given).await.unwrap();
    assert_eq!(rest(&mut execution).await.unwrap(), [[Some("2".into())]]);
    // The sidecar writes the booleans of every database this way.
    let mark = if own { "{ids:Bool}" } else { ":ids" };
    let flag = format!("SELECT id FROM linked_values WHERE (id = 1) IN ({mark})");
    let one = [("ids".into(), vec!["1".into()])];
    let (spread, given) = list::spread(session.as_ref(), driver.dialect(), &flag, &one).unwrap();
    execution.start_with(&spread, &given).await.unwrap();
    assert_eq!(rest(&mut execution).await.unwrap(), [[Some("1".into())]]);
    // A text is no number: at worst nothing is found, and not the row with 0.
    let (spread, given) = list::spread(
        session.as_ref(),
        driver.dialect(),
        &sql,
        &[("ids".into(), vec!["abc".into()])],
    )
    .unwrap();
    let wrong = match execution.start_with(&spread, &given).await {
        Ok(_) => rest(&mut execution).await,
        Err(error) => Err(error),
    };
    // MySQL and MariaDB read any text as a number, in every comparison: the wiki says so.
    let reads_texts = matches!(product.id, "mysql" | "mariadb");
    if matches!(&wrong, Ok(rows) if !rows.is_empty()) && !reads_texts {
        failed.push(format!("abc is taken for {wrong:?}"));
    }
    let mut execution = session.open().await.unwrap();
    run(&mut execution, drop).await.unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The form of the editor as it opens on a table.
pub async fn order(session: &dyn Session, path: &[String]) -> Result<Order> {
    fn kept<T>(items: Vec<T>) -> Vec<Drafted<T>> {
        let items = items.into_iter().enumerate();
        let items = items.map(|(at, now)| Drafted { was: Some(at), now });
        items.collect()
    }
    let (design, state) = design::read(session, path).await?;
    Ok(Order {
        path: path.to_vec(),
        create: false,
        draft: design::Draft {
            columns: kept(design.columns),
            parts: kept(design.parts),
        },
        state,
    })
}

/// Reviews what the form holds, then runs it.
pub async fn reshape(
    driver: &dyn Driver,
    product: &str,
    session: &dyn Session,
    order: &Order,
) -> Result<(Work, Applied)> {
    let editor = find(driver, product).capabilities.editor.as_ref().unwrap();
    let work = design::review(driver, editor, session, order).await?;
    let done = design::run(driver, editor, session, order, &work.statements).await?;
    Ok((work, done))
}

/// Changes a table that someone else made, then makes one with all that the form offers, in names
/// that need quotes. `types` are an integer, a wider one, and a text that a key can use.
#[allow(clippy::too_many_lines)]
pub async fn check_design(driver: &dyn Driver, product: &str, site: Site<'_>, types: [&str; 3]) {
    let product = find(driver, product);
    let editor = product.capabilities.editor.as_ref().unwrap();
    let [integer, wide, text] = types;
    let session = connect(driver, product.id, site.config.clone())
        .await
        .unwrap();
    let session = &*session;
    let name = |what: &str| format!("{what} é'\"`]; {}", std::process::id());
    let table = name("shape");
    let sql = |name: &str| format!("{}{}", site.prefix, driver.quote(name));
    let path = |name: &str| -> Vec<String> {
        let parent = site.parent.iter().copied();
        parent.chain([name]).map(Into::into).collect()
    };
    let write = async |sql: String| {
        let mut execution = session.open().await.unwrap();
        let done = run(&mut execution, &sql).await;
        done.unwrap_or_else(|error| panic!("{error}: {sql}"))
    };
    let read = async |name: &str| design::read(session, &path(name)).await.unwrap();
    let order = async |name: &str| order(session, &path(name)).await.unwrap();
    let review = async |order: &Order| design::review(driver, editor, session, order).await;
    let apply = async |order: &Order, work: &Work| {
        design::run(driver, editor, session, order, &work.statements).await
    };
    let does = async |order: &Order| {
        let work = review(order).await.unwrap();
        let done = apply(order, &work).await.unwrap();
        assert!(done.error.is_none(), "{:?}: {work:#?}", done.error);
        assert_eq!(done.count, work.statements.len());
    };
    let new = |now: Field| Drafted { was: None, now };
    let field = |name: &str, type_name: &str, nullable: bool| Field {
        name: name.into(),
        type_name: type_name.into(),
        nullable: nullable || !editor.nullable,
        ..Field::default()
    };
    let part = |kind, title: &str, columns: &[&str]| {
        let method = editor.methods.first().filter(|_| kind == PartKind::Index);
        let columns = columns.iter().map(|name| Sorted {
            name: (*name).into(),
            descending: false,
        });
        Drafted {
            was: None,
            now: Part {
                name: format!("{title} {}", std::process::id()),
                columns: columns.collect(),
                method: method.map_or("", |method| method).into(),
                ..Part::new(kind)
            },
        }
    };

    write(format!("CREATE TABLE {} {}", sql(&table), site.table)).await;
    write(format!(
        "INSERT INTO {} (id, name) VALUES (1, 'x')",
        sql(&table)
    ))
    .await;
    let mut wanted = order(&table).await;
    let nothing = review(&wanted).await.unwrap_err().to_string();
    assert_eq!(nothing, "Nothing changed.");
    let names = wanted.draft.columns.iter().map(|column| &*column.now.name);
    assert_eq!(names.collect::<Vec<_>>(), ["id", "name"]);

    // A new name, and a new column that the rows get too.
    let label = name("label");
    wanted.draft.columns[1].now.name.clone_from(&label);
    let mut added = field("added", integer, true);
    added.default = Some("7".into());
    wanted.draft.columns.push(new(added));
    let stale = order(&table).await;
    let work = review(&wanted).await.unwrap();
    // Nothing runs that was not reviewed.
    let mut other = work.clone();
    other.statements[0].push(' ');
    apply(&wanted, &other).await.unwrap_err();
    assert_eq!(order(&table).await.state, stale.state);
    does(&wanted).await;
    let rows = format!(
        "SELECT id, {}, added FROM {}",
        driver.quote(&label),
        sql(&table)
    );
    let text_of = |value: &str| Some(value.to_owned());
    let expected = vec![vec![text_of("1"), text_of("x"), text_of("7")]];
    assert_eq!(write(rows.clone()).await.1, expected);

    // What the form shows is not the table any more.
    let mut late = stale;
    late.draft.columns.push(new(field("late", integer, true)));
    let refused = review(&late).await.unwrap_err().to_string();
    assert!(refused.contains("changed since"), "{refused}");

    // Another type and another default, alone.
    let mut wanted = order(&table).await;
    let column = &mut wanted.draft.columns[2].now;
    wide.clone_into(&mut column.type_name);
    column.default = Some("9".into());
    let work = review(&wanted).await.unwrap();
    assert!(work.lost.iter().any(|lost| lost.contains("added")));
    does(&wanted).await;
    let now = write(rows).await.1;
    // ClickHouse does that, and the user was told.
    let told = work.lost.iter().any(|lost| lost.contains("the new one"));
    assert_eq!(now[0][2], text_of(if told { "9" } else { "7" }));

    // An index comes and goes.
    if editor.alter.contains(&PartKind::Index) {
        let mut wanted = order(&table).await;
        let before = wanted.draft.parts.len();
        let index = part(PartKind::Index, "by label", &[&label]);
        wanted.draft.parts.push(index);
        does(&wanted).await;
        let mut wanted = order(&table).await;
        assert_eq!(wanted.draft.parts.len(), before + 1);
        let index = &wanted.draft.parts[before].now;
        assert_eq!(index.fixed, None);
        assert_eq!(index.columns[0].name, label);
        wanted.draft.parts.pop();
        does(&wanted).await;
        assert_eq!(read(&table).await.0.parts.len(), before);
    }

    // SQL typed by the user stays in its place.
    for bad in ["int; DROP TABLE x", "int) --", "int, b int", "'"] {
        let mut wanted = order(&table).await;
        wanted.draft.columns.push(new(field("bad", bad, true)));
        review(&wanted).await.unwrap_err();
        let mut bad_default = field("bad", integer, true);
        bad_default.default = Some(bad.replace("int", "1"));
        wanted.draft.columns.pop();
        wanted.draft.columns.push(new(bad_default));
        review(&wanted).await.unwrap_err();
    }

    // After an error, exactly what was said is there.
    if editor.alter.contains(&PartKind::Unique) || editor.unique_index {
        write(format!("INSERT INTO {} (id) VALUES (2)", sql(&table))).await;
        let mut wanted = order(&table).await;
        wanted.draft.columns.push(new(field("more", integer, true)));
        let mut unique = part(PartKind::Unique, "only", &["added"]);
        if !editor.alter.contains(&PartKind::Unique) {
            unique = part(PartKind::Index, "only", &["added"]);
            unique.now.unique = true;
        }
        write(format!("UPDATE {} SET added = 5", sql(&table))).await;
        wanted.draft.parts.push(unique);
        let work = review(&wanted).await.unwrap();
        assert!(work.all_or_nothing);
        let done = apply(&wanted, &work).await.unwrap();
        assert!(done.error.is_some());
        assert_eq!(done.count, 0);
        assert_eq!(order(&table).await.state, wanted.state);
        write(format!("DELETE FROM {} WHERE id = 2", sql(&table))).await;
    }

    // A read-only connection refuses, even without the checks of the sidecar.
    if product.read_only {
        let config = ConnectConfig {
            read_only: true,
            ..site.config.clone()
        };
        let guarded = connect(driver, product.id, config).await.unwrap();
        let mut wanted = order(&table).await;
        wanted.draft.columns.push(new(field("no", integer, true)));
        let work = review(&wanted).await.unwrap();
        let done = design::run(driver, editor, &*guarded, &wanted, &work.statements).await;
        assert!(done.is_err() || done.is_ok_and(|done| done.error.is_some() && done.count == 0));
        assert_eq!(order(&table).await.state, wanted.state);
    }

    // The last column goes, and its values with it.
    let mut wanted = order(&table).await;
    wanted.draft.columns.pop();
    let work = review(&wanted).await.unwrap();
    assert!(work.lost[0].contains("added"), "{:?}", work.lost);
    does(&wanted).await;
    assert_eq!(read(&table).await.0.columns.len(), 2);

    // A new table, with one part of each kind.
    let made = name("made");
    let mut id = field("id", integer, false);
    id.automatic = editor.automatic;
    let mut label = field(&label, text, true);
    label.default = Some("'it''s'".into());
    let mut parts = vec![];
    for kind in editor.create {
        parts.push(match kind {
            PartKind::Primary => part(*kind, "pk", &["id"]),
            PartKind::Unique => part(*kind, "uq", &["other", "id"]),
            PartKind::Index => part(*kind, "ix", &["label"]),
            PartKind::Check => {
                let mut check = part(*kind, "ck", &[]);
                check.now.expression = format!("{} > 0", driver.quote("amount"));
                check
            }
            PartKind::Foreign => {
                let mut key = part(*kind, "fk", &["other"]);
                key.now.to = path(&table);
                key.now.others = vec!["id".into()];
                key
            }
        });
    }
    label.name = "label".into();
    let wanted = Order {
        path: path(&made),
        create: true,
        draft: design::Draft {
            columns: vec![
                new(id),
                new(field("other", integer, false)),
                new(field("amount", wide, true)),
                new(label),
            ],
            parts,
        },
        state: String::new(),
    };
    does(&wanted).await;
    // Its name is taken now.
    review(&wanted).await.unwrap_err();
    let shown = order(&made).await;
    let nothing = review(&shown).await.unwrap_err().to_string();
    assert_eq!(nothing, "Nothing changed.");
    let kinds = |order: &Order| {
        let parts = order.draft.parts.iter();
        let mut kinds: Vec<_> = parts
            .map(|part| (format!("{:?}", part.now.kind), part.now.fixed.is_some()))
            .collect();
        kinds.sort();
        kinds
    };
    assert_eq!(kinds(&shown), kinds(&wanted), "{:#?}", shown.draft.parts);
    for column in &shown.draft.columns {
        assert_eq!(
            column.now.automatic,
            editor.automatic && column.now.name == "id"
        );
    }
    if editor.create.contains(&PartKind::Foreign) {
        let mut parts = shown.draft.parts.iter();
        let key = parts
            .find(|part| part.now.kind == PartKind::Foreign)
            .unwrap();
        assert_eq!(key.now.to, path(&table));
        assert_eq!(key.now.others, ["id"]);
    }
    let ids = if editor.automatic {
        ("", "")
    } else {
        ("id, ", "1, ")
    };
    write(format!(
        "INSERT INTO {} ({}other, amount) VALUES ({}1, 5)",
        sql(&made),
        ids.0,
        ids.1
    ))
    .await;
    let rows = write(format!("SELECT id, label FROM {}", sql(&made)))
        .await
        .1;
    assert_eq!(rows, [[text_of("1"), text_of("it's")]]);

    // Everything that can go goes.
    let mut wanted = order(&made).await;
    let stays = |part: &Drafted<Part>| !editor.alter.contains(&part.now.kind);
    wanted.draft.parts.retain(stays);
    // Numbers need the key in MySQL.
    if editor.automatic_later {
        wanted.draft.columns[0].now.automatic = false;
    }
    if wanted.draft.parts.len() < editor.create.len() {
        does(&wanted).await;
        let left = read(&made).await.0.parts.len();
        assert_eq!(left, wanted.draft.parts.len());
    }
    for name in [&made, &table] {
        write(format!("DROP TABLE {}", sql(name))).await;
    }
}

/// A procedure or a function for `check_routines`.
pub struct Made<'a> {
    pub kind: NodeKind,
    /// As in the tree view.
    pub path: &'a [&'a str],
    /// The statement that makes it, which holds the text `one` once.
    pub create: &'a str,
    pub drop: &'a str,
    /// What `Session::call` writes, and the only value of its last result. No value to bind.
    pub call: &'a str,
}

/// Edits a routine that it makes, and checks that nothing is lost or overwritten.
pub async fn check_routines(
    driver: &dyn Driver,
    product: &str,
    config: ConnectConfig,
    made: Made<'_>,
) {
    let product = find(driver, product);
    let routines = product.capabilities.routines.unwrap();
    let session = connect(driver, product.id, config.clone()).await.unwrap();
    let session = &*session;
    let path: Vec<String> = made.path.iter().map(ToString::to_string).collect();
    let (name, parent) = path.split_last().unwrap();
    let write = async |sql: &str| {
        let mut execution = session.open().await.unwrap();
        let done = run(&mut execution, sql).await;
        done.unwrap_or_else(|error| panic!("{error}: {sql}"));
    };
    let node = async |session: &dyn Session| {
        let nodes = session.routines(parent).await.unwrap();
        nodes
            .into_iter()
            .find(|node| node.name == *name && node.kind == made.kind)
    };
    write(made.create).await;
    assert!(node(session).await.is_some());
    let first = session.routine(&path, made.kind).await.unwrap();
    assert!(first.sql.contains("one"), "{}", first.sql);

    let script = session.call(&path, made.kind).await.unwrap();
    assert_eq!(script, made.call);
    let value = async || {
        let mut execution = session.open().await.unwrap();
        let mut rows = vec![];
        for statement in driver.split(&script) {
            let result = run(&mut execution, statement).await;
            let result = result.unwrap_or_else(|error| panic!("{error}: {statement}"));
            rows = result.1;
        }
        rows.into_iter().flatten().flatten().next()
    };
    assert_eq!(value().await.as_deref(), Some("one"));

    if product.read_only {
        let config = ConnectConfig {
            read_only: true,
            ..config
        };
        let reader = connect(driver, product.id, config).await.unwrap();
        assert!(node(&*reader).await.is_some());
        assert_eq!(reader.routine(&path, made.kind).await.unwrap(), first);
        if routines.edit {
            let sql = first.sql.replace("one", "no");
            let plan = reader.plan_routine(&path, made.kind, &sql, &first);
            let statements = plan.await.unwrap().statements;
            let refused = reader.replace(&path, made.kind, &sql, &first, &statements);
            refused.await.unwrap_err();
            assert_eq!(value().await.as_deref(), Some("one"));
        }
    }

    if routines.edit {
        let review = async |sql: &str, known: &Routine| {
            routine::review(session, &path, made.kind, sql, &known.state).await
        };
        let ready = async |sql: &str, known: &Routine| match review(sql, known).await {
            Ok(routine::Review::Ready(plan)) => plan.statements,
            other => panic!("{other:?}: {sql}"),
        };
        let replace = async |sql: &str, known: &Routine, statements: &[String]| {
            routine::run(session, &path, made.kind, sql, &known.state, statements).await
        };
        assert_eq!(
            review(&first.sql, &first).await.unwrap(),
            routine::Review::Same
        );
        let sql = first.sql.replace("one", "two é");
        let statements = ready(&sql, &first).await;
        assert!(statements.iter().any(|one| one.trim() == sql.trim()));
        // Reading does nothing, and neither does what was not reviewed.
        assert_eq!(value().await.as_deref(), Some("one"));
        replace(&sql, &first, &statements[1..]).await.unwrap_err();
        assert_eq!(session.routine(&path, made.kind).await.unwrap(), first);
        let second = replace(&sql, &first, &statements).await.unwrap();
        assert_eq!(value().await.as_deref(), Some("two é"));
        assert_ne!(second.state, first.state);

        // Somebody changed it since: `first` is old.
        let mine = first.sql.replace("one", "mine");
        let changed = review(&mine, &first).await.unwrap();
        assert_eq!(changed, routine::Review::Changed(second.clone()));
        let statements = ready(&mine, &second).await;
        replace(&mine, &first, &statements).await.unwrap_err();
        assert_eq!(value().await.as_deref(), Some("two é"));

        // The server refuses the text, and the old one stays. So does it with a second statement,
        // but in T-SQL, where all that follows is in the body of the procedure.
        let is_body = product.id == "sqlserver" && made.kind == NodeKind::Procedure;
        for bad in [
            format!("{} FROM FROM", mine.trim_end().trim_end_matches(';')),
            format!("{};\n{}", mine.trim_end().trim_end_matches(';'), made.drop),
        ]
        .into_iter()
        .take(if is_body { 1 } else { 2 })
        {
            if let Ok(routine::Review::Ready(plan)) = review(&bad, &second).await {
                let done = replace(&bad, &second, &plan.statements).await;
                assert!(done.is_err(), "{bad}");
            }
            let now = session.routine(&path, made.kind).await.unwrap();
            assert_eq!(now, second, "{bad}");
        }
        let sql = second.sql.replace("two", "three");
        let statements = ready(&sql, &second).await;
        replace(&sql, &second, &statements).await.unwrap();
        assert_eq!(value().await.as_deref(), Some("three é"));
    }

    write(made.drop).await;
    assert_eq!(node(session).await, None);
    session.routine(&path, made.kind).await.unwrap_err();
}
