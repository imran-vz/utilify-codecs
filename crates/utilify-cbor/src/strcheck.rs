//! Tag content checks fed in pieces as a string is read (RFC 8949
//! §3.4.1, §3.4.5.1, §3.4.5.3), so decoding does bounded work per step
//! however long the string. Each agrees with the whole-string check in
//! `tags` (tested below).

use alloc::vec::Vec;

use crate::b64::sextet;
use crate::framer::{Framer, Progress};
use crate::tags::{is_ipv6, is_pchar, is_rfc3339_date_time, is_sub_delim, is_unreserved};

/// A check of the content of tag `number`, fed piece by piece.
pub(crate) enum StrCheck {
    /// Tag 0: RFC 3339 date-time.
    Date(DateCheck),
    /// Tag 32: RFC 3986 URI-reference.
    Uri(UriCheck),
    /// Tags 33 (base64url, no padding) and 34 (base64, padded).
    Base64(B64Check),
    /// Tag 24: one well-formed data item.
    Embedded(EmbeddedCheck),
}

impl StrCheck {
    /// The check for text (`major` 3) or byte (2) content of tag `number`,
    /// if it has one.
    pub(crate) fn for_tag(number: u64, major: u8, max_depth: usize) -> Option<StrCheck> {
        match (number, major) {
            (0, 3) => Some(StrCheck::Date(DateCheck::default())),
            (32, 3) => Some(StrCheck::Uri(UriCheck::new())),
            (33, 3) => Some(StrCheck::Base64(B64Check::new(true))),
            (34, 3) => Some(StrCheck::Base64(B64Check::new(false))),
            (24, 2) => Some(StrCheck::Embedded(EmbeddedCheck::new(max_depth))),
            _ => None,
        }
    }

    /// Feeds the next piece; `all` is the content so far, when the caller
    /// holds it contiguously (else tag 24 keeps its own copy).
    pub(crate) fn feed(&mut self, piece: &[u8], all: Option<&[u8]>) {
        match self {
            StrCheck::Date(c) => c.feed(piece),
            StrCheck::Uri(c) => piece.iter().for_each(|&b| c.feed(b)),
            StrCheck::Base64(c) => piece.iter().for_each(|&b| c.feed(b)),
            StrCheck::Embedded(c) => c.feed(piece, all),
        }
    }

    /// Whether the check has work left without more input.
    pub(crate) fn needs_work(&self) -> bool {
        matches!(self, StrCheck::Embedded(c) if c.pending && !c.failed && c.end.is_none())
    }

    /// Does up to `units` of that work; `all` is the whole content when
    /// the caller holds it contiguously.
    pub(crate) fn work(&mut self, units: usize, all: Option<&[u8]>) {
        if let StrCheck::Embedded(c) = self {
            c.run(all, units);
        }
    }

    pub(crate) fn finish(self) -> Result<(), &'static str> {
        match self {
            StrCheck::Date(c) => c.finish().then_some(()).ok_or("not an RFC 3339 date-time"),
            StrCheck::Uri(c) => c
                .finish()
                .then_some(())
                .ok_or("not an RFC 3986 URI-reference"),
            StrCheck::Base64(c) => {
                let url = c.url;
                match (c.finish(), url) {
                    (true, _) => Ok(()),
                    (false, true) => Err("not unpadded base64url"),
                    (false, false) => Err("not padded base64"),
                }
            }
            StrCheck::Embedded(c) => c
                .finish()
                .then_some(())
                .ok_or("byte string is not a well-formed CBOR data item"),
        }
    }
}

// ------------------------------------------------------------------ date

/// Tag 0. A date-time is at most 27 bytes but for its fraction digits:
/// the first 21 and last 6 bytes are kept, and the bytes in between must
/// be fraction digits; the kept bytes are then checked as a date-time with
/// a shorter fraction (equivalent).
#[derive(Default)]
pub(crate) struct DateCheck {
    head: [u8; 21],
    tail: [u8; 6],
    len: usize,
    middle_digits: bool,
}

impl DateCheck {
    fn feed(&mut self, piece: &[u8]) {
        if self.len == 0 {
            self.middle_digits = true;
        }
        for &b in piece {
            if self.len < 21 {
                self.head[self.len] = b;
            } else {
                // Shift the tail window; the byte leaving it is a middle
                // byte.
                if self.len >= 27 && !self.tail[0].is_ascii_digit() {
                    self.middle_digits = false;
                }
                if self.len >= 27 {
                    self.tail.copy_within(1.., 0);
                    self.tail[5] = b;
                } else {
                    self.tail[self.len - 21] = b;
                }
            }
            self.len += 1;
        }
    }

