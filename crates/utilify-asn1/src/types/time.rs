//! UTCTime and GeneralizedTime (X.680 46, 47; X.690 8.25, 11.7, 11.8).

use alloc::borrow::Cow;
use alloc::string::String;
use core::fmt::{self, Write as _};

use crate::error::{Error, ErrorKind, Result};
use crate::tag::universal;

/// UTCTime or GeneralizedTime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeKind {
    /// UTCTime (X.680 47): two-digit year.
    UtcTime,
    /// GeneralizedTime (X.680 46): four-digit year, optional fraction.
    GeneralizedTime,
}

impl TimeKind {
    /// The universal tag number.
    #[must_use]
    pub const fn tag_number(self) -> u64 {
        match self {
            TimeKind::UtcTime => universal::UTC_TIME,
            TimeKind::GeneralizedTime => universal::GENERALIZED_TIME,
        }
    }
}

/// A time value as its characters (contents octets).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Time<'a> {
    /// Which time type.
    pub kind: TimeKind,
    /// The contents octets.
    pub raw: Cow<'a, [u8]>,
}

/// The fields of a parsed time value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TimeFields {
    /// Full year. For UTCTime, 50–99 map to 1950–1999 and 00–49 to
    /// 2000–2049 (RFC 5280 4.1.2.5.1).
    pub year: u16,
    /// 1–12.
    pub month: u8,
    /// 1–31.
    pub day: u8,
    /// 0–23.
    pub hour: u8,
    /// 0–59, if present.
    pub minute: Option<u8>,
    /// 0–59 for UTCTime (X.680 47.3); 0–60 (leap second) for
    /// GeneralizedTime. `None` if absent.
    pub second: Option<u8>,
    /// Fraction digits after the decimal sign, if any (GeneralizedTime). Per
    /// X.680 46.3 the fraction belongs to the last field present: of the
    /// second if `second` is set, else of the minute if `minute` is set,
    /// else of the hour.
    pub fraction: Option<String>,
    /// `','` or `'.'` when a fraction is present.
    pub decimal_sign: Option<char>,
    /// Offset from UTC in minutes; `Some(0)` for `Z`; `None` for local time.
    pub offset_minutes: Option<i16>,
    /// `true` if the value ended with `Z`.
    pub zulu: bool,
}

