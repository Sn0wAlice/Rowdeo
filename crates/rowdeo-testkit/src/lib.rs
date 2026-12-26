//! What every database must pass, against a real server. A driver runs `check` once per product,
//! and adds tests of its own for its types and its oddities.

use std::{sync::Arc, time::Duration};

use rowdeo_core::{
    Address, Cell, Change, Column, ConnectConfig, Driver, Error, Execution, Exploration,
    ExploreQuery, NodeKind, Product, READ_ONLY_REFUSAL, Result, Secret, Session, Sort, TableQuery,
    Values, explore::Scope,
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
    let mut rows = vec![];
    loop {
        // Small on purpose: the rows must come in several batches.
        let batch = execution.next_batch(2).await?;
        assert!(batch.rows.len() <= 2, "a batch is larger than asked");
        rows.extend(batch.rows);
        if batch.done {
            return Ok((columns, rows));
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
    assert_eq!(rows, contract());

    tables(session.as_ref(), &path).await;
    if product.capabilities.explore {
        explore(session.as_ref(), &path).await;
    }
    errors(&sample, product).await;
    if product.read_only {
        read_only(&sample, product, &path).await;
    }
    if let Some(slow) = sample.slow {
        cancel(session.as_ref(), slow).await;
    }
    edit(session.as_ref(), &path).await;
}

fn contract() -> Vec<Vec<Cell>> {
    let row = |(id, name): (&str, Option<&str>)| vec![Some(id.into()), name.map(Into::into)];
    CONTRACT.into_iter().map(row).collect()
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
