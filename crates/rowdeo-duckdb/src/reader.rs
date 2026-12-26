//! Files that DuckDB only reads with an extension to download. Rowdeo reads them, and DuckDB gets
//! their rows from a function: it never has the file, so it can neither change it nor open others.

use std::{
    cell::RefCell,
    collections::HashSet,
    error::Error,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use arrow_avro::reader::ReaderBuilder;
use arrow_ipc::reader::{FileReader, StreamReader};
use duckdb::{
    Connection,
    arrow::{
        array::{Array, ArrayRef, AsArray, StringArray},
        compute::{CastOptions, can_cast_types, cast_with_options},
        datatypes::{
            DataType, Field, FieldRef, Fields, IntervalMonthDayNano, IntervalMonthDayNanoType,
            IntervalUnit, Schema, SchemaRef, TimeUnit,
        },
        error::ArrowError,
        record_batch::RecordBatch,
        util::display::ArrayFormatter,
    },
    core::{DataChunkHandle, LogicalTypeHandle, LogicalTypeId},
    vtab::{
        BindInfo, InitInfo, TableFunctionInfo, VTab, record_batch_to_duckdb_data_chunk,
        to_duckdb_logical_type_for_field,
    },
};

use crate::quote;

type Fault = Box<dyn Error>;

/// How many rows DuckDB takes at a time.
const CHUNK: usize = 2048;

/// The parts of a file to read, for the views and for the function behind them.
pub struct Table {
    name: String,
    columns: Vec<Column>,
    rows: Rows,
}

struct Column {
    /// As DuckDB gets it.
    field: Field,
    way: Way,
    /// The type of the view, when the function cannot give it.
    cast: Option<&'static str>,
}

/// How DuckDB gets the values of a column.
enum Way {
    AsTheyAre,
    /// No type of DuckDB fits.
    Texts,
    /// As a text that DuckDB reads: its Rust library turns NULL into zero for this type.
    Intervals,
}

enum Rows {
    Avro(PathBuf),
    Arrow(PathBuf),
    Sheet(RecordBatch),
}

type Batches = Box<dyn Iterator<Item = Result<RecordBatch, ArrowError>> + Send>;

pub fn avro(path: &Path, name: &str) -> Result<Vec<Table>, Fault> {
    Ok(vec![Table::new(name, Rows::Avro(path.into()))?])
}

pub fn arrow(path: &Path, name: &str) -> Result<Vec<Table>, Fault> {
    Ok(vec![Table::new(name, Rows::Arrow(path.into()))?])
}

impl Rows {
    fn read(&self) -> Result<(SchemaRef, Batches), Fault> {
        Ok(match self {
            Self::Avro(path) => {
                let mut file = File::open(path)?;
                let mut end = vec![];
                if file.seek(SeekFrom::End(-16)).is_ok() {
                    file.read_to_end(&mut end)?;
                }
                file.rewind()?;
                let rows = ReaderBuilder::new().with_batch_size(CHUNK);
                let rows = rows.build(BufReader::new(file))?;
                // Every block ends with this mark. The reader says nothing of one cut short.
                if end != rows.avro_header().sync() {
                    return Err("this file is cut short: its last rows are missing".into());
                }
                (rows.schema(), Box::new(rows))
            }
            Self::Arrow(path) => {
                let mut file = BufReader::new(File::open(path)?);
                let mut start = vec![];
                file.by_ref().take(6).read_to_end(&mut start)?;
                file.rewind()?;
                if start == b"ARROW1" {
                    let rows = FileReader::try_new(file, None)?;
                    (rows.schema(), Box::new(rows))
                } else {
                    let rows = StreamReader::try_new(file, None)?;
                    (rows.schema(), Box::new(rows))
                }
            }
            Self::Sheet(rows) => (rows.schema(), Box::new([Ok(rows.clone())].into_iter())),
        })
    }
}

impl Table {
    pub fn sheet(name: &str, rows: RecordBatch) -> Result<Self, Fault> {
        Self::new(name, Rows::Sheet(rows))
    }

    fn new(name: &str, rows: Rows) -> Result<Self, Fault> {
        let (schema, _) = rows.read()?;
        if schema.fields().is_empty() {
            return Err("this file has no columns".into());
        }
        // DuckDB compares names whatever their case.
        let mut taken = HashSet::new();
        let columns = schema.fields().iter().map(|field| {
            let name = (0..)
                .map(|n| match n {
                    0 => field.name().clone(),
                    n => format!("{}_{n}", field.name()),
                })
                .find(|name| taken.insert(name.to_lowercase()));
            Column::new(field, name.unwrap_or_default())
        });
        Ok(Self {
            name: name.into(),
            columns: columns.collect(),
            rows,
        })
    }

    /// The columns that were announced to DuckDB, and no others: it trusts their types.
    fn convert(&self, batch: &RecordBatch) -> Result<RecordBatch, Fault> {
        if batch.num_columns() != self.columns.len() {
            return Err("the columns of the file changed: refresh the connection".into());
        }
        let arrays: Result<Vec<_>, _> = self
            .columns
            .iter()
            .zip(batch.columns())
            .map(|(column, array)| column.convert(array))
            .collect();
        let fields: Vec<_> = self.columns.iter().map(|c| c.field.clone()).collect();
        Ok(RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            arrays?,
        )?)
    }
}

