//! Turns what the server sends into the text of the grid.

use rowdeo_core::{Cell, Column, Result};

use crate::client::{Reader, unexpected};

const TINY: u8 = 1;
const SHORT: u8 = 2;
const LONG: u8 = 3;
const FLOAT: u8 = 4;
const DOUBLE: u8 = 5;
const NULL: u8 = 6;
const TIMESTAMP: u8 = 7;
const LONGLONG: u8 = 8;
const INT24: u8 = 9;
const DATE: u8 = 10;
const TIME: u8 = 11;
const DATETIME: u8 = 12;
const YEAR: u8 = 13;
const VARCHAR: u8 = 15;
const BIT: u8 = 16;
const VECTOR: u8 = 242;
const JSON: u8 = 245;
const DECIMAL: u8 = 246;
const ENUM: u8 = 247;
const SET: u8 = 248;
const BLOBS: std::ops::RangeInclusive<u8> = 249..=252;
pub const VAR_STRING: u8 = 253;
const STRING: u8 = 254;
const GEOMETRY: u8 = 255;

const UNSIGNED: u16 = 1 << 5;
const ZEROFILL: u16 = 1 << 6;
const IS_ENUM: u16 = 1 << 8;
const IS_SET: u16 = 1 << 11;

/// The "character set" of bytes that are not a text.
const BINARY: u16 = 63;

/// A column of a result.
#[derive(Debug, Clone)]
pub struct Definition {
    pub name: String,
    kind: u8,
    charset: u16,
    length: u32,
    flags: u16,
    decimals: u8,
}

impl Definition {
    pub fn parse(packet: &[u8]) -> Result<Self> {
        let mut reader = Reader(packet);
        // Catalog, schema, table and its real name.
        for _ in 0..4 {
            reader.bytes()?;
        }
        let name = String::from_utf8_lossy(reader.bytes()?).into_owned();
        reader.bytes()?;
        reader.take(1)?;
        Ok(Self {
            name,
            charset: reader.u16()?,
            length: reader.u32()?,
            kind: reader.take(1)?[0],
            flags: reader.u16()?,
            decimals: reader.take(1)?[0],
        })
    }

    fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    fn is_bytes(&self) -> bool {
        match self.kind {
            VECTOR | GEOMETRY => true,
            VARCHAR | VAR_STRING | STRING => self.charset == BINARY,
            kind => BLOBS.contains(&kind) && self.charset == BINARY,
        }
    }

    pub fn column(&self) -> Column {
        let bytes = self.charset == BINARY;
        let name = match self.kind {
            TINY => "tinyint",
            SHORT => "smallint",
            INT24 => "mediumint",
            LONG => "int",
            LONGLONG => "bigint",
            FLOAT => "float",
            DOUBLE => "double",
            NULL => "null",
            TIMESTAMP => "timestamp",
            DATE => "date",
            TIME => "time",
            DATETIME => "datetime",
            YEAR => "year",
            BIT => "bit",
            VECTOR => "vector",
            JSON => "json",
            0 | DECIMAL => "decimal",
            GEOMETRY => "geometry",
            ENUM => "enum",
            SET => "set",
            _ if self.has(IS_ENUM) => "enum",
            _ if self.has(IS_SET) => "set",
            STRING if bytes => "binary",
            STRING => "char",
            VARCHAR | VAR_STRING if bytes => "varbinary",
            VARCHAR | VAR_STRING => "varchar",
            _ if bytes => "blob",
            _ => "text",
        };
        let number = matches!(self.kind, 0..=FLOAT | DOUBLE | LONGLONG | INT24 | DECIMAL);
        let unsigned = if number && self.has(UNSIGNED) {
            " unsigned"
        } else {
            ""
        };
        Column {
            name: self.name.clone(),
            type_name: format!("{name}{unsigned}"),
        }
    }

    fn text(&self, bytes: &[u8]) -> String {
        if self.kind == BIT {
            let bits: String = bytes.iter().map(|byte| format!("{byte:08b}")).collect();
            let extra = bits.len().saturating_sub(self.length as usize);
            return bits[extra..].to_owned();
        }
        if self.is_bytes() {
            return hex(bytes);
        }
        if matches!(self.kind, FLOAT | DOUBLE) {
            // As in the binary form.
            return readable(bytes).replace("e+", "e");
        }
        readable(bytes)
    }

