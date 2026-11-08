//! The event-driven emitter. Nesting lives in an explicit stack, so deep
//! documents never grow the call stack.
//!
//! YAML 1.2.2 references: §8.2.1 block sequences (`- ` entries, compact
//! nested collections), §8.2.2 block mappings (implicit keys, explicit
//! `? ` / `: ` entries), §7.4 flow collections, §6.8.1 and §6.9 node
//! properties, §7.1 aliases, §9.1 and §9.2 documents and streams.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::error::{Error, ErrorKind, Result, StyleRefusal};
use crate::event::{Collection, CollectionStyle, Event, ScalarStyle, ScalarValue, StyleMode, Tag};
use crate::number;
use crate::options::{LoneSurrogates, MAX_INDENT, Options, Schema};
use crate::scalar::{
    Place, Profile, ProfileBuilder, RenderJob, Style, chomping_keep, choose_style,
    is_flow_indicator, is_ns_char, push_indent, render_inline, request_style, resolve_style,
};

/// Implicit keys span at most 1024 Unicode characters (§7.4.2 rule [154]
/// `ns-s-implicit-yaml-key`, §8.2.2 block mapping implicit keys).
const MAX_IMPLICIT_KEY: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MapState {
    /// Waiting for a key.
    Key,
    /// The key being written is explicit (`? key`): its end writes `:` on
    /// a line of its own.
    KeyExplicit,
    /// Waiting for the value of an implicit or explicit key.
    Value { explicit: bool },
}

#[derive(Debug)]
enum Frame {
    /// A collection whose first event has not arrived yet, so it is not
    /// known whether it is empty (`[]`, `{}`).
    Pending {
        seq: bool,
        pos: Pos,
        props: String,
        style: CollectionStyle,
        level: usize,
    },
    BlockSeq {
        col: usize,
        first: bool,
        inline_first: bool,
    },
    BlockMap {
        col: usize,
        first: bool,
        inline_first: bool,
        state: MapState,
    },
    FlowSeq {
        first: bool,
    },
    FlowMap {
        first: bool,
        state: MapState,
    },
}

/// Where a node goes, relative to what has been written already.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pos {
    /// The document root, at the start of a line.
    Top,
    /// After `key:` of a block mapping at column `col`.
    MapValue { col: usize },
    /// After `-` of a block sequence at column `col`.
    SeqItem { col: usize },
    /// After the `?` of an explicit key of a block mapping at `col`.
    ExplicitKey { col: usize },
    /// After the `:` of an explicit entry of a block mapping at `col`.
    ExplicitValue { col: usize },
    /// An implicit key of a block mapping at `col`, at that column.
    BlockKey { col: usize },
    /// Inside a flow collection, after `[`, `{`, `, ` or `: `.
    Flow,
    /// A key of a flow mapping, after `{` or `, `.
    FlowKey,
}

/// Writes YAML from a sequence of [`Event`]s to a [`core::fmt::Write`]
/// sink.
///
/// Output is written to the sink as each event is processed (the emitter
/// keeps only the current scalar and one small entry per open
/// collection). On an error, the emitter stops: the error is returned for
/// every later event too, and the output written so far is incomplete.
///
/// ```
/// use utilify_yaml_emit::{Collection, CollectionStyle, Emitter, Event, Scalar, ScalarStyle, Tag};
///
/// let mut e = Emitter::new(String::new());
/// e.emit(Event::MappingStart(Collection::new()))?;
/// e.emit(Scalar::str("point"))?;
/// e.emit(Event::SequenceStart(Collection::new().tag(Tag::Local("xy")).style(CollectionStyle::Flow)))?;
/// e.emit(Scalar::int(1))?;
/// e.emit(Scalar::int(2))?;
/// e.emit(Event::SequenceEnd)?;
/// e.emit(Scalar::str("text"))?;
/// e.emit(Scalar::str("line 1\nline 2").style(ScalarStyle::DoubleQuoted))?;
/// e.emit(Event::MappingEnd)?;
/// assert_eq!(e.finish()?, "point: !xy [1, 2]\ntext: \"line 1\\nline 2\"\n");
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
pub struct Emitter<W> {
    writer: W,
    opts: Options,
    /// Output of the current event, written to `writer` when it is done.
    buf: String,
    stack: Vec<Frame>,
    in_doc: bool,
    prefix_done: bool,
    root_done: bool,
    /// Documents whose prefix has been written.
    docs: usize,
    /// The document root is a flow collection.
    root_flow: bool,
    /// The flushed output ends with a keep-chomped block scalar.
    keep_end: bool,
    /// Length of `buf` right after a keep-chomped block scalar.
    keep_at: Option<usize>,
    /// The last document ended with `...`.
    ended_marker: bool,
    poisoned: Option<Error>,
    /// Events taken.
    events: u64,
    /// Anchors defined so far in the current document (§7.1: an alias
    /// refers to a preceding anchor of the same document).
    anchors: BTreeSet<String>,
    /// For each open mapping, innermost last: the canonical forms of its
    /// scalar keys (duplicate detection, §3.2.1.1).
    keys: Vec<(BTreeSet<(String, String)>, usize)>,
    /// The string scalar being written, if it is not complete yet.
    job: Option<Box<Job>>,
    /// Release tracking sets a piece at a time (`collect_garbage`) instead
    /// of dropping them whole (async emitters).
    deferred: bool,
    garbage_keys: Vec<BTreeSet<(String, String)>>,
    garbage_anchors: Vec<BTreeSet<String>>,
    /// Bytes charged for `anchors` and `keys` (see `Options::max_tracked`).
    tracked: usize,
    anchors_bytes: usize,
    #[cfg(feature = "std")]
    io: Option<IoHooks<W>>,
}

/// How an `Emitter::from_io` emitter reaches into its [`IoWriter`]
/// (`crate::IoWriter`).
#[cfg(feature = "std")]
struct IoHooks<W> {
    take_error: fn(&mut W) -> Option<std::io::Error>,
    write_pending: fn(&mut W) -> std::io::Result<()>,
    drain_pending: fn(&mut W) -> std::io::Result<()>,
}

#[cfg(feature = "std")]
impl<W> Clone for IoHooks<W> {
    fn clone(&self) -> Self {
        *self
    }
}

#[cfg(feature = "std")]
impl<W> Copy for IoHooks<W> {}

/// Bytes charged per tracked key or anchor, besides its text (an estimate
/// of the set's per-entry overhead).
const TRACK_OVERHEAD: usize = 32;

const YAML_TAG: &str = "tag:yaml.org,2002:";

/// String keys longer than this many characters are compared by a digest
/// (see `Emitter::long_key_canonical`).
pub(crate) const LONG_KEY: usize = 16 * 1024;

fn key_too_large(measure: crate::error::KeyMeasure) -> Error {
    let limit = match measure {
        crate::error::KeyMeasure::DecimalDigits => MAX_DECIMAL_KEY_DIGITS,
        _ => LONG_KEY,
    };
    Error::new(ErrorKind::KeyTooLarge { limit, measure })
}

/// A string scalar being read: converted to code points and profiled a
/// piece at a time ([`StringPrep::step`]), before anything is written.
#[derive(Debug)]
pub(crate) struct StringPrep {
    chars: Vec<u32>,
    profile: ProfileBuilder,
    /// Input position: bytes of a `&str`, code units of UTF-16.
    pos: usize,
    /// UTF-16 input: the UTF-8 length counted so far, before converting.
    counted: usize,
    /// Code points counted so far (to reserve the exact capacity).
    points: usize,
    /// UTF-16 counting: a high surrogate waiting for its low half.
    pending_high: Option<u16>,
    /// UTF-16 counting: the first unpaired surrogate.
    first_lone: Option<u16>,
    counting: bool,
    digest: Option<sha2::Sha256>,
    lone: bool,
    max_event_len: usize,
    named: usize,
}

