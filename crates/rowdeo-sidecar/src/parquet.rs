//! Rows as a Parquet file. Each column has one type, chosen before the first value is written: the
//! rows wait in a temporary file until all of them were seen.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Seek, Write},
    sync::Arc,
};

use chrono::{NaiveDate, NaiveDateTime};
use parquet::{
    basic::{Compression, LogicalType, Repetition, TimeUnit, Type as Physical},
    data_type::{
        BoolType, ByteArray, ByteArrayType, DataType, DoubleType, FixedLenByteArray,
        FixedLenByteArrayType, Int32Type, Int64Type,
    },
    errors::ParquetError,
    file::{
        properties::WriterProperties,
        writer::{SerializedFileWriter, SerializedRowGroupWriter},
    },
    schema::types::Type,
};
use rowdeo_core::{Cell, Column, Error, Kind, Result, script::is_plain_number};

use crate::{dates, format::unique_names};

/// Text of the rows in memory at once.
const GROUP_BYTES: usize = 32 << 20;
/// The most that readers agree on.
const MAX_DIGITS: usize = 38;

pub struct Spool {
    file: BufWriter<File>,
    names: Vec<String>,
    guesses: Vec<Guess>,
}

impl Spool {
    pub fn new(columns: &[Column], kinds: &[Kind]) -> io::Result<Self> {
        Ok(Self {
            // It has no name: the system removes it, whatever happens to this process.
            file: BufWriter::new(tempfile::tempfile()?),
            names: unique_names(columns),
            guesses: kinds.iter().map(|kind| Guess::new(*kind)).collect(),
        })
    }

    pub fn rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        for row in rows {
            for (guess, cell) in self.guesses.iter_mut().zip(row) {
                if let Some(text) = cell {
                    guess.see(text);
                }
            }
        }
        if !rows.is_empty() {
            serde_json::to_writer(&mut self.file, rows)?;
            self.file.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn save(self, file: impl Write + Send) -> Result<()> {
        let types: Vec<_> = self.guesses.iter().map(Guess::kind).collect();
        let fields = self.names.iter().zip(&types);
        let fields: Result<Vec<_>, _> = fields
            .map(|(name, kind)| kind.field(name).map(Arc::new))
            .collect();
        let schema = Type::group_type_builder("rows")
            .with_fields(fields.map_err(error)?)
            .build()
            .map_err(error)?;
        let properties = WriterProperties::builder()
            .set_created_by("Rowdeo".into())
            .set_compression(Compression::SNAPPY)
            .build();
        let mut writer = SerializedFileWriter::new(file, Arc::new(schema), Arc::new(properties))
            .map_err(error)?;

        let mut spool = self.file.into_inner().map_err(|e| io_error(&e.into()))?;
        spool.rewind().map_err(|e| io_error(&e))?;
        let mut rows: Vec<Vec<Cell>> = vec![];
        let mut bytes = 0;
        for line in BufReader::new(spool).lines() {
            let line = line.map_err(|e| io_error(&e))?;
            let part: Vec<Vec<Cell>> =
                serde_json::from_str(&line).map_err(|e| io_error(&e.into()))?;
            rows.extend(part);
            bytes += line.len();
            if bytes >= GROUP_BYTES {
                write_group(&mut writer, &types, &rows)?;
                rows.clear();
                bytes = 0;
            }
        }
        if !rows.is_empty() {
            write_group(&mut writer, &types, &rows)?;
        }
        writer.close().map_err(error)?;
        Ok(())
    }
}

fn io_error(error: &io::Error) -> Error {
    Error::Unsupported(format!("The Parquet file could not be written: {error}"))
}

fn error(error: ParquetError) -> Error {
    Error::Unsupported(format!("The Parquet file could not be written: {error}"))
}

/// What all the values seen in a column can be. It only ever shrinks.
struct Guess {
    kind: Kind,
    integer: bool,
    /// Digits before and after the point.
    decimal: Option<(usize, usize)>,
    float: bool,
    boolean: bool,
    date: bool,
    local: bool,
    utc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnType {
    Integer,
    /// Digits in all, then after the point.
    Decimal(usize, usize),
    Float,
    Boolean,
    Date,
    Timestamp {
        utc: bool,
    },
    Text,
}

impl Guess {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            integer: kind == Kind::Number,
            decimal: (kind == Kind::Number).then_some((0, 0)),
            float: kind.is_number(),
            boolean: kind == Kind::Boolean,
            date: kind == Kind::Date,
            local: kind == Kind::Timestamp,
            utc: kind == Kind::Timestamp,
        }
    }