    fn finish(self) -> bool {
        let mut s = [0u8; 27];
        let head = self.len.min(21);
        s[..head].copy_from_slice(&self.head[..head]);
        let tail = self.len.saturating_sub(21).min(6);
        s[head..head + tail].copy_from_slice(&self.tail[..tail]);
        let n = head + tail;
        if self.len > 27 && !(self.middle_digits && self.head[19] == b'.') {
            return false;
        }
        core::str::from_utf8(&s[..n]).is_ok_and(is_rfc3339_date_time)
    }
}

// --------------------------------------------------------------- base64

/// Tags 33 and 34 (RFC 4648 §4, §5; RFC 8949 §3.4.5.3).
pub(crate) struct B64Check {
    url: bool,
    data: usize,
    pads: usize,
    last: u32,
    ok: bool,
}

impl B64Check {
    fn new(url: bool) -> B64Check {
        B64Check {
            url,
            data: 0,
            pads: 0,
            last: 0,
            ok: true,
        }
    }

    fn feed(&mut self, c: u8) {
        if c == b'=' && !self.url {
            self.pads += 1;
            return;
        }
        match sextet(c, self.url) {
            Some(v) if self.pads == 0 => {
                self.data += 1;
                self.last = v;
            }
            _ => self.ok = false,
        }
    }

    fn finish(self) -> bool {
        if !self.ok || self.data % 4 == 1 {
            return false;
        }
        if !self.url {
            let total = self.data + self.pads;
            if total % 4 != 0 || self.pads > 2 {
                return false;
            }
            if total != 0 && self.pads != (4 - self.data % 4) % 4 {
                return false;
            }
        }
        // Padding bits in the last character must be zero (RFC 4648 §3.5).
        match self.data % 4 {
            2 => self.last & 0x0f == 0,
            3 => self.last & 0x03 == 0,
            _ => true,
        }
    }
}

// ------------------------------------------------------------------- URI

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Before any ':', '/', '?' or '#': a scheme or a relative path.
    Start,
    /// After the scheme (or at the start, after one '/'): `n` slashes.
    Hier(u8),
    Authority,
    Path,
    Query,
    Fragment,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    Start,
    Name,
    Port,
    /// Inside `[ ]`.
    Literal,
    AfterLiteral,
    LiteralPort,
}

/// IPvFuture = "v" 1*HEXDIG "." 1*( unreserved / sub-delims / ":" ).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Future {
    Version(usize),
    Body(usize),
}

/// Tag 32: RFC 3986 §4.1 URI-reference, one byte at a time (the same
/// grammar as `tags::is_uri_reference`).
pub(crate) struct UriCheck {
    part: Part,
    ok: bool,
    /// Hex digits still expected after '%'.
    pct: u8,
    // Start:
    n: usize,
    scheme_ok: bool,
    path_ok: bool,
    // Authority:
    at: bool,
    userinfo_ok: bool,
    host: Host,
    host_ok: bool,
    literal: [u8; 64],
    literal_len: usize,
    future: Option<Future>,
}

impl UriCheck {
    fn new() -> UriCheck {
        UriCheck {
            part: Part::Start,
            ok: true,
            pct: 0,
            n: 0,
            scheme_ok: true,
            path_ok: true,
            at: false,
            userinfo_ok: true,
            host: Host::Start,
            host_ok: true,
            literal: [0; 64],
            literal_len: 0,
            future: None,
        }
    }

    fn feed(&mut self, c: u8) {
        if !self.ok {
            return;
        }
        if self.pct > 0 {
            if c.is_ascii_hexdigit() {
                self.pct -= 1;
            } else {
                self.ok = false;
            }
            return;
        }
        match self.part {
            Part::Start => match c {
                b':' => {
                    if self.n == 0 || !self.scheme_ok {
                        self.ok = false;
                    } else {
                        self.part = Part::Hier(0);
                    }
                }
                b'/' if self.n == 0 => self.part = Part::Hier(1),
                b'/' | b'?' | b'#' => {
                    if !self.path_ok {
                        self.ok = false;
                    }
                    self.part = match c {
                        b'/' => Part::Path,
                        b'?' => Part::Query,
                        _ => Part::Fragment,
                    };
                }
                _ => {
                    let scheme_char = if self.n == 0 {
                        c.is_ascii_alphabetic()
                    } else {
                        c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')
                    };
                    self.scheme_ok &= scheme_char;
                    if c == b'%' {
                        self.pct = 2;
                    } else if !is_pchar(c) {
                        self.path_ok = false;
                    }
                    self.n += 1;
                }
            },
            Part::Hier(k) => {
                if c == b'/' && k == 0 {
                    self.part = Part::Hier(1);
                } else if c == b'/' && k == 1 {
                    self.part = Part::Authority;
                } else {
                    self.part = Part::Path;
                    self.feed(c);
                }
            }
            Part::Authority => match c {
                b'/' | b'?' | b'#' => {
                    if !self.authority_done() {
                        self.ok = false;
                    }
                    self.part = match c {
                        b'/' => Part::Path,
                        b'?' => Part::Query,
                        _ => Part::Fragment,
                    };
                }
                _ => self.authority(c),
            },
            Part::Path | Part::Query | Part::Fragment => match c {
                b'%' => self.pct = 2,
                b'?' if self.part == Part::Path => self.part = Part::Query,
                b'#' if self.part != Part::Fragment => self.part = Part::Fragment,
                _ => {
                    let allowed =
                        is_pchar(c) || c == b'/' || (c == b'?' && self.part != Part::Path);
                    if !allowed {
                        self.ok = false;
                    }
                }
            },
        }
    }