impl Column {
    fn new(field: &Field, name: String) -> Self {
        let from = field.data_type();
        let sent = field.clone().with_name(name).with_nullable(true);
        let fitting = sent.clone().with_data_type(duckdb_type(from));
        let (way, cast) = match from {
            DataType::Duration(_) | DataType::Interval(_) => (Way::Intervals, Some("INTERVAL")),
            _ if !can_cast_types(from, fitting.data_type())
                || to_duckdb_logical_type_for_field(&fitting).is_err() =>
            {
                (Way::Texts, None)
            }
            DataType::Time64(TimeUnit::Nanosecond) => (Way::AsTheyAre, Some("TIME_NS")),
            DataType::Timestamp(TimeUnit::Nanosecond, Some(_)) => {
                (Way::AsTheyAre, Some("TIMESTAMPTZ_NS"))
            }
            _ => (Way::AsTheyAre, None),
        };
        let field = match way {
            Way::AsTheyAre => fitting,
            // Without what the file says of its own type.
            _ => Field::new(sent.name(), DataType::Utf8, true),
        };
        Self { field, way, cast }
    }

    fn convert(&self, array: &ArrayRef) -> Result<ArrayRef, Fault> {
        // What does not fit is an error, not NULL.
        let options = CastOptions {
            safe: false,
            ..CastOptions::default()
        };
        Ok(match self.way {
            Way::AsTheyAre => {
                // A time zone with a name must go first: only a time in UTC can become a text.
                let utc = cast_with_options(array, &in_utc(array.data_type()), &options)?;
                cast_with_options(&utc, self.field.data_type(), &options)?
            }
            Way::Texts => {
                let values = ArrayFormatter::try_new(array, &options.format_options)?;
                let texts = (0..array.len()).map(|row| {
                    let valid = array.is_valid(row);
                    valid.then(|| values.value(row).try_to_string()).transpose()
                });
                Arc::new(texts.collect::<Result<StringArray, _>>()?)
            }
            Way::Intervals => {
                let whole = DataType::Interval(IntervalUnit::MonthDayNano);
                let array = cast_with_options(array, &whole, &options)?;
                let values = array.as_primitive::<IntervalMonthDayNanoType>().iter();
                let texts = values.map(|value| value.map(interval_text).transpose());
                Arc::new(texts.collect::<Result<StringArray, Fault>>()?)
            }
        })
    }
}

fn interval_text(value: IntervalMonthDayNano) -> Result<String, Fault> {
    if value.nanoseconds % 1000 != 0 {
        return Err("this file has a duration in nanoseconds, finer than DuckDB can hold".into());
    }
    Ok(format!(
        "{} months {} days {} microseconds",
        value.months,
        value.days,
        value.nanoseconds / 1000
    ))
}

/// The type that holds the same values among those DuckDB knows.
fn duckdb_type(from: &DataType) -> DataType {
    use DataType::*;
    match from {
        // Inside a list or a structure, some stay texts.
        // ponytail: with their type written out in the cast of the view, they would not.
        Null | Decimal256(39.., _) | Time64(TimeUnit::Nanosecond) | Duration(_) | Interval(_) => {
            Utf8
        }
        Timestamp(TimeUnit::Nanosecond, Some(_)) => Utf8,
        Timestamp(_, Some(_)) => Timestamp(TimeUnit::Microsecond, Some("+00:00".into())),
        Float16 => Float32,
        Date64 => Timestamp(TimeUnit::Millisecond, None),
        Decimal32(width, scale)
        | Decimal64(width, scale)
        | Decimal128(width, scale)
        | Decimal256(width, scale) => {
            if u8::try_from(*scale).is_ok_and(|scale| scale <= *width) {
                Decimal128(*width, *scale)
            } else {
                Utf8
            }
        }
        FixedSizeList(item, 0) => List(with_type(item, duckdb_type)),
        _ => inside(from, duckdb_type),
    }
}

