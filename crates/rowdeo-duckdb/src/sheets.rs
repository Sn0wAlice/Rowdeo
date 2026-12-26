//! Turns the sheets of a workbook into tables. A sheet has no types: they come from its cells.

use std::{error::Error, path::Path, sync::Arc};

use calamine::{Data, Reader, SheetType, open_workbook_auto};
use duckdb::arrow::{
    array::{
        ArrayRef, BooleanArray, Date32Array, DurationMillisecondArray, Float64Array, Int64Array,
        StringArray, Time32MillisecondArray, TimestampMillisecondArray,
    },
    datatypes::{Field, Schema},
    record_batch::RecordBatch,
};

use crate::reader::Table;

const DAY: i64 = 86_400_000;

/// Up to here, a number of Excel is exact. Longer ones are kept as text there.
const EXACT: f64 = 9_007_199_254_740_992.0;

pub fn read(path: &Path) -> Result<Vec<Table>, Box<dyn Error>> {
    let mut book = open_workbook_auto(path)?;
    let mut tables = vec![];
    for sheet in book.sheets_metadata().to_vec() {
        if sheet.typ != SheetType::WorkSheet {
            continue;
        }
        let range = book.worksheet_range(&sheet.name)?;
        let (Some((_, left)), Some(first)) = (range.start(), range.rows().next()) else {
            continue;
        };
        let is_header = first
            .iter()
            .all(|cell| matches!(cell, Data::String(_) | Data::Empty));
        let mut fields = vec![];
        let mut columns = vec![];
        for (index, title) in first.iter().enumerate() {
            let cells: Vec<_> = range
                .rows()
                .skip(usize::from(is_header))
                .map(|row| &row[index])
                .collect();
            let column = column(&cells);
            let name = match title {
                Data::String(title) if is_header && !title.trim().is_empty() => title.clone(),
                _ => letters(left as usize + index),
            };
            fields.push(Field::new(name, column.data_type().clone(), true));
            columns.push(column);
        }
        let rows = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)?;
        tables.push(Table::sheet(&sheet.name, rows)?);
    }
    if tables.is_empty() {
        return Err("this workbook is empty".into());
    }
    Ok(tables)
}

/// A type that fits every cell, or else their text.
fn column(cells: &[&Data]) -> ArrayRef {
    if cells.iter().all(|cell| matches!(cell, Data::Empty)) {
        return Arc::new(StringArray::new_null(cells.len()));
    }
    if let Some(values) = all(cells, |cell| match cell {
        Data::Bool(value) => Some(*value),
        _ => None,
    }) {
        return Arc::new(BooleanArray::from(values));
    }
    if let Some(values) = all(cells, whole) {
        return Arc::new(Int64Array::from(values));
    }
    if let Some(values) = all(cells, |cell| match cell {
        Data::Float(value) => Some(*value),
        Data::Int(value) => whole(cell).map(|_| *value as f64),
        _ => None,
    }) {
        return Arc::new(Float64Array::from(values));
    }
    if let Some(values) = all(cells, |cell| match cell {
        Data::DateTime(value) if value.is_duration() => {
            value.as_duration().map(|value| value.num_milliseconds())
        }
        _ => None,
    }) {
        return Arc::new(DurationMillisecondArray::from(values));
    }
    // An hour without a day is a part of day 0.
    if let Some(values) = all(cells, |cell| match cell {
        Data::DateTime(value) if !value.is_duration() && (0.0..1.0).contains(&value.as_f64()) => {
            Some((value.as_f64() * DAY as f64).round() as i32)
        }
        _ => None,
    }) {
        return Arc::new(Time32MillisecondArray::from(values));
    }
    let Some(values) = all(cells, |cell| match cell {
        Data::DateTime(value) if !value.is_duration() => {
            let time = value.as_datetime()?;
            Some(time.and_utc().timestamp_millis())
        }
        _ => None,
    }) else {
        return Arc::new(StringArray::from_iter(cells.iter().map(|cell| text(cell))));
    };
    if values.iter().flatten().any(|time| time % DAY != 0) {
        return Arc::new(TimestampMillisecondArray::from(values));
    }
    let days = values.iter().map(|time| time.map(|ms| (ms / DAY) as i32));
    Arc::new(days.collect::<Date32Array>())
}

/// `None` as soon as a cell is something else. Empty cells are NULL.
fn all<T>(cells: &[&Data], read: impl Fn(&Data) -> Option<T>) -> Option<Vec<Option<T>>> {
    let read = |cell: &&Data| match cell {
        Data::Empty => Some(None),
        cell => read(cell).map(Some),
    };
    cells.iter().map(read).collect()
}

fn whole(cell: &Data) -> Option<i64> {
    match cell {
        Data::Int(value) if value.unsigned_abs() <= EXACT as u64 => Some(*value),
        Data::Float(value) if value.fract() == 0.0 && value.abs() <= EXACT => Some(*value as i64),
        // The same text comes back from the number: `007` stays a text.
        Data::String(text) => {
            let value = text.parse().ok();
            value.filter(|value: &i64| value.to_string() == *text)
        }
        _ => None,
    }
}

fn text(cell: &Data) -> Option<String> {
    match cell {
        Data::Empty => None,
        Data::DateTime(value) if value.is_duration() => {
            value.as_duration().map(|value| value.to_string())
        }
        Data::DateTime(value) => Some(match value.as_datetime() {
            Some(time) => time.to_string(),
            None => value.as_f64().to_string(),
        }),
        cell => Some(cell.to_string()),
    }
}

/// `A` to `Z`, then `AA`, as Excel names a column.
fn letters(index: usize) -> String {
    let last = char::from(b'A' + (index % 26) as u8);
    match index / 26 {
        0 => last.to_string(),
        more => letters(more - 1) + &last.to_string(),
    }
}