    /// The seconds have as many decimals as the column.
    fn fraction(&self, micros: u32) -> String {
        match self.decimals {
            0 => String::new(),
            digits @ 1..=6 => format!(".{}", &format!("{micros:06}")[..usize::from(digits)]),
            // An expression, whose precision is not known.
            _ if micros == 0 => String::new(),
            _ => format!(".{micros:06}"),
        }
    }

    fn binary(&self, reader: &mut Reader) -> Result<String> {
        let unsigned = self.has(UNSIGNED);
        let number = match self.kind {
            TINY if unsigned => u8::from_le_bytes(reader.array()?).to_string(),
            TINY => i8::from_le_bytes(reader.array()?).to_string(),
            YEAR => format!("{:04}", reader.u16()?),
            SHORT if unsigned => reader.u16()?.to_string(),
            SHORT => i16::from_le_bytes(reader.array()?).to_string(),
            LONG | INT24 if unsigned => reader.u32()?.to_string(),
            LONG | INT24 => i32::from_le_bytes(reader.array()?).to_string(),
            LONGLONG if unsigned => u64::from_le_bytes(reader.array()?).to_string(),
            LONGLONG => i64::from_le_bytes(reader.array()?).to_string(),
            // The shortest text that gives the same number back.
            FLOAT => short(format!("{:?}", f32::from_le_bytes(reader.array()?))),
            DOUBLE => short(format!("{:?}", f64::from_le_bytes(reader.array()?))),
            DATE | DATETIME | TIMESTAMP => return self.date(reader),
            TIME => return self.time(reader),
            _ => return Ok(self.text(reader.bytes()?)),
        };
        if self.has(ZEROFILL) {
            return Ok(format!("{number:0>width$}", width = self.length as usize));
        }
        Ok(number)
    }

    /// The parts that are zero at the end are left out by the server.
    fn date(&self, reader: &mut Reader) -> Result<String> {
        let length = reader.take(1)?[0].into();
        let mut parts = [0; 11];
        let sent = parts.get_mut(..length).ok_or_else(unexpected)?;
        sent.copy_from_slice(reader.take(length)?);
        let [y1, y2, month, day, hour, minute, second, micros @ ..] = parts;
        let date = format!("{:04}-{month:02}-{day:02}", u16::from_le_bytes([y1, y2]));
        if self.kind == DATE {
            return Ok(date);
        }
        let fraction = self.fraction(u32::from_le_bytes(micros));
        Ok(format!(
            "{date} {hour:02}:{minute:02}:{second:02}{fraction}"
        ))
    }

    fn time(&self, reader: &mut Reader) -> Result<String> {
        let length = reader.take(1)?[0].into();
        let mut parts = [0; 12];
        let sent = parts.get_mut(..length).ok_or_else(unexpected)?;
        sent.copy_from_slice(reader.take(length)?);
        let [negative, d1, d2, d3, d4, hour, minute, second, micros @ ..] = parts;
        let sign = if negative == 1 { "-" } else { "" };
        let days = u64::from(u32::from_le_bytes([d1, d2, d3, d4]));
        let hours = days * 24 + u64::from(hour);
        let fraction = self.fraction(u32::from_le_bytes(micros));
        Ok(format!(
            "{sign}{hours:02}:{minute:02}:{second:02}{fraction}"
        ))
    }
}

pub fn row(packet: &[u8], columns: &[Definition], binary: bool) -> Result<Vec<Cell>> {
    let mut reader = Reader(packet);
    if !binary {
        let cells = columns.iter().map(|column| {
            if reader.0.first() == Some(&0xfb) {
                reader.take(1)?;
                return Ok(None);
            }
            Ok(Some(column.text(reader.bytes()?)))
        });
        return cells.collect();
    }
    reader.take(1)?;
    // One bit per column, after two that mean nothing.
    let nulls = reader.take((columns.len() + 2).div_ceil(8))?;
    let cells = columns.iter().enumerate().map(|(i, column)| {
        let null = nulls[(i + 2) / 8] >> ((i + 2) % 8) & 1 == 1;
        (!null).then(|| column.binary(&mut reader)).transpose()
    });
    cells.collect()
}

fn short(number: String) -> String {
    match number.strip_suffix(".0") {
        Some(whole) => whole.to_owned(),
        None => number,
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 + bytes.len() * 2);
    text.push_str("0x");
    for byte in bytes {
        text.push_str(&format!("{byte:02X}"));
    }
    text
}

/// Bytes that are not UTF-8 show as `\xNN`.
fn readable(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        for byte in chunk.invalid() {
            text.push_str(&format!("\\x{byte:02X}"));
        }
    }
    text
}
