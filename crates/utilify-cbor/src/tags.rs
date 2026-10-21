//! Tag validity (RFC 8949 §3.4, §5.3.2) for the tags defined in RFC 8949
//! and the typed arrays of RFC 8746.

use alloc::vec::Vec;

use crate::tag::TypedArray;
use crate::value::Value;

/// The outcome of [`validate`].
pub(crate) enum Verdict {
    Valid,
    /// Tags 40 and 1040: the dimensions and element count are checked in
    /// pieces by [`multi_dimensional_step`].
    Steps,
}

fn is_text(v: &Value) -> bool {
    matches!(v, Value::Text(_) | Value::IndefiniteText(_))
}

fn is_bytes(v: &Value) -> bool {
    matches!(v, Value::Bytes(_) | Value::IndefiniteBytes(_))
}

/// Checks the content of tag `number` in O(1): string content was checked
/// while it was read (`check`, with its byte length `len`). Unknown tags
/// are always valid.
pub(crate) fn validate(
    number: u64,
    content: &Value,
    len: u64,
    check: Option<Result<(), &'static str>>,
) -> Result<Verdict, &'static str> {
    let string = |ok: bool, expected| {
        if !ok {
            return Err(expected);
        }
        check.unwrap_or(Ok(())).map(|()| Verdict::Valid)
    };
    match number {
        0 | 32 | 33 | 34 => string(is_text(content), "expected a text string"),
        24 => string(is_bytes(content), "expected a byte string"),
        1 => match content {
            Value::Unsigned(_) | Value::Negative(_) | Value::Float(_) => Ok(Verdict::Valid),
            _ => Err("expected an integer or a float"),
        },
        2 | 3 => is_bytes(content)
            .then_some(Verdict::Valid)
            .ok_or("expected a byte string"),
        4 | 5 => {
            let a = content
                .as_array()
                .ok_or("expected an array of two integers")?;
            if a.len() != 2 {
                return Err("expected an array of two integers");
            }
            let exponent_ok = matches!(a[0], Value::Unsigned(_) | Value::Negative(_));
            let mantissa_ok = match &a[1] {
                Value::Unsigned(_) | Value::Negative(_) => true,
                Value::Tag(t) => (t.number == 2 || t.number == 3) && is_bytes(&t.content),
                _ => false,
            };
            if exponent_ok && mantissa_ok {
                Ok(Verdict::Valid)
            } else {
                Err("expected an integer exponent and an integer or bignum mantissa")
            }
        }
        35 | 36 => is_text(content)
            .then_some(Verdict::Valid)
            .ok_or("expected a text string"),
        40 | 1040 => {
            const SHAPE: &str = "expected [dimensions, elements] (RFC 8746 §3.1)";
            let a = content.as_array().ok_or(SHAPE)?;
            if a.len() != 2 || a[0].as_array().is_none() {
                return Err(SHAPE);
            }
            Ok(Verdict::Steps)
        }
        41 => content
            .as_array()
            .map(|_| Verdict::Valid)
            .ok_or("expected an array (RFC 8746 §3.2)"),
        0xffff | 0xffff_ffff | u64::MAX => Err("tag number reserved as always invalid (§3.4)"),
        n => match TypedArray::from_tag(n) {
            Some(t) => {
                if !is_bytes(content) {
                    return Err("expected a byte string (RFC 8746 §2)");
                }
                if len % t.element_size() as u64 == 0 {
                    Ok(Verdict::Valid)
                } else {
                    Err("byte string length is not a multiple of the element size (RFC 8746 §2)")
                }
            }
            None => Ok(Verdict::Valid),
        },
    }
}

/// Tags 40 and 1040 (RFC 8746 §3.1), at most `n` dimensions or chunks per
/// call: `[dimensions, elements]` with positive unsigned dimensions whose
/// product is the number of elements. `None` until decided.
pub(crate) fn multi_dimensional_step(
    content: &Value,
    dims: &mut usize,
    product: &mut Option<u128>,
    chunks: &mut usize,
    bytes: &mut u128,
    n: usize,
) -> Option<Result<(), &'static str>> {
    const SHAPE: &str = "expected [dimensions, elements] (RFC 8746 §3.1)";
    let Some(a) = content.as_array() else {
        return Some(Err(SHAPE));
    };
    let Some(d) = a.first().and_then(Value::as_array) else {
        return Some(Err(SHAPE));
    };
    let mut left = n;
    while *dims < d.len() {
        if left == 0 {
            return None;
        }
        match d[*dims] {
            // Dimensions are positive (RFC 8746 §3.1.1).
            Value::Unsigned(0) => {
                return Some(Err("dimensions must not be zero (RFC 8746 §3.1.1)"));
            }
            Value::Unsigned(x) => *product = product.and_then(|p| p.checked_mul(x as u128)),
            _ => return Some(Err("dimensions must be unsigned integers (RFC 8746 §3.1)")),
        }
        *dims += 1;
        left -= 1;
    }
    let elements_err = "elements must be an array or a typed array (RFC 8746 §3.1)";
    let count: u128 = match a.get(1) {
        Some(Value::Array(x) | Value::IndefiniteArray(x)) => x.len() as u128,
        Some(Value::Tag(t)) if t.number == 41 => match t.content.as_array() {
            Some(x) => x.len() as u128,
            None => return Some(Err(elements_err)),
        },
        Some(Value::Tag(t)) => {
            let Some(ta) = TypedArray::from_tag(t.number) else {
                return Some(Err(elements_err));
            };
            match &*t.content {
                Value::Bytes(b) => (b.len() / ta.element_size()) as u128,
                Value::IndefiniteBytes(c) => {
                    while *chunks < c.len() {
                        if left == 0 {
                            return None;
                        }
                        *bytes += c[*chunks].len() as u128;
                        *chunks += 1;
                        left -= 1;
                    }
                    *bytes / ta.element_size() as u128
                }
                _ => return Some(Err(elements_err)),
            }
        }
        _ => return Some(Err(elements_err)),
    };
    if *product == Some(count) {
        Some(Ok(()))
    } else {
        Some(Err(
            "element count is not the product of the dimensions (RFC 8746 §3.1)",
        ))
    }
}

