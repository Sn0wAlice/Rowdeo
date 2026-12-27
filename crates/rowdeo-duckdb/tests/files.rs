//! Excel, Avro and Arrow files, which Rowdeo reads for DuckDB.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
};

use arrow_avro::writer::AvroWriter;
use arrow_ipc::{
    CompressionType,
    writer::{FileWriter, IpcWriteOptions, StreamWriter},
};
use duckdb::arrow::{array::*, buffer::OffsetBuffer, datatypes::*, record_batch::RecordBatch};
use rowdeo_core::{Cell, ConnectConfig, Error, NodeKind, READ_ONLY_REFUSAL, Secret, Session, Tls};
use rowdeo_duckdb::DuckDbDriver;
use rowdeo_testkit::{CONTRACT, Sample, run};
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook, XlsxError};

const PRODUCTS: [&str; 3] = ["excel", "avro", "arrow"];
const ENDLESS: &str = "SELECT count(*) FROM range(3000000) a, range(3000000) b";

/// A folder of its own for each test.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let name = format!("rowdeo-files-{}-{test}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir(&folder).unwrap();
        Self(folder)
    }

    /// The contract, as a file of this product.
    fn contract(&self, product: &str) -> PathBuf {
        let file = self.0.join(format!("contract.{product}"));
        if product == "excel" {
            let mut book = Workbook::new();
            let sheet = book.add_worksheet().set_name("contract").unwrap();
            sheet.write_row(0, 0, ["id", "name"]).unwrap();
            for (line, (id, name)) in (1..).zip(CONTRACT) {
                // Excel would round the last one as a number.
                sheet.write(line, 0, id).unwrap();
                sheet.write(line, 1, name).unwrap();
            }
            book.save(&file).unwrap();
            return file;
        }
        let ids = CONTRACT.map(|(id, _)| id.parse::<i64>().unwrap());
        let names = CONTRACT.map(|(_, name)| name);
        let rows = batch(vec![
            ("id", Arc::new(Int64Array::from(ids.to_vec()))),
            ("name", Arc::new(StringArray::from(names.to_vec()))),
        ]);
        write(&file, product, &[rows]);
        file
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
    let columns = columns.into_iter().map(|(name, array)| (name, array, true));
    RecordBatch::try_from_iter_with_nullable(columns).unwrap()
}

fn write(file: &Path, product: &str, rows: &[RecordBatch]) {
    let (schema, file) = (rows[0].schema(), File::create(file).unwrap());
    if product == "avro" {
        let mut writer = AvroWriter::new(file, schema.as_ref().clone()).unwrap();
        rows.iter().for_each(|rows| writer.write(rows).unwrap());
        writer.finish().unwrap();
    } else {
        let mut writer = FileWriter::try_new(file, &schema).unwrap();
        rows.iter().for_each(|rows| writer.write(rows).unwrap());
        writer.finish().unwrap();
    }
}

fn config(file: &Path, read_only: bool) -> ConnectConfig {
    ConnectConfig {
        host: String::new(),
        port: 0,
        user: String::new(),
        file: Some(file.to_str().unwrap().into()),
        password: Secret::default(),
        database: None,
        tls: Tls::Disable,
        read_only,
        cluster: Default::default(),
    }
}

async fn connect(product: &str, file: &Path) -> Result<Arc<dyn Session>, Error> {
    rowdeo_testkit::connect(&DuckDbDriver, product, config(file, true)).await
}

/// Name, type and values of each column.
async fn columns(session: &Arc<dyn Session>, sql: &str) -> Vec<(String, String, Vec<Cell>)> {
    let mut execution = session.open().await.unwrap();
    let (columns, rows) = run(&mut execution, sql).await.unwrap();
    let values = |index: usize| rows.iter().map(|row| row[index].clone()).collect();
    let columns = columns.into_iter().enumerate();
    columns
        .map(|(index, column)| (column.name, column.type_name, values(index)))
        .collect()
}

