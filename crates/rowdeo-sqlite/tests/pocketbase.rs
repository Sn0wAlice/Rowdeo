//! On the file made by the PocketBase of testdata/sqlite/compose.yml.

use std::fs;

use rowdeo_core::{Change, ConnectConfig, Editing, Secret, TableQuery, Tls};
use rowdeo_sqlite::SqliteDriver;
use rowdeo_testkit::{Sample, run};

#[tokio::test]
async fn opens_the_file_of_pocketbase() {
    let made = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/sqlite/pocketbase.db"
    );
    let file = std::env::temp_dir().join(format!("rowdeo-pocketbase-{}.db", std::process::id()));
    fs::copy(made, &file).expect("the pocketbase of testdata/sqlite/compose.yml must be started");
    let config = ConnectConfig {
        host: String::new(),
        port: 0,
        user: String::new(),
        file: Some(file.to_str().unwrap().into()),
        password: Secret::default(),
        database: None,
        tls: Tls::Disable,
        read_only: false,
    };
    rowdeo_testkit::check(Sample {
        driver: &SqliteDriver,
        product: "pocketbase",
        config: config.clone(),
        table: &["contract"],
        select: "SELECT id, name FROM contract ORDER BY id",
        write: "INSERT INTO contract VALUES (5, 'no')",
        slow: Some(
            "WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s) SELECT count(*) FROM s",
        ),
    })
    .await;

    let session = rowdeo_testkit::connect(&SqliteDriver, "pocketbase", config);
    let session = session.await.unwrap();
    let editing = async |table: &str| session.editing(&[table.to_owned()]).await.unwrap();
    assert_eq!(editing("posts").await.key, ["id"]);
    // PocketBase makes the id when it is left out.
    assert_eq!(editing("posts").await.automatic, ["id"]);
    for table in ["_collections", "_superusers", "_params"] {
        assert_eq!(editing(table).await, Editing::default(), "{table}");
    }
    let posts = ["posts".to_owned()];
    let query = TableQuery {
        path: posts.to_vec(),
        filter: "title = 'Lasso'".into(),
        sort: None,
        limit: 10,
        offset: 0,
    };
    let (mut execution, sql) = session.open_table(&query).await.unwrap();
    let (columns, mut rows) = run(&mut execution, &sql).await.unwrap();
    let names = columns.into_iter().map(|column| column.name);
    let row: Vec<_> = names.zip(rows.remove(0)).collect();
    let update = Change::Update {
        row,
        values: vec![("views".into(), Some("13".into()))],
    };
    session.apply(&posts, &[update]).await.unwrap();
    drop((execution, session));
    for suffix in ["", "-wal", "-shm"] {
        fs::remove_file(format!("{}{suffix}", file.display())).ok();
    }
}