impl StringPrep {
    /// Reads at most about `work` more units of `value` (the same value the
    /// prep was made for). Returns whether the string is complete.
    pub(crate) fn step(
        &mut self,
        value: ScalarValue<'_>,
        opts: &Options,
        work: usize,
    ) -> Result<bool> {
        let work = work.max(1);
        match value {
            ScalarValue::Str(text) => {
                if self.counting {
                    // Count the characters first, so the code points take
                    // exactly the room they need.
                    let end = text.len().min(self.pos.saturating_add(work));
                    let mut end = end;
                    while !text.is_char_boundary(end) {
                        end += 1;
                    }
                    self.points += text[self.pos..end].chars().count();
                    self.pos = end;
                    if end < text.len() {
                        return Ok(false);
                    }
                    self.counting = false;
                    self.pos = 0;
                    self.chars.reserve_exact(self.points);
                    return Ok(text.is_empty());
                }
                let start = self.chars.len();
                let rest = &text[self.pos..];
                let mut taken = 0;
                for c in rest.chars().take(work) {
                    self.chars.push(c as u32);
                    taken += c.len_utf8();
                }
                self.pos += taken;
                self.feed(start);
                Ok(self.pos == text.len())
            }
            ScalarValue::Utf16(units) => {
                if self.counting {
                    // First pass, before anything is allocated: the UTF-8
                    // length (a lone surrogate counts 2, as its `\u`
                    // escape needs at least that), the exact number of
                    // code points, and the first lone surrogate. Pairing
                    // state carries across steps.
                    let end = units.len().min(self.pos.saturating_add(work));
                    for &u in &units[self.pos..end] {
                        self.counted = self.counted.saturating_add(match u {
                            0..=0x7F => 1,
                            0x80..=0x7FF | 0xD800..=0xDFFF => 2,
                            _ => 3,
                        });
                        let high = (0xD800..=0xDBFF).contains(&u);
                        let low = (0xDC00..=0xDFFF).contains(&u);
                        match self.pending_high.take() {
                            // The second half of a pair: no new code point.
                            Some(_) if low => continue,
                            Some(h) => {
                                self.first_lone.get_or_insert(h);
                            }
                            None => {}
                        }
                        if high {
                            self.pending_high = Some(u);
                        } else if low {
                            self.first_lone.get_or_insert(u);
                        }
                        self.points += 1;
                    }
                    self.pos = end;
                    let limit = self.max_event_len;
                    if self.counted.saturating_add(self.named) > limit {
                        return Err(Error::new(ErrorKind::EventTooLarge { limit }));
                    }
                    if end < units.len() {
                        return Ok(false);
                    }
                    if let Some(h) = self.pending_high.take() {
                        self.first_lone.get_or_insert(h);
                    }
                    if let Some(unit) = self.first_lone {
                        if opts.lone_surrogates == LoneSurrogates::Reject {
                            return Err(Error::new(ErrorKind::LoneSurrogate { unit }));
                        }
                    }
                    self.counting = false;
                    self.pos = 0;
                    self.chars.reserve_exact(self.points);
                    return Ok(units.is_empty());
                }
                let start = self.chars.len();
                let end = units.len().min(self.pos.saturating_add(work));
                while self.pos < end {
                    let u = units[self.pos];
                    let next = units.get(self.pos + 1).copied();
                    let pair = (0xD800..=0xDBFF).contains(&u)
                        && next.is_some_and(|n| (0xDC00..=0xDFFF).contains(&n));
                    if pair {
                        let n = next.unwrap_or(0);
                        let c = 0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(n) - 0xDC00);
                        self.chars.push(c);
                        self.pos += 2;
                    } else {
                        if (0xD800..=0xDFFF).contains(&u) {
                            if opts.lone_surrogates == LoneSurrogates::Reject {
                                return Err(Error::new(ErrorKind::LoneSurrogate { unit: u }));
                            }
                            self.lone = true;
                        }
                        self.chars.push(u32::from(u));
                        self.pos += 1;
                    }
                }
                self.feed(start);
                Ok(self.pos == units.len())
            }
            _ => Ok(true),
        }
    }

    /// Profiles (and, for keys, digests) the code points from `start`.
    fn feed(&mut self, start: usize) {
        let piece = &self.chars[start..];
        self.profile.feed(piece);
        if let Some(d) = &mut self.digest {
            for &c in piece {
                // UTF-8, or the 3-byte form for a lone surrogate.
                let bytes = [
                    0xE0 | ((c >> 12) & 0x0F) as u8,
                    0x80 | ((c >> 6) & 0x3F) as u8,
                    0x80 | (c & 0x3F) as u8,
                ];
                match char::from_u32(c) {
                    Some(ch) => {
                        let mut b = [0u8; 4];
                        sha2::Digest::update(d, ch.encode_utf8(&mut b).as_bytes());
                    }
                    None => sha2::Digest::update(d, bytes),
                }
            }
        }
    }
}

/// What remains to do once a string's [`RenderJob`] is complete.
#[derive(Debug)]
struct Job {
    render: RenderJob,
    pos: Pos,
    /// A key written in explicit form (`? key`, line break after it).
    explicit_key: bool,
    canon: Option<(String, String)>,
    shown: String,
    anchor: Option<String>,
}

/// The expanded form of a tag (§6.8.1): `!x`, a `tag:yaml.org,2002:` URI,
/// or a verbatim URI (a verbatim `!x` is the local tag `!x`).
fn expand_tag(tag: Tag<'_>) -> String {
    match tag {
        Tag::NonSpecific => "!".into(),
        Tag::Local(n) => format!("!{n}"),
        Tag::Yaml(n) => format!("{YAML_TAG}{n}"),
        Tag::Verbatim(u) => u.into(),
    }
}

/// Core schema null (§10.3.2): `null | Null | NULL | ~ |` (empty).
fn canon_null(text: &str) -> Option<String> {
    matches!(text, "" | "~" | "null" | "Null" | "NULL").then(|| "v".into())
}

/// Core schema boolean: `true | True | TRUE | false | False | FALSE`.
fn canon_bool(text: &str) -> Option<String> {
    match text {
        "true" | "True" | "TRUE" => Some("vtrue".into()),
        "false" | "False" | "FALSE" => Some("vfalse".into()),
        _ => None,
    }
}

/// Integer keys with more decimal digits than this are not compared:
/// converting a decimal numeral to binary takes time quadratic in its
/// length, so it is bounded here (at most about 300,000 word operations per
/// key, a few dozen per byte of the key).
pub(crate) const MAX_DECIMAL_KEY_DIGITS: usize = 10_000;

