//! Rows as an Excel workbook. Rows go to temporary files, never all in memory.

use std::io::Write;

use chrono::NaiveDateTime;
use rowdeo_core::{Cell, Column, Error, Kind, Result};
use rust_xlsxwriter::{Format, Workbook, XlsxError};

use crate::{
    dates,
    format::{is_short_number, unique_names},
};

/// The most that Excel opens.
const MAX_ROWS: u32 = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
const MAX_CHARS: usize = 32_767;

pub struct Sheets {
    workbook: Workbook,
    names: Vec<String>,
    kinds: Vec<Kind>,
    sheets: usize,
    /// Where the next row goes in the last sheet.
    next: u32,
    bold: Format,
    date: Format,
    timestamp: Format,
}

impl Sheets {
    pub fn new(columns: &[Column], kinds: Vec<Kind>) -> Result<Self> {
        if columns.len() > MAX_COLUMNS {
            return Err(Error::Unsupported(format!(
                "Excel takes {MAX_COLUMNS} columns at most"
            )));
        }
        let mut sheets = Self {
            workbook: Workbook::new(),
            names: unique_names(columns),
            kinds,
            sheets: 0,
            next: 0,
            bold: Format::new().set_bold(),
            date: Format::new().set_num_format("yyyy-mm-dd"),
            timestamp: Format::new().set_num_format("yyyy-mm-dd hh:mm:ss.000"),
        };
        sheets.add_sheet()?;
        Ok(sheets)
    }

    fn add_sheet(&mut self) -> Result<()> {
        self.sheets += 1;
        let sheet = self.workbook.add_worksheet_with_constant_memory();
        let sheet = sheet.map_err(error)?;
        let name = match self.sheets {
            1 => "Rows".into(),
            number => format!("Rows {number}"),
        };
        sheet.set_name(name).map_err(error)?;
        sheet.set_freeze_panes(1, 0).map_err(error)?;
        for (at, (name, kind)) in (0..).zip(self.names.iter().zip(&self.kinds)) {
            let width = match kind {
                Kind::Timestamp => 24.0,
                Kind::Text => 28.0,
                _ => 14.0,
            };
            sheet.set_column_width(at, width).map_err(error)?;
            check_length(name, name)?;
            sheet
                .write_string_with_format(0, at, name, &self.bold)
                .map_err(error)?;
        }
        self.next = 1;
        Ok(())
    }

    pub fn rows(&mut self, rows: &[Vec<Cell>]) -> Result<()> {
        for row in rows {
            if self.next == MAX_ROWS {
                self.add_sheet()?;
            }
            let sheet = self.workbook.worksheet_from_index(self.sheets - 1);
            let sheet = sheet.map_err(error)?;
            for (at, ((cell, kind), name)) in
                (0..).zip(row.iter().zip(&self.kinds).zip(&self.names))
            {
                let Some(text) = cell else { continue };
                let written = match value(*kind, text) {
                    Value::Number(number) => sheet.write_number(self.next, at, number),
                    Value::Boolean(boolean) => sheet.write_boolean(self.next, at, boolean),
                    Value::Date(serial) => {
                        sheet.write_number_with_format(self.next, at, serial, &self.date)
                    }
                    Value::Timestamp(serial) => {
                        sheet.write_number_with_format(self.next, at, serial, &self.timestamp)
                    }
                    Value::Text => {
                        check_length(name, text)?;
                        sheet.write_string(self.next, at, text)
                    }
                };
                written.map_err(error)?;
            }
            self.next += 1;
        }
        Ok(())
    }

    pub fn save(mut self, file: impl Write + Send) -> Result<()> {
        self.workbook.save_to_writer(file).map_err(error)
    }
}

/// Cutting it would lose data without a word.
fn check_length(column: &str, text: &str) -> Result<()> {
    if text.len() > MAX_CHARS && text.encode_utf16().count() > MAX_CHARS {
        return Err(Error::Unsupported(format!(
            "Column \"{column}\" has a text of more than {MAX_CHARS} characters, the most that a cell of Excel holds. Choose another format."
        )));
    }
    Ok(())
}

fn error(error: XlsxError) -> Error {
    Error::Unsupported(format!("The Excel file could not be written: {error}"))
}

#[derive(Debug, PartialEq)]
enum Value {
    Number(f64),
    Boolean(bool),
    Date(f64),
    Timestamp(f64),
    /// Also what Excel would change: long numbers, old dates, time zones.
    Text,
}

fn value(kind: Kind, text: &str) -> Value {
    let found = match kind {
        Kind::Number | Kind::Float if is_short_number(text) => text.parse().ok().map(Value::Number),
        Kind::Boolean => match text {
            "t" | "true" => Some(Value::Boolean(true)),
            "f" | "false" => Some(Value::Boolean(false)),
            _ => None,
        },
        Kind::Date => dates::date(text)
            .and_then(|date| serial(date.into()))
            .map(Value::Date),
        Kind::Timestamp => dates::timestamp(text)
            .filter(|timestamp| !timestamp.has_offset)
            .and_then(|timestamp| serial(timestamp.at))
            .map(Value::Timestamp),
        _ => None,
    };
    found.unwrap_or(Value::Text)
}

/// Days since the end of 1899. `None` before March 1900: Excel believes that February had 29 days.
fn serial(at: NaiveDateTime) -> Option<f64> {
    let origin = NaiveDateTime::default() - chrono::TimeDelta::days(25_569);
    let micros = at.signed_duration_since(origin).num_microseconds()?;
    let days = micros as f64 / 86_400_000_000.0;
    (days >= 61.0).then_some(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_as_text_what_excel_would_change() {
        for (kind, text, expected) in [
            (Kind::Number, "1.50", Value::Number(1.5)),
            (
                Kind::Number,
                "123456789012345",
                Value::Number(123456789012345.0),
            ),
            (Kind::Number, "1234567890123456", Value::Text),
            (Kind::Float, "NaN", Value::Text),
            (Kind::Text, "007", Value::Text),
            (Kind::Text, "=1+1", Value::Text),
            (Kind::Boolean, "t", Value::Boolean(true)),
            (Kind::Date, "1900-03-01", Value::Date(61.0)),
            (Kind::Date, "1900-02-28", Value::Text),
            (Kind::Date, "2024-02-29", Value::Date(45351.0)),
            (
                Kind::Timestamp,
                "2024-02-29 12:00:00",
                Value::Timestamp(45351.5),
            ),
            (Kind::Timestamp, "2024-02-29 12:00:00+00", Value::Text),
            (Kind::Timestamp, "infinity", Value::Text),
        ] {
            assert_eq!(value(kind, text), expected, "{text}");
        }
    }
}
