//! Decoding character references from a complete string.

#[cfg(feature = "alloc")]
use alloc::{borrow::Cow, string::String, vec::Vec};
use core::fmt;

#[cfg(feature = "alloc")]
use crate::error::Error;
use crate::error::{LineCounter, ParseError, ParseErrorKind, Result};
use crate::table::NAMED;

/// Where the text being decoded comes from.
///
/// The tokenizer treats a named reference without a semicolon differently
/// inside attribute values (HTML Living Standard, section 13.2.5.78).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Context {
    /// Text content (the data and RCDATA states).
    #[default]
    Text,
    /// An attribute value. A legacy reference such as `&not` that is followed
    /// by `=` or an ASCII alphanumeric is left as written, so `?a=1&notify=2`
    /// survives.
    Attribute,
}

/// What to do on a parse error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ErrorMode {
    /// Fail with the first parse error ([`ErrorKind::Parse`](crate::ErrorKind::Parse)).
    #[default]
    Strict,
    /// Recover the way the tokenizer does (what browsers display) and carry on.
    Recover,
}

/// Options for the decoders.
///
/// ```
/// use utilify_html_entities::{Context, DecodeOptions, ErrorMode};
/// let o = DecodeOptions::RECOVER.attribute();
/// assert_eq!(o.context, Context::Attribute);
/// assert_eq!(o.errors, ErrorMode::Recover);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct DecodeOptions {
    /// Text or attribute value.
    pub context: Context,
    /// Strict or recovering.
    pub errors: ErrorMode,
}

impl DecodeOptions {
    /// Spec rules, text context, any parse error is an error (the default).
    pub const STRICT: Self = Self {
        context: Context::Text,
        errors: ErrorMode::Strict,
    };
    /// Spec rules with the tokenizer's error recovery: the text a browser shows.
    pub const RECOVER: Self = Self {
        context: Context::Text,
        errors: ErrorMode::Recover,
    };

    /// Same as [`DecodeOptions::STRICT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Sets the context.
    #[must_use]
    pub const fn context(mut self, context: Context) -> Self {
        self.context = context;
        self
    }

    /// Shorthand for `context(Context::Attribute)`.
    #[must_use]
    pub const fn attribute(self) -> Self {
        self.context(Context::Attribute)
    }

    /// Sets the error mode.
    #[must_use]
    pub const fn errors(mut self, errors: ErrorMode) -> Self {
        self.errors = errors;
        self
    }
}

/// Decodes the character references in `input` by the spec, rejecting any
/// parse error. Same as `decode_with(input, &DecodeOptions::STRICT)`.
///
/// The result borrows `input` when no reference was replaced.
///
/// ```
/// use std::borrow::Cow;
/// assert_eq!(utilify_html_entities::decode("a &lt; b &amp;&amp; &#x1F600;").unwrap(), "a < b && 😀");
/// assert!(matches!(utilify_html_entities::decode("fish & chips"), Ok(Cow::Borrowed(_))));
/// assert!(utilify_html_entities::decode("&copy 2024").is_err()); // missing semicolon
/// ```
#[cfg(feature = "alloc")]
pub fn decode(input: &str) -> Result<Cow<'_, str>> {
    decode_with(input, &DecodeOptions::STRICT)
}

/// Decodes the character references in `input`.
///
/// Only character references are interpreted; everything else, including
/// `<`, is copied. The input stream preprocessing of section 13.2.3.5
/// (newline normalisation) is not applied. The result borrows `input` when no
/// reference was replaced.
///
/// ```
/// use utilify_html_entities::{decode_with, DecodeOptions};
/// let lenient = DecodeOptions::RECOVER;
/// assert_eq!(decode_with("&copy 2024 &#150; &bogus;", &lenient).unwrap(), "© 2024 – &bogus;");
/// let attr = DecodeOptions::RECOVER.attribute();
/// assert_eq!(decode_with("?x=1&not=2&notx", &attr).unwrap(), "?x=1&not=2&notx");
/// ```
#[cfg(feature = "alloc")]
pub fn decode_with<'a>(input: &'a str, options: &DecodeOptions) -> Result<Cow<'a, str>> {
    let mut sink = CowSink {
        out: None,
        copied: 0,
    };
    scan(input, options.context, &mut sink, &mut strictness(options))?;
    Ok(match sink.out {
        None => Cow::Borrowed(input),
        Some(mut out) => {
            out.push_str(&input[sink.copied..]);
            Cow::Owned(out)
        }
    })
}