fn digits(b: &[u8], at: usize, n: usize) -> Option<u32> {
    let s = b.get(at..at + n)?;
    let mut v = 0;
    for &c in s {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + (c - b'0') as u32;
    }
    Some(v)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

/// Whether local time `minutes` (since midnight) on `year-month-day`, at
/// `offset` minutes east of UTC, is 23:59 UTC on the last day of a month
/// (RFC 3339 §5.7: a leap second is 23:59:60 UTC).
fn is_leap_second_instant(year: u32, month: u32, day: u32, minutes: u32, offset: i32) -> bool {
    let utc = minutes as i32 - offset;
    let (mut y, mut m, mut d) = (year as i64, month, day);
    if utc < 0 {
        // The previous day in UTC.
        if d > 1 {
            d -= 1;
        } else if m > 1 {
            m -= 1;
            d = days_in_month(y, m);
        } else {
            y -= 1;
            m = 12;
            d = 31;
        }
    } else if utc >= 24 * 60 {
        // The next day in UTC.
        if d < days_in_month(y, m) {
            d += 1;
        } else if m < 12 {
            m += 1;
            d = 1;
        } else {
            y += 1;
            m = 1;
            d = 1;
        }
    }
    utc.rem_euclid(24 * 60) == 23 * 60 + 59 && d == days_in_month(y, m)
}

/// RFC 3339 §5.6 `date-time`, as refined by RFC 4287 §3.3 (uppercase `T`
/// and `Z`), with the date and time restrictions of §5.7: day within the
/// month, and second 60 (a leap second) only where one can occur, at
/// 23:59:60 UTC (after applying the offset) on the last day of a month.
/// ITU-R TF.460 allows leap seconds at the end of any month, so the
/// published table of past leap seconds is not consulted.
pub(crate) fn is_rfc3339_date_time(s: &str) -> bool {
    let b = s.as_bytes();
    let check = || -> Option<()> {
        let year = digits(b, 0, 4)?;
        (b.get(4)? == &b'-').then_some(())?;
        let month = digits(b, 5, 2)?;
        (b.get(7)? == &b'-').then_some(())?;
        let day = digits(b, 8, 2)?;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year as i64, month) {
            return None;
        }
        (b.get(10)? == &b'T').then_some(())?;
        let hour = digits(b, 11, 2)?;
        (b.get(13)? == &b':').then_some(())?;
        let minute = digits(b, 14, 2)?;
        (b.get(16)? == &b':').then_some(())?;
        let second = digits(b, 17, 2)?;
        if hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        let mut i = 19;
        let leap = second == 60;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return None;
            }
        }
        let offset: i32;
        match b.get(i)? {
            b'Z' => {
                i += 1;
                offset = 0;
            }
            sign @ (b'+' | b'-') => {
                let oh = digits(b, i + 1, 2)?;
                (b.get(i + 3)? == &b':').then_some(())?;
                let om = digits(b, i + 4, 2)?;
                if oh > 23 || om > 59 {
                    return None;
                }
                let m = (oh * 60 + om) as i32;
                offset = if *sign == b'-' { -m } else { m };
                i += 6;
            }
            _ => return None,
        }
        (i == b.len()).then_some(())?;
        if leap && !is_leap_second_instant(year, month, day, hour * 60 + minute, offset) {
            return None;
        }
        Some(())
    };
    check().is_some()
}

pub(crate) fn is_unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~')
}

pub(crate) fn is_sub_delim(c: u8) -> bool {
    matches!(
        c,
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
    )
}

