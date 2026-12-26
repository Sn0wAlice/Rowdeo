//! What the server sends of a value, as text.

use std::fmt::Write;

use encoding_rs::{
    BIG5, EUC_KR, Encoding, GBK, SHIFT_JIS, WINDOWS_874, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252,
    WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256, WINDOWS_1257, WINDOWS_1258,
};
use rowdeo_core::{Cell, Error, Result};

use crate::client::unexpected;

pub const XML: u8 = 0xf1;
/// Types written in .NET, like `geography`.
pub const OBJECT: u8 = 0xf0;
const VARIANT: u8 = 0x62;
const NVARCHAR: u8 = 0xe7;
/// Length of a type without a limit, such as `varchar(max)`.
const MAX: usize = 0xffff;
const COLLATION: usize = 5;

/// How the length of a value is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Fixed(usize),
    Byte,
    Short,
    /// Behind a pointer: `text`, `ntext` and `image`.
    Pointer,
    /// In several parts.
    Parts,
    Variant,
}

#[derive(Debug, Clone)]
pub struct Type {
    pub id: u8,
    pub name: String,
    pub layout: Layout,
    /// Digits after the point, of numbers and of seconds.
    scale: u8,
    charset: Charset,
}

impl Type {
    pub fn new(id: u8, user_type: u32) -> Result<Self> {
        /// What tells a `timestamp` from another `binary(8)`.
        const TIMESTAMP: u32 = 80;
        let (name, layout) = match id {
            0x1f => ("null", Layout::Fixed(0)),
            0x30 => ("tinyint", Layout::Fixed(1)),
            0x32 => ("bit", Layout::Fixed(1)),
            0x34 => ("smallint", Layout::Fixed(2)),
            0x38 => ("int", Layout::Fixed(4)),
            0x3a => ("smalldatetime", Layout::Fixed(4)),
            0x3b => ("real", Layout::Fixed(4)),
            0x3c => ("money", Layout::Fixed(8)),
            0x3d => ("datetime", Layout::Fixed(8)),
            0x3e => ("float", Layout::Fixed(8)),
            0x7a => ("smallmoney", Layout::Fixed(4)),
            0x7f => ("bigint", Layout::Fixed(8)),
            // Those with several names get theirs from their length.
            0x26 | 0x6d | 0x6e | 0x6f => ("", Layout::Byte),
            0x24 => ("uniqueidentifier", Layout::Byte),
            0x28 => ("date", Layout::Byte),
            0x29 => ("time", Layout::Byte),
            0x2a => ("datetime2", Layout::Byte),
            0x2b => ("datetimeoffset", Layout::Byte),
            0x37 | 0x6a => ("decimal", Layout::Byte),
            0x3f | 0x6c => ("numeric", Layout::Byte),
            0x68 => ("bit", Layout::Byte),
            0xa5 => ("varbinary", Layout::Short),
            0xad if user_type == TIMESTAMP => ("timestamp", Layout::Short),
            0xad => ("binary", Layout::Short),
            0xa7 => ("varchar", Layout::Short),
            0xaf => ("char", Layout::Short),
            NVARCHAR => ("nvarchar", Layout::Short),
            0xef => ("nchar", Layout::Short),
            0x22 => ("image", Layout::Pointer),
            0x23 => ("text", Layout::Pointer),
            0x63 => ("ntext", Layout::Pointer),
            VARIANT => ("sql_variant", Layout::Variant),
            XML => ("xml", Layout::Parts),
            OBJECT => ("", Layout::Parts),
            _ => {
                return Err(Error::Unsupported(format!(
                    "Rowdeo does not know this type of SQL Server yet: {id:#x}"
                )));
            }
        };
        Ok(Self {
            id,
            name: name.into(),
            layout,
            scale: 0,
            charset: Charset::Encoding(WINDOWS_1252),
        })
    }

    fn has_collation(&self) -> bool {
        matches!(self.id, 0xa7 | 0xaf | NVARCHAR | 0xef | 0x23 | 0x63)
    }

    /// How many bytes describe it in the columns of a result, for `describe`.
    pub fn details(&self) -> usize {
        let length = match self.layout {
            Layout::Fixed(_) => 0,
            Layout::Byte => match self.id {
                0x28 => 0,
                0x37 | 0x3f | 0x6a | 0x6c => 3,
                _ => 1,
            },
            Layout::Short => 2,
            _ => 4,
        };
        length + if self.has_collation() { COLLATION } else { 0 }
    }