/// Lowercase hex digits of a magnitude given as base-2^32 limbs (least
/// significant first), without leading zeros (`0` for zero).
fn limbs_to_hex(limbs: &[u32]) -> String {
    let mut s = String::new();
    for (i, l) in limbs.iter().rev().enumerate() {
        if i == 0 {
            s.push_str(&format!("{l:x}"));
        } else {
            s.push_str(&format!("{l:08x}"));
        }
    }
    let trimmed = s.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

/// The magnitude of a decimal numeral as hex digits (schoolbook: 9 digits
/// at a time, times 10^9).
fn decimal_to_hex(digits: &str) -> String {
    let mut limbs: Vec<u32> = Vec::new();
    let bytes = digits.as_bytes();
    let first = bytes.len() % 9;
    let mut chunks: Vec<&[u8]> = Vec::new();
    if first > 0 {
        chunks.push(&bytes[..first]);
    }
    chunks.extend(bytes[first..].chunks(9));
    for chunk in chunks {
        let mul = 10u64.pow(chunk.len() as u32);
        let mut carry = chunk
            .iter()
            .fold(0u64, |n, &d| n * 10 + u64::from(d - b'0'));
        for l in &mut limbs {
            let v = u64::from(*l) * mul + carry;
            *l = v as u32;
            carry = v >> 32;
        }
        while carry > 0 {
            limbs.push(carry as u32);
            carry >>= 32;
        }
    }
    limbs_to_hex(&limbs)
}

/// The magnitude of an octal numeral as hex digits (3 bits per digit,
/// linear).
fn octal_to_hex(digits: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rev: Vec<u8> = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for d in digits.bytes().rev() {
        acc |= u32::from(d - b'0') << bits;
        bits += 3;
        while bits >= 4 {
            rev.push(HEX[(acc & 15) as usize]);
            acc >>= 4;
            bits -= 4;
        }
    }
    if bits > 0 {
        rev.push(HEX[(acc & 15) as usize]);
    }
    while rev.len() > 1 && rev.last() == Some(&b'0') {
        rev.pop();
    }
    rev.reverse();
    let s = String::from_utf8(rev).unwrap_or_default();
    if s.is_empty() { "0".into() } else { s }
}

/// Core schema integer: `[-+]? [0-9]+ | 0o [0-7]+ | 0x [0-9a-fA-F]+`
/// (§10.3.2), as a canonical magnitude of any size (§10.2.1.3: integers
/// are arbitrary-sized): sign and lowercase hex digits without leading
/// zeros, so every radix of a value compares equal. `Err` for a decimal
/// numeral too long to convert (see [`MAX_DECIMAL_KEY_DIGITS`]).
fn canon_int(text: &str) -> Option<core::result::Result<String, ()>> {
    let hex = |s: &str| -> String {
        let t = s.trim_start_matches('0').to_ascii_lowercase();
        if t.is_empty() { "0".into() } else { t }
    };
    if let Some(d) = text.strip_prefix("0o") {
        if d.is_empty() || !d.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        return Some(Ok(format!("v{}", octal_to_hex(d))));
    }
    if let Some(d) = text.strip_prefix("0x") {
        if d.is_empty() || !d.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return Some(Ok(format!("v{}", hex(d))));
    }
    let (neg, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    if digits.len() > MAX_DECIMAL_KEY_DIGITS {
        return Some(Err(()));
    }
    let mag = if digits.is_empty() {
        "0".into()
    } else {
        decimal_to_hex(digits)
    };
    Some(Ok(if neg && mag != "0" {
        format!("v-{mag}")
    } else {
        format!("v{mag}")
    }))
}

/// Core schema float: `[-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? )
/// ( [eE] [-+]? [0-9]+ )?`, `[-+]? \. ( inf | Inf | INF )`,
/// `\. ( nan | NaN | NAN )`. `Some(None)` is NaN (canonical form `.nan`).
fn canon_float(text: &str) -> Option<Option<String>> {
    let bits = |x: f64| {
        Some(Some(format!(
            "v{:x}",
            if x == 0.0 { 0.0 } else { x }.to_bits()
        )))
    };
    if matches!(text, ".nan" | ".NaN" | ".NAN") {
        return Some(None);
    }
    let (neg, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if matches!(body, ".inf" | ".Inf" | ".INF") {
        return bits(if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let mant_ok = match mant.split_once('.') {
        Some((a, b)) => (a.is_empty() && digits(b)) || (digits(a) && (b.is_empty() || digits(b))),
        None => digits(mant),
    };
    let exp_ok = exp.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)));
    if !(mant_ok && exp_ok) {
        return None;
    }
    // Rust's parser takes these forms (`1.`, `.5`, `1e3`) directly.
    let x: f64 = text.parse().ok()?;
    bits(x)
}

/// The canonical form of a key for duplicate detection (§3.2.1.3): the
/// expanded tag and the canonical value, as separate fields, or `None` when
/// it cannot be compared. Scalars with one of the core schema tags
/// (`str`, `null`, `bool`, `int`, `float`), explicit or resolved, compare
/// by value whatever event produced them; text that is not a valid form of
/// its core tag, and other tags, compare by text.
fn key_canon(
    tag: Option<Tag<'_>>,
    is_str: bool,
    text: &str,
) -> core::result::Result<Option<(String, String)>, ()> {
    let expanded = tag.map(expand_tag);
    let core = |name: &str| format!("{YAML_TAG}{name}");
    let tag = match expanded.as_deref() {
        // An untagged string, or a non-specific `!` scalar (§6.8.1: read as
        // a string).
        None if is_str => core("str"),
        Some("!") => core("str"),
        Some(t) => t.into(),
        // An untagged plain scalar written by the emitter (`null`, `true`,
        // `12`, `0.5`, `.inf`) or a trusted plain string: its core schema
        // type.
        None => core(if canon_null(text).is_some() {
            "null"
        } else if canon_bool(text).is_some() {
            "bool"
        } else if canon_int(text).is_some() {
            "int"
        } else if canon_float(text).is_some() {
            "float"
        } else {
            "str"
        }),
    };
    let raw = || format!("r{text}");
    let value = match tag.strip_prefix(YAML_TAG) {
        Some("str") => raw(),
        Some("null") => canon_null(text).unwrap_or_else(raw),
        Some("bool") => canon_bool(text).unwrap_or_else(raw),
        Some("int") => match canon_int(text) {
            Some(Ok(v)) => v,
            Some(Err(())) => return Err(()),
            None => raw(),
        },
        Some("float") => match canon_float(text) {
            Some(Some(v)) => v,
            // Every NaN has one canonical form, `.nan` (§10.2.1.4), so two
            // NaN keys are equal as nodes.
            Some(None) => "vnan".into(),
            None => raw(),
        },
        _ => raw(),
    };
    Ok(Some((tag, value)))
}

/// Output buffers larger than this are shrunk once written.
const KEEP_CAPACITY: usize = 16 * 1024;

impl<W: fmt::Debug> fmt::Debug for Emitter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emitter")
            .field("writer", &self.writer)
            .field("options", &self.opts)
            .field("depth", &self.stack.len())
            .field("documents", &self.docs)
            .finish_non_exhaustive()
    }
}

impl<W: fmt::Write> Emitter<W> {
    /// An emitter with the default options ([`Options::YAML_1_2`]).
    pub fn new(writer: W) -> Emitter<W> {
        Emitter::with_options(writer, Options::YAML_1_2)
    }

    /// An emitter with the given options.
    pub fn with_options(writer: W, options: Options) -> Emitter<W> {
        Emitter {
            writer,
            opts: options,
            buf: String::new(),
            stack: Vec::new(),
            in_doc: false,
            prefix_done: false,
            root_done: false,
            docs: 0,
            root_flow: false,
            keep_end: false,
            keep_at: None,
            ended_marker: false,
            poisoned: None,
            events: 0,
            anchors: BTreeSet::new(),
            keys: Vec::new(),
            tracked: 0,
            anchors_bytes: 0,
            job: None,
            deferred: false,
            garbage_keys: Vec::new(),
            garbage_anchors: Vec::new(),
            #[cfg(feature = "std")]
            io: None,
        }
    }

    /// The options in use.
    pub fn options(&self) -> &Options {
        &self.opts
    }

    /// The sink.
    pub fn get_ref(&self) -> &W {
        &self.writer
    }

    /// The sink, mutably. Every event that returned `Ok` has been written
    /// to it (an `Emitter::from_io` sink may still hold bytes kept after
    /// an I/O error), except the `...` that [`finish`](Emitter::finish)
    /// may add.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// The sink, without finishing the stream.
    pub fn into_inner(self) -> W {
        self.writer
    }

    /// Ends the open document, if any (writing `...` if it needs one),
    /// and returns the sink. Fails with [`ErrorKind::UnexpectedEvent`]
    /// when a collection is still open. A document begun with
    /// [`Event::DocumentStart`] and given no root node is written as an
    /// empty document.
    ///
    /// With an `Emitter::from_io` sink this also writes any bytes kept
    /// after an I/O error and flushes the writer. To be able to retry after
    /// an I/O error, use [`end_stream`](Emitter::end_stream) and
    /// [`flush`](Emitter::flush), then [`into_inner`](Emitter::into_inner).
    pub fn finish(mut self) -> Result<W> {
        self.end_stream()?;
        self.flush()?;
        Ok(self.writer)
    }

    /// Like [`finish`](Emitter::finish), keeping the emitter (which then
    /// accepts a new document). Calling it again is harmless.
    pub fn end_stream(&mut self) -> Result<()> {
        self.run(|e| {
            if e.in_doc {
                if !e.stack.is_empty() {
                    return Err(unexpected("a collection is still open"));
                }
                e.end_document()?;
            }
            Ok(())
        })
    }