impl TimeFields {
    /// A UTC time with seconds and no fraction (the canonical form of
    /// 11.7 / 11.8). Ranges are checked when it is encoded.
    #[must_use]
    pub fn utc(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> TimeFields {
        TimeFields {
            year,
            month,
            day,
            hour,
            minute: Some(minute),
            second: Some(second),
            fraction: None,
            decimal_sign: None,
            offset_minutes: Some(0),
            zulu: true,
        }
    }

    /// The same time with fractional-second digits (GeneralizedTime only).
    #[must_use]
    pub fn with_fraction(mut self, digits: impl Into<String>) -> TimeFields {
        self.fraction = Some(digits.into());
        self.decimal_sign = Some('.');
        self
    }

    /// X.690 11.7 / 11.8: `Z`, seconds present, fraction without trailing
    /// zeros and with `.` as the decimal sign.
    #[must_use]
    pub fn is_der(&self, kind: TimeKind) -> bool {
        if !self.zulu || self.minute.is_none() || self.second.is_none() {
            return false;
        }
        match kind {
            TimeKind::UtcTime => self.fraction.is_none(),
            TimeKind::GeneralizedTime => match &self.fraction {
                None => true,
                Some(f) => self.decimal_sign == Some('.') && !f.ends_with('0'),
            },
        }
    }

    /// The X.680 character form for `kind`, checked by parsing it back.
    pub fn to_text(&self, kind: TimeKind) -> Result<String> {
        let bad = |r| Error::new(ErrorKind::InvalidInput, None, r);
        // Check the borrowed fraction before building anything: its length
        // against the 64 KiB time limit, and that it is digits.
        let frac_len = self.fraction.as_ref().map_or(0, String::len);
        if frac_len.saturating_add(24) > crate::core::MAX_SCALAR_LEN {
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "REAL and time contents are limited to 64 KiB",
            ));
        }
        if let Some(f) = &self.fraction {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad("a time fraction is one or more decimal digits"));
            }
        }
        let mut s = String::with_capacity(24 + frac_len);
        match kind {
            TimeKind::UtcTime => {
                if !(1950..=2049).contains(&self.year) {
                    return Err(bad("UTCTime years are 1950-2049 (RFC 5280 4.1.2.5.1)"));
                }
                let _ = write!(s, "{:02}", self.year % 100);
            }
            TimeKind::GeneralizedTime => {
                if self.year > 9999 {
                    return Err(bad("GeneralizedTime years have four digits"));
                }
                let _ = write!(s, "{:04}", self.year);
            }
        }
        let _ = write!(s, "{:02}{:02}{:02}", self.month, self.day, self.hour);
        if let Some(m) = self.minute {
            let _ = write!(s, "{m:02}");
            if let Some(sec) = self.second {
                let _ = write!(s, "{sec:02}");
            }
        } else if self.second.is_some() {
            return Err(bad("seconds without minutes"));
        }
        if let Some(f) = &self.fraction {
            s.push(self.decimal_sign.unwrap_or('.'));
            s.push_str(f);
        }
        if self.zulu {
            s.push('Z');
        } else if let Some(off) = self.offset_minutes {
            let sign = if off < 0 { '-' } else { '+' };
            let m = off.unsigned_abs();
            let _ = write!(s, "{sign}{:02}{:02}", m / 60, m % 60);
        }
        if check(kind, s.as_bytes()).is_none() {
            return Err(bad(
                "time fields out of range or not representable (X.680 46, 47)",
            ));
        }
        Ok(s)
    }
}

impl<'a> Time<'a> {
    /// A time value from its fields.
    pub fn from_fields(kind: TimeKind, fields: &TimeFields) -> Result<Time<'static>> {
        Ok(Time {
            kind,
            raw: Cow::Owned(fields.to_text(kind)?.into_bytes()),
        })
    }

    /// A time value from contents octets, checked against the X.680
    /// syntax.
    pub fn new(kind: TimeKind, contents: impl Into<Cow<'a, [u8]>>) -> Result<Time<'a>> {
        let raw = contents.into();
        if check(kind, &raw).is_none() {
            return Err(Error::new(
                ErrorKind::InvalidValue,
                None,
                "malformed time value (X.680 46, 47)",
            ));
        }
        Ok(Time { kind, raw })
    }

    /// Parse the X.680 syntax. UTCTime: `YYMMDDhhmm[ss](Z|±hhmm)`.
    /// GeneralizedTime: `YYYYMMDDhh[mm[ss]][(.|,)f+][Z|±hh[mm]]`.
    /// Field ranges are checked; day-of-month is checked against the month.
    #[must_use]
    pub fn parse(&self) -> Option<TimeFields> {
        parse_fields(self.kind, &self.raw)
    }

    /// The characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.raw).unwrap_or("")
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> Time<'static> {
        Time {
            kind: self.kind,
            raw: Cow::Owned(self.raw.into_owned()),
        }
    }
}

impl fmt::Display for Time<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parse the X.680 syntax of `kind` (see [`Time::parse`]).
pub(crate) fn parse_fields(kind: TimeKind, raw: &[u8]) -> Option<TimeFields> {
    let p = parse_raw(kind, raw)?;
    Some(TimeFields {
        year: p.year,
        month: p.month,
        day: p.day,
        hour: p.hour,
        minute: p.minute,
        second: p.second,
        fraction: p.fraction.map(String::from),
        decimal_sign: p.decimal_sign,
        offset_minutes: p.offset_minutes,
        zulu: p.zulu,
    })
}