    pub fn describe(&mut self, details: &[u8]) -> Result<()> {
        let name = match (self.id, details) {
            (0x26, [1]) => "tinyint",
            (0x26, [2]) => "smallint",
            (0x26, [4]) => "int",
            (0x26, [8]) => "bigint",
            (0x6d, [4]) => "real",
            (0x6d, [8]) => "float",
            (0x6e, [4]) => "smallmoney",
            (0x6e, [8]) => "money",
            (0x6f, [4]) => "smalldatetime",
            (0x6f, [8]) => "datetime",
            (0x26 | 0x6d | 0x6e | 0x6f, _) => return Err(unexpected()),
            _ => &self.name,
        };
        self.name = name.to_owned();
        match (self.layout, details) {
            (Layout::Byte, [_, _, scale]) => self.scale = *scale,
            (Layout::Byte, [scale]) if matches!(self.id, 0x29..=0x2b) => self.scale = *scale,
            (Layout::Short, [low, high, ..])
                if usize::from(u16::from_le_bytes([*low, *high])) == MAX =>
            {
                self.layout = Layout::Parts;
            }
            _ => {}
        }
        if self.has_collation() {
            self.charset = Charset::of(&details[details.len() - COLLATION..]);
        }
        Ok(())
    }

    pub fn text(&self, bytes: &[u8]) -> Result<String> {
        Ok(match (self.id, bytes) {
            (0x1f, _) => String::new(),
            (0x32 | 0x68, [bit]) => u8::from(*bit != 0).to_string(),
            // Has no sign.
            (0x30 | 0x26, [byte]) => byte.to_string(),
            (0x34 | 0x38 | 0x7f | 0x26, _) => integer(bytes)?.to_string(),
            (0x3b | 0x3e | 0x6d, _) => match bytes.len() {
                4 => short(format!("{:?}", f32::from_le_bytes(array(bytes)?))),
                _ => short(format!("{:?}", f64::from_le_bytes(array(bytes)?))),
            },
            // The high half of the number comes first.
            (0x3c | 0x6e, [a, b, c, d, e, f, g, h]) => {
                let units = i64::from_le_bytes([*e, *f, *g, *h, *a, *b, *c, *d]);
                decimal(units < 0, units.unsigned_abs().into(), 4)
            }
            (0x7a | 0x6e, _) => {
                let units = i32::from_le_bytes(array(bytes)?);
                decimal(units < 0, units.unsigned_abs().into(), 4)
            }
            (0x37 | 0x3f | 0x6a | 0x6c, [sign, digits @ ..]) => {
                decimal(*sign == 0, unsigned(digits)?, self.scale)
            }
            // Days, then units of 1/300 of a second.
            (0x3d | 0x6f, [a, b, c, d, units @ ..]) if bytes.len() == 8 => {
                let days = i32::from_le_bytes([*a, *b, *c, *d]);
                let units = u32::from_le_bytes(array(units)?);
                let millis = (u64::from(units) * 10 + 1) / 3;
                format!(
                    "{} {}",
                    date(DAYS_TO_1900 + i64::from(days)),
                    time(millis, 3)
                )
            }
            (0x3a | 0x6f, [a, b, c, d]) => {
                let days = u16::from_le_bytes([*a, *b]);
                let minutes = u16::from_le_bytes([*c, *d]);
                let day = date(DAYS_TO_1900 + i64::from(days));
                format!("{day} {}", time(u64::from(minutes) * 60, 0))
            }
            (0x28, _) => date(unsigned(bytes)? as i64),
            (0x29, _) => time(unsigned(bytes)? as u64, self.scale),
            (0x2a, [units @ .., _, _, _]) => {
                let days = unsigned(&bytes[units.len()..])? as i64;
                format!(
                    "{} {}",
                    date(days),
                    time(unsigned(units)? as u64, self.scale)
                )
            }
            (0x2b, [rest @ .., low, high]) if rest.len() >= 3 => {
                self.zoned(rest, i16::from_le_bytes([*low, *high]))?
            }
            (0x24, _) => {
                let [a, b, c, d, e, f, g, h, rest @ ..] = array::<16>(bytes)?;
                let start = [d, c, b, a, f, e, h, g];
                let digits = hexadecimal(&[&start[..], &rest].concat());
                let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|part| &digits[part]);
                parts.join("-")
            }
            (0x22 | 0xa5 | 0xad | OBJECT, _) => format!("0x{}", hexadecimal(bytes)),
            (NVARCHAR | 0xef | 0x63 | XML, _) => {
                let text = utf16(bytes);
                match text.strip_prefix('\u{feff}') {
                    Some(text) if self.id == XML => text.to_owned(),
                    _ => text,
                }
            }
            (0xa7 | 0xaf | 0x23, _) => self.charset.decode(bytes),
            (VARIANT, [id, length, rest @ ..]) => {
                let (details, value) = rest
                    .split_at_checked((*length).into())
                    .ok_or_else(unexpected)?;
                Self::variant(*id, details)?.text(value)?
            }
            _ => return Err(unexpected()),
        })
    }

    /// The type of what a `sql_variant` holds.
    fn variant(id: u8, details: &[u8]) -> Result<Self> {
        let mut type_ = Self::new(id, 0)?;
        match details {
            [collation @ .., _, _] if collation.len() == COLLATION => {
                type_.charset = Charset::of(collation);
            }
            [_, scale] if matches!(id, 0x6a | 0x6c) => type_.scale = *scale,
            [scale] => type_.scale = *scale,
            _ => {}
        }
        Ok(type_)
    }

    /// The time is that of Greenwich, and the grid shows the one of its place.
    fn zoned(&self, bytes: &[u8], offset: i16) -> Result<String> {
        let (units, days) = bytes.split_at(bytes.len() - 3);
        let second = 10i64.pow(self.scale.min(7).into());
        let day = 86400 * second;
        let units = unsigned(units)? as i64 + i64::from(offset) * 60 * second;
        let days = unsigned(days)? as i64 + units.div_euclid(day);
        let time = time(units.rem_euclid(day) as u64, self.scale);
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.unsigned_abs();
        Ok(format!(
            "{} {time} {sign}{:02}:{:02}",
            date(days),
            offset / 60,
            offset % 60
        ))
    }
}