    /// Processes one event.
    ///
    /// Errors about the events (wrong order, limits, invalid names) and
    /// failures of a plain [`core::fmt::Write`] sink stop the emitter: it
    /// returns that error from then on. An I/O error of an
    /// `Emitter::from_io` sink does not. If the error came while writing
    /// this event's output, the event has been taken and the unwritten
    /// part is kept (do not emit the event again). If output kept from an
    /// earlier error still cannot be written, the error is returned before
    /// the event is looked at, as `ErrorKind::OutputPending`: the event
    /// is *not* taken, so emit it again once the sink recovers. (An
    /// `ErrorKind::Io` error means the event was taken.) [`flush`](Emitter::flush) and
    /// [`finish`](Emitter::finish) also write kept output.
    pub fn emit<'e>(&mut self, event: impl Into<Event<'e>>) -> Result<()> {
        let event = event.into();
        self.run(|e| {
            e.handle(event)?;
            e.events += 1;
            Ok(())
        })
    }

    /// The number of events taken so far. After an `emit` error it tells
    /// whether that event was taken (an I/O error while writing its output)
    /// or not (refused because of earlier output, or invalid).
    pub fn events(&self) -> u64 {
        self.events
    }

    /// Writes everything emitted so far. With an `Emitter::from_io` sink
    /// it also writes the bytes kept after an I/O error and flushes the
    /// writer; it returns `Ok` only once every byte has been accepted, and
    /// can be retried after an I/O error.
    pub fn flush(&mut self) -> Result<()> {
        self.run(|_| Ok(()))?;
        #[cfg(feature = "std")]
        if let Some(h) = self.io {
            return (h.write_pending)(&mut self.writer).map_err(Error::io);
        }
        Ok(())
    }

    fn run(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        if let Some(e) = &self.poisoned {
            return Err(e.clone());
        }
        // Output kept after an I/O error is written before anything new is
        // taken: if that fails, the event is refused (not consumed), so kept
        // output never exceeds one event's.
        #[cfg(feature = "std")]
        if let Some(h) = self.io {
            (h.drain_pending)(&mut self.writer).map_err(Error::pending)?;
        }
        let r = f(self).and_then(|()| self.write_buf());
        if let Err(e) = &r {
            self.buf.clear();
            self.keep_at = None;
            // An I/O sink kept the output: the stream can go on.
            let kept = cfg!(feature = "std") && e.is_io() && e.kind() != &ErrorKind::Write;
            if !kept {
                self.poisoned = Some(e.clone());
            }
        }
        r
    }

    fn write_buf(&mut self) -> Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        self.keep_end = self.keep_at == Some(self.buf.len());
        self.keep_at = None;
        let r = self.writer.write_str(&self.buf);
        self.buf.clear();
        if self.buf.capacity() > KEEP_CAPACITY {
            self.buf.shrink_to(KEEP_CAPACITY / 4);
        }
        r.map_err(|_| self.write_error())
    }

    fn write_error(&mut self) -> Error {
        #[cfg(feature = "std")]
        if let Some(h) = self.io {
            if let Some(e) = (h.take_error)(&mut self.writer) {
                return Error::io(e);
            }
        }
        Error::new(ErrorKind::Write)
    }
}

#[cfg(feature = "std")]
impl<W: std::io::Write> Emitter<crate::IoWriter<W>> {
    /// An emitter writing to a [`std::io::Write`] sink; a failed write is
    /// reported as [`ErrorKind::Io`] with the [`std::io::Error`] as its
    /// source, and can be retried (see [`emit`](Emitter::emit) and
    /// [`flush`](Emitter::flush)). The emitter writes in small pieces, so
    /// a buffered writer (`std::io::BufWriter`) is usually wanted.
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn from_io(writer: W, options: Options) -> Emitter<crate::IoWriter<W>> {
        let mut e = Emitter::with_options(crate::IoWriter::new(writer), options);
        e.io = Some(IoHooks {
            take_error: crate::IoWriter::take_error,
            write_pending: crate::IoWriter::write_pending,
            drain_pending: crate::IoWriter::drain_pending,
        });
        e
    }
}

/// A refused style request ([`StyleMode::Require`] / [`StyleMode::Trusted`]).
fn style_error(requested: ScalarStyle, reason: StyleRefusal) -> Error {
    Error::new(ErrorKind::StyleNotAllowed { requested, reason })
}

fn unexpected(what: &str) -> Error {
    Error::with_message(ErrorKind::UnexpectedEvent, what)
}

/// `ns-anchor-char` (§6.9.2): a printable non-space character other than a
/// flow indicator. Characters this crate always escapes (NEL, NBSP, LS,
/// PS, BOM) are refused too. With [`Schema::Yaml11Safe`], only ASCII
/// letters, digits, `-` and `_`: what libyaml and PyYAML accept (they read
/// `&x:y` in a flow collection as the anchor `x` and a mapping, and reject
/// non-ASCII names).
fn check_anchor(name: &str, schema: Schema) -> Result<()> {
    let ok = !name.is_empty()
        && name.chars().all(|c| match schema {
            Schema::Core => is_ns_char(c as u32) && !is_flow_indicator(c as u32),
            _ => c.is_ascii_alphanumeric() || c == '-' || c == '_',
        });
    if ok {
        Ok(())
    } else {
        Err(Error::with_message(
            ErrorKind::InvalidAnchor,
            format!("{name:?}"),
        ))
    }
}

/// `ns-uri-char` (§5.6) without the `%` escape form, and without `#`,
/// which PyYAML and ruamel.yaml do not accept in tags (it is written
/// `%23`, which every parser decodes to the same tag).
fn is_uri_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-;/?:@&=+$,_.!~*'()[]".contains(c)
}

/// `ns-tag-char` (§5.6): a URI character other than `!` and the flow
/// indicators.
fn is_tag_char(c: char) -> bool {
    is_uri_char(c) && c != '!' && !",[]{}".contains(c)
}

/// Appends `text`, percent-encoding (as UTF-8) every character `allowed`
/// rejects and every `%`.
fn push_encoded(out: &mut String, text: &str, allowed: fn(char) -> bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for c in text.chars() {
        if c != '%' && allowed(c) {
            out.push(c);
        } else {
            let mut b = [0u8; 4];
            for &byte in c.encode_utf8(&mut b).as_bytes() {
                out.push('%');
                out.push(HEX[usize::from(byte >> 4)] as char);
                out.push(HEX[usize::from(byte & 0xF)] as char);
            }
        }
    }
}

fn push_tag(out: &mut String, tag: Tag<'_>) -> Result<()> {
    let empty = || Error::with_message(ErrorKind::InvalidTag, "empty tag name");
    match tag {
        Tag::NonSpecific => out.push('!'),
        Tag::Local(name) => {
            if name.is_empty() {
                return Err(empty());
            }
            out.push('!');
            push_encoded(out, name, is_tag_char);
        }
        Tag::Yaml(name) => {
            if name.is_empty() {
                return Err(empty());
            }
            out.push_str("!!");
            push_encoded(out, name, is_tag_char);
        }
        Tag::Verbatim(uri) => {
            // §6.8.1: a verbatim tag is a local tag (`!` and a name) or a
            // URI (RFC 3986 `URI`, checked on the written, escaped form);
            // Example 6.25 marks `!<!>` and `!<$:?>` invalid.
            let mut text = String::new();
            push_encoded(&mut text, uri, is_uri_char);
            let valid = match uri.strip_prefix('!') {
                Some(name) => !name.is_empty(),
                None => crate::uri::is_uri(text.as_bytes()),
            };
            if !valid {
                return Err(Error::with_message(
                    ErrorKind::InvalidTag,
                    format!("verbatim tag {uri:?} is neither a local tag nor a URI"),
                ));
            }
            out.push_str("!<");
            out.push_str(&text);
            out.push('>');
        }
    }
    Ok(())
}

/// The length of [`render_props`]'s output, computed without allocating.
fn props_len(anchor: Option<&str>, tag: Option<Tag<'_>>) -> usize {
    let encoded = |text: &str, allowed: fn(char) -> bool| -> usize {
        text.chars()
            .map(|c| {
                if c != '%' && allowed(c) {
                    c.len_utf8()
                } else {
                    3 * c.len_utf8()
                }
            })
            .fold(0usize, usize::saturating_add)
    };
    let a = anchor.map_or(0, |a| 1 + a.len());
    let t = match tag {
        None => 0,
        Some(Tag::NonSpecific) => 1,
        Some(Tag::Local(n)) => 1 + encoded(n, is_tag_char),
        Some(Tag::Yaml(n)) => 2 + encoded(n, is_tag_char),
        Some(Tag::Verbatim(u)) => 3 + encoded(u, is_uri_char),
    };
    a.saturating_add(t)
        .saturating_add(usize::from(anchor.is_some() && tag.is_some()))
}

/// `&anchor !tag`, or empty.
pub(crate) fn render_props(
    anchor: Option<&str>,
    tag: Option<Tag<'_>>,
    schema: Schema,
) -> Result<String> {
    let mut s = String::new();
    if let Some(a) = anchor {
        check_anchor(a, schema)?;
        s.push('&');
        s.push_str(a);
    }
    if let Some(t) = tag {
        if !s.is_empty() {
            s.push(' ');
        }
        push_tag(&mut s, t)?;
    }
    Ok(s)
}