    fn authority(&mut self, c: u8) {
        if c == b'%' {
            // Allowed in userinfo and a host name; the hex digits are
            // checked by `feed`.
            self.pct = 2;
        }
        if c == b'@' && !self.at {
            if !self.userinfo_ok {
                self.ok = false;
            }
            self.at = true;
            self.host = Host::Start;
            self.host_ok = true;
            return;
        }
        if !self.at {
            self.userinfo_ok &= is_unreserved(c) || is_sub_delim(c) || c == b':' || c == b'%';
        }
        if !self.host_ok {
            return;
        }
        match self.host {
            Host::Start if c == b'[' => {
                self.host = Host::Literal;
                self.literal_len = 0;
                self.future = None;
            }
            Host::Start | Host::Name => {
                if c == b':' {
                    self.host = Host::Port;
                } else if is_unreserved(c) || is_sub_delim(c) || c == b'%' {
                    self.host = Host::Name;
                } else {
                    self.host_ok = false;
                }
            }
            Host::Port | Host::LiteralPort => self.host_ok &= c.is_ascii_digit(),
            Host::AfterLiteral => {
                if c == b':' {
                    self.host = Host::LiteralPort;
                } else {
                    self.host_ok = false;
                }
            }
            Host::Literal => {
                if c == b']' {
                    let ok = match self.future {
                        Some(Future::Body(n)) => n > 0,
                        Some(Future::Version(_)) => false,
                        None => is_ipv6(&self.literal[..self.literal_len]),
                    };
                    self.host_ok = ok;
                    self.host = Host::AfterLiteral;
                    return;
                }
                if self.literal_len == 0 && self.future.is_none() && (c == b'v' || c == b'V') {
                    self.future = Some(Future::Version(0));
                    return;
                }
                match self.future {
                    Some(Future::Version(n)) => {
                        if c == b'.' && n > 0 {
                            self.future = Some(Future::Body(0));
                        } else if c.is_ascii_hexdigit() {
                            self.future = Some(Future::Version(n + 1));
                        } else {
                            self.host_ok = false;
                        }
                    }
                    Some(Future::Body(n)) => {
                        if is_unreserved(c) || is_sub_delim(c) || c == b':' {
                            self.future = Some(Future::Body(n + 1));
                        } else {
                            self.host_ok = false;
                        }
                    }
                    None => {
                        if self.literal_len < self.literal.len() {
                            self.literal[self.literal_len] = c;
                            self.literal_len += 1;
                        } else {
                            // Longer than any IPv6 address.
                            self.host_ok = false;
                        }
                    }
                }
            }
        }
    }

    fn authority_done(&self) -> bool {
        self.host_ok && self.host != Host::Literal
    }

    fn finish(self) -> bool {
        if !self.ok || self.pct != 0 {
            return false;
        }
        match self.part {
            Part::Start => self.path_ok,
            Part::Authority => self.authority_done(),
            _ => true,
        }
    }
}

// ---------------------------------------------------------------- tag 24

/// Tag 24: exactly one well-formed data item (§3.4.5.1), through the
/// resumable framer (well-formedness, UTF-8, the nesting limit).
pub(crate) struct EmbeddedCheck {
    framer: Framer,
    /// The content so far, when the caller does not hold it contiguously.
    staged: Vec<u8>,
    len: usize,
    end: Option<usize>,
    failed: bool,
    /// The framer has work left (frame closures) without new input.
    pending: bool,
}

impl EmbeddedCheck {
    fn new(max_depth: usize) -> EmbeddedCheck {
        let opts = crate::DecodeOptions::LENIENT
            .max_depth(max_depth)
            .max_item_size(usize::MAX);
        EmbeddedCheck {
            framer: Framer::new(&opts).check_utf8(true),
            staged: Vec::new(),
            len: 0,
            end: None,
            failed: false,
            pending: false,
        }
    }