/// Validity and canonical form of a time value, without allocating:
/// `None` if malformed, `Some(true)` if in the CER / DER form (11.7, 11.8).
pub(crate) fn check(kind: TimeKind, raw: &[u8]) -> Option<bool> {
    let p = parse_raw(kind, raw)?;
    if !p.zulu || p.minute.is_none() || p.second.is_none() {
        return Some(false);
    }
    Some(match kind {
        TimeKind::UtcTime => p.fraction.is_none(),
        TimeKind::GeneralizedTime => match p.fraction {
            None => true,
            Some(f) => p.decimal_sign == Some('.') && !f.ends_with('0'),
        },
    })
}

/// The fields with the fraction borrowed.
struct Raw<'a> {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<&'a str>,
    decimal_sign: Option<char>,
    offset_minutes: Option<i16>,
    zulu: bool,
}

fn parse_raw(kind: TimeKind, raw: &[u8]) -> Option<Raw<'_>> {
    let s = core::str::from_utf8(raw).ok()?;
    let b = s.as_bytes();
    let mut p = 0;
    let num = |p: &mut usize, n: usize| -> Option<u32> {
        let d = b.get(*p..*p + n)?;
        if !d.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *p += n;
        Some(d.iter().fold(0u32, |a, &c| a * 10 + u32::from(c - b'0')))
    };
    let year = match kind {
        TimeKind::UtcTime => {
            let y = num(&mut p, 2)?;
            if y >= 50 { 1900 + y } else { 2000 + y }
        }
        TimeKind::GeneralizedTime => num(&mut p, 4)?,
    };
    let month = num(&mut p, 2)?;
    let day = num(&mut p, 2)?;
    let hour = num(&mut p, 2)?;
    let digits_follow = |p: usize| b.get(p).is_some_and(u8::is_ascii_digit);
    let minute = if digits_follow(p) {
        Some(num(&mut p, 2)?)
    } else {
        None
    };
    let second = if minute.is_some() && digits_follow(p) {
        Some(num(&mut p, 2)?)
    } else {
        None
    };
    let (mut fraction, mut decimal_sign) = (None, None);
    if kind == TimeKind::GeneralizedTime && matches!(b.get(p), Some(b'.') | Some(b',')) {
        decimal_sign = Some(char::from(b[p]));
        p += 1;
        let start = p;
        while digits_follow(p) {
            p += 1;
        }
        if p == start {
            return None;
        }
        fraction = Some(&s[start..p]);
    }
    if kind == TimeKind::UtcTime && minute.is_none() {
        return None;
    }
    let (mut zulu, mut offset_minutes) = (false, None);
    match b.get(p) {
        Some(b'Z') => {
            zulu = true;
            offset_minutes = Some(0);
            p += 1;
        }
        Some(&sign @ (b'+' | b'-')) => {
            p += 1;
            let hh = num(&mut p, 2)?;
            let mm = match kind {
                TimeKind::UtcTime => num(&mut p, 2)?,
                TimeKind::GeneralizedTime if digits_follow(p) => num(&mut p, 2)?,
                TimeKind::GeneralizedTime => 0,
            };
            if hh > 23 || mm > 59 {
                return None;
            }
            let total = (hh * 60 + mm) as i16;
            offset_minutes = Some(if sign == b'-' { -total } else { total });
        }
        None if kind == TimeKind::GeneralizedTime => {}
        _ => return None,
    }
    if p != b.len() {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days_in_month || hour > 23 {
        return None;
    }
    // X.680 47.3 b): UTCTime seconds are 00-59; GeneralizedTime follows
    // ISO 8601, which allows a leap second 60.
    let max_second = match kind {
        TimeKind::UtcTime => 59,
        TimeKind::GeneralizedTime => 60,
    };
    if minute.is_some_and(|m| m > 59) || second.is_some_and(|s| s > max_second) {
        return None;
    }
    Some(Raw {
        year: year as u16,
        month: month as u8,
        day: day as u8,
        hour: hour as u8,
        minute: minute.map(|m| m as u8),
        second: second.map(|s| s as u8),
        fraction,
        decimal_sign,
        offset_minutes,
        zulu,
    })
}
