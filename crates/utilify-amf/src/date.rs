//! Dates (AMF 0 §2.13, AMF 3 §3.10).

/// A date: milliseconds since 1970-01-01T00:00:00Z, as AMF 0 (§2.13) and
/// AMF 3 (§3.10) send it, with AMF 0's reserved time-zone field.
///
/// With the `serde` feature this is also the type to use in serde data
/// structures for an AMF date marker: the serialisers write a date (in
/// AMF 0 with the time zone 0, the specification's "should be" value), the
/// deserialisers read one (ignoring the time zone), and other formats see
/// the milliseconds as an `f64`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Date {
    /// Milliseconds since 1970-01-01T00:00:00Z.
    pub millis: f64,
    /// The reserved AMF 0 time-zone field; "should be set to 0x0000"
    /// (AMF 0 §2.13). AMF 3 has no such field.
    pub time_zone: i16,
}

impl Date {
    /// A date at `millis` milliseconds since the epoch, time zone 0.
    #[must_use]
    pub const fn from_millis(millis: f64) -> Date {
        Date {
            millis,
            time_zone: 0,
        }
    }
}

impl From<f64> for Date {
    fn from(millis: f64) -> Self {
        Date::from_millis(millis)
    }
}

#[cfg(feature = "std")]
impl From<std::time::SystemTime> for Date {
    /// The time in whole milliseconds (truncated toward the epoch).
    fn from(t: std::time::SystemTime) -> Self {
        let millis = match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_millis() as f64,
            Err(e) => -(e.duration().as_millis() as f64),
        };
        Date::from_millis(millis)
    }
}