/// Each expected column is its name, its type, and its values from top to bottom.
async fn check(session: &Arc<dyn Session>, table: &str, expected: &[(&str, &str, &[&str])]) {
    let found = columns(session, &format!("FROM \"{table}\"")).await;
    for (found, expected) in found.iter().zip(expected) {
        let values: Vec<_> = found
            .2
            .iter()
            .map(|v| v.as_deref().unwrap_or("∅"))
            .collect();
        assert_eq!((&*found.0, &*found.1, &*values), *expected);
    }
    assert_eq!(found.len(), expected.len());
}

#[tokio::test]
async fn keep_the_common_contract() {
    let folder = Folder::new("contract");
    for product in PRODUCTS {
        let file = folder.contract(product);
        let write = format!("COPY contract TO '{}' (FORMAT csv)", file.display());
        rowdeo_testkit::check(Sample {
            driver: &DuckDbDriver,
            product,
            config: config(&file, false),
            table: &["contract"],
            select: "SELECT id, name FROM contract ORDER BY id",
            write: &write,
            slow: Some(ENDLESS),
        })
        .await;
    }
}

#[tokio::test]
async fn read_only_cannot_be_escaped() {
    let folder = Folder::new("escape");
    for product in PRODUCTS {
        let file = folder.contract(product);
        let before = fs::read(&file).unwrap();
        let files = fs::read_dir(&folder.0).unwrap().count();
        let session = connect(product, &file).await.unwrap();
        let (path, new) = (file.display(), folder.0.join("new"));
        let new = new.display();
        for sql in [
            format!("COPY contract TO '{path}' (FORMAT csv, USE_TMP_FILE false)"),
            format!("COPY contract TO '{new}'"),
            format!("EXPORT DATABASE '{new}'"),
            format!("ATTACH '{new}' AS other"),
            format!("SELECT * FROM read_text('{path}')"),
            "INSTALL httpfs".into(),
            "SET enable_external_access = true".into(),
            "RESET lock_configuration".into(),
        ] {
            let mut execution = session.open().await.unwrap();
            let error = run(&mut execution, &sql).await.unwrap_err().to_string();
            assert!(error.starts_with(READ_ONLY_REFUSAL), "{sql}: {error}");
        }
        for sql in [
            "INSERT INTO contract VALUES (5, 'no')",
            "DELETE FROM contract",
            "FROM rowdeo_rows(1)",
            "FROM rowdeo_rows(-1)",
            "FROM rowdeo_rows(NULL)",
        ] {
            let mut execution = session.open().await.unwrap();
            assert!(run(&mut execution, sql).await.is_err(), "{sql}");
        }
        // What is made in memory never reaches the file, nor the next statement.
        let mut execution = session.open().await.unwrap();
        let sql = "CREATE OR REPLACE VIEW contract AS SELECT 1 AS id";
        run(&mut execution, sql).await.unwrap();
        assert_eq!(columns(&session, "FROM contract").await[0].2.len(), 3);
        assert!(fs::read(&file).unwrap() == before, "the file changed");
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), files);
    }
}