fn in_utc(from: &DataType) -> DataType {
    match from {
        DataType::Timestamp(unit, Some(_)) => DataType::Timestamp(*unit, Some("+00:00".into())),
        _ => inside(from, in_utc),
    }
}

/// Changes the types that a type is made of.
fn inside(from: &DataType, change: fn(&DataType) -> DataType) -> DataType {
    use DataType::*;
    match from {
        // These only save space.
        Dictionary(_, value) => change(value),
        RunEndEncoded(_, value) => change(value.data_type()),
        List(item) | ListView(item) => List(with_type(item, change)),
        LargeList(item) | LargeListView(item) => LargeList(with_type(item, change)),
        FixedSizeList(item, size) => FixedSizeList(with_type(item, change), *size),
        Struct(fields) => Struct(
            fields
                .iter()
                .map(|f| with_type(f, change))
                .collect::<Fields>(),
        ),
        Map(entries, sorted) => Map(with_type(entries, change), *sorted),
        other => other.clone(),
    }
}

fn with_type(field: &FieldRef, change: fn(&DataType) -> DataType) -> FieldRef {
    let field = field.as_ref().clone();
    let data_type = change(field.data_type());
    Arc::new(field.with_data_type(data_type))
}

thread_local! {
    /// The file of this thread, which each connection has one of. Statements are prepared there.
    static TABLES: RefCell<Arc<Vec<Table>>> = RefCell::default();
}

pub fn create_views(connection: &Connection, tables: Arc<Vec<Table>>) -> duckdb::Result<()> {
    let mut sql = String::new();
    for (index, table) in tables.iter().enumerate() {
        let columns: Vec<_> = table
            .columns
            .iter()
            .map(|column| match (quote(column.field.name()), column.cast) {
                (name, None) => name,
                (name, Some(cast)) => format!("CAST({name} AS {cast}) AS {name}"),
            })
            .collect();
        sql.push_str(&format!(
            "CREATE VIEW {} AS SELECT {} FROM rowdeo_rows({index});\n",
            quote(&table.name),
            columns.join(", ")
        ));
    }
    TABLES.set(tables);
    connection.register_table_function::<RowsFunction>("rowdeo_rows")?;
    connection.execute_batch(&sql)
}

// ponytail: every column is read whatever the statement needs. Ask DuckDB which ones it wants
// (`supports_pushdown`) if wide files turn out slow.
struct RowsFunction;

struct Reading {
    batches: Batches,
    /// What is left of the last one.
    current: Option<RecordBatch>,
}

impl VTab for RowsFunction {
    type BindData = (Arc<Vec<Table>>, usize);
    type InitData = Mutex<Option<Reading>>;

    fn parameters() -> Option<Vec<LogicalTypeHandle>> {
        Some(vec![LogicalTypeHandle::from(LogicalTypeId::Bigint)])
    }

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Fault> {
        let tables = TABLES.with_borrow(Arc::clone);
        let index = bind.get_parameter(0);
        // Reading NULL as a number would stop the whole process.
        if index.is_null() {
            return Err("there is no such table".into());
        }
        let index = usize::try_from(index.to_int64())?;
        let table = tables.get(index).ok_or("there is no such table")?;
        for column in &table.columns {
            let type_name = to_duckdb_logical_type_for_field(&column.field)?;
            bind.add_result_column(column.field.name(), type_name);
        }
        Ok((tables, index))
    }

    fn init(init: &InitInfo) -> Result<Self::InitData, Fault> {
        init.set_max_threads(1);
        Ok(Mutex::default())
    }

    fn func(info: &TableFunctionInfo<Self>, output: &mut DataChunkHandle) -> Result<(), Fault> {
        let (tables, index) = info.get_bind_data();
        let table = &tables[*index];
        let mut reading = info
            .get_init_data()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let reading = match &mut *reading {
            Some(reading) => reading,
            none => none.insert(Reading {
                batches: table.rows.read()?.1,
                current: None,
            }),
        };
        let batch = loop {
            match reading.current.take() {
                Some(batch) if batch.num_rows() > 0 => break batch,
                _ => match reading.batches.next() {
                    Some(batch) => reading.current = Some(table.convert(&batch?)?),
                    None => {
                        output.set_len(0);
                        return Ok(());
                    }
                },
            }
        };
        let count = batch.num_rows().min(CHUNK);
        reading.current = Some(batch.slice(count, batch.num_rows() - count));
        record_batch_to_duckdb_data_chunk(&batch.slice(0, count), output)
    }
}