    fn feed(&mut self, piece: &[u8], all: Option<&[u8]>) {
        self.len += piece.len();
        if self.failed || self.end.is_some() {
            return;
        }
        if all.is_none() {
            self.staged.extend_from_slice(piece);
        }
        // Enough work for the heads in the piece; closures left over are
        // done by `work`.
        self.run(all, piece.len() + 64);
    }

    fn run(&mut self, all: Option<&[u8]>, mut units: usize) {
        let buf: &[u8] = all.unwrap_or(&self.staged);
        match self.framer.advance_some(buf, &mut units) {
            Ok(Progress::Done(n)) => {
                self.end = Some(n);
                self.pending = false;
            }
            Ok(Progress::Need(_)) => self.pending = false,
            Ok(Progress::Pending) => self.pending = true,
            Err(_) => self.failed = true,
        }
    }

    fn finish(self) -> bool {
        !self.failed && self.end == Some(self.len)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;
    use crate::tags::is_uri_reference;
    use alloc::string::String;

    fn pieces(s: &str, seed: u64) -> Vec<&[u8]> {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut at = 0;
        let mut x = seed | 1;
        while at < b.len() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let n = 1 + (x % 5) as usize;
            let end = (at + n).min(b.len());
            out.push(&b[at..end]);
            at = end;
        }
        out
    }

    fn run(mut c: StrCheck, s: &str, seed: u64) -> bool {
        for p in pieces(s, seed) {
            c.feed(p, None);
        }
        c.finish().is_ok()
    }

    /// Strings built from the characters that matter to each grammar.
    fn random(alphabet: &[u8], seed: u64, max: usize) -> String {
        let mut x = seed | 1;
        let mut s = String::new();
        x ^= x << 13;
        let n = (x % max as u64) as usize;
        for _ in 0..n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            s.push(alphabet[(x % alphabet.len() as u64) as usize] as char);
        }
        s
    }

    #[test]
    fn uri_agrees_with_the_whole_string_check() {
        let alphabet = b"a:/?#@[]%1Ff.v-_~!$&'()*+,;= Z]^";
        for seed in 0..300_000u64 {
            let s = random(alphabet, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 24);
            let want = is_uri_reference(&s);
            assert_eq!(run(StrCheck::Uri(UriCheck::new()), &s, seed), want, "{s:?}");
        }
        for s in [
            "http://user:pw@[::1]:80/a?b#c",
            "http://[v1.x:y]/",
            "http://[v1.]/",
            "//host",
            "/a/b",
            "a:b",
            "1a:b",
            "a/b:c",
            "http://[::1",
            "%41",
            "%4",
            "mailto:x@y",
            "http://a@b@c",
            "",
        ] {
            assert_eq!(
                run(StrCheck::Uri(UriCheck::new()), s, 7),
                is_uri_reference(s),
                "{s}"
            );
        }
    }

    #[test]
    fn base64_agrees_with_the_whole_string_check() {
        for url in [false, true] {
            for seed in 0..100_000u64 {
                let s = random(b"AQIwg=-_+/", seed.wrapping_mul(0x2545_f491_4f6c_dd1d), 12);
                let want = crate::b64::is_valid(&s, url);
                assert_eq!(
                    run(StrCheck::Base64(B64Check::new(url)), &s, seed),
                    want,
                    "{s:?} {url}"
                );
            }
        }
    }

    #[test]
    fn dates_agree_with_the_whole_string_check() {
        let base = [
            "2013-03-21T20:04:00Z",
            "2013-03-21T20:04:00.5Z",
            "2013-03-21T20:04:00.123456789+05:30",
            "1990-12-31T23:59:60Z",
            "1990-12-31T15:59:60.000000000000000-08:00",
            "2013-03-21T20:04:00.1234567x9Z",
            "2013-03-21T20:04:00.Z",
            "2013-03-21T20:04:00.1234567890123456789",
        ];
        for s in base {
            for seed in 0..50 {
                assert_eq!(
                    run(StrCheck::Date(DateCheck::default()), s, seed),
                    is_rfc3339_date_time(s),
                    "{s}"
                );
            }
        }
        let long = alloc::format!("2013-03-21T20:04:00.{}Z", "1".repeat(100_000));
        assert!(run(StrCheck::Date(DateCheck::default()), &long, 1));
        let bad = alloc::format!("2013-03-21T20:04:00.{}x1111Z", "1".repeat(100_000));
        assert!(!run(StrCheck::Date(DateCheck::default()), &bad, 1));
    }
}
