//! Encoding with preferred serialization (RFC 8949 §4.1) and deterministic
//! encoding (§4.2).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::decode::DecodeOptions;
use crate::error::Error;
use crate::float;
use crate::value::Value;

/// How map keys are ordered on output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyOrder {
    /// The order the map holds them in.
    AsGiven,
    /// Bytewise lexicographic order of the keys' encodings (§4.2.1).
    Bytewise,
    /// Shorter encodings first, then bytewise (§4.2.3, RFC 7049 "canonical
    /// CBOR").
    LengthFirst,
}

/// How to encode.
///
/// Every mode uses the shortest argument for integers, lengths and tags and
/// the shortest float width that holds the value exactly (§4.1); NaN
/// payloads are kept unless [`canonical_nan`](Self::canonical_nan) is set.
///
/// ```
/// use utilify_cbor::{EncodeOptions, Map, Value};
///
/// let mut m = Map::new();
/// m.push("aa", 1);
/// m.push(-1, 2);
/// m.push(10, 3);
/// let v = Value::Map(m);
/// assert_eq!(EncodeOptions::PREFERRED.encode(&v), [0xa3, 0x62, 0x61, 0x61, 0x01, 0x20, 0x02, 0x0a, 0x03]);
/// assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), [0xa3, 0x0a, 0x03, 0x20, 0x02, 0x62, 0x61, 0x61, 0x01]);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodeOptions {
    key_order: KeyOrder,
    definite: bool,
    canonical_nan: bool,
    preferred_bignums: bool,
    self_described: bool,
    max_item_size: usize,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions::PREFERRED
    }
}

impl EncodeOptions {
    /// Preferred serialization (§4.1). Map entries keep their order and
    /// indefinite-length items stay indefinite (they were built that way on
    /// purpose; see [`definite_lengths`](Self::definite_lengths)). Bignums
    /// (tags 2 and 3 on a byte string) lose leading zero bytes and become
    /// basic integers when they fit (§3.4.3).
    pub const PREFERRED: EncodeOptions = EncodeOptions {
        key_order: KeyOrder::AsGiven,
        definite: false,
        canonical_nan: false,
        preferred_bignums: true,
        self_described: false,
        max_item_size: usize::MAX,
    };

    /// Core deterministic encoding (§4.2.1): preferred serialization,
    /// definite lengths only, map keys sorted bytewise by their encodings.
    /// Entries with equal keys keep their relative order.
    pub const DETERMINISTIC: EncodeOptions = EncodeOptions {
        key_order: KeyOrder::Bytewise,
        definite: true,
        canonical_nan: false,
        preferred_bignums: true,
        self_described: false,
        max_item_size: usize::MAX,
    };

    /// Length-first core deterministic encoding (§4.2.3).
    pub const LENGTH_FIRST_DETERMINISTIC: EncodeOptions = EncodeOptions {
        key_order: KeyOrder::LengthFirst,
        ..EncodeOptions::DETERMINISTIC
    };

    /// Exactly what the value holds: no bignum rewriting (used for cloning).
    pub(crate) const LOSSLESS: EncodeOptions = EncodeOptions {
        key_order: KeyOrder::AsGiven,
        definite: false,
        canonical_nan: false,
        preferred_bignums: false,
        self_described: false,
        max_item_size: usize::MAX,
    };

    /// The default, [`PREFERRED`](Self::PREFERRED).
    pub const fn new() -> Self {
        EncodeOptions::PREFERRED
    }

    /// Map key order.
    pub const fn key_order(mut self, order: KeyOrder) -> Self {
        self.key_order = order;
        self
    }

    /// Write indefinite-length items with definite lengths (strings
    /// concatenated).
    pub const fn definite_lengths(mut self, yes: bool) -> Self {
        self.definite = yes;
        self
    }

    /// Write every NaN as `0xf97e00` (§4.2.2).
    pub const fn canonical_nan(mut self, yes: bool) -> Self {
        self.canonical_nan = yes;
        self
    }

    /// Rewrite bignums in preferred form (§3.4.3); on by default.
    pub const fn preferred_bignums(mut self, yes: bool) -> Self {
        self.preferred_bignums = yes;
        self
    }

    /// Start the output with the self-described CBOR tag 55799
    /// (`0xd9d9f7`, §3.4.6), so the data can be recognised as CBOR.
    pub const fn self_described(mut self, yes: bool) -> Self {
        self.self_described = yes;
        self
    }