const DAYS_TO_1900: i64 = 693_595;

/// From the number of days since 0001-01-01.
fn date(days: i64) -> String {
    // Years start in March, so that the day that is not always there is the last one.
    let days = days + 306;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!("{:04}-{month:02}-{day:02}", era * 400 + year + next)
}

/// From the time since midnight, whose last `scale` digits are after the seconds.
fn time(units: u64, scale: u8) -> String {
    let second = 10u64.pow(scale.min(7).into());
    let (seconds, rest) = (units / second, units % second);
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    let mut text = format!("{hours:02}:{minutes:02}:{:02}", seconds % 60);
    if scale > 0 {
        let _ = write!(text, ".{rest:0width$}", width = usize::from(scale));
    }
    text
}

fn decimal(negative: bool, units: u128, scale: u8) -> String {
    let scale = usize::from(scale);
    let mut digits = format!("{units:0width$}", width = scale + 1);
    if scale > 0 {
        digits.insert(digits.len() - scale, '.');
    }
    if negative && units != 0 {
        digits.insert(0, '-');
    }
    digits
}

/// `1.0` is `1`.
fn short(number: String) -> String {
    match number.strip_suffix(".0") {
        Some(whole) => whole.to_owned(),
        None => number,
    }
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    bytes.try_into().map_err(|_| unexpected())
}

fn unsigned(bytes: &[u8]) -> Result<u128> {
    let mut all = [0; 16];
    let start = all.get_mut(..bytes.len()).ok_or_else(unexpected)?;
    start.copy_from_slice(bytes);
    Ok(u128::from_le_bytes(all))
}

fn integer(bytes: &[u8]) -> Result<i64> {
    Ok(match bytes.len() {
        2 => i16::from_le_bytes(array(bytes)?).into(),
        4 => i32::from_le_bytes(array(bytes)?).into(),
        _ => i64::from_le_bytes(array(bytes)?),
    })
}

fn hexadecimal(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02X}");
    }
    text
}

/// What is not a character shows as `\u{fffd}`.
pub fn utf16(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit));
    char::decode_utf16(units)
        .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

