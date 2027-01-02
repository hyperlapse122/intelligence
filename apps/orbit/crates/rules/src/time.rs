use jiff::{
    civil::DateTime,
    tz::{AmbiguousOffset, Offset, TimeZoneDatabase},
};
use serde::{Deserialize, Serialize};

const MAX_OFFSET_SECONDS: i32 = 14 * 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeError {
    Invalid,
    /// Orbit stores whole seconds and never rounds a time it was given.
    Fraction,
    UnknownZone,
    /// Clocks skip this local time.
    Gap,
    /// Clocks show this local time twice. Somebody has to say which one is meant.
    Ambiguous {
        earlier: i64,
        later: i64,
    },
}

/// Unix seconds of `2027-01-02T09:30[:00[.000]][Z|+09:00]`. A time without an offset is local to
/// `zone`.
pub fn timestamp(text: &str, zone: Option<&str>) -> Result<i64, TimeError> {
    let text = without_zero_fraction(text)?;
    let (date, time) = text.split_at_checked(10).ok_or(TimeError::Invalid)?;
    let time = time.strip_prefix(['T', ' ']).ok_or(TimeError::Invalid)?;
    let (clock, offset) = match time.find(['Z', '+', '-']) {
        Some(at) => (&time[..at], Some(parse_offset(&time[at..])?)),
        None => (time, None),
    };
    let local = parse_local(date, clock)?;
    if let Some(offset) = offset {
        return seconds(offset, local);
    }
    let zone = TimeZoneDatabase::bundled()
        .get(zone.ok_or(TimeError::UnknownZone)?)
        .map_err(|_| TimeError::UnknownZone)?;
    match zone.to_ambiguous_timestamp(local).offset() {
        AmbiguousOffset::Unambiguous { offset } => seconds(offset, local),
        AmbiguousOffset::Gap { .. } => Err(TimeError::Gap),
        AmbiguousOffset::Fold { before, after } => Err(TimeError::Ambiguous {
            earlier: seconds(before, local)?,
            later: seconds(after, local)?,
        }),
    }
}

/// Providers send more digits than a time type keeps, so the digits are checked as text.
fn without_zero_fraction(text: &str) -> Result<String, TimeError> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['.', ',']) {
        let digits = rest[at + 1..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let fraction = &rest[at + 1..at + 1 + digits];
        if digits == 0 {
            return Err(TimeError::Invalid);
        }
        if fraction.bytes().any(|b| b != b'0') {
            return Err(TimeError::Fraction);
        }
        out.push_str(&rest[..at]);
        rest = &rest[at + 1 + digits..];
    }
    out.push_str(rest);
    Ok(out)
}

fn parse_local(date: &str, clock: &str) -> Result<DateTime, TimeError> {
    let [year, month, day] = numbers(date, '-', [4, 2, 2])?;
    let [hour, minute, second] = clock_numbers(clock)?;
    let small = |n: i32| i8::try_from(n).map_err(|_| TimeError::Invalid);
    DateTime::new(
        i16::try_from(year).map_err(|_| TimeError::Invalid)?,
        small(month)?,
        small(day)?,
        small(hour)?,
        small(minute)?,
        small(second)?,
        0,
    )
    .map_err(|_| TimeError::Invalid)
}

fn parse_offset(text: &str) -> Result<Offset, TimeError> {
    let (sign, clock) = match text.split_at(1) {
        ("Z", "") => return Ok(Offset::UTC),
        ("+", clock) => (1, clock),
        ("-", clock) => (-1, clock),
        _ => return Err(TimeError::Invalid),
    };
    let [hours, minutes, seconds] = clock_numbers(clock)?;
    let total = hours * 3600 + minutes * 60 + seconds;
    if minutes > 59 || seconds > 59 || total > MAX_OFFSET_SECONDS {
        return Err(TimeError::Invalid);
    }
    Offset::from_seconds(sign * total).map_err(|_| TimeError::Invalid)
}

/// `HH:MM` or `HH:MM:SS`.
fn clock_numbers(text: &str) -> Result<[i32; 3], TimeError> {
    if text.len() == 5 {
        let [hours, minutes] = numbers(text, ':', [2, 2])?;
        return Ok([hours, minutes, 0]);
    }
    numbers(text, ':', [2, 2, 2])
}

fn numbers<const N: usize>(
    text: &str,
    separator: char,
    widths: [usize; N],
) -> Result<[i32; N], TimeError> {
    let mut parts = text.split(separator);
    let mut out = [0; N];
    for (slot, width) in out.iter_mut().zip(widths) {
        let part = parts.next().ok_or(TimeError::Invalid)?;
        if part.len() != width || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TimeError::Invalid);
        }
        *slot = part.parse().map_err(|_| TimeError::Invalid)?;
    }
    match parts.next() {
        None => Ok(out),
        Some(_) => Err(TimeError::Invalid),
    }
}

fn seconds(offset: Offset, local: DateTime) -> Result<i64, TimeError> {
    offset
        .to_timestamp(local)
        .map(|time| time.as_second())
        .map_err(|_| TimeError::Invalid)
}