    /// Limit on a byte string that has to be joined in memory (an
    /// indefinite-length byte string or a chunked bignum magnitude, when a
    /// [`Value`] is serialized through serde with
    /// [`Value::serialize_with`]). Unlimited by default; the encoders stream
    /// and never join.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub const fn max_item_size(mut self, bytes: usize) -> Self {
        self.max_item_size = bytes;
        self
    }

    /// The join limit (see `max_item_size`).
    pub(crate) const fn item_size_limit(&self) -> usize {
        self.max_item_size
    }

    /// The map key order.
    pub const fn order(&self) -> KeyOrder {
        self.key_order
    }

    /// Whether indefinite-length items are written with definite lengths.
    pub const fn writes_definite_lengths(&self) -> bool {
        self.definite
    }

    /// Whether NaNs are written as `0xf97e00`.
    pub const fn writes_canonical_nan(&self) -> bool {
        self.canonical_nan
    }

    /// Whether bignums are written in preferred form.
    pub(crate) const fn wants_preferred_bignums(&self) -> bool {
        self.preferred_bignums
    }

    /// Whether the output starts with the self-described tag.
    pub(crate) const fn is_self_described(&self) -> bool {
        self.self_described
    }

    /// Whether the output is exactly what this crate's serde `Serializer`
    /// writes (preferred serialization, keys as given).
    pub(crate) fn is_plain_preferred(&self) -> bool {
        self.key_order == KeyOrder::AsGiven
            && !self.definite
            && !self.canonical_nan
            && self.preferred_bignums
            && !self.self_described
    }

    /// Encodes `value`.
    #[must_use]
    pub fn encode(&self, value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(value, &mut out);
        out
    }

    /// Encodes `value` and checks that the output has no duplicate map keys
    /// (§5.6.1, comparing bignums by numeric value as §3.4.3 does).
    ///
    /// [`encode`](Self::encode) writes the map keys a [`Value`] holds
    /// without checking them. Besides keys that are already equal, the
    /// rewriting this encoder does can make distinct keys equal:
    /// [`preferred_bignums`](Self::preferred_bignums) turns `2(h'01')` into
    /// `1` and strips leading zero bytes, and
    /// [`canonical_nan`](Self::canonical_nan) merges NaNs with different
    /// payloads. Use this method when the value did not come from a strict
    /// decoder (which rejects such keys) and the output must be valid CBOR.
    ///
    /// The error is [`ErrorKind::DuplicateMapKey`](crate::ErrorKind::DuplicateMapKey) with the offset of the second
    /// key in the output.
    ///
    /// ```
    /// use utilify_cbor::{EncodeOptions, Error, ErrorKind, Map, TaggedValue, Value};
    ///
    /// let mut m = Map::new();
    /// m.push(1, 0);
    /// m.push(Value::Tag(TaggedValue::new(2, Value::Bytes(vec![1]))), 1);
    /// let v = Value::Map(m);
    /// assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), [0xa2, 0x01, 0x00, 0x01, 0x01]);
    /// assert_eq!(
    ///     EncodeOptions::DETERMINISTIC.encode_checked(&v),
    ///     Err(Error::new(ErrorKind::DuplicateMapKey, 3))
    /// );
    /// ```
    pub fn encode_checked(&self, value: &Value) -> Result<Vec<u8>, Error> {
        let out = self.encode(value);
        DecodeOptions::KEY_CHECK.decode(&out)?;
        Ok(out)
    }

    /// Appends the encoding of `value` to `out`.
    pub fn encode_into(&self, value: &Value, out: &mut Vec<u8>) {
        let mut e = ValueEncoder::new(self, value);
        while !e.fill(out, usize::MAX) {}
    }
}

/// Encodes `value` with [`EncodeOptions::PREFERRED`].
///
/// ```
/// use utilify_cbor::{encode, Value};
///
/// assert_eq!(encode(&Value::from(1000)), [0x19, 0x03, 0xe8]);
/// assert_eq!(encode(&Value::from(100000.0)), [0xfa, 0x47, 0xc3, 0x50, 0x00]);
/// assert_eq!(encode(&Value::from(-4.1)), [0xfb, 0xc0, 0x10, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66]);
/// ```
#[must_use]
pub fn encode(value: &Value) -> Vec<u8> {
    EncodeOptions::PREFERRED.encode(value)
}

impl EncodeOptions {
    /// Writes the encoding of `value` to `out` (a `Vec<u8>`, or any
    /// `std::io::Write` with the `std` feature).
    ///
    /// The output is produced and written in pieces of at most 64 KiB (long
    /// strings are split), so memory stays bounded whatever the size of the
    /// value; deterministic encodings also hold the encodings of map keys
    /// (to sort them).
    pub fn encode_to_writer<W: crate::Write + ?Sized>(
        &self,
        value: &Value,
        out: &mut W,
    ) -> Result<(), Error> {
        let mut e = ValueEncoder::new(self, value);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let done = e.fill(&mut buf, STREAM_CHUNK);
            out.write_all(&buf)?;
            if done {
                return Ok(());
            }
        }
    }
}

/// Writes a head (§3) with the shortest argument.
pub(crate) fn write_head(out: &mut Vec<u8>, major: u8, arg: u64) {
    let (buf, n) = head(major, arg);
    out.extend_from_slice(&buf[..n]);
}