/// Like [`decode_with`] for bytes, which must be UTF-8.
///
/// ```
/// use utilify_html_entities::{decode_bytes, ErrorKind};
/// assert_eq!(decode_bytes(b"&quot;hi&quot;", &Default::default()).unwrap(), "\"hi\"");
/// assert_eq!(decode_bytes(b"\xff", &Default::default()).unwrap_err().kind(), ErrorKind::InvalidUtf8);
/// ```
#[cfg(feature = "alloc")]
pub fn decode_bytes<'a>(input: &'a [u8], options: &DecodeOptions) -> Result<Cow<'a, str>> {
    decode_with(utf8(input)?, options)
}

/// Decodes `input` and appends the result to `out`.
///
/// On error `out` is left as it was.
///
/// ```
/// let mut s = String::from("> ");
/// utilify_html_entities::decode_into("&lt;3", &mut s, &Default::default()).unwrap();
/// assert_eq!(s, "> <3");
/// ```
#[cfg(feature = "alloc")]
pub fn decode_into(input: &str, out: &mut String, options: &DecodeOptions) -> Result<()> {
    let start = out.len();
    let mut sink = StringSink { out, copied: 0 };
    let r = scan(input, options.context, &mut sink, &mut strictness(options));
    match r {
        Ok(()) => {
            sink.out.push_str(&input[sink.copied..]);
            Ok(())
        }
        Err(e) => {
            out.truncate(start);
            Err(e)
        }
    }
}

/// Decodes `input` into a [`fmt::Write`]. Needs no allocator.
///
/// On error, `out` may have received part of the output.
///
/// ```
/// use core::fmt::Write;
/// let mut s = String::new();
/// utilify_html_entities::decode_to("caf&eacute;", &mut s, &Default::default()).unwrap();
/// assert_eq!(s, "café");
/// ```
pub fn decode_to<W: fmt::Write + ?Sized>(
    input: &str,
    out: &mut W,
    options: &DecodeOptions,
) -> Result<()> {
    let mut sink = FmtSink { out, copied: 0 };
    scan(input, options.context, &mut sink, &mut strictness(options))?;
    sink.out.write_str(&input[sink.copied..])?;
    Ok(())
}

/// Decodes by the spec with error recovery and returns every parse error, in
/// input order.
///
/// ```
/// use utilify_html_entities::{decode_report, Context, ParseErrorKind};
/// let (text, errors) = decode_report("&notit; &#0;", Context::Text);
/// assert_eq!(text, "¬it; \u{FFFD}");
/// assert_eq!(errors[0].kind(), ParseErrorKind::MissingSemicolon);
/// assert_eq!(errors[1].kind(), ParseErrorKind::NullCharacterReference);
/// assert_eq!(errors[1].offset(), 8);
/// ```
#[cfg(feature = "alloc")]
pub fn decode_report(input: &str, context: Context) -> (Cow<'_, str>, Vec<ParseError>) {
    let mut errors = Vec::new();
    let mut sink = CowSink {
        out: None,
        copied: 0,
    };
    // The sink cannot fail and the error handler always continues.
    let _ = scan(input, context, &mut sink, &mut |e| {
        errors.push(e);
        Ok(())
    });
    let text = match sink.out {
        None => Cow::Borrowed(input),
        Some(mut out) => {
            out.push_str(&input[sink.copied..]);
            Cow::Owned(out)
        }
    };
    (text, errors)
}

