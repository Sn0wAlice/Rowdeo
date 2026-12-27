//! Exports from every database, by the real binary. A Parquet file is read again, and must hold
//! what the grid shows. The servers and files are those of `testdata`.

mod support;

use std::{fs, io::BufReader, path::Path};

use chrono::{DateTime, NaiveDate, TimeDelta};
use parquet::{
    file::reader::{FileReader, SerializedFileReader},
    record::Field,
};
use serde_json::{Value, json};
use support::Sidecar;

fn export(sidecar: &mut Sidecar, path: &Value, format: &str, file: &Path) -> Value {
    sidecar.open(path);
    let params = json!({
        "queryId": "q", "file": file, "format": format, "title": "Rows", "path": path,
    });
    sidecar.ok("export", params)
}

/// What the grid shows, for a value read from the file.
fn text(field: &Field) -> Option<String> {
    Some(match field {
        Field::Null => return None,
        Field::Date(days) => (NaiveDate::default() + TimeDelta::days(i64::from(*days))).to_string(),
        Field::TimestampMicros(micros) => {
            let at = DateTime::from_timestamp_micros(*micros).unwrap();
            at.naive_utc().to_string()
        }
        Field::Str(text) => text.clone(),
        Field::Bool(value) => value.to_string(),
        Field::Long(value) => value.to_string(),
        Field::Double(value) => value.to_string(),
        Field::Decimal(_) => field.to_string(),
        other => panic!("unexpected {other:?}"),
    })
}

fn is_same(field: &Field, cell: &Option<String>) -> bool {
    let (Some(found), Some(cell)) = (text(field), cell) else {
        return matches!(field, Field::Null) && cell.is_none();
    };
    let shortest = |text: &str| match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text.to_owned(),
    };
    match field {
        Field::Bool(_) => found.starts_with(cell.as_str()),
        Field::Double(value) => cell
            .parse()
            .is_ok_and(|cell: f64| cell == *value || cell.is_nan() && value.is_nan()),
        Field::Decimal(_) => shortest(&found) == shortest(cell),
        // The servers answer in UTC.
        Field::TimestampMicros(_) => {
            let cell = cell.strip_suffix("+00").unwrap_or(cell);
            shortest(&found) == shortest(cell)
        }
        _ => found == *cell,
    }
}

fn exports(product: &str, tables: &[&[&str]]) {
    let mut sidecar = Sidecar::connect(product);
    let folder = tempfile::tempdir().unwrap();
    // To look at them with other programs.
    let kept = std::env::var("ROWDEO_KEEP_EXPORTS").ok();
    let folder = kept.as_deref().map_or(folder.path(), Path::new);
    for path in tables {
        let path = json!(path);
        let (columns, rows) = sidecar.rows(&path);
        let name = path.as_array().unwrap().last().unwrap().as_str().unwrap();
        for (format, extension) in [
            ("csv", "csv"),
            ("json", "json"),
            ("markdown", "md"),
            ("page", "html"),
            ("excel", "xlsx"),
            ("parquet", "parquet"),
        ] {
            let file = folder.join(format!("{product} {name}.{extension}"));
            let reply = export(&mut sidecar, &path, format, &file);
            assert_eq!(reply["rows"], rows.len(), "{product} {name} {format}");
        }

        let file = |extension| folder.join(format!("{product} {name}.{extension}"));
        let json: Vec<Value> =
            serde_json::from_reader(BufReader::new(fs::File::open(file("json")).unwrap())).unwrap();
        assert_eq!(json.len(), rows.len());

        let reader = SerializedFileReader::new(fs::File::open(file("parquet")).unwrap()).unwrap();
        let types = reader.metadata().file_metadata().schema_descr();
        for (column, stored) in columns.iter().zip(types.columns()) {
            let (physical, logical) = (stored.physical_type(), stored.logical_type_ref());
            println!("{product} {name} {column}: {physical} {logical:?}");
        }
        let mut wanted: Vec<_> = rows.iter().collect();
        let mut found: Vec<_> = reader
            .get_row_iter(None)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(found.len(), wanted.len());
        // Without an order, a server may give the rows in another one each time.
        let first = |cell: &Option<String>| cell.clone().unwrap_or_default();
        wanted.sort_by_key(|row| first(&row[0]));
        found.sort_by_key(|row| first(&text(row.get_column_iter().next().unwrap().1)));
        for (found, wanted) in found.iter().zip(wanted) {
            for ((name, field), cell) in found.get_column_iter().zip(wanted) {
                assert!(is_same(field, cell), "{product} {name}: {field:?} {cell:?}");
            }
        }
    }
}

macro_rules! exports {
    ($($(#[$attribute:meta])* $product:ident: $paths:expr;)*) => { $(
        #[test]
        $(#[$attribute])*
        fn $product() {
            exports(stringify!($product), $paths);
        }
    )* };
}

exports! {
    sqlite: &[&["types"], &["orders"], &["customers"]];
    pocketbase: &[&["_collections"]];
    libsql: &[&["types"]];
    duckdb: &[&["main", "types"], &["main", "no_key"], &["main", "orders"], &["sales", "regions"]];
    csv: &[&["customers"]];
    parquet: &[&["orders"]];
    excel: &[&["customers"]];
    avro: &[&["orders"]];
    arrow: &[&["orders"]];
    postgres: &[&["rowdeo", "public", "types"], &["rowdeo", "public", "contract"], &["rowdeo", "shop", "orders"]];
    clickhouse: &[&["demo", "types"], &["demo", "contract"], &["demo", "events"]];
    mongodb: &[&["demo", "types"], &["demo", "contract"], &["demo", "orders"], &["demo", "mixed"]];
    mysql: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    mariadb: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    tidb: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    sqlserver: &[&["demo", "dbo", "types"], &["demo", "dbo", "contract"], &["demo", "shop", "orders"]];
    #[ignore = "its server is not started by default"]
    timescaledb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    cockroachdb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    yugabytedb: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    greenplum: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    risingwave: &[&["dev", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    questdb: &[&["qdb", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    h2: &[&["rowdeo", "public", "contract"]];
    #[ignore = "its server is not started by default"]
    singlestore: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    #[ignore = "its server is not started by default"]
    doris: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
    #[ignore = "its server is not started by default"]
    starrocks: &[&["demo", "types"], &["demo", "contract"], &["shop", "orders"]];
}