impl<W: fmt::Write> Emitter<W> {
    fn handle(&mut self, event: Event<'_>) -> Result<()> {
        if !(1..=MAX_INDENT).contains(&self.opts.indent) {
            return Err(Error::new(ErrorKind::InvalidIndent {
                indent: self.opts.indent,
            }));
        }
        match event {
            Event::DocumentStart => {
                if self.in_doc {
                    if !self.stack.is_empty() {
                        return Err(unexpected("document start inside a collection"));
                    }
                    self.end_document()?;
                }
                self.begin_document();
            }
            Event::DocumentEnd => {
                if !self.in_doc {
                    return Err(unexpected("document end outside a document"));
                }
                if !self.stack.is_empty() {
                    return Err(unexpected("document end inside a collection"));
                }
                self.end_document()?;
            }
            Event::SequenceStart(c) => self.start_collection(true, c)?,
            Event::MappingStart(c) => self.start_collection(false, c)?,
            Event::SequenceEnd => self.end_collection(true)?,
            Event::MappingEnd => self.end_collection(false)?,
            Event::Scalar(s) if matches!(s.value, ScalarValue::Str(_) | ScalarValue::Utf16(_)) => {
                let mut prep = self.prepare_string(&s)?;
                while !prep.step(s.value, &self.opts, usize::MAX)? {}
                self.commit_string(&s, prep)?;
                while self.job.is_some() {
                    self.job_step(usize::MAX)?;
                }
            }
            Event::Scalar(s) => {
                let text_len = match s.value {
                    ScalarValue::Str(text) => text.len(),
                    // The UTF-8 length (a lone surrogate counts 2), in one
                    // pass without allocating.
                    ScalarValue::Utf16(units) => units.iter().fold(0usize, |n, &u| {
                        n.saturating_add(match u {
                            0..=0x7F => 1,
                            0x80..=0x7FF | 0xD800..=0xDFFF => 2,
                            _ => 3,
                        })
                    }),
                    _ => 0,
                };
                self.check_event_len(text_len, s.anchor, s.tag)?;
                // Quotes or a block style would make the value a string.
                if s.style_mode != StyleMode::Prefer
                    && !matches!(s.style, ScalarStyle::Any | ScalarStyle::Plain)
                {
                    return Err(style_error(s.style, StyleRefusal::NotAString));
                }
                let pos = self.node_slot()?;
                self.check_rendered(props_len(s.anchor, s.tag))?;
                let props = render_props(s.anchor, s.tag, self.opts.schema)?;
                debug_assert_eq!(props.len(), props_len(s.anchor, s.tag));
                // The fixed text of a non-string scalar.
                let token: Option<String> = match s.value {
                    ScalarValue::Str(_) | ScalarValue::Utf16(_) => None,
                    ScalarValue::Null => Some("null".into()),
                    ScalarValue::Bool(b) => Some(if b { "true" } else { "false" }.into()),
                    ScalarValue::Int(i) => Some(format!("{i}")),
                    ScalarValue::UInt(u) => Some(format!("{u}")),
                    ScalarValue::Float(x) => Some(number::float64(x)),
                    ScalarValue::Float32(x) => Some(number::float32(x)),
                    ScalarValue::Number(x) => Some(number::json_number(x, self.opts.schema)),
                };
                let Some(text) = token else {
                    return Ok(());
                };
                self.write_token(pos, &props, &text, false)?;
                // Tracked only once the node has been written within its
                // budget.
                if matches!(pos, Pos::BlockKey { .. } | Pos::FlowKey) {
                    if let Some(canon) = self.key_canonical(&s, Some(&text))? {
                        self.track_key(canon, &text)?;
                    }
                }
                if let Some(a) = s.anchor {
                    self.track_anchor(a)?;
                }
                self.node_done();
            }
            Event::Alias(name) => {
                self.check_event_len(0, Some(name), None)?;
                check_anchor(name, self.opts.schema)?;
                let pos = self.node_slot()?;
                if !self.anchors.contains(name) {
                    return Err(Error::with_message(
                        ErrorKind::UndefinedAlias,
                        format!("*{name}"),
                    ));
                }
                self.write_token(pos, "", &format!("*{name}"), true)?;
                self.node_done();
            }
        }
        Ok(())
    }

    /// Fails when an event's text (scalar, anchor and tag) is longer than
    /// [`Options::max_event_len`]; checked before anything is allocated
    /// for it.
    pub(crate) fn check_event_len(
        &self,
        text: usize,
        anchor: Option<&str>,
        tag: Option<Tag<'_>>,
    ) -> Result<()> {
        let tag_len = match tag {
            Some(Tag::Local(s) | Tag::Yaml(s) | Tag::Verbatim(s)) => s.len(),
            _ => 0,
        };
        let name_limit = self.opts.max_name_len;
        if anchor.map_or(0, str::len) > name_limit || tag_len > name_limit {
            return Err(Error::new(ErrorKind::NameTooLong { limit: name_limit }));
        }
        let len = text
            .saturating_add(anchor.map_or(0, str::len))
            .saturating_add(tag_len);
        let limit = self.opts.max_event_len;
        if len > limit {
            return Err(Error::new(ErrorKind::EventTooLarge { limit }));
        }
        Ok(())
    }

    /// Charges `bytes` of key or anchor tracking to the budget.
    fn charge(&mut self, bytes: usize) -> Result<()> {
        let limit = self.opts.max_tracked;
        let total = self.tracked.saturating_add(bytes);
        if total > limit {
            return Err(Error::new(ErrorKind::TrackingLimitExceeded { limit }));
        }
        self.tracked = total;
        Ok(())
    }

    /// Records an anchor of the current document.
    fn track_anchor(&mut self, name: &str) -> Result<()> {
        if !self.anchors.contains(name) {
            let cost = name.len() + TRACK_OVERHEAD;
            self.charge(cost)?;
            self.anchors_bytes += cost;
            self.anchors.insert(name.into());
        }
        Ok(())
    }

    /// Rejects a scalar key equal to an earlier key of the same mapping
    /// (§3.2.1.1: mapping keys are unique). Keys are compared as a parser
    /// reads the emitted scalar (§3.2.1.3): the expanded tag (resolved
    /// under the core schema for untagged plain scalars, `!` and untagged
    /// quoted scalars being strings) and the canonical value, so `1` and
    /// `1.0` differ while `Float32(0.1)` and `Float(0.1)`, both written
    /// `0.1`, are equal, and all NaNs are one key (`.nan`). Collection and
    /// alias keys are not compared.
    /// The canonical form of a scalar key for duplicate detection
    /// (§3.2.1.1, §3.2.1.3), or `None` when keys are not compared. Keys of
    /// up to [`LONG_KEY`] characters are compared by their canonical text;
    /// longer string keys by a SHA-256 digest of their text, computed while
    /// they are read.
    fn key_canonical(
        &self,
        s: &crate::event::Scalar<'_>,
        token: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        if !self.opts.unique_keys {
            return Ok(None);
        }
        // UTF-16 text with a lone surrogate compares by its code units, and
        // never equals well-formed text (its canonical form starts with `~`,
        // which no expanded tag does).
        let lone = match s.value {
            ScalarValue::Utf16(units) if token.is_none() => {
                char::decode_utf16(units.iter().copied()).any(|r| r.is_err())
            }
            _ => false,
        };
        let text: String = match (s.value, token) {
            (_, Some(t)) => t.into(),
            (ScalarValue::Str(text), None) => text.into(),
            (ScalarValue::Utf16(units), None) if lone => {
                units.iter().map(|u| format!("{u:04x}")).collect()
            }
            (ScalarValue::Utf16(units), None) => char::decode_utf16(units.iter().copied())
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
            _ => String::new(),
        };
        let canon = key_canon(s.tag, token.is_none(), &text)
            .map_err(|()| key_too_large(crate::error::KeyMeasure::DecimalDigits))?;
        Ok(canon.map(|mut c| {
            if lone {
                c.0.insert(0, '~');
            }
            c
        }))
    }

    /// The canonical form of a string key longer than [`LONG_KEY`]
    /// characters: its expanded tag and the SHA-256 digest of its text.
    /// Typed core tags (`null`, `bool`, `int`, `float`) on such long text
    /// cannot be canonicalised cheaply and fail with `KeyTooLarge`.
    fn long_key_canonical(
        &self,
        s: &crate::event::Scalar<'_>,
        len: usize,
        digest: [u8; 32],
        lone: bool,
    ) -> Result<Option<(String, String)>> {
        if !self.opts.unique_keys {
            return Ok(None);
        }
        let str_tag = format!("{YAML_TAG}str");
        let tag = match s.tag.map(expand_tag) {
            None => str_tag,
            Some(t) if t == "!" => str_tag,
            Some(t) => t,
        };
        if matches!(
            tag.strip_prefix(YAML_TAG),
            Some("null" | "bool" | "int" | "float")
        ) {
            return Err(key_too_large(crate::error::KeyMeasure::Characters));
        }
        let mut value = String::from("H");
        for b in digest {
            value.push_str(&format!("{b:02x}"));
        }
        value.push_str(&format!(":{len}"));
        let tag = if lone { format!("~{tag}") } else { tag };
        Ok(Some((tag, value)))
    }