#[tokio::test]
async fn arrow_types_lose_nothing() {
    let folder = Folder::new("arrow");
    let file = folder.0.join("types.arrow");
    let nanos = 1_700_000_000_123_456_789;
    let uuid = FixedSizeBinaryArray::try_from_iter([[0x5f; 16], [0; 16]].into_iter()).unwrap();
    let list = |items: ArrayRef| -> ArrayRef {
        let field = Arc::new(Field::new("item", items.data_type().clone(), true));
        let offsets = OffsetBuffer::from_lengths([2, 0]);
        Arc::new(ListArray::new(field, offsets, items, None))
    };
    let mut map = MapBuilder::new(None, StringBuilder::new(), Int32Builder::new());
    map.keys().append_value("k");
    map.values().append_value(1);
    map.append(true).unwrap();
    map.append(false).unwrap();
    let decimal = |text: &str| i256::from_string(text).unwrap();
    let rows = batch(vec![
        ("null", Arc::new(NullArray::new(2))),
        ("yes", Arc::new(BooleanArray::from(vec![Some(true), None]))),
        ("u64", Arc::new(UInt64Array::from(vec![u64::MAX, 0]))),
        (
            "half",
            Arc::new(Float16Array::from_iter_values([half("1.5"), half("-0.25")])),
        ),
        (
            "dec",
            Arc::new(
                Decimal128Array::from(vec![12345, -1])
                    .with_precision_and_scale(9, 2)
                    .unwrap(),
            ),
        ),
        (
            "negative",
            Arc::new(
                Decimal128Array::from(vec![12, 0])
                    .with_precision_and_scale(9, -2)
                    .unwrap(),
            ),
        ),
        (
            "wide",
            Arc::new(
                Decimal256Array::from(vec![
                    decimal("1234567890123456789012345678901234567890123"),
                    decimal("0"),
                ])
                .with_precision_and_scale(50, 3)
                .unwrap(),
            ),
        ),
        ("text", Arc::new(StringViewArray::from(vec!["é🦀 'q'", ""]))),
        (
            "bytes",
            Arc::new(BinaryArray::from(vec![&b"\x00\xffa"[..], b""])),
        ),
        ("day", Arc::new(Date32Array::from(vec![19000, -1]))),
        (
            "time",
            Arc::new(Time64NanosecondArray::from(vec![1, 86_399_999_999_999])),
        ),
        (
            "ns",
            Arc::new(TimestampNanosecondArray::from(vec![nanos, 0])),
        ),
        (
            "paris",
            Arc::new(TimestampNanosecondArray::from(vec![nanos, 0]).with_timezone("Europe/Paris")),
        ),
        (
            "utc",
            Arc::new(TimestampSecondArray::from(vec![1_700_000_000, 0]).with_timezone("UTC")),
        ),
        ("span", Arc::new(DurationSecondArray::from(vec![90, -1]))),
        (
            "months",
            Arc::new(IntervalYearMonthArray::from(vec![14, 0])),
        ),
        (
            "dict",
            Arc::new(
                ["b", "a"]
                    .into_iter()
                    .collect::<DictionaryArray<Int32Type>>(),
            ),
        ),
        (
            "dicts",
            list(Arc::new(
                ["b", "a"]
                    .into_iter()
                    .collect::<DictionaryArray<Int8Type>>(),
            )),
        ),
        (
            "times",
            list(Arc::new(
                TimestampNanosecondArray::from(vec![nanos, 0]).with_timezone("Asia/Tokyo"),
            )),
        ),
        (
            "fixed",
            Arc::new(FixedSizeListArray::from_iter_primitive::<Int32Type, _, _>(
                [Some([Some(1), None]), None],
                2,
            )),
        ),
        ("map", Arc::new(map.finish())),
        (
            "pair",
            Arc::new(StructArray::from(vec![
                (
                    Arc::new(Field::new("a", DataType::Int32, true)),
                    Arc::new(Int32Array::from(vec![1, 2])) as ArrayRef,
                ),
                (
                    Arc::new(Field::new("b c", DataType::Utf8, true)),
                    Arc::new(StringArray::from(vec![None, Some("x")])) as ArrayRef,
                ),
            ])),
        ),
        ("Text", Arc::new(Int8Array::from(vec![1, 2]))),
    ]);
    // What says that these bytes are a UUID is next to the type.
    let field = Field::new("uuid", DataType::FixedSizeBinary(16), true);
    let known = [("ARROW:extension:name".to_owned(), "arrow.uuid".to_owned())];
    let mut fields: Vec<_> = rows.schema().fields().iter().cloned().collect();
    fields.push(Arc::new(field.with_metadata(known)));
    let mut arrays = rows.columns().to_vec();
    arrays.push(Arc::new(uuid));
    // And NULL, for every type.
    for array in &mut arrays {
        let null = new_null_array(array.data_type(), 1);
        *array = duckdb::arrow::compute::concat(&[array, &null]).unwrap();
    }
    let rows = RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).unwrap();
    write(&file, "arrow", &[rows]);

    let session = connect("arrow", &file).await.unwrap();
    let mut execution = session.open().await.unwrap();
    run(&mut execution, "SET TimeZone = 'UTC'").await.unwrap();
    let expected: &[(&str, &str, &[&str])] = &[
        ("null", "VARCHAR", &["∅", "∅"]),
        ("yes", "BOOLEAN", &["true", "∅"]),
        ("u64", "UBIGINT", &["18446744073709551615", "0"]),
        ("half", "FLOAT", &["1.5", "-0.25"]),
        ("dec", "DECIMAL(9,2)", &["123.45", "-0.01"]),
        ("negative", "VARCHAR", &["1200", "0"]),
        (
            "wide",
            "VARCHAR",
            &["1234567890123456789012345678901234567890.123", "0.000"],
        ),
        ("text", "VARCHAR", &["é🦀 'q'", ""]),
        ("bytes", "BLOB", &["\\x00\\xFFa", ""]),
        ("day", "DATE", &["2022-01-08", "1969-12-31"]),
        (
            "time",
            "TIME_NS",
            &["00:00:00.000000001", "23:59:59.999999999"],
        ),
        (
            "ns",
            "TIMESTAMP_NS",
            &["2023-11-14 22:13:20.123456789", "1970-01-01 00:00:00"],
        ),
        (
            "paris",
            "TIMESTAMPTZ_NS",
            &["2023-11-14 22:13:20.123456789+00", "1970-01-01 00:00:00+00"],
        ),
        (
            "utc",
            "TIMESTAMP WITH TIME ZONE",
            &["2023-11-14 22:13:20+00", "1970-01-01 00:00:00+00"],
        ),
        ("span", "INTERVAL", &["00:01:30", "-00:00:01"]),
        ("months", "INTERVAL", &["1 year 2 months", "00:00:00"]),
        ("dict", "VARCHAR", &["b", "a"]),
        ("dicts", "VARCHAR[]", &["[b, a]", "[]"]),
        (
            "times",
            "VARCHAR[]",
            &[
                "['2023-11-14T22:13:20.123456789Z', '1970-01-01T00:00:00Z']",
                "[]",
            ],
        ),
        ("fixed", "INTEGER[2]", &["[1, NULL]", "∅"]),
        ("map", "MAP(VARCHAR, INTEGER)", &["{k=1}", "∅"]),
        (
            "pair",
            "STRUCT(a INTEGER, \"b c\" VARCHAR)",
            &["{'a': 1, 'b c': NULL}", "{'a': 2, 'b c': x}"],
        ),
        // DuckDB would take it for the other one.
        ("Text_1", "TINYINT", &["1", "2"]),
        (
            "uuid",
            "UUID",
            &[
                "5f5f5f5f-5f5f-5f5f-5f5f-5f5f5f5f5f5f",
                "00000000-0000-0000-0000-000000000000",
            ],
        ),
    ];
    let (names, rows) = run(&mut execution, "FROM types").await.unwrap();
    for (index, (name, type_name, values)) in expected.iter().enumerate() {
        let column = &names[index];
        assert_eq!((&*column.name, &*column.type_name), (*name, *type_name));
        let found: Vec<_> = rows
            .iter()
            .map(|r| r[index].as_deref().unwrap_or("∅"))
            .collect();
        assert_eq!(found, [*values, &["∅"]].concat(), "{name}");
    }
    assert_eq!(names.len(), expected.len());

    // Rather an error than a value that is not the one of the file.
    let rows = batch(vec![(
        "d",
        Arc::new(DurationNanosecondArray::from(vec![1500])),
    )]);
    write(&file, "arrow", &[rows]);
    let session = connect("arrow", &file).await.unwrap();
    let mut execution = session.open().await.unwrap();
    let error = run(&mut execution, "FROM types").await.unwrap_err();
    assert!(error.to_string().contains("finer than"), "{error}");
}

