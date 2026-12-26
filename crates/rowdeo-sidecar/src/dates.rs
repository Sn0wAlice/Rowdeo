//! Dates as every driver writes them, for the files that have a type for them.

use chrono::{NaiveDate, NaiveDateTime, TimeDelta};

/// `2024-02-29`. Not `infinity`, `0000-00-00` nor a year before our era.
pub fn date(text: &str) -> Option<NaiveDate> {
    let mut parts = text.splitn(3, '-');
    let year = digits(parts.next()?, 4)?;
    let month = digits(parts.next()?, 2)?;
    let day = digits(parts.next()?, 2)?;
    NaiveDate::from_ymd_opt(year.try_into().ok()?, month, day)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    /// As written, or in UTC when it had an offset.
    pub at: NaiveDateTime,
    pub has_offset: bool,
}

/// `2024-02-29 12:34:56.123456`, then maybe `+02` or `-03:30`. `None` beyond the microsecond.
pub fn timestamp(text: &str) -> Option<Timestamp> {
    let (day, time) = text.split_once([' ', 'T'])?;
    let (time, offset) = match time.find(['+', '-', 'Z']) {
        Some(at) => (&time[..at], Some(offset(&time[at..])?)),
        None => (time, None),
    };
    let (time, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let fraction = fraction.trim_end_matches('0');
    let micros = match fraction {
        "" => 0,
        _ => {
            digits(fraction, fraction.len())?
                * 10_u32.checked_pow(6_u32.checked_sub(fraction.len() as u32)?)?
        }
    };
    let mut parts = time.splitn(3, ':');
    let hours = digits(parts.next()?, 2)?;
    let minutes = digits(parts.next()?, 2)?;
    let seconds = digits(parts.next()?, 2)?;
    let at = date(day)?.and_hms_micro_opt(hours, minutes, seconds, micros)?;
    Some(Timestamp {
        at: at.checked_sub_signed(offset.unwrap_or_default())?,
        has_offset: offset.is_some(),
    })
}

fn offset(text: &str) -> Option<TimeDelta> {
    if text == "Z" {
        return Some(TimeDelta::zero());
    }
    let mut seconds = 0;
    let mut unit = 3600;
    for part in text.get(1..)?.split(':') {
        seconds += i64::from(digits(part, 2)?) * unit;
        unit /= 60;
    }
    Some(TimeDelta::seconds(if text.starts_with('-') {
        -seconds
    } else {
        seconds
    }))
}

fn digits(text: &str, count: usize) -> Option<u32> {
    let valid = text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit());
    valid.then(|| text.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_what_it_can_write_back() {
        for text in ["2024-02-29", "0001-01-01", "9999-12-31"] {
            assert_eq!(date(text).unwrap().to_string(), text);
        }
        for text in [
            "0000-00-00",
            "2023-02-29",
            "infinity",
            "0044-03-15 BC",
            "12024-01-01",
            "",
            "2024-1-1",
            "+024-01-01",
        ] {
            assert_eq!(date(text), None, "{text}");
        }
        for (text, utc, has_offset) in [
            ("2024-02-29 12:34:56", "2024-02-29 12:34:56", false),
            (
                "2024-02-29T12:34:56.120000000",
                "2024-02-29 12:34:56.120",
                false,
            ),
            (
                "2024-02-29 12:34:56.123456+00",
                "2024-02-29 12:34:56.123456",
                true,
            ),
            ("2024-01-01 01:00:00+05:30", "2023-12-31 19:30:00", true),
            ("2024-01-01 01:00:00-03", "2024-01-01 04:00:00", true),
        ] {
            let found = timestamp(text).unwrap();
            assert_eq!(
                (found.at.to_string().as_str(), found.has_offset),
                (utc, has_offset)
            );
        }
        for text in [
            "2024-02-29",
            "2024-02-29 12:34:56.1234567",
            "2024-02-29 25:00:00",
            "infinity",
            "0044-03-15 00:00:00 BC",
            "2024-02-29 12:34",
            "2024-02-29 12:34:56 ",
        ] {
            assert_eq!(timestamp(text), None, "{text}");
        }
    }
}