    /// Records a key of the innermost mapping, failing on a duplicate.
    fn track_key(&mut self, canon: (String, String), shown: &str) -> Result<()> {
        let cost = canon.0.len() + canon.1.len() + TRACK_OVERHEAD;
        if self
            .keys
            .last()
            .is_some_and(|(set, _)| set.contains(&canon))
        {
            let mut shown: String = shown.chars().take(64).collect();
            if shown.len() < canon.1.len() && canon.1.starts_with('H') {
                shown.push_str("...");
            }
            return Err(Error::with_message(
                ErrorKind::DuplicateKey,
                format!("{shown:?}"),
            ));
        }
        if self.keys.is_empty() {
            return Ok(());
        }
        self.charge(cost)?;
        if let Some((set, bytes)) = self.keys.last_mut() {
            set.insert(canon);
            *bytes += cost;
        }
        Ok(())
    }

    /// Whether the next node is a mapping key.
    fn next_is_key(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(
                Frame::Pending { seq: false, .. }
                    | Frame::BlockMap {
                        state: MapState::Key,
                        ..
                    }
                    | Frame::FlowMap {
                        state: MapState::Key,
                        ..
                    }
            )
        )
    }

    /// Starts reading a string scalar: checks what can be checked without
    /// reading the text, and changes nothing.
    pub(crate) fn prepare_string(&self, s: &crate::event::Scalar<'_>) -> Result<StringPrep> {
        if let Some(e) = &self.poisoned {
            return Err(e.clone());
        }
        if !(1..=MAX_INDENT).contains(&self.opts.indent) {
            return Err(Error::new(ErrorKind::InvalidIndent {
                indent: self.opts.indent,
            }));
        }
        let text_len = match s.value {
            ScalarValue::Str(text) => text.len(),
            _ => 0,
        };
        let counting = true;
        self.check_event_len(text_len, s.anchor, s.tag)?;
        let tag_len = match s.tag {
            Some(Tag::Local(n) | Tag::Yaml(n) | Tag::Verbatim(n)) => n.len(),
            _ => 0,
        };
        Ok(StringPrep {
            chars: Vec::new(),
            profile: ProfileBuilder::new(),
            pos: 0,
            counted: 0,
            points: 0,
            pending_high: None,
            first_lone: None,
            counting,
            digest: (self.opts.unique_keys && self.next_is_key())
                .then(<sha2::Sha256 as sha2::Digest>::new),
            lone: false,
            max_event_len: self.opts.max_event_len,
            named: s.anchor.map_or(0, str::len) + tag_len,
        })
    }

    /// The place of a string at `pos`, and its content column.
    fn string_place(&self, pos: Pos) -> Result<(Place, usize)> {
        let indent = self.opts.indent;
        Ok(match pos {
            Pos::Top => (
                Place::Block {
                    content_col: indent,
                    indicator: indent,
                    root: true,
                },
                indent,
            ),
            Pos::Flow | Pos::FlowKey => (
                Place::Flow {
                    root: self.root_flow,
                },
                0,
            ),
            Pos::BlockKey { col } => (Place::BlockKey { col }, 0),
            Pos::MapValue { col }
            | Pos::SeqItem { col }
            | Pos::ExplicitKey { col }
            | Pos::ExplicitValue { col } => {
                let content_col = self.deeper(col)?;
                (
                    Place::Block {
                        content_col,
                        indicator: indent,
                        root: false,
                    },
                    content_col,
                )
            }
        })
    }

    /// Takes a read string scalar: places it, chooses its style, writes
    /// what precedes its text and sets up its [`RenderJob`] (run to the end
    /// here unless the emitter is deferred).
    fn commit_string(&mut self, s: &crate::event::Scalar<'_>, prep: StringPrep) -> Result<()> {
        let StringPrep {
            chars,
            profile,
            digest,
            lone,
            ..
        } = prep;
        let profile: Profile = profile.finish();
        let pos = self.node_slot()?;
        self.check_rendered(props_len(s.anchor, s.tag))?;
        let props = render_props(s.anchor, s.tag, self.opts.schema)?;
        let (place, content_col) = self.string_place(pos)?;
        let strict = s.style_mode != StyleMode::Prefer;
        let style = if strict {
            // Untagged (or `!`, which YAML 1.1 loaders still resolve)
            // plain text is checked against the schema unless trusted; any
            // other tag decides the type itself.
            let check_schema = s.style_mode == StyleMode::Require
                && matches!(s.tag, None | Some(Tag::NonSpecific));
            match request_style(&profile, place, s.style, check_schema, &self.opts) {
                Ok(Some(style)) => style,
                Ok(None) => choose_style(&profile, place, &self.opts),
                Err(reason) => return Err(style_error(s.style, reason)),
            }
        } else {
            resolve_style(&profile, place, s.style, &self.opts)
        };
        let keep_one = if matches!(style, Style::Literal | Style::Folded) {
            match chomping_keep(&profile, s.chomping) {
                Some(keep) => keep,
                None if strict => return Err(style_error(s.style, StyleRefusal::Chomping)),
                None => false,
            }
        } else {
            false
        };
        // A trusted plain string reads back as whatever its text resolves
        // to, so as a key it compares by that value.
        let resolved_plain =
            style == Style::Plain && s.tag.is_none() && s.style_mode == StyleMode::Trusted;
        let limit = self.opts.max_rendered_len;
        let too_large = || Error::new(ErrorKind::RenderedTooLarge { limit });
        let is_key = matches!(pos, Pos::BlockKey { .. } | Pos::FlowKey);
        let canon = match (is_key, digest) {
            (false, _) => None,
            // Possibly a typed key too long to canonicalise.
            (true, _)
                if resolved_plain
                    && chars.len() > LONG_KEY
                    && self.opts.unique_keys
                    && profile.ambiguous(&Options::YAML_1_2) =>
            {
                return Err(key_too_large(crate::error::KeyMeasure::Characters));
            }
            (true, Some(d)) if chars.len() > LONG_KEY => {
                self.long_key_canonical(s, chars.len(), sha2::Digest::finalize(d).into(), lone)?
            }
            (true, _) if resolved_plain && chars.len() <= LONG_KEY => {
                let text: String = chars.iter().filter_map(|&c| char::from_u32(c)).collect();
                self.key_canonical(s, Some(&text))?
            }
            (true, _) => self.key_canonical(s, None)?,
        };
        let shown: String = if is_key {
            chars
                .iter()
                .take(64)
                .filter_map(|&c| char::from_u32(c))
                .collect()
        } else {
            String::new()
        };
        let sep = usize::from(!props.is_empty());
        let budget = limit.checked_sub(props.len() + sep).ok_or_else(too_large)?;
        let mut explicit_key = false;
        if is_key && chars.len() <= MAX_IMPLICIT_KEY {
            // Short keys are rendered whole: the text decides between the
            // implicit and the explicit form.
            let text = render_inline(&chars, style, budget).map_err(|_| too_large())?;
            let mut full = String::with_capacity(props.len() + sep + text.len());
            full.push_str(&props);
            if sep == 1 {
                full.push(' ');
            }
            full.push_str(&text);
            self.write_inline_node(pos, &full, profile.has_lf(), false);
            self.finish_string(canon, &shown, s.anchor)?;
            return Ok(());
        }
        if is_key {
            // Longer than any implicit key (§7.4.2): explicit.
            self.buf.push_str("? ");
            if matches!(pos, Pos::BlockKey { .. }) {
                self.set_key_explicit();
                explicit_key = true;
            }
        } else {
            match pos {
                Pos::Top => self.top_prefix(),
                Pos::Flow => {}
                _ => self.buf.push(' '),
            }
        }
        self.buf.push_str(&props);
        if sep == 1 {
            self.buf.push(' ');
        }
        let mut render = RenderJob::new(
            chars,
            &profile,
            style,
            content_col,
            self.opts.indent,
            &self.opts,
            budget,
        );
        if keep_one {
            render = render.keep_chomping();
        }
        self.job = Some(Box::new(Job {
            render,
            pos,
            explicit_key,
            canon,
            shown,
            anchor: s.anchor.map(String::from),
        }));
        if !self.deferred {
            while self.job.is_some() {
                self.job_step(usize::MAX)?;
            }
        }
        Ok(())
    }

    /// Advances the pending string by about `work` units; completes the
    /// node when its text is done.
    fn job_step(&mut self, work: usize) -> Result<()> {
        let limit = self.opts.max_rendered_len;
        let Some(job) = self.job.as_mut() else {
            return Ok(());
        };
        let done = job
            .render
            .step(&mut self.buf, work)
            .map_err(|_| Error::new(ErrorKind::RenderedTooLarge { limit }))?;
        if !done {
            return Ok(());
        }
        let Some(job) = self.job.take() else {
            return Ok(());
        };
        let Job {
            render,
            pos,
            explicit_key,
            canon,
            shown,
            anchor,
        } = *job;
        let keep = render.keep();
        let block = render.is_block();
        // An explicit key's text, and an inline value outside a flow
        // collection, end their line.
        if explicit_key || (!block && !matches!(pos, Pos::Flow | Pos::FlowKey)) {
            self.buf.push('\n');
        }
        if keep {
            self.keep_at = Some(self.buf.len());
        }
        self.finish_string(canon, &shown, anchor.as_deref())
    }

    /// Tracks a written string's key and anchor and completes the node.
    fn finish_string(
        &mut self,
        canon: Option<(String, String)>,
        shown: &str,
        anchor: Option<&str>,
    ) -> Result<()> {
        if let Some(c) = canon {
            self.track_key(c, shown)?;
        }
        if let Some(a) = anchor {
            self.track_anchor(a)?;
        }
        self.node_done();
        Ok(())
    }

    // ---------------------------------------------- piece-wise (async) use

    /// Writes string jobs and frees tracking sets a piece at a time (via
    /// [`Emitter::step_job`] and [`Emitter::collect_garbage`]) instead of
    /// in one call.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn set_deferred(&mut self) {
        self.deferred = true;
    }

    /// Stops the emitter with `e` (an event error found outside `emit`).
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn poison(&mut self, e: Error) -> Error {
        if !e.is_io() {
            self.poisoned = Some(e.clone());
        }
        e
    }

    /// Whether a string scalar is still being written.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn has_job(&self) -> bool {
        self.job.is_some()
    }

    /// Takes a string scalar read with [`Emitter::prepare_string`]: the
    /// event counts as taken from here on.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn commit_prepared(
        &mut self,
        s: &crate::event::Scalar<'_>,
        prep: StringPrep,
    ) -> Result<()> {
        self.run(|e| {
            e.commit_string(s, prep)?;
            e.events += 1;
            Ok(())
        })
    }

    /// Writes about `work` more units of the pending string.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn step_job(&mut self, work: usize) -> Result<()> {
        self.run(|e| e.job_step(work))
    }

    /// Frees up to `work` entries of released tracking sets; returns
    /// whether none are left.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn collect_garbage(&mut self, work: usize) -> bool {
        let mut left = work.max(1);
        while left > 0 {
            if let Some(set) = self.garbage_keys.last_mut() {
                if set.pop_first().is_none() {
                    self.garbage_keys.pop();
                }
            } else if let Some(set) = self.garbage_anchors.last_mut() {
                if set.pop_first().is_none() {
                    self.garbage_anchors.pop();
                }
            } else {
                return true;
            }
            left -= 1;
        }
        self.garbage_keys.is_empty() && self.garbage_anchors.is_empty()
    }

    /// Forgets the anchors of the document that ended (§7.1: aliases are
    /// document-local) and releases their tracking charge.
    fn release_anchors(&mut self) {
        if self.deferred && !self.anchors.is_empty() {
            self.garbage_anchors
                .push(core::mem::take(&mut self.anchors));
        }
        self.anchors.clear();
        self.tracked -= self.anchors_bytes;
        self.anchors_bytes = 0;
    }

    fn begin_document(&mut self) {
        self.release_anchors();
        self.in_doc = true;
        self.prefix_done = false;
        self.root_done = false;
        self.root_flow = false;
    }

    fn ends_with_keep(&self) -> bool {
        if self.buf.is_empty() {
            self.keep_end
        } else {
            self.keep_at == Some(self.buf.len())
        }
    }

    fn end_document(&mut self) -> Result<()> {
        if !self.prefix_done {
            // An explicitly started document without a root node.
            self.write_prefix(true);
            self.buf.push_str("---\n");
        }
        // A keep-chomped last scalar would also take the line breaks of
        // anything after it; `...` ends it (§9.1.2).
        if self.opts.explicit_end || self.ends_with_keep() {
            self.buf.push_str("...\n");
            self.ended_marker = true;
        } else {
            self.ended_marker = false;
        }
        self.keep_at = None;
        self.in_doc = false;
        self.release_anchors();
        Ok(())
    }

    /// Writes the directives a document needs; returns whether it must
    /// start with `---` (§9.1.3: after a previous document, with
    /// directives, or when `force`d).
    fn write_prefix(&mut self, force: bool) -> bool {
        let directive = self.opts.version_directive;
        if self.docs > 0 && directive && !self.ended_marker {
            // §9.2: a document with directives must follow a document
            // suffix.
            self.buf.push_str("...\n");
        }
        if directive {
            self.buf.push_str("%YAML 1.2\n");
        }
        let marker = force || directive || self.opts.explicit_start || self.docs > 0;
        self.docs += 1;
        self.prefix_done = true;
        marker
    }

    /// The document prefix for a root node that is not a block collection
    /// with properties.
    fn top_prefix(&mut self) {
        if self.write_prefix(false) {
            self.buf.push_str("---\n");
        }
    }

    /// Prepares for a node: begins a document when needed, opens a
    /// pending parent collection, and writes what precedes the node in
    /// its parent (indentation, `-`, `, `).
    fn node_slot(&mut self) -> Result<Pos> {
        if !self.in_doc {
            self.begin_document();
        } else if self.root_done && self.stack.is_empty() {
            self.end_document()?;
            self.begin_document();
        }
        if matches!(self.stack.last(), Some(Frame::Pending { .. })) {
            self.open_pending()?;
        }
        let Emitter { stack, buf, .. } = self;
        let Some(frame) = stack.last_mut() else {
            return Ok(Pos::Top);
        };
        Ok(match frame {
            Frame::BlockSeq {
                col,
                first,
                inline_first,
            } => {
                if !(*first && *inline_first) {
                    push_indent(buf, *col);
                }
                *first = false;
                buf.push('-');
                Pos::SeqItem { col: *col }
            }
            Frame::BlockMap {
                col,
                first,
                inline_first,
                state,
            } => match *state {
                MapState::Key => {
                    if !(*first && *inline_first) {
                        push_indent(buf, *col);
                    }
                    *first = false;
                    Pos::BlockKey { col: *col }
                }
                MapState::Value { explicit: true } => Pos::ExplicitValue { col: *col },
                MapState::Value { explicit: false } => Pos::MapValue { col: *col },
                MapState::KeyExplicit => return Err(unexpected("two nodes in one key")),
            },
            Frame::FlowSeq { first } => {
                if !core::mem::replace(first, false) {
                    buf.push_str(", ");
                }
                Pos::Flow
            }
            Frame::FlowMap { first, state } => match *state {
                MapState::Key => {
                    if !core::mem::replace(first, false) {
                        buf.push_str(", ");
                    }
                    Pos::FlowKey
                }
                MapState::Value { .. } => Pos::Flow,
                MapState::KeyExplicit => return Err(unexpected("two nodes in one key")),
            },
            Frame::Pending { .. } => return Err(unexpected("pending collection")),
        })
    }

    /// After a complete node: a mapping moves between key and value.
    fn node_done(&mut self) {
        let Emitter { stack, buf, .. } = self;
        match stack.last_mut() {
            None => self.root_done = true,
            Some(Frame::BlockMap { col, state, .. }) => match *state {
                MapState::Key => {
                    buf.push(':');
                    *state = MapState::Value { explicit: false };
                }
                MapState::KeyExplicit => {
                    push_indent(buf, *col);
                    buf.push(':');
                    *state = MapState::Value { explicit: true };
                }
                MapState::Value { .. } => *state = MapState::Key,
            },
            Some(Frame::FlowMap { state, .. }) => match *state {
                MapState::Key | MapState::KeyExplicit => {
                    buf.push_str(": ");
                    *state = MapState::Value { explicit: false };
                }
                MapState::Value { .. } => *state = MapState::Key,
            },
            Some(_) => {}
        }
    }

    fn set_key_explicit(&mut self) {
        if let Some(Frame::BlockMap { state, .. }) = self.stack.last_mut() {
            *state = MapState::KeyExplicit;
        }
    }

    /// The column one indentation level right of `col`.
    fn deeper(&self, col: usize) -> Result<usize> {
        col.checked_add(self.opts.indent)
            .ok_or(Error::new(ErrorKind::InvalidIndent {
                indent: self.opts.indent,
            }))
    }

    fn start_collection(&mut self, seq: bool, c: Collection<'_>) -> Result<()> {
        self.check_event_len(0, c.anchor, c.tag)?;
        let mut pos = self.node_slot()?;
        if self.stack.len() >= self.opts.max_depth {
            return Err(Error::new(ErrorKind::DepthLimitExceeded {
                limit: self.opts.max_depth,
            }));
        }
        self.check_rendered(props_len(c.anchor, c.tag))?;
        let props = render_props(c.anchor, c.tag, self.opts.schema)?;
        if let Some(a) = c.anchor {
            self.track_anchor(a)?;
        }
        if !seq {
            self.keys.push((BTreeSet::new(), 0));
        }
        // A collection as a key is always an explicit key (§8.2.2, §7.4.1).
        match pos {
            Pos::BlockKey { col } => {
                self.buf.push('?');
                self.set_key_explicit();
                pos = Pos::ExplicitKey { col };
            }
            Pos::FlowKey => {
                self.buf.push_str("? ");
                pos = Pos::Flow;
            }
            _ => {}
        }
        let level = self.stack.len();
        self.stack.push(Frame::Pending {
            seq,
            pos,
            props,
            style: c.style,
            level,
        });
        Ok(())
    }

    /// Opens the pending collection on top of the stack: it has a child.
    fn open_pending(&mut self) -> Result<()> {
        let Some(Frame::Pending {
            seq,
            pos,
            props,
            style,
            level,
        }) = self.stack.pop()
        else {
            return Ok(());
        };
        let indent = self.opts.indent;
        let flow = matches!(pos, Pos::Flow | Pos::FlowKey)
            || match style {
                CollectionStyle::Flow => true,
                CollectionStyle::Block => false,
                _ => self.opts.flow_level.is_some_and(|f| level >= f),
            };
        if pos == Pos::Top {
            let block_props = !flow && !props.is_empty();
            if self.write_prefix(block_props) {
                self.buf.push_str("---");
                if block_props {
                    self.buf.push(' ');
                    self.buf.push_str(&props);
                }
                self.buf.push('\n');
            }
        }
        if flow {
            match pos {
                Pos::Top => self.root_flow = true,
                Pos::Flow | Pos::FlowKey => {}
                _ => self.buf.push(' '),
            }
            if !props.is_empty() {
                self.buf.push_str(&props);
                self.buf.push(' ');
            }
            self.buf.push(if seq { '[' } else { '{' });
            self.stack.push(if seq {
                Frame::FlowSeq { first: true }
            } else {
                Frame::FlowMap {
                    first: true,
                    state: MapState::Key,
                }
            });
            return Ok(());
        }
        let (col, inline_first) = match pos {
            Pos::Top => (0, true),
            Pos::MapValue { col } => {
                if !props.is_empty() {
                    self.buf.push(' ');
                    self.buf.push_str(&props);
                }
                self.buf.push('\n');
                (self.deeper(col)?, false)
            }
            Pos::SeqItem { col } | Pos::ExplicitKey { col } | Pos::ExplicitValue { col } => {
                let col = self.deeper(col)?;
                if !props.is_empty() {
                    self.buf.push(' ');
                    self.buf.push_str(&props);
                    self.buf.push('\n');
                    (col, false)
                } else if indent >= 2 {
                    push_indent(&mut self.buf, indent - 1);
                    (col, true)
                } else {
                    self.buf.push('\n');
                    (col, false)
                }
            }
            Pos::BlockKey { .. } | Pos::Flow | Pos::FlowKey => {
                return Err(unexpected("block collection in flow context"));
            }
        };
        self.stack.push(if seq {
            Frame::BlockSeq {
                col,
                first: true,
                inline_first,
            }
        } else {
            Frame::BlockMap {
                col,
                first: true,
                inline_first,
                state: MapState::Key,
            }
        });
        Ok(())
    }

    fn end_collection(&mut self, seq: bool) -> Result<()> {
        let what = if seq { "sequence end" } else { "mapping end" };
        let fits = match self.stack.last() {
            Some(Frame::Pending { seq: s, .. }) => *s == seq,
            Some(Frame::BlockSeq { .. } | Frame::FlowSeq { .. }) => seq,
            Some(
                Frame::BlockMap {
                    state: MapState::Key,
                    ..
                }
                | Frame::FlowMap {
                    state: MapState::Key,
                    ..
                },
            ) => !seq,
            Some(Frame::BlockMap { .. } | Frame::FlowMap { .. }) if !seq => {
                return Err(unexpected("mapping end before the value of a key"));
            }
            _ => false,
        };
        if !fits {
            return Err(unexpected(what));
        }
        if !seq {
            if let Some((set, bytes)) = self.keys.pop() {
                self.tracked -= bytes;
                if self.deferred && !set.is_empty() {
                    self.garbage_keys.push(set);
                }
            }
        }
        match self.stack.pop() {
            Some(Frame::Pending {
                seq, pos, props, ..
            }) => {
                // The length is checked before properties and token are
                // put together.
                self.write_token(pos, &props, if seq { "[]" } else { "{}" }, false)?;
            }
            Some(Frame::FlowSeq { .. }) => {
                self.buf.push(']');
                self.end_flow();
            }
            Some(Frame::FlowMap { .. }) => {
                self.buf.push('}');
                self.end_flow();
            }
            _ => {}
        }
        self.node_done();
        Ok(())
    }

    /// After closing a flow collection: end the line unless the parent is a
    /// flow collection too.
    fn end_flow(&mut self) {
        if !matches!(
            self.stack.last(),
            Some(Frame::FlowSeq { .. } | Frame::FlowMap { .. })
        ) {
            self.buf.push('\n');
        }
    }

    /// Writes a node whose text is fixed (`null`, `12`, `*a`, `[]`) at
    /// `pos`. `alias`: in an implicit key, a space must separate it from
    /// the `:` (which an anchor name may contain).
    fn write_token(&mut self, pos: Pos, props: &str, text: &str, alias: bool) -> Result<()> {
        let sep = usize::from(!props.is_empty());
        self.check_rendered(props.len() + sep + text.len())?;
        let mut full = String::with_capacity(props.len() + text.len() + 1);
        if !props.is_empty() {
            full.push_str(props);
            full.push(' ');
        }
        full.push_str(text);
        self.write_inline_node(pos, &full, false, alias);
        Ok(())
    }

    /// Writes the one-line text of a node at `pos`. `multiline_key`: the
    /// key text spans lines in the source value (so it must be explicit).
    fn write_inline_node(&mut self, pos: Pos, full: &str, multiline_key: bool, alias: bool) {
        match pos {
            Pos::Top => {
                self.top_prefix();
                self.buf.push_str(full);
                self.buf.push('\n');
            }
            Pos::Flow => self.buf.push_str(full),
            Pos::FlowKey => {
                // Flow scalars never span lines (multi-line strings are
                // double-quoted), so only the length limit applies: an
                // implicit key is at most 1024 characters (§7.4.2 rule
                // [154]); a longer one becomes an explicit `? ` entry
                // (§7.4.1 `ns-flow-map-explicit-entry`).
                // An alias key is followed by a space, part of the key.
                if full.chars().count() + usize::from(alias) > MAX_IMPLICIT_KEY {
                    self.buf.push_str("? ");
                }
                self.buf.push_str(full);
                if alias {
                    self.buf.push(' ');
                }
            }
            Pos::BlockKey { .. } => {
                if multiline_key || full.chars().count() + usize::from(alias) > MAX_IMPLICIT_KEY {
                    self.buf.push_str("? ");
                    self.buf.push_str(full);
                    self.buf.push('\n');
                    self.set_key_explicit();
                } else {
                    self.buf.push_str(full);
                    if alias {
                        self.buf.push(' ');
                    }
                }
            }
            Pos::MapValue { .. }
            | Pos::SeqItem { .. }
            | Pos::ExplicitKey { .. }
            | Pos::ExplicitValue { .. } => {
                self.buf.push(' ');
                self.buf.push_str(full);
                self.buf.push('\n');
            }
        }
    }

    fn check_rendered(&self, len: usize) -> Result<()> {
        let limit = self.opts.max_rendered_len;
        if len > limit {
            return Err(Error::new(ErrorKind::RenderedTooLarge { limit }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use core::fmt::Write;
    use sha2::Digest;

    /// FIPS 180-4 vectors, as a sanity check of the digest used for long
    /// keys.
    #[test]
    fn sha256_vectors() {
        let hex = |data: &[u8]| {
            let mut s = String::new();
            for b in sha2::Sha256::digest(data) {
                let _ = write!(s, "{b:02x}");
            }
            s
        };
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