/// Decodes with error recovery into a [`fmt::Write`], passing every parse
/// error to `on_error` in input order. Needs no allocator. Fails only if
/// `out` does.
///
/// ```
/// use utilify_html_entities::{decode_report_to, Context};
/// let mut s = String::new();
/// let mut n = 0;
/// decode_report_to("&amp &lt", Context::Text, &mut s, |_| n += 1).unwrap();
/// assert_eq!((s.as_str(), n), ("& <", 2));
/// ```
pub fn decode_report_to<W: fmt::Write + ?Sized, F: FnMut(ParseError)>(
    input: &str,
    context: Context,
    out: &mut W,
    mut on_error: F,
) -> Result<()> {
    let mut sink = FmtSink { out, copied: 0 };
    scan(input, context, &mut sink, &mut |e| {
        on_error(e);
        Ok(())
    })?;
    sink.out.write_str(&input[sink.copied..])?;
    Ok(())
}

/// Looks up a named character reference. `name` excludes the `&` and includes
/// the `;` if it has one; legacy names are found both with and without it.
///
/// ```
/// assert_eq!(utilify_html_entities::lookup("amp;"), Some("&"));
/// assert_eq!(utilify_html_entities::lookup("amp"), Some("&"));
/// assert_eq!(utilify_html_entities::lookup("nGt;"), Some("\u{226B}\u{20D2}"));
/// assert_eq!(utilify_html_entities::lookup("bogus;"), None);
/// ```
#[must_use]
pub fn lookup(name: &str) -> Option<&'static str> {
    lookup_bytes(name.as_bytes())
}

pub(crate) fn lookup_bytes(name: &[u8]) -> Option<&'static str> {
    NAMED
        .binary_search_by(|(n, _)| n.as_bytes().cmp(name))
        .ok()
        .map(|i| NAMED[i].1)
}

/// Whether some name in the table starts with `prefix`, and the value of
/// `prefix` itself if it is a (legacy, semicolon-less) name.
pub(crate) fn prefix_lookup(prefix: &[u8]) -> (bool, Option<&'static str>) {
    let i = NAMED.partition_point(|(n, _)| n.as_bytes() < prefix);
    match NAMED.get(i) {
        Some((n, v)) if n.as_bytes() == prefix => (true, Some(v)),
        Some((n, _)) if n.as_bytes().starts_with(prefix) => (true, None),
        _ => (false, None),
    }
}

/// Cap on the first output reservation; buffers grow from there as output
/// is produced.
#[cfg(feature = "alloc")]
pub(crate) const FIRST_RESERVE: usize = 64 * 1024;

/// The longest name in the table, including its `;`.
pub(crate) const MAX_NAME: usize = 32;

#[cfg(feature = "alloc")]
fn utf8(input: &[u8]) -> Result<&str> {
    core::str::from_utf8(input).map_err(|e| {
        let valid = &input[..e.valid_up_to()];
        let mut lines = LineCounter::new();
        // The prefix is valid UTF-8 by construction.
        if let Ok(s) = core::str::from_utf8(valid) {
            lines.advance(s);
        }
        Error::invalid_utf8(lines.position())
    })
}

fn strictness(options: &DecodeOptions) -> impl FnMut(ParseError) -> Result<()> {
    let strict = options.errors == ErrorMode::Strict;
    move |e| if strict { Err(e.into()) } else { Ok(()) }
}