fn half(text: &str) -> <Float16Type as ArrowPrimitiveType>::Native {
    let one = Float32Array::from(vec![text.parse::<f32>().unwrap()]);
    let cast = duckdb::arrow::compute::cast(&one, &DataType::Float16).unwrap();
    cast.as_primitive::<Float16Type>().value(0)
}

#[tokio::test]
async fn reads_every_kind_of_arrow_file() {
    let folder = Folder::new("ipc");
    // More rows than DuckDB takes at a time, in uneven parts, one of them empty.
    let parts = [0..3000, 3000..3000, 3000..3001, 3001..10_000];
    let parts = parts.map(|ids| batch(vec![("id", Arc::new(Int32Array::from_iter_values(ids)))]));
    let schema = parts[0].schema();
    let file = folder.0.join("ids.arrow");
    for compression in [
        None,
        Some(CompressionType::LZ4_FRAME),
        Some(CompressionType::ZSTD),
    ] {
        let options = IpcWriteOptions::default()
            .try_with_compression(compression)
            .unwrap();
        let out = File::create(&file).unwrap();
        let mut writer = FileWriter::try_new_with_options(out, &schema, options).unwrap();
        parts.iter().for_each(|rows| writer.write(rows).unwrap());
        writer.finish().unwrap();
        let session = connect("arrow", &file).await.unwrap();
        let sql = "SELECT count(*), sum(id), count(DISTINCT id) FROM ids";
        let found = columns(&session, sql).await;
        let found: Vec<_> = found.iter().map(|c| c.2[0].as_deref().unwrap()).collect();
        assert_eq!(found, ["10000", "49995000", "10000"]);
        // In the order of the file.
        let ids = columns(&session, "SELECT id FROM ids LIMIT 5 OFFSET 2998").await;
        let ids: Vec<_> = ids[0].2.iter().flatten().collect();
        assert_eq!(ids, ["2998", "2999", "3000", "3001", "3002"]);
    }
    let stream = folder.0.join("stream.arrows");
    let mut writer = StreamWriter::try_new(File::create(&stream).unwrap(), &schema).unwrap();
    parts.iter().for_each(|rows| writer.write(rows).unwrap());
    writer.finish().unwrap();
    let session = connect("arrow", &stream).await.unwrap();
    let count = columns(&session, "SELECT count(*) FROM stream").await;
    assert_eq!(count[0].2, [Some("10000".into())]);

    // The session sees the file as it is now.
    let session = connect("arrow", &file).await.unwrap();
    write(
        &file,
        "arrow",
        &[batch(vec![(
            "other",
            Arc::new(StringArray::from(vec!["x"])),
        )])],
    );
    check(&session, "ids", &[("other", "VARCHAR", &["x"])]).await;
}