    fn see(&mut self, text: &str) {
        self.integer = self.integer && is_plain_number(text) && text.parse::<i64>().is_ok();
        if let Some((whole, scale)) = self.decimal {
            self.decimal = decimal_size(text).map(|(w, s)| (whole.max(w), scale.max(s)));
        }
        self.float = self.float && exact_float(self.kind, text).is_some();
        self.boolean = self.boolean && boolean(text).is_some();
        self.date = self.date && dates::date(text).is_some();
        if self.local || self.utc {
            let has_offset = dates::timestamp(text).map(|timestamp| timestamp.has_offset);
            self.local &= has_offset == Some(false);
            self.utc &= has_offset == Some(true);
        }
    }

    fn kind(&self) -> ColumnType {
        match self.decimal {
            _ if self.integer => ColumnType::Integer,
            Some((whole, scale)) if whole + scale <= MAX_DIGITS => {
                ColumnType::Decimal((whole + scale).max(1), scale)
            }
            _ if self.float => ColumnType::Float,
            _ if self.boolean => ColumnType::Boolean,
            _ if self.date => ColumnType::Date,
            _ if self.local => ColumnType::Timestamp { utc: false },
            _ if self.utc => ColumnType::Timestamp { utc: true },
            _ => ColumnType::Text,
        }
    }
}

fn decimal_size(text: &str) -> Option<(usize, usize)> {
    if !is_plain_number(text) || text.contains(['e', 'E']) {
        return None;
    }
    let text = text.strip_prefix('-').unwrap_or(text);
    let (whole, scale) = text.split_once('.').unwrap_or((text, ""));
    Some((whole.trim_start_matches('0').len(), scale.len()))
}

/// Only when the 64-bit float reads back as the same digits.
fn exact_float(kind: Kind, text: &str) -> Option<f64> {
    let float: f64 = text.parse().ok()?;
    if !float.is_finite() {
        // The server means infinity, and not a number too long for a float.
        let is_word = !text.bytes().any(|byte| byte.is_ascii_digit());
        return (kind == Kind::Float && is_word).then_some(float);
    }
    let digits = |text: &str| -> String {
        let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        digits.trim_matches('0').to_owned()
    };
    (digits(&format!("{float:e}")) == digits(text)).then_some(float)
}

fn boolean(text: &str) -> Option<bool> {
    match text {
        "t" | "true" => Some(true),
        "f" | "false" => Some(false),
        _ => None,
    }
}

/// `12.5` with 2 digits after the point is 1250.
fn unscaled(text: &str, scale: usize) -> Option<i128> {
    let (whole, decimals) = text.split_once('.').unwrap_or((text, ""));
    format!("{whole}{decimals:0<scale$}").parse().ok()
}

fn days(date: NaiveDate) -> Option<i32> {
    let days = date.signed_duration_since(NaiveDate::default()).num_days();
    days.try_into().ok()
}

fn micros(at: NaiveDateTime) -> i64 {
    at.and_utc().timestamp_micros()
}

impl ColumnType {
    fn field(self, name: &str) -> Result<Type, ParquetError> {
        let (physical, logical) = match self {
            Self::Integer => (Physical::INT64, None),
            Self::Decimal(digits, scale) => (
                match digits {
                    ..=18 => Physical::INT64,
                    _ => Physical::FIXED_LEN_BYTE_ARRAY,
                },
                Some(LogicalType::decimal(scale as i32, digits as i32)),
            ),
            Self::Float => (Physical::DOUBLE, None),
            Self::Boolean => (Physical::BOOLEAN, None),
            Self::Date => (Physical::INT32, Some(LogicalType::Date)),
            Self::Timestamp { utc } => (
                Physical::INT64,
                Some(LogicalType::timestamp(utc, TimeUnit::MICROS)),
            ),
            Self::Text => (Physical::BYTE_ARRAY, Some(LogicalType::String)),
        };
        let mut field = Type::primitive_type_builder(name, physical)
            .with_repetition(Repetition::OPTIONAL)
            .with_logical_type(logical);
        if let Self::Decimal(digits, scale) = self {
            field = field.with_precision(digits as i32).with_scale(scale as i32);
            if physical == Physical::FIXED_LEN_BYTE_ARRAY {
                field = field.with_length(16);
            }
        }
        field.build()
    }
}

