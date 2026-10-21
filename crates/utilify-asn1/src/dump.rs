//! The crate's own text dump of a decoded tree.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use crate::element::{Content, Element, parse_all};
use crate::error::Result;
use crate::header::Length;
use crate::options::DecodeOptions;
use crate::tag::Class;
use crate::types::oid::{Arc, Oid};
use crate::types::time::Time;
use crate::value::Value;

/// Writes into a `fmt::Write`, remembering the first error so that the
/// formatting code can stay infallible.
struct Out<'w, W: Write> {
    w: &'w mut W,
    err: fmt::Result,
    /// The text of the current line after its prefix (for OID lookups).
    scratch: String,
}

impl<W: Write> Out<'_, W> {
    fn push_str(&mut self, s: &str) {
        if self.err.is_ok() {
            self.err = self.w.write_str(s);
        }
    }
    fn push(&mut self, c: char) {
        if self.err.is_ok() {
            self.err = self.w.write_char(c);
        }
    }
}

impl<W: Write> Write for Out<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
}

/// Options for [`dump`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DumpOptions {
    /// Prefix each line with the element's byte offset.
    pub offsets: bool,
    /// Spaces per nesting level.
    pub indent: usize,
    /// Show at most this many bytes of hex for byte-valued contents
    /// (`None`: no limit).
    pub max_bytes: Option<usize>,
    /// Append the name of known OIDs.
    pub oid_names: bool,
}

impl DumpOptions {
    /// Offsets on, two-space indent, at most 32 bytes of hex, OID names on.
    pub const DEFAULT: DumpOptions = DumpOptions {
        offsets: true,
        indent: 2,
        max_bytes: Some(32),
        oid_names: true,
    };

    /// Turn offsets on or off.
    #[must_use]
    pub const fn offsets(mut self, on: bool) -> DumpOptions {
        self.offsets = on;
        self
    }

    /// Set the indent width.
    #[must_use]
    pub const fn indent(mut self, n: usize) -> DumpOptions {
        self.indent = n;
        self
    }

    /// Limit hex output per value (`None`: unlimited).
    #[must_use]
    pub const fn max_bytes(mut self, n: Option<usize>) -> DumpOptions {
        self.max_bytes = n;
        self
    }

    /// Turn OID names on or off.
    #[must_use]
    pub const fn oid_names(mut self, on: bool) -> DumpOptions {
        self.oid_names = on;
        self
    }
}

impl Default for DumpOptions {
    fn default() -> DumpOptions {
        DumpOptions::DEFAULT
    }
}

/// Decode `input` (one or more concatenated elements) and dump it.
///
/// ```
/// use utilify_asn1::{dump_bytes, DecodeOptions, DumpOptions};
/// // X.690 8.19.5: OBJECT IDENTIFIER {2 999 3}
/// let text = dump_bytes(&[0x06, 0x03, 0x88, 0x37, 0x03], &DecodeOptions::der(), &DumpOptions::default())?;
/// assert_eq!(text, "     0: OBJECT IDENTIFIER 2.999.3\n");
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
pub fn dump_bytes(
    input: &[u8],
    options: &DecodeOptions,
    dump_options: &DumpOptions,
) -> Result<String> {
    let elements = parse_all(input, options)?;
    let mut out = String::new();
    for e in &elements {
        let _ = dump_to(e, dump_options, &mut out);
    }
    Ok(out)
}

/// Dump a decoded element and its descendants, one line per element.
#[must_use]
pub fn dump(element: &Element<'_>, options: &DumpOptions) -> String {
    let mut out = String::new();
    let _ = dump_to(element, options, &mut out);
    out
}

/// Dump into any [`core::fmt::Write`] (a `String`, a `Formatter`, …).
/// Iterative; memory beyond the output is one line.
pub fn dump_to<W: Write>(root: &Element<'_>, o: &DumpOptions, w: &mut W) -> fmt::Result {
    let mut out = Out {
        w,
        err: Ok(()),
        scratch: String::new(),
    };
    root.walk(|e, depth| {
        if out.err.is_err() {
            return;
        }
        if o.offsets {
            let _ = write!(out, "{:>6}: ", e.offset);
        }
        for _ in 0..depth * o.indent {
            out.push(' ');
        }
        let mut line_text = core::mem::take(&mut out.scratch);
        line_text.clear();
        line(e, o, &mut line_text);
        out.push_str(&line_text);
        out.scratch = line_text;
        out.push('\n');
    });
    out.err
}

fn line(e: &Element<'_>, o: &DumpOptions, out: &mut String) {
    let _ = write!(out, "{}", e.tag);
    match &e.content {
        Content::Constructed(children) => {
            let n = children.len();
            let _ = write!(out, " ({n} element{})", if n == 1 { "" } else { "s" });
            if e.length == Length::Indefinite {
                out.push_str(" (indefinite length)");
            }
        }
        Content::Encapsulated(_) => out.push_str(" (encapsulates)"),
        Content::Primitive(bytes) => match e.value() {
            // REAL is shown as its contents octets.
            Some(Value::Real(_)) | None => raw_bytes(e, bytes, o, out),
            Some(v) => value_text(&v, o, out),
        },
    }
}

fn raw_bytes(e: &Element<'_>, bytes: &[u8], o: &DumpOptions, out: &mut String) {
    let _ = write!(
        out,
        " ({} byte{}) ",
        bytes.len(),
        if bytes.len() == 1 { "" } else { "s" }
    );
    hex(bytes, o, out);
    if e.tag.class != Class::Universal
        && !bytes.is_empty()
        && bytes.iter().all(|b| (0x20..0x7f).contains(b))
    {
        out.push_str(" \"");
        escape_into(&String::from_utf8_lossy(bytes), '"', out);
        out.push('"');
    }
}