#[tokio::test]
async fn avro_types_lose_nothing() {
    let folder = Folder::new("avro");
    let file = folder.0.join("types.avro");
    // Written by hand: what other programs write, Arrow does not.
    let schema = r#"{"type":"record","name":"r","fields":[
        {"name":"n","type":["null","long"]},
        {"name":"either","type":["int","string"]},
        {"name":"feeling","type":{"type":"enum","name":"e","symbols":["HAPPY","SAD"]}},
        {"name":"id","type":{"type":"string","logicalType":"uuid"}},
        {"name":"price","type":{"type":"bytes","logicalType":"decimal","precision":9,"scale":2}},
        {"name":"day","type":{"type":"int","logicalType":"date"}},
        {"name":"at","type":{"type":"long","logicalType":"timestamp-micros"}},
        {"name":"local","type":{"type":"long","logicalType":"local-timestamp-millis"}},
        {"name":"tags","type":{"type":"array","items":"string"}},
        {"name":"counts","type":{"type":"map","values":"int"}},
        {"name":"in","type":{"type":"record","name":"s","fields":[{"name":"b","type":"bytes"}]}}
    ]}"#;
    let long = |out: &mut Vec<u8>, value: i64| {
        let mut left = ((value << 1) ^ (value >> 63)) as u64;
        while left > 0x7f {
            out.push(left as u8 | 0x80);
            left >>= 7;
        }
        out.push(left as u8);
    };
    let bytes = |out: &mut Vec<u8>, value: &[u8]| {
        long(out, value.len() as i64);
        out.extend(value);
    };
    let mut rows = vec![];
    for second in [false, true] {
        long(&mut rows, i64::from(second));
        if second {
            long(&mut rows, i64::MIN);
        }
        long(&mut rows, i64::from(second));
        if second {
            bytes(&mut rows, "é".as_bytes());
        } else {
            long(&mut rows, 7);
        }
        long(&mut rows, i64::from(second));
        bytes(&mut rows, b"5f0c1a52-1111-4222-8333-444455556666");
        bytes(&mut rows, &(-12345_i32).to_be_bytes());
        long(&mut rows, 19000);
        long(&mut rows, 1_700_000_000_123_456);
        long(&mut rows, 1_700_000_000_123);
        long(&mut rows, 1);
        bytes(&mut rows, b"a");
        long(&mut rows, 0);
        long(&mut rows, 1);
        bytes(&mut rows, b"k");
        long(&mut rows, 3);
        long(&mut rows, 0);
        bytes(&mut rows, b"\x00\xff");
    }
    let mut out = b"Obj\x01".to_vec();
    long(&mut out, 1);
    bytes(&mut out, b"avro.schema");
    bytes(&mut out, schema.as_bytes());
    long(&mut out, 0);
    out.extend([7; 16]);
    long(&mut out, 2);
    bytes(&mut out, &rows);
    out.extend([7; 16]);
    fs::write(&file, &out).unwrap();

    let session = connect("avro", &file).await.unwrap();
    let id = "5f0c1a52-1111-4222-8333-444455556666";
    let mut found = columns(
        &session,
        "SELECT * REPLACE (\"at\" AT TIME ZONE 'UTC' AS \"at\") FROM types",
    )
    .await;
    let expected: &[(&str, &str, &[&str])] = &[
        ("n", "BIGINT", &["∅", "-9223372036854775808"]),
        ("either", "VARCHAR", &["{int=7}", "{string=é}"]),
        ("feeling", "VARCHAR", &["HAPPY", "SAD"]),
        ("id", "UUID", &[id, id]),
        ("price", "DECIMAL(9,2)", &["-123.45", "-123.45"]),
        ("day", "DATE", &["2022-01-08", "2022-01-08"]),
        ("at", "TIMESTAMP", &["2023-11-14 22:13:20.123456"; 2]),
        ("local", "TIMESTAMP_MS", &["2023-11-14 22:13:20.123"; 2]),
        ("tags", "VARCHAR[]", &["[a]", "[a]"]),
        ("counts", "MAP(VARCHAR, INTEGER)", &["{k=3}", "{k=3}"]),
        ("in", "STRUCT(b BLOB)", &["{'b': '\\\\x00\\\\xFF'}"; 2]),
    ];
    for (name, type_name, values) in expected {
        let found = found.remove(0);
        let cells: Vec<_> = found
            .2
            .iter()
            .map(|v| v.as_deref().unwrap_or("∅"))
            .collect();
        assert_eq!(
            (&*found.0, &*found.1, &*cells),
            (*name, *type_name, *values)
        );
    }

    // Cut short, it says so.
    fs::write(&file, &out[..out.len() - 40]).unwrap();
    let error = connect("avro", &file).await.err().unwrap();
    assert!(error.to_string().contains("cut short"), "{error}");
}