pub fn to_utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A parameter of type `nvarchar(max)`.
pub fn write_text(out: &mut Vec<u8>, cell: &Cell) {
    out.push(NVARCHAR);
    out.extend((MAX as u16).to_le_bytes());
    out.extend([0; COLLATION]);
    let Some(text) = cell else {
        out.extend(u64::MAX.to_le_bytes());
        return;
    };
    let bytes = to_utf16(text);
    out.extend((bytes.len() as u64).to_le_bytes());
    for part in bytes.chunks(1 << 30) {
        out.extend((part.len() as u32).to_le_bytes());
        out.extend(part);
    }
    out.extend([0; 4]);
}

/// The characters of `char`, `varchar` and `text`, which depend on the collation of the column.
#[derive(Debug, Clone, Copy)]
enum Charset {
    Utf8,
    Encoding(&'static Encoding),
    /// The characters from 128 on, of the sets that browsers do not know.
    Dos(&'static str),
}

const DOS_437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
const DOS_850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";

impl Charset {
    /// From the five bytes that name a collation. A test compares this with what the server says of
    /// each of its collations.
    fn of(collation: &[u8]) -> Self {
        const UTF8: u32 = 1 << 26;
        let info = u32::from_le_bytes([collation[0], collation[1], collation[2], collation[3]]);
        if info & UTF8 != 0 {
            return Self::Utf8;
        }
        // Those of the first versions have a number of their own.
        Self::Encoding(match collation[4] {
            0 => match info & 0xffff {
                0x41e => WINDOWS_874,
                0x411 => SHIFT_JIS,
                0x804 => GBK,
                0x412 => EUC_KR,
                0x404 | 0xc04 | 0x1404 => BIG5,
                0x405 | 0x40e | 0x415 | 0x418 | 0x41a | 0x41b | 0x41c | 0x424 | 0x442 | 0x81a
                | 0x141a => WINDOWS_1250,
                0x419 | 0x422 | 0x42f | 0x43f | 0x444 | 0x46d | 0x485 | 0x82c | 0xc1a | 0x201a => {
                    WINDOWS_1251
                }
                0x408 => WINDOWS_1253,
                0x41f | 0x42c | 0x443 => WINDOWS_1254,
                0x40d => WINDOWS_1255,
                0x401 | 0x420 | 0x429 | 0x480 | 0x48c => WINDOWS_1256,
                0x425..=0x427 => WINDOWS_1257,
                0x42a => WINDOWS_1258,
                _ => WINDOWS_1252,
            },
            30..=35 => return Self::Dos(DOS_437),
            40..=49 | 55..=61 => return Self::Dos(DOS_850),
            80..=98 => WINDOWS_1250,
            104..=108 => WINDOWS_1251,
            112..=124 => WINDOWS_1253,
            128..=130 => WINDOWS_1254,
            136..=138 => WINDOWS_1255,
            144..=146 => WINDOWS_1256,
            152..=160 => WINDOWS_1257,
            192 | 193 | 200 => SHIFT_JIS,
            194 | 195 | 201 => EUC_KR,
            196 | 197 | 202 => BIG5,
            198 | 199 | 203 => GBK,
            204..=206 => WINDOWS_874,
            _ => WINDOWS_1252,
        })
    }

    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Self::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Self::Encoding(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
            Self::Dos(high) => bytes
                .iter()
                .map(|byte| match byte.checked_sub(128) {
                    None => char::from(*byte),
                    Some(index) => high.chars().nth(index.into()).unwrap_or('\u{fffd}'),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dates_and_numbers() {
        assert_eq!(date(0), "0001-01-01");
        assert_eq!(date(DAYS_TO_1900), "1900-01-01");
        assert_eq!(date(738_944), "2024-02-29");
        assert_eq!(date(3_652_058), "9999-12-31");
        assert_eq!(date(DAYS_TO_1900 - 53_690), "1753-01-01");
        assert_eq!(time(863_999_999_999, 7), "23:59:59.9999999");
        assert_eq!(time(5, 0), "00:00:05");
        assert_eq!(decimal(true, 1, 4), "-0.0001");
        assert_eq!(decimal(true, 0, 0), "0");
        for (number, text) in [(1.0, "1"), (0.1, "0.1"), (1e300, "1e300"), (-0.0, "-0")] {
            assert_eq!(short(format!("{number:?}")), text);
        }
        assert_eq!(DOS_437.chars().count(), 128);
        assert_eq!(DOS_850.chars().count(), 128);
    }
}