/// A decoded replacement.
#[derive(Clone, Copy)]
enum Rep {
    Str(&'static str),
    Char(char),
}

/// Receives "replace `input[start..end]` with `rep`" events, in order; the
/// text between them is copied from the input.
trait Sink {
    fn replace(&mut self, input: &str, start: usize, end: usize, rep: Rep) -> Result<()>;
}

#[cfg(feature = "alloc")]
struct CowSink {
    out: Option<String>,
    copied: usize,
}

#[cfg(feature = "alloc")]
impl Sink for CowSink {
    fn replace(&mut self, input: &str, start: usize, end: usize, rep: Rep) -> Result<()> {
        let out = self
            .out
            .get_or_insert_with(|| String::with_capacity(input.len().min(FIRST_RESERVE)));
        out.push_str(&input[self.copied..start]);
        match rep {
            Rep::Str(s) => out.push_str(s),
            Rep::Char(c) => out.push(c),
        }
        self.copied = end;
        Ok(())
    }
}

#[cfg(feature = "alloc")]
struct StringSink<'a> {
    out: &'a mut String,
    copied: usize,
}

#[cfg(feature = "alloc")]
impl Sink for StringSink<'_> {
    fn replace(&mut self, input: &str, start: usize, end: usize, rep: Rep) -> Result<()> {
        self.out.push_str(&input[self.copied..start]);
        match rep {
            Rep::Str(s) => self.out.push_str(s),
            Rep::Char(c) => self.out.push(c),
        }
        self.copied = end;
        Ok(())
    }
}

struct FmtSink<'a, W: fmt::Write + ?Sized> {
    out: &'a mut W,
    copied: usize,
}

impl<W: fmt::Write + ?Sized> Sink for FmtSink<'_, W> {
    fn replace(&mut self, input: &str, start: usize, end: usize, rep: Rep) -> Result<()> {
        self.out.write_str(&input[self.copied..start])?;
        match rep {
            Rep::Str(s) => self.out.write_str(s)?,
            Rep::Char(c) => self.out.write_char(c)?,
        }
        self.copied = end;
        Ok(())
    }
}