/// A head (§3) with the shortest argument: bytes and length.
pub(crate) fn head(major: u8, arg: u64) -> ([u8; 9], usize) {
    let mt = major << 5;
    let mut b = [0u8; 9];
    if arg < 24 {
        b[0] = mt | arg as u8;
        (b, 1)
    } else if arg <= 0xff {
        b[0] = mt | 24;
        b[1] = arg as u8;
        (b, 2)
    } else if arg <= 0xffff {
        b[0] = mt | 25;
        b[1..3].copy_from_slice(&(arg as u16).to_be_bytes());
        (b, 3)
    } else if arg <= 0xffff_ffff {
        b[0] = mt | 26;
        b[1..5].copy_from_slice(&(arg as u32).to_be_bytes());
        (b, 5)
    } else {
        b[0] = mt | 27;
        b[1..9].copy_from_slice(&arg.to_be_bytes());
        (b, 9)
    }
}

/// The shortest float encoding (§4.1) of `f`: bytes and length.
pub(crate) fn float_bytes(f: f64, canonical_nan: bool) -> ([u8; 9], usize) {
    let mut b = [0u8; 9];
    if canonical_nan && f.is_nan() {
        b[..3].copy_from_slice(&[0xf9, 0x7e, 0x00]);
        return (b, 3);
    }
    match float::shortest(f) {
        (2, h) => {
            b[0] = 0xf9;
            b[1..3].copy_from_slice(&(h as u16).to_be_bytes());
            (b, 3)
        }
        (4, s) => {
            b[0] = 0xfa;
            b[1..5].copy_from_slice(&(s as u32).to_be_bytes());
            (b, 5)
        }
        (_, d) => {
            b[0] = 0xfb;
            b[1..9].copy_from_slice(&d.to_be_bytes());
            (b, 9)
        }
    }
}

pub(crate) fn write_float(out: &mut Vec<u8>, f: f64, canonical_nan: bool) {
    let (b, n) = float_bytes(f, canonical_nan);
    out.extend_from_slice(&b[..n]);
}

/// How much streaming writers produce at a time.
pub(crate) const STREAM_CHUNK: usize = 64 * 1024;