fn write_group<W: Write + Send>(
    writer: &mut SerializedFileWriter<W>,
    types: &[ColumnType],
    rows: &[Vec<Cell>],
) -> Result<()> {
    let mut group = writer.next_row_group().map_err(error)?;
    for (at, kind) in types.iter().enumerate() {
        let cells = || rows.iter().map(|row| row[at].as_deref());
        match *kind {
            ColumnType::Integer => {
                write::<Int64Type, _>(&mut group, cells(), |text| text.parse().ok())
            }
            ColumnType::Decimal(..=18, scale) => {
                write::<Int64Type, _>(&mut group, cells(), |text| {
                    unscaled(text, scale)?.try_into().ok()
                })
            }
            ColumnType::Decimal(_, scale) => {
                write::<FixedLenByteArrayType, _>(&mut group, cells(), |text| {
                    let bytes = unscaled(text, scale)?.to_be_bytes().to_vec();
                    Some(FixedLenByteArray::from(bytes))
                })
            }
            ColumnType::Float => {
                write::<DoubleType, _>(&mut group, cells(), |text| text.parse().ok())
            }
            ColumnType::Boolean => write::<BoolType, _>(&mut group, cells(), boolean),
            ColumnType::Date => {
                write::<Int32Type, _>(&mut group, cells(), |text| days(dates::date(text)?))
            }
            ColumnType::Timestamp { .. } => write::<Int64Type, _>(&mut group, cells(), |text| {
                Some(micros(dates::timestamp(text)?.at))
            }),
            ColumnType::Text => {
                write::<ByteArrayType, _>(&mut group, cells(), |text| Some(ByteArray::from(text)))
            }
        }?;
    }
    group.close().map_err(error)?;
    Ok(())
}

fn write<'a, T, W>(
    group: &mut SerializedRowGroupWriter<'_, W>,
    cells: impl Iterator<Item = Option<&'a str>>,
    read: impl Fn(&str) -> Option<T::T>,
) -> Result<()>
where
    T: DataType,
    W: Write + Send,
{
    let mut values = vec![];
    let mut levels = vec![];
    for cell in cells {
        levels.push(i16::from(cell.is_some()));
        if let Some(text) = cell {
            let value = read(text);
            values.push(value.ok_or_else(|| Error::Unsupported("a value changed type".into()))?);
        }
    }
    let column = group.next_column().map_err(error)?;
    let mut column = column.ok_or_else(|| Error::Unsupported("a column is missing".into()))?;
    let typed = column.typed::<T>();
    typed
        .write_batch(&values, Some(&levels), None)
        .map_err(error)?;
    column.close().map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_gets_the_type_of_all_its_values() {
        use ColumnType::*;
        for (kind, values, expected) in [
            (Kind::Number, &["1", "-9223372036854775808"][..], Integer),
            (Kind::Number, &["1", "18446744073709551615"], Decimal(20, 0)),
            (Kind::Number, &["-0.05", "12.5", "1"], Decimal(4, 2)),
            (Kind::Number, &["0"], Integer),
            (Kind::Number, &["0.0"], Decimal(1, 1)),
            (Kind::Number, &["1.5", "NaN"], Text),
            (Kind::Number, &["1.5", "abc"], Text),
            (
                Kind::Float,
                &["1", "0.1", "1e-7", "NaN", "-Infinity"],
                Float,
            ),
            (Kind::Float, &["9007199254740993"], Text),
            (Kind::Float, &["1.0", "1.7976931348623157e+308"], Float),
            (Kind::Text, &["1", "2"], Text),
            (Kind::Boolean, &["t", "false"], Boolean),
            (Kind::Date, &["2024-02-29"], Date),
            (Kind::Date, &["2024-02-29", "infinity"], Text),
            (
                Kind::Timestamp,
                &["2024-02-29 12:00:00"],
                Timestamp { utc: false },
            ),
            (
                Kind::Timestamp,
                &["2024-02-29 12:00:00+00"],
                Timestamp { utc: true },
            ),
            (
                Kind::Timestamp,
                &["2024-02-29 12:00:00", "2024-02-29 12:00:00+00"],
                Text,
            ),
            (Kind::Date, &[], Date),
        ] {
            let mut guess = Guess::new(kind);
            for value in values {
                guess.see(value);
            }
            assert_eq!(guess.kind(), expected, "{values:?}");
        }
        assert_eq!(unscaled("-0.05", 2), Some(-5));
        assert_eq!(unscaled("12.5", 3), Some(12500));
    }
}