/// The tokenizer's character reference states (13.2.5.77 to 13.2.5.84) over
/// a complete string. `on_error` returns `Err` to stop (strict mode).
fn scan<S: Sink + ?Sized, F: FnMut(ParseError) -> Result<()> + ?Sized>(
    input: &str,
    context: Context,
    sink: &mut S,
    on_error: &mut F,
) -> Result<()> {
    let b = input.as_bytes();
    let mut lines = LineCounter::new();
    let mut counted = 0; // lines is at input[counted]
    let mut i = 0;
    let mut error = |kind: ParseErrorKind, amp: usize| -> Result<()> {
        lines.advance(&input[counted..amp]);
        counted = amp;
        on_error(ParseError::new(kind, lines.position()))
    };
    while let Some(off) = b[i..].iter().position(|&c| c == b'&') {
        let amp = i + off;
        let j = amp + 1;
        match b.get(j) {
            // 13.2.5.78 Named character reference state.
            Some(c) if c.is_ascii_alphanumeric() => {
                let run_end = j + b[j..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .count();
                let semi = b.get(run_end) == Some(&b';');
                match longest_match(&b[j..run_end], semi) {
                    Some((len, value)) => {
                        let ends_semi = b[j + len - 1] == b';';
                        let next = b.get(j + len);
                        if context == Context::Attribute
                            && !ends_semi
                            && next.is_some_and(|&c| c == b'=' || c.is_ascii_alphanumeric())
                        {
                            // "For historical reasons": leave it as written.
                            i = j;
                            continue;
                        }
                        if !ends_semi {
                            error(ParseErrorKind::MissingSemicolon, amp)?;
                        }
                        sink.replace(input, amp, j + len, Rep::Str(value))?;
                        i = j + len;
                    }
                    None => {
                        // 13.2.5.79 Ambiguous ampersand state.
                        if semi {
                            error(ParseErrorKind::UnknownNamedCharacterReference, amp)?;
                        }
                        i = run_end;
                    }
                }
            }
            // 13.2.5.80 Numeric character reference state.
            Some(b'#') => {
                let mut p = j + 1;
                let hex = matches!(b.get(p), Some(b'x' | b'X'));
                if hex {
                    p += 1;
                }
                let radix = if hex { 16 } else { 10 };
                let digits = b[p..]
                    .iter()
                    .take_while(|c| (**c as char).is_digit(radix))
                    .count();
                if digits == 0 {
                    // 13.2.5.80 / 13.2.5.81 "anything else": flush and reconsume.
                    error(ParseErrorKind::AbsenceOfDigits, amp)?;
                    i = p;
                    continue;
                }
                // 13.2.5.82 / 13.2.5.83: accumulate; anything above 0x10FFFF
                // stays above it.
                let mut code: u32 = 0;
                for &c in &b[p..p + digits] {
                    code = accumulate(code, c, radix);
                }
                let mut q = p + digits;
                if b.get(q) == Some(&b';') {
                    q += 1;
                } else {
                    error(ParseErrorKind::MissingSemicolon, amp)?;
                }
                // 13.2.5.84 Numeric character reference end state.
                let (ch, kind) = numeric_end(code);
                if let Some(kind) = kind {
                    error(kind, amp)?;
                }
                sink.replace(input, amp, q, Rep::Char(ch))?;
                i = q;
            }
            // 13.2.5.77 "anything else": the & is literal.
            _ => i = j,
        }
    }
    Ok(())
}

/// Adds one digit to a numeric reference's value, saturating just above
/// U+10FFFF (13.2.5.82 / 13.2.5.83 only need to know it is out of range).
pub(crate) fn accumulate(code: u32, digit: u8, radix: u32) -> u32 {
    let d = (digit as char).to_digit(radix).unwrap_or(0);
    code.saturating_mul(radix).saturating_add(d).min(0x11_0000)
}

/// Longest name in the table matching a prefix of `run` (ASCII alphanumerics),
/// where `semi` says whether `run` is followed by `;`. Returns the matched
/// length (including `;`) and the replacement.
fn longest_match(run: &[u8], semi: bool) -> Option<(usize, &'static str)> {
    if semi && run.len() < MAX_NAME {
        let mut key = [0u8; MAX_NAME];
        key[..run.len()].copy_from_slice(run);
        key[run.len()] = b';';
        if let Some(v) = lookup_bytes(&key[..=run.len()]) {
            return Some((run.len() + 1, v));
        }
    }
    // Only the legacy names lack a semicolon; they are at most 6 bytes long.
    (1..=run.len().min(MAX_NAME))
        .rev()
        .find_map(|len| lookup_bytes(&run[..len]).map(|v| (len, v)))
}

/// The numeric character reference end state (13.2.5.84): the character a
/// code decodes to and the parse error it raises, if any.
pub(crate) fn numeric_end(code: u32) -> (char, Option<ParseErrorKind>) {
    use ParseErrorKind::*;
    if code == 0 {
        return ('\u{FFFD}', Some(NullCharacterReference));
    }
    if code > 0x10_FFFF {
        return ('\u{FFFD}', Some(OutsideUnicodeRange));
    }
    let Some(ch) = char::from_u32(code) else {
        return ('\u{FFFD}', Some(SurrogateCharacterReference));
    };
    if is_noncharacter(code) {
        return (ch, Some(NoncharacterCharacterReference));
    }
    let control = code < 0x20 || (0x7F..=0x9F).contains(&code);
    let whitespace = matches!(code, 0x09 | 0x0A | 0x0C | 0x20);
    if code == 0x0D || (control && !whitespace) {
        return (
            c1_replacement(code).unwrap_or(ch),
            Some(ControlCharacterReference),
        );
    }
    (ch, None)
}

/// Unicode noncharacters (Infra Standard, "noncharacter").
pub(crate) fn is_noncharacter(code: u32) -> bool {
    (0xFDD0..=0xFDEF).contains(&code) || (code & 0xFFFE) == 0xFFFE
}

/// The replacement table of section 13.2.5.84 (Windows-1252 for C1 controls).
fn c1_replacement(code: u32) -> Option<char> {
    Some(match code {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        _ => return None,
    })
}