fn workbook(file: &Path) -> Result<(), XlsxError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet().set_name("All types")?;
    let titles = [
        "n", "x", "yes", "day", "at", "hour", "span", "mixed", "", "N", "none",
    ];
    sheet.write_row(0, 0, titles)?;
    let format = |text: &str| Format::new().set_num_format(text);
    for (line, n) in [(1, 1.0), (3, -9_007_199_254_740_992.0)] {
        sheet.write(line, 0, n)?;
        sheet.write(line, 1, n / 8.0)?;
        sheet.write(line, 2, n > 0.0)?;
        let day = ExcelDateTime::from_ymd(2024, 2, 29)?;
        sheet.write_with_format(line, 3, &day, &format("yyyy-mm-dd"))?;
        let at = ExcelDateTime::from_ymd(2024, 2, 29)?.and_hms_milli(23, 59, 59, 125)?;
        sheet.write_with_format(line, 4, &at, &format("yyyy-mm-dd hh:mm:ss"))?;
        let hour = ExcelDateTime::from_hms(13, 30, 0)?;
        sheet.write_with_format(line, 5, &hour, &format("hh:mm"))?;
        sheet.write_with_format(line, 6, 1.5, &format("[h]:mm:ss"))?;
        sheet.write(line, 8, "é🦀")?;
        sheet.write(line, 9, n)?;
    }
    sheet.write(1, 7, 0.1)?;
    sheet.write(2, 7, "=1+1")?;
    let day = ExcelDateTime::from_ymd(2024, 1, 2)?;
    sheet.write_with_format(3, 7, &day, &format("yyyy-mm-dd"))?;
    // Without titles, and not from the corner.
    let sheet = book.add_worksheet().set_name("select <b>\"x\"")?;
    sheet.write(4, 27, 1)?;
    sheet.write(4, 28, "a")?;
    sheet.write_formula(5, 27, rust_xlsxwriter::Formula::new("=1+1").set_result("2"))?;
    book.add_worksheet().set_name("empty")?;
    book.save(file)
}