/// Whether every character of `s` is in `allowed` or part of a
/// percent-encoding.
fn all_chars(s: &[u8], allowed: impl Fn(u8) -> bool) -> bool {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'%' {
            if !(s.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && s.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
            {
                return false;
            }
            i += 3;
        } else if allowed(c) {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

pub(crate) fn is_pchar(c: u8) -> bool {
    is_unreserved(c) || is_sub_delim(c) || c == b':' || c == b'@'
}

fn is_ipv4(s: &[u8]) -> bool {
    let parts: Vec<&[u8]> = s.split(|&c| c == b'.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.iter().all(u8::is_ascii_digit)
                && (p.len() == 1 || p[0] != b'0')
                && p.iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32) <= 255
        })
}

pub(crate) fn is_ipv6(s: &[u8]) -> bool {
    // Split at "::" (at most once).
    let text = s;
    let (head, tail, compressed) = match text.windows(2).position(|w| w == b"::") {
        Some(i) => (&text[..i], &text[i + 2..], true),
        None => (text, &text[..0], false),
    };
    if compressed && tail.windows(2).any(|w| w == b"::") {
        return false;
    }
    let groups = |part: &[u8], last_part: bool| -> Option<usize> {
        if part.is_empty() {
            return Some(0);
        }
        let pieces: Vec<&[u8]> = part.split(|&c| c == b':').collect();
        let mut n = 0;
        for (i, p) in pieces.iter().enumerate() {
            let is_last = i + 1 == pieces.len();
            if is_last && last_part && p.contains(&b'.') {
                if !is_ipv4(p) {
                    return None;
                }
                n += 2;
            } else if !p.is_empty() && p.len() <= 4 && p.iter().all(u8::is_ascii_hexdigit) {
                n += 1;
            } else {
                return None;
            }
        }
        Some(n)
    };
    let Some(h) = groups(head, !compressed) else {
        return false;
    };
    if !compressed {
        return h == 8;
    }
    let Some(t) = groups(tail, true) else {
        return false;
    };
    h + t <= 7
}

fn is_authority(a: &[u8]) -> bool {
    let (userinfo, hostport) = match a.iter().position(|&c| c == b'@') {
        Some(i) => (Some(&a[..i]), &a[i + 1..]),
        None => (None, a),
    };
    if let Some(u) = userinfo {
        if !all_chars(u, |c| is_unreserved(c) || is_sub_delim(c) || c == b':') {
            return false;
        }
    }
    let (host, port) = if hostport.first() == Some(&b'[') {
        let Some(end) = hostport.iter().position(|&c| c == b']') else {
            return false;
        };
        let lit = &hostport[1..end];
        let ok = if lit.first().is_some_and(|&c| c == b'v' || c == b'V') {
            // IPvFuture = "v" 1*HEXDIG "." 1*( unreserved / sub-delims / ":" )
            match lit.iter().position(|&c| c == b'.') {
                Some(dot) => {
                    dot > 1
                        && lit[1..dot].iter().all(u8::is_ascii_hexdigit)
                        && dot + 1 < lit.len()
                        && lit[dot + 1..]
                            .iter()
                            .all(|&c| is_unreserved(c) || is_sub_delim(c) || c == b':')
                }
                None => false,
            }
        } else {
            is_ipv6(lit)
        };
        if !ok {
            return false;
        }
        let rest = &hostport[end + 1..];
        match rest.first() {
            None => (&b""[..], None),
            Some(b':') => (&b""[..], Some(&rest[1..])),
            Some(_) => return false,
        }
    } else {
        match hostport.iter().position(|&c| c == b':') {
            Some(i) => (&hostport[..i], Some(&hostport[i + 1..])),
            None => (hostport, None),
        }
    };
    if !all_chars(host, |c| is_unreserved(c) || is_sub_delim(c)) {
        return false;
    }
    port.is_none_or(|p| p.iter().all(u8::is_ascii_digit))
}

/// RFC 3986 §4.1 `URI-reference`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_uri_reference(s: &str) -> bool {
    let b = s.as_bytes();
    let (rest, fragment) = match b.iter().position(|&c| c == b'#') {
        Some(i) => (&b[..i], Some(&b[i + 1..])),
        None => (b, None),
    };
    let (rest, query) = match rest.iter().position(|&c| c == b'?') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let qf = |c: u8| is_pchar(c) || c == b'/' || c == b'?';
    if !fragment.is_none_or(|f| all_chars(f, qf)) || !query.is_none_or(|q| all_chars(q, qf)) {
        return false;
    }
    // Scheme: ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":" before any '/'.
    let colon = rest.iter().position(|&c| c == b':');
    let slash = rest.iter().position(|&c| c == b'/');
    let mut path = rest;
    let mut has_scheme = false;
    if let Some(c) = colon {
        if slash.is_none_or(|s| c < s) {
            let scheme = &rest[..c];
            let valid = scheme.first().is_some_and(u8::is_ascii_alphabetic)
                && scheme
                    .iter()
                    .all(|&x| x.is_ascii_alphanumeric() || matches!(x, b'+' | b'-' | b'.'));
            if !valid {
                // A relative path's first segment must not contain ':'
                // (path-noscheme).
                return false;
            }
            has_scheme = true;
            path = &rest[c + 1..];
        }
    }
    let _ = has_scheme;
    if let Some(after) = path.strip_prefix(b"//") {
        let end = after.iter().position(|&c| c == b'/').unwrap_or(after.len());
        if !is_authority(&after[..end]) {
            return false;
        }
        path = &after[end..];
    }
    all_chars(path, |c| is_pchar(c) || c == b'/')
}