fn value_text(v: &Value<'_>, o: &DumpOptions, out: &mut String) {
    match v {
        Value::Boolean(b) => out.push_str(if *b { " TRUE" } else { " FALSE" }),
        Value::Integer(i) | Value::Enumerated(i) => {
            if i.as_bytes().len() <= 16 {
                let _ = write!(out, " {}", i.to_decimal());
            } else {
                let _ = write!(out, " ({} bytes) ", i.as_bytes().len());
                hex(i.as_bytes(), o, out);
            }
        }
        Value::BitString(b) => {
            let _ = write!(
                out,
                " ({} bit{}) ",
                b.bit_len(),
                if b.bit_len() == 1 { "" } else { "s" }
            );
            hex(b.as_bytes(), o, out);
        }
        Value::OctetString(b) => {
            let _ = write!(
                out,
                " ({} byte{}) ",
                b.len(),
                if b.len() == 1 { "" } else { "s" }
            );
            hex(b, o, out);
        }
        Value::Null => {}
        Value::ObjectIdentifier(oid) => {
            out.push(' ');
            let start = out.len();
            let exact = oid_text(oid, o, out);
            if o.oid_names && exact && oid.as_bytes().len() <= crate::oid_names::MAX_CONTENTS_LEN {
                if let Some(name) = crate::oid_names::lookup(&out[start..]) {
                    let _ = write!(out, " ({name})");
                }
            }
        }
        Value::RelativeOid(oid) => {
            out.push(' ');
            oid_text(oid, o, out);
        }
        Value::String(_, s) => {
            out.push_str(" '");
            escape_into(s, '\'', out);
            out.push('\'');
        }
        Value::InvalidString(_, b) => {
            let _ = write!(out, " (invalid, {} bytes) ", b.len());
            hex(b, o, out);
        }
        Value::Time(t) => time_text(t, out),
        Value::Real(_) => {}
    }
}

/// Write the dotted OID. Hex arcs (see [`Arc`]) are cut to `max_bytes`
/// bytes of hex; returns `false` if any arc is in hex.
fn oid_text(oid: &Oid<'_>, o: &DumpOptions, out: &mut String) -> bool {
    let mut exact = true;
    for (i, arc) in oid.arcs().iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        match arc {
            Arc::Hex(h) => {
                exact = false;
                let limit = o.max_bytes.map_or(usize::MAX, |n| n.saturating_mul(2));
                out.push_str("0x");
                if h.len() > limit {
                    out.push_str(&h[..limit]);
                    let _ = write!(out, ".. (+{} hex digits)", h.len() - limit);
                } else {
                    out.push_str(h);
                }
            }
            arc => {
                let _ = write!(out, "{arc}");
            }
        }
    }
    exact
}

/// `0.<digits> * factor`, exactly: the integer part and the fraction digits
/// (without trailing zeros).
fn scale_fraction(digits: &str, factor: u32) -> (u32, String) {
    let mut carry = 0u32;
    let mut frac: Vec<u8> = Vec::with_capacity(digits.len());
    for d in digits.bytes().rev() {
        let v = u32::from(d - b'0') * factor + carry;
        frac.push(b'0' + (v % 10) as u8);
        carry = v / 10;
    }
    frac.reverse();
    while frac.last() == Some(&b'0') {
        frac.pop();
    }
    (carry, frac.into_iter().map(char::from).collect())
}

fn time_text(t: &Time<'_>, out: &mut String) {
    out.push(' ');
    escape_into(&String::from_utf8_lossy(&t.raw), '\0', out);
    if let Some(f) = t.parse() {
        // X.680 46.3: a fraction belongs to the last field present. Turn a
        // fraction of an hour or minute into exact minutes and seconds.
        let (minute, second, frac) = match (&f.fraction, f.minute, f.second) {
            (Some(d), None, _) => {
                let (secs, rest) = scale_fraction(d, 3600);
                (secs / 60, Some(secs % 60), rest)
            }
            (Some(d), Some(m), None) => {
                let (secs, rest) = scale_fraction(d, 60);
                (u32::from(m), Some(secs), rest)
            }
            (frac, m, s) => (
                u32::from(m.unwrap_or(0)),
                s.map(u32::from),
                frac.clone().unwrap_or_default(),
            ),
        };
        let _ = write!(
            out,
            " ({:04}-{:02}-{:02} {:02}:{:02}",
            f.year, f.month, f.day, f.hour, minute
        );
        if let Some(s) = second {
            let _ = write!(out, ":{s:02}");
        }
        if !frac.is_empty() {
            let _ = write!(out, ".{frac}");
        }
        match f.offset_minutes {
            Some(0) if f.zulu => out.push_str(" UTC"),
            Some(m) => {
                let sign = if m < 0 { '-' } else { '+' };
                let m = m.unsigned_abs();
                let _ = write!(out, " {sign}{:02}:{:02}", m / 60, m % 60);
            }
            None => out.push_str(" local"),
        }
        out.push(')');
    }
}

fn hex(bytes: &[u8], o: &DumpOptions, out: &mut String) {
    let limit = o.max_bytes.unwrap_or(usize::MAX);
    for b in bytes.iter().take(limit) {
        let _ = write!(out, "{b:02x}");
    }
    if bytes.len() > limit {
        let _ = write!(out, ".. (+{} bytes)", bytes.len() - limit);
    }
}

/// Escape `s` for display between `quote` characters: backslash, the quote,
/// and control characters are escaped.
fn escape_into(s: &str, quote: char, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
}