enum Task<'a> {
    Item(&'a Value),
    /// The remaining items of an array.
    Items(core::slice::Iter<'a, Value>),
    /// The remaining entries of a map, in the order given.
    Entries(core::slice::Iter<'a, (Value, Value)>),
    /// Capturing the keys of a map to be sorted: entries `next..`.
    CaptureKeys {
        entries: &'a [(Value, Value)],
        next: usize,
        indefinite: bool,
    },
    /// The entries of a sorted map: `order` holds entry indices, `ids`
    /// their keys' ids.
    Sorted {
        entries: &'a [(Value, Value)],
        ids: Vec<usize>,
        order: Vec<usize>,
        next: usize,
    },
    /// String content, written in pieces when streaming.
    Payload(&'a [u8]),
    /// The chunks of an indefinite-length string from `next` (with a head
    /// before each unless they are joined into one definite string).
    Chunks {
        src: Src<'a>,
        next: usize,
        heads: bool,
    },
    /// Summing chunk lengths for a definite-length string.
    ChunkSum {
        src: Src<'a>,
        major: u8,
        next: usize,
        sum: u64,
    },
    /// A bignum (tag `number` on `src`) being normalised: leading zero
    /// bytes are skipped from `at`, then the magnitude is measured.
    Bignum {
        number: u64,
        src: Src<'a>,
        at: (usize, usize),
        zeros: u64,
        /// Measuring the magnitude: next chunk, length so far, and its
        /// value while it is at most eight bytes.
        measure: Option<(usize, u64, u64)>,
        content: &'a Value,
    },
    /// The magnitude of a bignum from a position (as chunks, with heads,
    /// when `heads`).
    Rest {
        src: Src<'a>,
        at: (usize, usize),
        heads: bool,
    },
    /// Sorting the keys of a map in bounded merge passes.
    Sort {
        entries: &'a [(Value, Value)],
        indefinite: bool,
        /// Where the map's keys start in `keys`.
        base: usize,
        ids: Vec<usize>,
        order: Vec<usize>,
        tmp: Vec<usize>,
        width: usize,
        start: usize,
        /// Merge state within the current pair of runs.
        merge: Option<(usize, usize, usize)>,
        /// A key comparison in progress.
        cmp: Option<RopeCmp>,
    },
    /// A head.
    Head(u8, u64),
    Break,
    BeginKey,
    EndKey,
    SortedEntries {
        entries: &'a [(Value, Value)],
        indefinite: bool,
    },
    /// Writes a captured key (into an enclosing capture, or out in
    /// pieces).
    Key(usize),
    /// A captured key being written out: rope positions and the rest of
    /// the current raw range.
    KeyOut {
        stack: Vec<(usize, usize)>,
        raw: (usize, usize),
    },
}

/// The content of a string value: one slice or chunks.
#[derive(Clone, Copy)]
enum Src<'a> {
    One(&'a [u8]),
    Bytes(&'a [Vec<u8>]),
    Text(&'a [String]),
}

impl<'a> Src<'a> {
    fn len(self) -> usize {
        match self {
            Src::One(_) => 1,
            Src::Bytes(c) => c.len(),
            Src::Text(c) => c.len(),
        }
    }
    fn get(self, i: usize) -> &'a [u8] {
        match self {
            Src::One(b) => b,
            Src::Bytes(c) => &c[i],
            Src::Text(c) => c[i].as_bytes(),
        }
    }
}

/// A piece of a captured key encoding.
#[derive(Clone, Copy)]
enum Seg {
    /// Bytes `start..end` of the arena.
    Raw(usize, usize),
    /// Another captured key, by index.
    Key(usize),
}

/// A captured map key encoding: arena ranges and nested keys, so a key is
/// written once and never copied into the keys that enclose it.
struct Rope {
    segs: Vec<Seg>,
    len: usize,
    /// The arena range when the key is one contiguous run.
    flat: Option<(usize, usize)>,
}

impl Rope {
    /// Segment `i`.
    fn seg(&self, i: usize) -> Option<Seg> {
        match self.flat {
            Some((a, b)) => (i == 0).then_some(Seg::Raw(a, b)),
            None => self.segs.get(i).copied(),
        }
    }
}

/// A key being captured.
struct Capture {
    segs: Vec<Seg>,
    len: usize,
    /// Where the current run of raw bytes starts in the arena.
    run: usize,
}

impl Capture {
    fn close_run(&mut self, end: usize) {
        if end > self.run {
            self.segs.push(Seg::Raw(self.run, end));
            self.len += end - self.run;
        }
        self.run = end;
    }
}

/// A resumable value encoder: [`fill`](Self::fill) does a bounded amount of
/// work and produces output in bounded pieces, so writers can stream.
/// Containers, map keys and long strings are walked with cursors, so the
/// encoder's own memory is proportional to the nesting depth (plus, for
/// deterministic encodings, the captured map keys).
pub(crate) struct ValueEncoder<'a> {
    opts: &'a EncodeOptions,
    tasks: Vec<Task<'a>>,
    /// Finished keys of the maps being sorted, innermost last.
    keys: Vec<usize>,
    /// Keys being captured for sorting, innermost last; while any is open,
    /// writes go to `arena`.
    caps: Vec<Capture>,
    /// Bytes of every captured key, each written once.
    arena: Vec<u8>,
    /// Finished keys.
    ropes: Vec<Rope>,
}

/// Work counters for the complexity tests: bytes of captured keys copied
/// or compared, and rope pieces visited.
#[cfg(test)]
mod work {
    use std::cell::Cell;

    std::thread_local! {
        pub(super) static BYTES: Cell<usize> = const { Cell::new(0) };
        pub(super) static PIECES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn reset() {
        BYTES.with(|c| c.set(0));
        PIECES.with(|c| c.set(0));
    }

    pub(super) fn get() -> (usize, usize) {
        (BYTES.with(Cell::get), PIECES.with(Cell::get))
    }
}

/// Records work on captured keys (a no-op outside the crate's tests).
#[inline(always)]
fn count(bytes: usize, pieces: usize) {
    #[cfg(test)]
    {
        work::BYTES.with(|c| c.set(c.get() + bytes));
        work::PIECES.with(|c| c.set(c.get() + pieces));
    }
    #[cfg(not(test))]
    let _ = (bytes, pieces);
}

/// A position in a captured key's bytes: rope segments still to visit and
/// the rest of the current raw range.
struct RopeCursor {
    stack: Vec<(usize, usize)>,
    raw: (usize, usize),
}

/// What a cursor has next.
enum Next {
    Bytes,
    End,
    /// The step's budget ran out first.
    Out,
}

impl RopeCursor {
    fn new(key: usize) -> RopeCursor {
        RopeCursor {
            stack: vec![(key, 0)],
            raw: (0, 0),
        }
    }

    /// Moves to the next raw range if the current one is used up (one
    /// unit of `left` per rope segment visited).
    fn fill(&mut self, ropes: &[Rope], left: &mut usize) -> Next {
        while self.raw.0 == self.raw.1 {
            if *left == 0 {
                return Next::Out;
            }
            *left -= 1;
            let Some((key, i)) = self.stack.last_mut() else {
                return Next::End;
            };
            let Some(seg) = ropes[*key].seg(*i) else {
                self.stack.pop();
                continue;
            };
            *i += 1;
            count(0, 1);
            match seg {
                Seg::Raw(a, b) => self.raw = (a, b),
                Seg::Key(k) => self.stack.push((k, 0)),
            }
        }
        Next::Bytes
    }
}

/// A bytewise comparison of two captured keys, resumable: at most a
/// budget of bytes and segments per step.
struct RopeCmp {
    a: RopeCursor,
    b: RopeCursor,
}

impl RopeCmp {
    fn new(a: usize, b: usize) -> RopeCmp {
        RopeCmp {
            a: RopeCursor::new(a),
            b: RopeCursor::new(b),
        }
    }

    /// `None` if the budget ran out first.
    fn step(
        &mut self,
        arena: &[u8],
        ropes: &[Rope],
        left: &mut usize,
    ) -> Option<core::cmp::Ordering> {
        use core::cmp::Ordering;
        loop {
            let na = self.a.fill(ropes, left);
            let nb = self.b.fill(ropes, left);
            match (na, nb) {
                (Next::Out, _) | (_, Next::Out) => return None,
                (Next::End, Next::End) => return Some(Ordering::Equal),
                (Next::End, _) => return Some(Ordering::Less),
                (_, Next::End) => return Some(Ordering::Greater),
                _ => {}
            }
            if *left == 0 {
                return None;
            }
            let (a0, a1) = self.a.raw;
            let (b0, b1) = self.b.raw;
            let n = (a1 - a0).min(b1 - b0).min(*left);
            *left -= n;
            count(n, 0);
            match arena[a0..a0 + n].cmp(&arena[b0..b0 + n]) {
                Ordering::Equal => {
                    self.a.raw.0 += n;
                    self.b.raw.0 += n;
                }
                o => return Some(o),
            }
        }
    }
}

impl<'a> ValueEncoder<'a> {
    pub(crate) fn new(opts: &'a EncodeOptions, value: &'a Value) -> Self {
        let mut tasks = vec![Task::Item(value)];
        if opts.self_described {
            tasks.push(Task::Head(6, 55799));
        }
        ValueEncoder {
            opts,
            tasks,
            keys: Vec::new(),
            caps: Vec::new(),
            arena: Vec::new(),
            ropes: Vec::new(),
        }
    }

    /// Frees up to `n` pieces of state; returns whether nothing large is
    /// left to free (so dropping the encoder is O(1) in deallocations).
    pub(crate) fn release_some(&mut self, n: usize) -> bool {
        // Pending tasks (sorting state, index vectors), keys being
        // captured, then captured keys: one each per unit (each holds at
        // most a few allocations).
        for _ in 0..n {
            if self.tasks.pop().is_some() || self.caps.pop().is_some() || self.ropes.pop().is_some()
            {
                continue;
            }
            break;
        }
        self.tasks.is_empty() && self.caps.is_empty() && self.ropes.is_empty()
    }

    /// Does about `budget` units of work (bytes written to `out` or to the
    /// key arena, plus one per step), appending output to `out`; returns
    /// whether the value is complete.
    pub(crate) fn fill(&mut self, out: &mut Vec<u8>, budget: usize) -> bool {
        let opts = self.opts;
        let mut work: usize = 0;
        loop {
            if work >= budget {
                return self.tasks.is_empty();
            }
            let Some(task) = self.tasks.pop() else {
                return true;
            };
            work += 1;
            let room = budget.saturating_sub(work).max(1);
            match task {
                Task::Payload(b) => {
                    let n = b.len().min(room);
                    self.writer(out).extend_from_slice(&b[..n]);
                    work = work.saturating_add(n);
                    if n < b.len() {
                        self.tasks.push(Task::Payload(&b[n..]));
                    }
                }
                Task::Head(major, arg) => write_head(self.writer(out), major, arg),
                Task::Items(mut it) => {
                    if let Some(v) = it.next() {
                        self.tasks.push(Task::Items(it));
                        self.tasks.push(Task::Item(v));
                    }
                }
                Task::Entries(mut it) => {
                    if let Some((k, v)) = it.next() {
                        self.tasks.push(Task::Entries(it));
                        self.tasks.push(Task::Item(v));
                        self.tasks.push(Task::Item(k));
                    }
                }
                Task::CaptureKeys {
                    entries,
                    next,
                    indefinite,
                } => {
                    if next < entries.len() {
                        self.tasks.push(Task::CaptureKeys {
                            entries,
                            next: next + 1,
                            indefinite,
                        });
                        self.tasks.push(Task::EndKey);
                        self.tasks.push(Task::Item(&entries[next].0));
                        self.tasks.push(Task::BeginKey);
                    } else {
                        self.tasks.push(Task::SortedEntries {
                            entries,
                            indefinite,
                        });
                    }
                }
                Task::Sorted {
                    entries,
                    ids,
                    order,
                    next,
                } => {
                    if let Some(&i) = order.get(next) {
                        let key = ids[i];
                        self.tasks.push(Task::Sorted {
                            entries,
                            ids,
                            order,
                            next: next + 1,
                        });
                        self.tasks.push(Task::Item(&entries[i].1));
                        self.tasks.push(Task::Key(key));
                    }
                }
                Task::BeginKey => {
                    let end = self.arena.len();
                    if let Some(c) = self.caps.last_mut() {
                        c.close_run(end);
                    }
                    self.caps.push(Capture {
                        segs: Vec::new(),
                        len: 0,
                        run: end,
                    });
                }
                Task::EndKey => {
                    let end = self.arena.len();
                    if let Some(mut c) = self.caps.pop() {
                        c.close_run(end);
                        self.keys.push(self.ropes.len());
                        let flat = match c.segs.as_slice() {
                            [Seg::Raw(a, b)] => Some((*a, *b)),
                            _ => None,
                        };
                        // A contiguous key keeps no segment list (so
                        // dropping the encoder frees one block per
                        // compound key only).
                        let segs = if flat.is_some() { Vec::new() } else { c.segs };
                        self.ropes.push(Rope {
                            segs,
                            len: c.len,
                            flat,
                        });
                    }
                    if let Some(c) = self.caps.last_mut() {
                        c.run = end;
                    }
                }
                Task::Key(k) => {
                    let end = self.arena.len();
                    if let Some(c) = self.caps.last_mut() {
                        c.close_run(end);
                        c.segs.push(Seg::Key(k));
                        c.len += self.ropes[k].len;
                    } else {
                        self.tasks.push(Task::KeyOut {
                            stack: vec![(k, 0)],
                            raw: (0, 0),
                        });
                    }
                }
                Task::KeyOut { mut stack, raw } => {
                    // Copy at most `room` bytes of the key out.
                    let (mut a, b) = raw;
                    if a == b {
                        // Next raw range of the rope.
                        let mut found = None;
                        while let Some((key, i)) = stack.last_mut() {
                            let Some(seg) = self.ropes[*key].seg(*i) else {
                                stack.pop();
                                continue;
                            };
                            *i += 1;
                            count(0, 1);
                            match seg {
                                Seg::Raw(x, y) => {
                                    found = Some((x, y));
                                    break;
                                }
                                Seg::Key(k) => stack.push((k, 0)),
                            }
                        }
                        if let Some(r) = found {
                            self.tasks.push(Task::KeyOut { stack, raw: r });
                        }
                        continue;
                    }
                    let n = (b - a).min(room);
                    count(n, 0);
                    out.extend_from_slice(&self.arena[a..a + n]);
                    work = work.saturating_add(n);
                    a += n;
                    self.tasks.push(Task::KeyOut { stack, raw: (a, b) });
                }
                Task::SortedEntries {
                    entries,
                    indefinite,
                } => {
                    let n = entries.len();
                    self.tasks.push(Task::Sort {
                        entries,
                        indefinite,
                        base: self.keys.len() - n,
                        ids: Vec::new(),
                        order: Vec::new(),
                        tmp: Vec::new(),
                        width: 1,
                        start: 0,
                        merge: None,
                        cmp: None,
                    });
                }
                Task::Sort {
                    entries,
                    indefinite,
                    base,
                    mut ids,
                    mut order,
                    mut tmp,
                    mut width,
                    mut start,
                    mut merge,
                    mut cmp,
                } => {
                    let n = entries.len();
                    let allowed = room.max(1);
                    let mut left = allowed;
                    // Setup in pieces: the keys' ids and the index vectors.
                    while ids.len() < n && left > 0 {
                        ids.push(self.keys[base + ids.len()]);
                        order.push(order.len());
                        tmp.push(0);
                        left -= 1;
                    }
                    if ids.len() == n && self.keys.len() > base {
                        self.keys.truncate(base);
                    }
                    // Bottom-up merge sort (stable); comparisons are
                    // resumable, so a step does a bounded amount of work.
                    let (arena, ropes) = (&self.arena, &self.ropes);
                    while ids.len() == n && width < n && left > 0 {
                        let mid = (start + width).min(n);
                        let end = (start + 2 * width).min(n);
                        let (mut i, mut j, mut k) = merge.unwrap_or((start, mid, start));
                        let mut out_of_budget = false;
                        while k < end {
                            let take_left = if j >= end {
                                true
                            } else if i >= mid {
                                false
                            } else {
                                let (ka, kb) = (ids[order[i]], ids[order[j]]);
                                let lf = opts.key_order == KeyOrder::LengthFirst;
                                let o = if lf && ropes[ka].len != ropes[kb].len {
                                    Some(ropes[ka].len.cmp(&ropes[kb].len))
                                } else if let (None, Some(x), Some(y)) =
                                    (&cmp, ropes[ka].flat, ropes[kb].flat)
                                {
                                    // Both keys contiguous: one slice
                                    // comparison, charged like `RopeCmp`.
                                    let n = (x.1 - x.0).min(y.1 - y.0);
                                    if n < left {
                                        left -= n;
                                        count(n, 2);
                                        Some(arena[x.0..x.1].cmp(&arena[y.0..y.1]))
                                    } else {
                                        let c = cmp.get_or_insert_with(|| RopeCmp::new(ka, kb));
                                        c.step(arena, ropes, &mut left)
                                    }
                                } else {
                                    let c = cmp.get_or_insert_with(|| RopeCmp::new(ka, kb));
                                    c.step(arena, ropes, &mut left)
                                };
                                match o {
                                    Some(o) => {
                                        cmp = None;
                                        o != core::cmp::Ordering::Greater
                                    }
                                    None => {
                                        out_of_budget = true;
                                        break;
                                    }
                                }
                            };
                            if take_left {
                                tmp[k] = order[i];
                                i += 1;
                            } else {
                                tmp[k] = order[j];
                                j += 1;
                            }
                            k += 1;
                            if left == 0 {
                                out_of_budget = k < end;
                                break;
                            }
                            left -= 1;
                        }
                        if out_of_budget || k < end {
                            merge = Some((i, j, k));
                            break;
                        }
                        merge = None;
                        start = end;
                        if start >= n {
                            core::mem::swap(&mut order, &mut tmp);
                            start = 0;
                            width *= 2;
                        }
                    }
                    work = work.saturating_add(allowed - left);
                    if ids.len() < n || width < n {
                        self.tasks.push(Task::Sort {
                            entries,
                            indefinite,
                            base,
                            ids,
                            order,
                            tmp,
                            width,
                            start,
                            merge,
                            cmp,
                        });
                        continue;
                    }
                    if indefinite {
                        self.tasks.push(Task::Break);
                    }
                    self.tasks.push(Task::Sorted {
                        entries,
                        ids,
                        order,
                        next: 0,
                    });
                    let w = self.writer(out);
                    if indefinite {
                        w.push(0xbf);
                    } else {
                        write_head(w, 5, n as u64);
                    }
                }
                Task::Chunks { src, next, heads } => {
                    if next < src.len() {
                        let c = src.get(next);
                        self.tasks.push(Task::Chunks {
                            src,
                            next: next + 1,
                            heads,
                        });
                        self.tasks.push(Task::Payload(c));
                        if heads {
                            let major = if matches!(src, Src::Text(_)) { 3 } else { 2 };
                            write_head(self.writer(out), major, c.len() as u64);
                        }
                    }
                }
                Task::ChunkSum {
                    src,
                    major,
                    mut next,
                    mut sum,
                } => {
                    let stop = next.saturating_add(room.max(1)).min(src.len());
                    work = work.saturating_add(stop - next);
                    while next < stop {
                        sum += src.get(next).len() as u64;
                        next += 1;
                    }
                    if next < src.len() {
                        self.tasks.push(Task::ChunkSum {
                            src,
                            major,
                            next,
                            sum,
                        });
                    } else {
                        write_head(self.writer(out), major, sum);
                        self.tasks.push(Task::Chunks {
                            src,
                            next: 0,
                            heads: false,
                        });
                    }
                }
                Task::Bignum {
                    number,
                    src,
                    mut at,
                    mut zeros,
                    mut measure,
                    content,
                } => {
                    // Skip leading zeros, then measure the magnitude: at most
                    // `room` bytes or chunks per step.
                    let allowed = room.max(1);
                    let mut left = allowed;
                    while measure.is_none() && left > 0 {
                        if at.0 >= src.len() {
                            measure = Some((src.len(), 0, 0));
                            break;
                        }
                        let c = src.get(at.0);
                        let z = c[at.1..].iter().take(left).take_while(|&&b| b == 0).count();
                        at.1 += z;
                        zeros += z as u64;
                        left = left.saturating_sub(z.max(1));
                        if at.1 < c.len() && c[at.1] != 0 {
                            let tail = &c[at.1..];
                            let small = tail.iter().take(9).fold(0u64, |a, &b| (a << 8) | b as u64);
                            measure = Some((at.0 + 1, tail.len() as u64, small));
                        } else if at.1 >= c.len() {
                            at = (at.0 + 1, 0);
                        }
                    }
                    if let Some((mut next, mut len, mut small)) = measure {
                        while next < src.len() && left > 0 {
                            let c = src.get(next);
                            if len + c.len() as u64 <= 8 {
                                small = c.iter().fold(small, |a, &b| (a << 8) | b as u64);
                            }
                            len += c.len() as u64;
                            next += 1;
                            left -= 1;
                        }
                        measure = Some((next, len, small));
                        if next >= src.len() {
                            work = work.saturating_add(allowed - left);
                            let w = self.writer(out);
                            if len <= 8 {
                                write_head(w, if number == 2 { 0 } else { 1 }, small);
                            } else if zeros == 0 {
                                // Already preferred: written as it is,
                                // chunks kept.
                                write_head(w, 6, number);
                                self.tasks.push(Task::Item(content));
                            } else {
                                // Leading zeros dropped: one definite byte
                                // string (as the serde serializer writes it).
                                write_head(w, 6, number);
                                write_head(w, 2, len);
                                self.tasks.push(Task::Rest {
                                    src,
                                    at,
                                    heads: false,
                                });
                            }
                            continue;
                        }
                    }
                    work = work.saturating_add(allowed - left);
                    self.tasks.push(Task::Bignum {
                        number,
                        src,
                        at,
                        zeros,
                        measure,
                        content,
                    });
                }
                Task::Rest { src, at, heads } => {
                    if at.0 < src.len() {
                        let c = &src.get(at.0)[at.1..];
                        self.tasks.push(Task::Rest {
                            src,
                            at: (at.0 + 1, 0),
                            heads,
                        });
                        self.tasks.push(Task::Payload(c));
                        if heads {
                            write_head(self.writer(out), 2, c.len() as u64);
                        }
                    }
                }
                Task::Break => self.writer(out).push(0xff),
                Task::Item(v) => {
                    let mut tasks = core::mem::take(&mut self.tasks);
                    Self::item(opts, v, self.writer(out), &mut tasks);
                    self.tasks = tasks;
                }
            }
        }
    }

    /// Where writes go: the arena while a key is being captured.
    fn writer<'w>(&'w mut self, out: &'w mut Vec<u8>) -> &'w mut Vec<u8> {
        if self.caps.is_empty() {
            out
        } else {
            &mut self.arena
        }
    }

    /// An indefinite-length string (definite if the options ask), walked
    /// with a cursor.
    fn chunked(
        opts: &EncodeOptions,
        major: u8,
        src: Src<'a>,
        w: &mut Vec<u8>,
        tasks: &mut Vec<Task<'a>>,
    ) {
        if opts.definite {
            tasks.push(Task::ChunkSum {
                src,
                major,
                next: 0,
                sum: 0,
            });
        } else {
            w.push((major << 5) | 31);
            tasks.push(Task::Break);
            tasks.push(Task::Chunks {
                src,
                next: 0,
                heads: true,
            });
        }
    }

    fn item(opts: &EncodeOptions, v: &'a Value, w: &mut Vec<u8>, tasks: &mut Vec<Task<'a>>) {
        match v {
            Value::Unsigned(n) => write_head(w, 0, *n),
            Value::Negative(n) => write_head(w, 1, *n),
            Value::Bytes(b) => {
                write_head(w, 2, b.len() as u64);
                tasks.push(Task::Payload(b));
            }
            Value::Text(t) => {
                write_head(w, 3, t.len() as u64);
                tasks.push(Task::Payload(t.as_bytes()));
            }
            Value::IndefiniteBytes(chunks) => Self::chunked(opts, 2, Src::Bytes(chunks), w, tasks),
            Value::IndefiniteText(chunks) => Self::chunked(opts, 3, Src::Text(chunks), w, tasks),
            Value::Array(a) | Value::IndefiniteArray(a) => {
                let indefinite = matches!(v, Value::IndefiniteArray(_)) && !opts.definite;
                if indefinite {
                    w.push(0x9f);
                    tasks.push(Task::Break);
                } else {
                    write_head(w, 4, a.len() as u64);
                }
                tasks.push(Task::Items(a.iter()));
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                let indefinite = matches!(v, Value::IndefiniteMap(_)) && !opts.definite;
                if opts.key_order == KeyOrder::AsGiven || m.len() < 2 {
                    if indefinite {
                        w.push(0xbf);
                        tasks.push(Task::Break);
                    } else {
                        write_head(w, 5, m.len() as u64);
                    }
                    tasks.push(Task::Entries(m.iter()));
                } else {
                    tasks.push(Task::CaptureKeys {
                        entries: m,
                        next: 0,
                        indefinite,
                    });
                }
            }
            Value::Tag(t) => {
                if opts.preferred_bignums && (t.number == 2 || t.number == 3) {
                    let src = match &*t.content {
                        Value::Bytes(b) => Some(Src::One(b)),
                        Value::IndefiniteBytes(c) => Some(Src::Bytes(c)),
                        _ => None,
                    };
                    if let Some(src) = src {
                        tasks.push(Task::Bignum {
                            number: t.number,
                            src,
                            at: (0, 0),
                            zeros: 0,
                            measure: None,
                            content: &t.content,
                        });
                        return;
                    }
                }
                write_head(w, 6, t.number);
                tasks.push(Task::Item(&t.content));
            }
            Value::Bool(false) => w.push(0xf4),
            Value::Bool(true) => w.push(0xf5),
            Value::Null => w.push(0xf6),
            Value::Undefined => w.push(0xf7),
            Value::Simple(s) => {
                let n = s.get();
                if n < 24 {
                    w.push(0xe0 | n);
                } else {
                    w.push(0xf8);
                    w.push(n);
                }
            }
            Value::Float(f) => {
                write_float(w, *f, opts.canonical_nan);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;
    use crate::value::Map;

    /// v0 = null, vn = {0: 0, v(n-1): 0}: every level's second key holds the
    /// whole map below it.
    fn nested_keys(n: usize) -> Value {
        let mut v = Value::Null;
        for _ in 0..n {
            let mut m = Map::new();
            m.push(0, 0);
            m.push(v, 0);
            v = Value::Map(m);
        }
        v
    }

    /// Work on captured keys for the deterministic encodings of
    /// `nested_keys(n)`: (bytes copied or compared, rope pieces visited).
    fn work_for(n: usize) -> [(usize, usize); 2] {
        let v = nested_keys(n);
        [
            EncodeOptions::DETERMINISTIC,
            EncodeOptions::LENGTH_FIRST_DETERMINISTIC,
        ]
        .map(|opts| {
            work::reset();
            let out = opts.encode(&v);
            assert_eq!(out.len(), 4 * n + 1);
            work::get()
        })
    }

    /// Key encodings are written once and never copied into enclosing keys:
    /// the work per nesting level is bounded by a constant, so it grows
    /// linearly. (Copying each key into its enclosing capture, as an earlier
    /// version did, makes the bytes copied grow with n^2.)
    #[test]
    fn nested_key_work_is_linear() {
        const PER_LEVEL: usize = 10;
        for n in [1_000, 16_000] {
            for (bytes, pieces) in work_for(n) {
                assert!(bytes <= PER_LEVEL * n, "n = {n}: {bytes} bytes");
                assert!(pieces <= PER_LEVEL * n, "n = {n}: {pieces} pieces");
            }
        }
        // And the counters do see the work: the outermost key is copied out
        // in full.
        for (bytes, _) in work_for(1_000) {
            assert!(bytes >= 4 * 999);
        }
    }
}