#[tokio::test]
async fn sheets_become_tables() {
    let folder = Folder::new("sheets");
    let file = folder.0.join("book.xlsx");
    workbook(&file).unwrap();
    let session = connect("excel", &file).await.unwrap();
    let nodes = session.introspect(&[]).await.unwrap();
    let names: Vec<_> = nodes.iter().map(|node| (node.kind, &*node.name)).collect();
    let expected = ["All types", "select <b>\"x\""];
    assert_eq!(names, expected.map(|name| (NodeKind::View, name)));
    check(
        &session,
        "All types",
        &[
            ("n", "BIGINT", &["1", "∅", "-9007199254740992"]),
            ("x", "DOUBLE", &["0.125", "∅", "-1125899906842624.0"]),
            ("yes", "BOOLEAN", &["true", "∅", "false"]),
            ("day", "DATE", &["2024-02-29", "∅", "2024-02-29"]),
            (
                "at",
                "TIMESTAMP_MS",
                &["2024-02-29 23:59:59.125", "∅", "2024-02-29 23:59:59.125"],
            ),
            ("hour", "TIME", &["13:30:00", "∅", "13:30:00"]),
            ("span", "INTERVAL", &["36:00:00", "∅", "36:00:00"]),
            ("mixed", "VARCHAR", &["0.1", "=1+1", "2024-01-02 00:00:00"]),
            ("I", "VARCHAR", &["é🦀", "∅", "é🦀"]),
            ("N_1", "BIGINT", &["1", "∅", "-9007199254740992"]),
            ("none", "VARCHAR", &["∅", "∅", "∅"]),
        ],
    )
    .await;
    let quoted = "select <b>\"\"x\"\"";
    check(
        &session,
        quoted,
        &[
            ("AB", "BIGINT", &["1", "2"]),
            ("AC", "VARCHAR", &["a", "∅"]),
        ],
    )
    .await;
}

#[tokio::test]
async fn says_why_a_file_cannot_be_opened() {
    let folder = Folder::new("wrong");
    let file = folder.0.join("wrong");
    for product in PRODUCTS {
        for content in [
            &b""[..],
            b"hello, this is not it",
            &[0xff; 64],
            b"ARROW1",
            b"PK\x03\x04",
        ] {
            fs::write(&file, content).unwrap();
            let error = connect(product, &file).await.err();
            let error = error.unwrap_or_else(|| panic!("{product} opened {content:?}"));
            assert!(!error.to_string().is_empty());
        }
    }
    let mut book = Workbook::new();
    book.add_worksheet();
    book.save(&file).unwrap();
    let error = connect("excel", &file).await.err().unwrap();
    assert!(error.to_string().contains("empty"), "{error}");
}
