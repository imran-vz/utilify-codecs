//! The Timestamp extension type (spec "Timestamp extension type") and the
//! calendar arithmetic used to print it.

use core::fmt;

#[cfg(feature = "alloc")]
use alloc::string::{String, ToString};

/// A point in time: seconds since 1970-01-01T00:00:00Z (negative before) and
/// nanoseconds `0..=999_999_999` (spec "Timestamp extension type").
///
/// The encoder picks timestamp 32, 64 or 96 exactly as the spec's
/// serialization pseudo code does.
///
/// ```
/// use utilify_msgpack::{encode, Timestamp, Value};
///
/// let t = Timestamp::new(1514862245, 678901234).unwrap();
/// assert_eq!(t.to_rfc3339().unwrap(), "2018-01-02T03:04:05.678901234Z");
/// assert_eq!(
///     encode(&Value::Timestamp(t)).unwrap(),
///     [0xd7, 0xff, 0xa1, 0xdc, 0xd7, 0xc8, 0x5a, 0x4a, 0xf6, 0xa5]
/// );
/// assert!(Timestamp::new(0, 1_000_000_000).is_none());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    seconds: i64,
    nanoseconds: u32,
}

/// Largest valid nanoseconds value (spec: "must not be larger than
/// 999999999").
pub const MAX_NANOSECONDS: u32 = 999_999_999;

impl Timestamp {
    /// The Unix epoch.
    pub const EPOCH: Timestamp = Timestamp {
        seconds: 0,
        nanoseconds: 0,
    };

    /// A timestamp, or `None` if `nanoseconds > 999_999_999`.
    pub const fn new(seconds: i64, nanoseconds: u32) -> Option<Timestamp> {
        if nanoseconds > MAX_NANOSECONDS {
            None
        } else {
            Some(Timestamp {
                seconds,
                nanoseconds,
            })
        }
    }

    /// A whole number of seconds since the epoch.
    pub const fn from_seconds(seconds: i64) -> Timestamp {
        Timestamp {
            seconds,
            nanoseconds: 0,
        }
    }

    /// Without the nanoseconds check (callers guarantee the range).
    #[cfg(feature = "alloc")]
    pub(crate) const fn new_unchecked(seconds: i64, nanoseconds: u32) -> Timestamp {
        Timestamp {
            seconds,
            nanoseconds,
        }
    }

    /// Seconds since the epoch.
    pub const fn seconds(self) -> i64 {
        self.seconds
    }

    /// Nanoseconds within the second.
    pub const fn nanoseconds(self) -> u32 {
        self.nanoseconds
    }

    /// RFC 3339 text in UTC (`2018-01-02T03:04:05.678901234Z`; the fraction
    /// drops trailing zeros and is omitted when zero). `None` outside years
    /// 0000–9999, which RFC 3339 cannot express.
    #[cfg(feature = "alloc")]
    #[must_use]
    pub fn to_rfc3339(self) -> Option<String> {
        self.in_rfc3339_range().then(|| self.to_string())
    }

    /// ISO 8601 text in UTC: the RFC 3339 form for years 0000–9999, and
    /// otherwise an expanded year with a sign and at least six digits
    /// (ISO 8601 §4.1.2.4, as JavaScript's `toISOString` prints them), e.g.
    /// `+292277026596-12-04T15:30:07Z`. Defined for every timestamp; the
    /// same text as `Display`.
    #[cfg(feature = "alloc")]
    #[must_use]
    pub fn to_iso8601(self) -> String {
        self.to_string()
    }

    fn in_rfc3339_range(self) -> bool {
        let y = civil_from_days(self.seconds.div_euclid(86_400)).0;
        (0..=9999).contains(&y)
    }
}

/// ISO 8601 / RFC 3339 text in UTC: RFC 3339 for years 0000–9999, else an
/// expanded year (see `Timestamp::to_iso8601`).
///
/// ```
/// use utilify_msgpack::Timestamp;
///
/// assert_eq!(Timestamp::from_seconds(-1).to_string(), "1969-12-31T23:59:59Z");
/// ```
impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days = self.seconds.div_euclid(86_400);
        let secs = self.seconds.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        if (0..=9999).contains(&y) {
            write!(f, "{y:04}")?;
        } else {
            write!(
                f,
                "{}{:06}",
                if y < 0 { '-' } else { '+' },
                y.unsigned_abs()
            )?;
        }
        write!(
            f,
            "-{m:02}-{d:02}T{:02}:{:02}:{:02}",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        )?;
        if self.nanoseconds != 0 {
            let mut n = self.nanoseconds;
            let mut digits = 9;
            while n % 10 == 0 {
                n /= 10;
                digits -= 1;
            }
            write!(f, ".{n:0digits$}")?;
        }
        f.write_str("Z")
    }
}

#[cfg(feature = "std")]
impl TryFrom<Timestamp> for std::time::SystemTime {
    type Error = TimestampOutOfRange;

    /// The same instant, or an error where `SystemTime` cannot hold it.
    fn try_from(t: Timestamp) -> Result<Self, TimestampOutOfRange> {
        use std::time::{Duration, UNIX_EPOCH};
        let instant = if t.seconds >= 0 {
            UNIX_EPOCH.checked_add(Duration::new(t.seconds as u64, t.nanoseconds))
        } else {
            UNIX_EPOCH
                .checked_sub(Duration::from_secs(t.seconds.unsigned_abs()))
                .and_then(|s| s.checked_add(Duration::from_nanos(u64::from(t.nanoseconds))))
        };
        instant.ok_or(TimestampOutOfRange)
    }
}

#[cfg(feature = "std")]
impl TryFrom<std::time::SystemTime> for Timestamp {
    type Error = TimestampOutOfRange;

    /// The same instant, or an error beyond `i64` seconds from the epoch.
    fn try_from(t: std::time::SystemTime) -> Result<Self, TimestampOutOfRange> {
        match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => {
                let s = i64::try_from(d.as_secs()).map_err(|_| TimestampOutOfRange)?;
                Ok(Timestamp::new_unchecked(s, d.subsec_nanos()))
            }
            Err(e) => {
                let d = e.duration();
                let mut s = i64::try_from(d.as_secs())
                    .ok()
                    .and_then(i64::checked_neg)
                    .ok_or(TimestampOutOfRange)?;
                let mut n = d.subsec_nanos();
                if n > 0 {
                    s = s.checked_sub(1).ok_or(TimestampOutOfRange)?;
                    n = 1_000_000_000 - n;
                }
                Ok(Timestamp::new_unchecked(s, n))
            }
        }
    }
}

/// A time that the target type cannot hold: a `SystemTime` more than
/// `i64::MAX` seconds from the epoch, or a timestamp beyond `SystemTime`.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimestampOutOfRange;

#[cfg(feature = "std")]
impl fmt::Display for TimestampOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("time outside the MessagePack timestamp range")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for TimestampOutOfRange {}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.in_rfc3339_range() {
            write!(f, "timestamp({self})")
        } else {
            write!(f, "timestamp({}s, {}ns)", self.seconds, self.nanoseconds)
        }
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (era-based
/// arithmetic: 400-year eras of 146097 days).
#[cfg(test)]
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date of a day number (inverse of
/// `days_from_civil`).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for z in (-800_000_000i64..800_000_000).step_by(9_973) {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-719_528), (0, 1, 1));
    }
}
