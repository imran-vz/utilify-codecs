//! Decoding (RFC 8949 §3, Appendix C) with well-formedness (Appendix F),
//! validity (§5.3) and serialization (§4.1, §4.2) checks.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use crate::encode::EncodeOptions;
use crate::error::{Error, ErrorKind};
use crate::float;
use crate::hash::{Keys, Sip};
use crate::strcheck::StrCheck;
use crate::tag::TagValidator;
use crate::tags;
use crate::value::{Array, Map, Simple, TaggedValue, Value};

/// The default nesting limit: arrays, maps and tags nested at most this
/// deep.
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// The default limit on the encoded size of one data item: 64 MiB.
pub const DEFAULT_MAX_ITEM_SIZE: usize = 64 * 1024 * 1024;

/// The default nesting limit for recursive consumers (the serde
/// `Deserializer`).
pub const DEFAULT_RECURSION_LIMIT: usize = 128;

/// Which serialization a decoder requires its input to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Conformance {
    /// Any well-formed encoding.
    Any,
    /// Preferred serialization (§4.1): shortest arguments, shortest exact
    /// floats, and bignums only for values outside the basic integer range,
    /// without leading zero bytes (§3.4.3). Indefinite lengths are allowed.
    Preferred,
    /// Core deterministic encoding (§4.2.1): preferred serialization, no
    /// indefinite lengths, map keys in bytewise lexicographic order of their
    /// encodings.
    CoreDeterministic,
    /// Length-first core deterministic encoding (§4.2.3): as
    /// `CoreDeterministic`, but shorter keys sort first.
    LengthFirstDeterministic,
}

/// How to decode: limits, validity checks and required serialization.
///
/// The same options drive every decoder: slices, CBOR sequences, `std::io`
/// and async readers, codecs and the serde `Deserializer`.
///
/// ```
/// use utilify_cbor::{DecodeOptions, Error, ErrorKind, Value};
///
/// // Duplicate keys are invalid (RFC 8949 §5.3.1) unless allowed.
/// let dup = [0xa2, 0x01, 0x02, 0x01, 0x03];
/// assert_eq!(DecodeOptions::STRICT.decode(&dup), Err(Error::new(ErrorKind::DuplicateMapKey, 3)));
/// assert!(DecodeOptions::LENIENT.decode(&dup).is_ok());
///
/// // Deterministic decoding rejects non-shortest arguments.
/// let long = [0x18, 0x01];
/// assert!(DecodeOptions::DETERMINISTIC.decode(&long).is_err());
/// assert_eq!(DecodeOptions::STRICT.decode(&long)?, Value::from(1));
/// # Ok::<(), Error>(())
/// ```
#[derive(Clone)]
pub struct DecodeOptions {
    max_depth: usize,
    max_item_size: usize,
    recursion_limit: usize,
    allow_duplicate_keys: bool,
    validate_tags: bool,
    conformance: Conformance,
    tag_validator: Option<Arc<dyn TagValidator>>,
    /// Compare bignum keys by numeric value even without tag validation
    /// (used by [`EncodeOptions::encode_checked`]).
    bignum_keys: bool,
}

impl fmt::Debug for DecodeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodeOptions")
            .field("max_depth", &self.max_depth)
            .field("max_item_size", &self.max_item_size)
            .field("recursion_limit", &self.recursion_limit)
            .field("allow_duplicate_keys", &self.allow_duplicate_keys)
            .field("validate_tags", &self.validate_tags)
            .field("conformance", &self.conformance)
            .field("tag_validator", &self.tag_validator.is_some())
            .finish()
    }
}

impl Default for DecodeOptions {
    fn default() -> Self {
        DecodeOptions::STRICT
    }
}

impl DecodeOptions {
    /// Well-formed and valid (§5.3): UTF-8 text, no duplicate map keys
    /// (bignums compared by value, see [`validate_tags`](Self::validate_tags)),
    /// and tag content valid for the tags defined in RFC 8949 §3.4 and
    /// RFC 8746 (see the crate documentation). Any serialization.
    pub const STRICT: DecodeOptions = DecodeOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        max_item_size: DEFAULT_MAX_ITEM_SIZE,
        recursion_limit: DEFAULT_RECURSION_LIMIT,
        allow_duplicate_keys: false,
        validate_tags: true,
        conformance: Conformance::Any,
        tag_validator: None,
        bignum_keys: false,
    };

    /// Well-formed with UTF-8 text; duplicate keys are kept and tag content
    /// is not checked.
    pub const LENIENT: DecodeOptions = DecodeOptions {
        allow_duplicate_keys: true,
        validate_tags: false,
        ..DecodeOptions::STRICT
    };

    /// [`STRICT`](Self::STRICT) plus core deterministic encoding (§4.2.1).
    pub const DETERMINISTIC: DecodeOptions = DecodeOptions {
        conformance: Conformance::CoreDeterministic,
        ..DecodeOptions::STRICT
    };

    /// Only the duplicate-key check, in the extended data model (used to
    /// check encoder output).
    pub(crate) const KEY_CHECK: DecodeOptions = DecodeOptions {
        max_depth: usize::MAX,
        max_item_size: usize::MAX,
        allow_duplicate_keys: false,
        validate_tags: false,
        bignum_keys: true,
        ..DecodeOptions::STRICT
    };

    /// Our own output, already in memory: no limits, no validity checks.
    pub(crate) const UNLIMITED: DecodeOptions = DecodeOptions {
        max_depth: usize::MAX,
        max_item_size: usize::MAX,
        ..DecodeOptions::LENIENT
    };

    /// The default, [`STRICT`](Self::STRICT).
    pub const fn new() -> Self {
        DecodeOptions::STRICT
    }

    /// Nesting limit for arrays, maps and tags (default
    /// [`DEFAULT_MAX_DEPTH`]). Decoding never recurses, so this bounds work,
    /// not stack use.
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Limit on the encoded size of one data item in bytes (default
    /// [`DEFAULT_MAX_ITEM_SIZE`]). Fails with [`ErrorKind::ItemTooLarge`].
    /// Readers check it before reading a string payload, so a hostile
    /// length head never allocates or waits for data.
    pub const fn max_item_size(mut self, bytes: usize) -> Self {
        self.max_item_size = bytes;
        self
    }

    /// Nesting limit for the serde `Deserializer`, which recurses as serde
    /// requires (default [`DEFAULT_RECURSION_LIMIT`], safe on a 512 KiB
    /// stack). The lower of this and [`max_depth`](Self::max_depth)
    /// applies there.
    pub const fn recursion_limit(mut self, depth: usize) -> Self {
        self.recursion_limit = depth;
        self
    }

    /// Accept maps with duplicate keys (keeping every entry).
    pub const fn allow_duplicate_keys(mut self, yes: bool) -> Self {
        self.allow_duplicate_keys = yes;
        self
    }

    /// Check tag content (§5.3.2) for the tags this crate knows.
    ///
    /// This also decides which data model map keys are compared in. With
    /// tag checks on, the decoder understands bignums, so keys are compared
    /// in the extended generic data model of §3.4.3, where a bignum equals
    /// the basic integer of the same value and leading zero bytes do not
    /// matter: `{1: 0, 2(h'01'): 1}` and `{2(h'01'): 0, 2(h'0001'): 1}`
    /// have duplicate keys. With tag checks off, keys are compared in the
    /// basic generic data model (§5.6.1), where those keys are distinct.
    pub const fn validate_tags(mut self, yes: bool) -> Self {
        self.validate_tags = yes;
        self
    }

    /// Adds an application tag check (a [`TagValidator`], such as a
    /// closure or a [`TagRegistry`](crate::TagRegistry)), run for every tag
    /// after the built-in ones (whether or not
    /// [`validate_tags`](Self::validate_tags) is on). Replaces any earlier
    /// one.
    ///
    /// ```
    /// use utilify_cbor::{DecodeOptions, ErrorKind, Value};
    ///
    /// // Tag 37 (UUID) must hold a 16-byte string.
    /// let opts = DecodeOptions::STRICT.tag_validator(|tag: u64, content: &Value| {
    ///     match (tag, content.as_bytes()) {
    ///         (37, Some(b)) if b.len() == 16 => Ok(()),
    ///         (37, _) => Err("expected 16 bytes"),
    ///         _ => Ok(()),
    ///     }
    /// });
    /// let e = opts.decode(&[0xd8, 0x25, 0x41, 0x00]).unwrap_err();
    /// assert!(matches!(e.kind(), ErrorKind::InvalidTagContent { tag: 37, .. }));
    /// ```
    #[must_use]
    pub fn tag_validator(mut self, check: impl TagValidator + 'static) -> Self {
        self.tag_validator = Some(Arc::new(check));
        self
    }

    /// Require a serialization.
    pub const fn require(mut self, conformance: Conformance) -> Self {
        self.conformance = conformance;
        self
    }

    /// The nesting limit.
    pub const fn depth_limit(&self) -> usize {
        self.max_depth
    }

    /// The item size limit.
    pub const fn item_size_limit(&self) -> usize {
        self.max_item_size
    }

    /// The serde recursion limit (already lowered to the nesting limit).
    pub const fn serde_depth_limit(&self) -> usize {
        if self.recursion_limit < self.max_depth {
            self.recursion_limit
        } else {
            self.max_depth
        }
    }

    /// The required serialization.
    pub const fn conformance(&self) -> Conformance {
        self.conformance
    }

    /// Whether these options check nothing beyond well-formedness, UTF-8
    /// and the limits (so the serde walker need not run the validator).
    pub(crate) fn checks_only_well_formedness(&self) -> bool {
        self.allow_duplicate_keys
            && !self.validate_tags
            && self.conformance == Conformance::Any
            && self.tag_validator.is_none()
    }

    /// Decodes exactly one data item; trailing bytes are an error.
    pub fn decode(&self, input: &[u8]) -> Result<Value, Error> {
        let (v, end) = self.decode_prefix(input)?;
        if end != input.len() {
            return Err(Error::at(ErrorKind::TrailingData, end));
        }
        Ok(v)
    }

    /// Decodes the data item at the start of `input` and returns it with the
    /// number of bytes it used.
    pub fn decode_prefix(&self, input: &[u8]) -> Result<(Value, usize), Error> {
        decode_at(input, self, 0)
    }

    /// Decodes a CBOR sequence (RFC 8742): zero or more data items back to
    /// back. The limits apply to each item.
    pub fn decode_sequence(&self, input: &[u8]) -> Result<Vec<Value>, Error> {
        let mut out = Vec::new();
        let mut m = Machine::new(self, 0);
        let mut pos = 0;
        while pos < input.len() {
            m.next_item(pos);
            let mut budget = usize::MAX;
            match m.step(input, self, &mut budget) {
                Ok(Step::Done(v, end)) => {
                    out.push(v);
                    pos = end;
                }
                Ok(Step::Pending) => return unreachable_frame(),
                Err(e) => {
                    m.into_junk().drop_all();
                    Junk::of(Value::Array(Array::from(out))).drop_all();
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    /// Checks that `input` holds exactly one data item these options accept,
    /// without keeping it.
    pub fn validate(&self, input: &[u8]) -> Result<(), Error> {
        self.decode(input).map(drop)
    }

    /// The options for data these options have already checked: limits
    /// only.
    pub(crate) fn prevalidated(&self) -> DecodeOptions {
        DecodeOptions {
            allow_duplicate_keys: true,
            validate_tags: false,
            conformance: Conformance::Any,
            tag_validator: None,
            bignum_keys: false,
            ..self.clone()
        }
    }

    fn preferred(&self) -> bool {
        self.conformance != Conformance::Any
    }

    /// Whether keys are compared in the extended generic data model of
    /// §3.4.3, where a bignum equals the basic integer of the same value.
    fn numeric_bignums(&self) -> bool {
        self.validate_tags || self.bignum_keys
    }

    fn deterministic(&self) -> bool {
        matches!(
            self.conformance,
            Conformance::CoreDeterministic | Conformance::LengthFirstDeterministic
        )
    }
}

/// Decodes one data item with [`DecodeOptions::STRICT`].
///
/// ```
/// use utilify_cbor::{decode, Error, ErrorKind};
///
/// assert_eq!(decode(&[0x18, 0x64])?.as_integer(), Some(100));
/// assert_eq!(decode(&[0x82, 0x01]), Err(Error::new(ErrorKind::UnexpectedEof, 0)));
/// # Ok::<(), Error>(())
/// ```
pub fn decode(input: &[u8]) -> Result<Value, Error> {
    DecodeOptions::STRICT.decode(input)
}

/// Checks that `input` is exactly one well-formed data item (Appendix F),
/// ignoring validity (UTF-8 is still checked) and limits.
pub fn check_well_formed(input: &[u8]) -> Result<(), Error> {
    DecodeOptions::UNLIMITED.decode(input).map(drop)
}

/// Decodes our own encoding without limits or checks (used by `Clone`).
pub(crate) fn decode_lossless(bytes: &[u8]) -> Value {
    match DecodeOptions::UNLIMITED.decode(bytes) {
        Ok(v) => v,
        Err(_) => {
            debug_assert!(false, "lossless re-decode failed");
            Value::Null
        }
    }
}

pub(crate) fn clone_via_encoding(v: &Value) -> Value {
    let bytes = EncodeOptions::LOSSLESS.encode(v);
    decode_lossless(&bytes)
}

// ------------------------------------------------------------------ core

/// A 128-bit keyed digest of a data item in the generic data model
/// (§5.6.1): equal items have equal digests regardless of length encoding,
/// float width or map order. Built bottom-up, so finding duplicate keys is
/// linear in the input however deeply keys nest.
struct Dig(Sip, Sip);

impl Dig {
    fn new(seeds: &Keys, kind: u8) -> Dig {
        let (a, b) = seeds.pair();
        let mut d = Dig(a, b);
        d.u8(kind);
        d
    }
    fn u8(&mut self, x: u8) {
        self.0.write(&[x]);
        self.1.write(&[x]);
    }
    fn u64(&mut self, x: u64) {
        self.0.write(&x.to_le_bytes());
        self.1.write(&x.to_le_bytes());
    }
    fn u128(&mut self, x: u128) {
        self.0.write(&x.to_le_bytes());
        self.1.write(&x.to_le_bytes());
    }
    fn finish(&self) -> u128 {
        ((self.0.finish() as u128) << 64) | self.1.finish() as u128
    }
}

/// The digest of an item without children (anything but arrays, maps and
/// tags).
fn leaf_digest(seeds: &Keys, v: &Value) -> u128 {
    let mut d;
    match v {
        Value::Unsigned(n) => {
            d = Dig::new(seeds, 0);
            d.u64(*n);
        }
        Value::Negative(n) => {
            d = Dig::new(seeds, 1);
            d.u64(*n);
        }
        // Strings: as the decoder hashes them, piece by piece.
        Value::Bytes(_) | Value::IndefiniteBytes(_) | Value::Text(_) | Value::IndefiniteText(_) => {
            let kind = if matches!(v, Value::Bytes(_) | Value::IndefiniteBytes(_)) {
                2
            } else {
                3
            };
            let mut s = StrDig::new(seeds, kind);
            match v {
                Value::Bytes(b) => s.feed(b),
                Value::Text(t) => s.feed(t.as_bytes()),
                Value::IndefiniteBytes(c) => c.iter().for_each(|x| s.feed(x)),
                Value::IndefiniteText(c) => c.iter().for_each(|x| s.feed(x.as_bytes())),
                _ => {}
            }
            return s.finish();
        }
        Value::Bool(b) => {
            d = Dig::new(seeds, 7);
            d.u8(20 + *b as u8);
        }
        Value::Null => {
            d = Dig::new(seeds, 7);
            d.u8(22);
        }
        Value::Undefined => {
            d = Dig::new(seeds, 7);
            d.u8(23);
        }
        Value::Simple(s) => {
            d = Dig::new(seeds, 7);
            d.u8(s.get());
        }
        Value::Float(f) => {
            d = Dig::new(seeds, 8);
            // -0.0 equals 0.0; NaNs are equal when their (zero-extended)
            // significands are.
            let bits = if *f == 0.0 {
                0
            } else if f.is_nan() {
                f.to_bits() & 0x7fff_ffff_ffff_ffff
            } else {
                f.to_bits()
            };
            d.u64(bits);
        }
        Value::Array(_)
        | Value::IndefiniteArray(_)
        | Value::Map(_)
        | Value::IndefiniteMap(_)
        | Value::Tag(_) => {
            d = Dig::new(seeds, 9);
        }
    }
    d.finish()
}

enum Frame {
    Array {
        items: Vec<Value>,
        remaining: u64,
        indefinite: bool,
        offset: usize,
        dig: Option<Dig>,
    },
    Map {
        entries: Vec<(Value, Value)>,
        key: Option<Value>,
        remaining: u64,
        indefinite: bool,
        offset: usize,
        /// Input range of the previous key (deterministic order check).
        prev_key: Option<(usize, usize)>,
        /// Digests of the keys seen so far (duplicate check).
        seen: BTreeSet<u128>,
        /// Digest of the pending key.
        key_digest: u128,
        /// Order-independent sum of the entries' digests.
        sum: u128,
    },
    Tag {
        number: u64,
        offset: usize,
    },
    /// An indefinite-length string (not a nesting level).
    Chunks {
        major: u8,
        offset: usize,
        bytes: Vec<Vec<u8>>,
        texts: Vec<String>,
        dig: Option<StrDig>,
        big: Option<BigAcc>,
        check: Option<Box<StrCheck>>,
        len: u64,
    },
}

impl Frame {
    fn offset(&self) -> usize {
        match *self {
            Frame::Array { offset, .. }
            | Frame::Map { offset, .. }
            | Frame::Tag { offset, .. }
            | Frame::Chunks { offset, .. } => offset,
        }
    }
}

/// An argument (§3): `None` for indefinite length (additional info 31).
struct Head {
    major: u8,
    ai: u8,
    arg: Option<u64>,
}

/// A data item's bytes being hashed: kind, then the bytes, then the
/// length (so pieces can be fed as they arrive).
struct StrDig {
    dig: Dig,
    len: u64,
}

impl StrDig {
    /// Major type 2 or 3.
    fn new(seeds: &Keys, kind: u8) -> StrDig {
        StrDig {
            dig: Dig::new(seeds, kind),
            len: 0,
        }
    }
    fn feed(&mut self, b: &[u8]) {
        self.dig.0.write(b);
        self.dig.1.write(b);
        self.len += b.len() as u64;
    }
    fn finish(mut self) -> u128 {
        self.dig.u64(self.len);
        self.dig.finish()
    }
}

/// The magnitude of a bignum being read: leading zero bytes skipped, the
/// rest hashed, the first eight bytes kept (for the basic-integer case).
struct BigAcc {
    nonzero: bool,
    mag: Option<StrDig>,
    mag_len: u64,
    small: u64,
    total: u64,
    first: Option<u8>,
}

impl BigAcc {
    fn new(seeds: Option<&Keys>) -> BigAcc {
        BigAcc {
            nonzero: false,
            mag: seeds.map(|s| StrDig::new(s, 2)),
            mag_len: 0,
            small: 0,
            total: 0,
            first: None,
        }
    }
    fn feed(&mut self, mut b: &[u8]) {
        self.total += b.len() as u64;
        if self.first.is_none() {
            self.first = b.first().copied();
        }
        if !self.nonzero {
            let z = b.iter().take_while(|&&x| x == 0).count();
            b = &b[z..];
            if b.is_empty() {
                return;
            }
            self.nonzero = true;
        }
        if let Some(m) = self.mag.as_mut() {
            m.feed(b);
        }
        for &x in b.iter().take(8usize.saturating_sub(self.mag_len as usize)) {
            self.small = (self.small << 8) | x as u64;
        }
        self.mag_len += b.len() as u64;
    }
    /// The digest in the extended generic data model (§3.4.3): the basic
    /// integer of the same value when there is one.
    fn digest(self, seeds: &Keys, number: u64) -> u128 {
        if self.mag_len <= 8 {
            let mut d = Dig::new(seeds, if number == 2 { 0 } else { 1 });
            d.u64(self.small);
            return d.finish();
        }
        let inner = match self.mag {
            Some(m) => m.finish(),
            None => 0,
        };
        let mut d = Dig::new(seeds, 6);
        d.u64(number);
        d.u128(inner);
        d.finish()
    }
}

/// A definite-length string (or chunk) being copied in pieces.
struct Partial {
    major: u8,
    /// Offset of its head (for errors).
    offset: usize,
    /// Input range still to copy.
    from: usize,
    to: usize,
    bytes: Vec<u8>,
    text: String,
    dig: Option<StrDig>,
    big: Option<BigAcc>,
    /// The content check of the tag around it, fed as it is copied.
    check: Option<Box<StrCheck>>,
    /// A chunk of the indefinite-length string on top of the stack.
    chunk: bool,
}

/// A completed item waiting to be attached to its parent.
struct Done {
    value: Value,
    digest: u128,
    /// Where it started.
    start: usize,
    /// For a byte string under tag 2 or 3: its bignum magnitude.
    big: Option<BigAcc>,
    /// For a string: its length in bytes, and the result of the content
    /// check of the tag around it.
    len: u64,
    check: Option<Box<StrCheck>>,
}

/// A deterministic key-order check in progress (§4.2.1, §4.2.3): the
/// previous and the new key's input ranges, compared a piece at a time.
struct KeyOrderCheck {
    prev: (usize, usize),
    cur: (usize, usize),
    /// Bytes compared so far.
    at: usize,
    /// The key, attached once the check passes.
    done: Done,
}

/// Tags 40 and 1040 (RFC 8746 §3.1) being checked a piece at a time:
/// dimensions, then the element count.
struct TagWork {
    number: u64,
    offset: usize,
    content: Value,
    digest: u128,
    /// Dimensions checked so far and their product (`None` past `u128`).
    dims: usize,
    product: Option<u128>,
    /// Chunks of a typed array counted so far and their length.
    chunks: usize,
    bytes: u128,
}

/// How much input is copied or scanned per unit of work.
const PIECE: usize = 4096;

/// The decoder: a resumable state machine over the bytes of one input.
/// [`step`](Self::step) does about `budget` units of work and keeps its
/// state, so async readers can build values cooperatively; slice decoding
/// runs it with an unlimited budget. It never recurses.
pub(crate) struct Machine {
    pos: usize,
    /// Where the current top-level item started (size limit).
    item_start: usize,
    /// Hash keys for the data-model digests used to find duplicate map keys
    /// (absent when duplicates are allowed).
    seeds: Option<Keys>,
    stack: Vec<Frame>,
    /// Arrays, maps and tags on the stack.
    depth: usize,
    partial: Option<Partial>,
    pending: Option<Done>,
    keycheck: Option<KeyOrderCheck>,
    /// The key in `pending` has passed the order check.
    key_ordered: bool,
    tagwork: Option<TagWork>,
    /// Values rejected by a check, dismantled with the rest after the error.
    rejected: Vec<Value>,
    /// Key digest sets of finished maps, freed a node at a time.
    retired: Vec<alloc::collections::btree_set::IntoIter<u128>>,
    /// The item, held until the retired sets are freed.
    finished: Option<(Value, usize)>,
    started: bool,
}

/// The result of a [`Machine::step`].
pub(crate) enum Step {
    /// More work to do.
    Pending,
    /// The item, and the offset after it.
    Done(Value, usize),
}

impl Machine {
    /// A machine decoding the item at `pos`.
    pub(crate) fn new(opts: &DecodeOptions, pos: usize) -> Machine {
        Machine {
            pos,
            item_start: pos,
            seeds: (!opts.allow_duplicate_keys).then(Keys::new),
            stack: Vec::new(),
            depth: 0,
            partial: None,
            pending: None,
            keycheck: None,
            key_ordered: false,
            tagwork: None,
            rejected: Vec::new(),
            retired: Vec::new(),
            finished: None,
            started: false,
        }
    }

    /// Restarts at `pos` for the next item (keeping the hash keys).
    pub(crate) fn next_item(&mut self, pos: usize) {
        self.pos = pos;
        self.item_start = pos;
        self.started = false;
    }

    /// The values held by the machine, for dismantling after an error, in
    /// O(1) (the frames are taken apart by the [`Junk`]).
    pub(crate) fn into_junk(self) -> Junk {
        let mut values = self.rejected;
        if let Some(d) = self.pending {
            values.push(d.value);
        }
        if let Some(k) = self.keycheck {
            values.push(k.done.value);
        }
        if let Some(t) = self.tagwork {
            values.push(t.content);
        }
        if let Some((v, _)) = self.finished {
            values.push(v);
        }
        Junk {
            frames: self.stack.into_iter(),
            values,
            iters: self.retired.into_iter().map(JunkIter::Seen).collect(),
        }
    }

    fn eof(&self, offset: usize) -> Error {
        Error::at(ErrorKind::UnexpectedEof, offset)
    }

    /// Keeps a finished map's key digests to be freed in bounded steps
    /// (returns `None`, for use in a `Done` literal).
    fn retire(&mut self, seen: BTreeSet<u128>) -> Option<BigAcc> {
        if !seen.is_empty() {
            self.retired.push(seen.into_iter());
        }
        None
    }

    fn check_size_at(&self, pos: usize, opts: &DecodeOptions) -> Result<(), Error> {
        if pos - self.item_start > opts.max_item_size {
            return Err(Error::at(
                ErrorKind::ItemTooLarge {
                    limit: opts.max_item_size,
                },
                self.item_start,
            ));
        }
        Ok(())
    }

    fn container_digest(&self, kind: u8, len: usize, acc: Option<Dig>, sum: u128) -> u128 {
        let Some(seeds) = &self.seeds else { return 0 };
        let mut d = acc.unwrap_or_else(|| Dig::new(seeds, kind));
        d.u64(len as u64);
        d.u128(sum);
        d.finish()
    }

    fn read_head(&mut self, input: &[u8], opts: &DecodeOptions) -> Result<Head, Error> {
        let offset = self.pos;
        let Some(&ib) = input.get(self.pos) else {
            return Err(self.eof(offset));
        };
        self.pos += 1;
        let major = ib >> 5;
        let ai = ib & 0x1f;
        let arg = match ai {
            0..=23 => Some(ai as u64),
            24..=27 => {
                let n = 1usize << (ai - 24);
                let Some(bytes) = input.get(self.pos..self.pos + n) else {
                    return Err(self.eof(offset));
                };
                self.pos += n;
                let v = bytes.iter().fold(0u64, |a, &b| (a << 8) | b as u64);
                if opts.preferred() && major != 7 {
                    let short = match ai {
                        24 => v < 24,
                        25 => v <= 0xff,
                        26 => v <= 0xffff,
                        _ => v <= 0xffff_ffff,
                    };
                    if short {
                        return Err(Error::at(
                            ErrorKind::NotPreferred {
                                reason: "argument not in its shortest form",
                            },
                            offset,
                        ));
                    }
                }
                Some(v)
            }
            28..=30 => {
                return Err(Error::at(
                    ErrorKind::ReservedAdditionalInfo { byte: ib },
                    offset,
                ));
            }
            _ => {
                if matches!(major, 0 | 1 | 6) {
                    return Err(Error::at(
                        ErrorKind::InvalidIndefiniteLength { major },
                        offset,
                    ));
                }
                if opts.deterministic() && major != 7 {
                    return Err(Error::at(
                        ErrorKind::NotPreferred {
                            reason: "indefinite length",
                        },
                        offset,
                    ));
                }
                None
            }
        };
        self.check_size_at(self.pos, opts)?;
        Ok(Head { major, ai, arg })
    }

    fn push_frame(&mut self, frame: Frame, opts: &DecodeOptions) -> Result<(), Error> {
        if !matches!(frame, Frame::Chunks { .. }) {
            if self.depth >= opts.max_depth {
                return Err(Error::at(
                    ErrorKind::DepthLimitExceeded {
                        limit: opts.max_depth,
                    },
                    frame.offset(),
                ));
            }
            self.depth += 1;
        }
        self.stack.push(frame);
        Ok(())
    }

    fn pop_frame(&mut self) -> Option<Frame> {
        let f = self.stack.pop()?;
        if !matches!(f, Frame::Chunks { .. }) {
            self.depth -= 1;
        }
        Some(f)
    }

    /// Whether a byte string at this point is the content of a bignum.
    fn under_bignum(&self) -> bool {
        matches!(self.stack.last(), Some(Frame::Tag { number: 2 | 3, .. }))
    }

    /// The content check for a string directly inside a tag, when tags are
    /// checked.
    fn tag_check(&self, opts: &DecodeOptions, major: u8) -> Option<Box<StrCheck>> {
        match self.stack.last() {
            Some(Frame::Tag { number, .. }) if opts.validate_tags => {
                StrCheck::for_tag(*number, major, opts.max_depth).map(Box::new)
            }
            _ => None,
        }
    }

    /// Starts a definite-length string (or chunk) of `len` bytes whose head
    /// is at `offset`.
    fn start_string(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        major: u8,
        len: u64,
        offset: usize,
        chunk: bool,
    ) -> Result<(), Error> {
        let avail = (input.len() - self.pos) as u64;
        if len > avail {
            return Err(self.eof(offset));
        }
        let len = len as usize;
        self.check_size_at(self.pos + len, opts)?;
        let big =
            (major == 2 && !chunk && self.under_bignum()).then(|| BigAcc::new(self.seeds.as_ref()));
        let check = if chunk {
            None
        } else {
            self.tag_check(opts, major)
        };
        let first = len.min(PIECE * 16);
        self.partial = Some(Partial {
            major,
            offset,
            from: self.pos,
            to: self.pos + len,
            bytes: if major == 2 {
                Vec::with_capacity(first)
            } else {
                Vec::new()
            },
            text: if major == 3 {
                String::with_capacity(first)
            } else {
                String::new()
            },
            dig: if chunk {
                None
            } else {
                self.seeds.as_ref().map(|s| StrDig::new(s, major))
            },
            big,
            check,
            chunk,
        });
        self.pos += len;
        Ok(())
    }

    /// Copies (and checks) up to `n` bytes of the partial string; returns
    /// the work done.
    fn copy_piece(&mut self, input: &[u8], n: usize) -> Result<usize, Error> {
        let Some(p) = self.partial.as_mut() else {
            return Ok(0);
        };
        let mut end = (p.from + n.max(4)).min(p.to);
        let piece = &input[p.from..end];
        let piece = if p.major == 3 {
            match core::str::from_utf8(piece) {
                Ok(s) => {
                    p.text.push_str(s);
                    piece
                }
                Err(e) if e.error_len().is_none() && end < p.to => {
                    // A character continues in the next piece.
                    let valid = e.valid_up_to();
                    end = p.from + valid;
                    let s = core::str::from_utf8(&piece[..valid]).unwrap_or_default();
                    p.text.push_str(s);
                    &piece[..valid]
                }
                Err(_) => return Err(Error::at(ErrorKind::InvalidUtf8, p.offset)),
            }
        } else {
            p.bytes.extend_from_slice(piece);
            piece
        };
        if p.chunk {
            // Fed to the indefinite-length string as it is copied.
            if let Some(Frame::Chunks {
                dig,
                big,
                check,
                len,
                ..
            }) = self.stack.last_mut()
            {
                if let Some(d) = dig.as_mut() {
                    d.feed(piece);
                }
                if let Some(b) = big.as_mut() {
                    b.feed(piece);
                }
                if let Some(c) = check.as_mut() {
                    c.feed(piece, None);
                }
                *len += piece.len() as u64;
            }
        } else {
            if let Some(d) = p.dig.as_mut() {
                d.feed(piece);
            }
            if let Some(b) = p.big.as_mut() {
                b.feed(piece);
            }
            if let Some(c) = p.check.as_mut() {
                let all = if p.major == 2 {
                    Some(&p.bytes[..])
                } else {
                    None
                };
                c.feed(piece, all);
            }
        }
        let done = end - p.from;
        p.from = end;
        Ok(done.max(1))
    }

    /// Finishes the partial string: a value to attach, or a chunk added to
    /// the indefinite-length string on top of the stack.
    fn finish_string(&mut self, p: Partial) -> Option<Done> {
        if p.chunk {
            if let Some(Frame::Chunks { bytes, texts, .. }) = self.stack.last_mut() {
                if p.major == 2 {
                    bytes.push(p.bytes);
                } else {
                    texts.push(p.text);
                }
            }
            return None;
        }
        let digest = p.dig.map_or(0, StrDig::finish);
        let len = if p.major == 2 {
            p.bytes.len() as u64
        } else {
            p.text.len() as u64
        };
        let value = if p.major == 2 {
            Value::Bytes(p.bytes)
        } else {
            Value::Text(p.text)
        };
        Some(Done {
            value,
            digest,
            start: p.offset,
            big: p.big,
            len,
            check: p.check,
        })
    }

    /// Runs about `budget` units of work on `input` (one unit per head or
    /// attachment, one per byte copied); `budget` is decremented.
    pub(crate) fn step(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        budget: &mut usize,
    ) -> Result<Step, Error> {
        if !self.started {
            self.started = true;
            self.item_start = self.pos;
        }
        loop {
            if *budget == 0 {
                return Ok(Step::Pending);
            }
            if let Some(it) = self.retired.last_mut() {
                // One node or entry per unit.
                let n = (*budget).min(PIECE);
                *budget -= n;
                let drained = it.by_ref().take(n).count();
                if drained < n {
                    self.retired.pop();
                }
                continue;
            }
            if let Some((v, end)) = self.finished.take() {
                return Ok(Step::Done(v, end));
            }
            if self.keycheck.is_some() {
                self.key_order_step(input, opts, budget)?;
                continue;
            }
            if self.tagwork.is_some() {
                self.tag_work_step(opts, budget)?;
                continue;
            }
            if self.partial.is_some() {
                let n = self.copy_piece(input, (*budget).min(PIECE * 16))?;
                *budget = budget.saturating_sub(n);
                let complete = self.partial.as_ref().is_some_and(|p| p.from == p.to);
                if complete {
                    if let Some(p) = self.partial.take() {
                        self.pending = self.finish_string(p);
                    }
                }
                continue;
            }
            *budget -= 1;
            // A tag-24 check with closures left over finishes first.
            if let Some(d) = self.pending.as_mut() {
                if let Some(c) = d.check.as_mut() {
                    if c.needs_work() {
                        let n = (*budget).min(PIECE);
                        *budget -= n;
                        let all = match &d.value {
                            Value::Bytes(b) => Some(&b[..]),
                            _ => None,
                        };
                        c.work(n, all);
                        continue;
                    }
                }
            }
            if let Some(done) = self.pending.take() {
                if let Some(v) = self.attach(done, opts)? {
                    if self.retired.is_empty() {
                        return Ok(Step::Done(v, self.pos));
                    }
                    self.finished = Some((v, self.pos));
                }
                continue;
            }
            self.head_step(input, opts)?;
        }
    }

    /// Reads the next head and starts or completes an item.
    fn head_step(&mut self, input: &[u8], opts: &DecodeOptions) -> Result<(), Error> {
        let offset = self.pos;
        let Some(&ib) = input.get(offset) else {
            let at = self.stack.last().map_or(offset, Frame::offset);
            return Err(self.eof(at));
        };
        let in_chunks = match self.stack.last() {
            Some(Frame::Chunks { major, .. }) => Some(*major),
            _ => None,
        };
        if ib == 0xff {
            self.pos += 1;
            self.check_size_at(self.pos, opts)?;
            let done = match self.pop_frame() {
                Some(Frame::Chunks {
                    major,
                    offset,
                    bytes,
                    texts,
                    dig,
                    big,
                    check,
                    len,
                }) => Done {
                    value: if major == 2 {
                        Value::IndefiniteBytes(bytes)
                    } else {
                        Value::IndefiniteText(texts)
                    },
                    digest: dig.map_or(0, StrDig::finish),
                    start: offset,
                    big,
                    len,
                    check,
                },
                Some(Frame::Array {
                    items,
                    indefinite: true,
                    offset,
                    dig,
                    ..
                }) => Done {
                    digest: self.container_digest(4, items.len(), dig, 0),
                    value: Value::IndefiniteArray(Array::from(items)),
                    start: offset,
                    big: None,
                    len: 0,
                    check: None,
                },
                Some(Frame::Map {
                    entries,
                    key: None,
                    indefinite: true,
                    offset,
                    sum,
                    seen,
                    ..
                }) => Done {
                    big: self.retire(seen),
                    digest: self.container_digest(5, entries.len(), None, sum),
                    value: Value::IndefiniteMap(Map::from(entries)),
                    start: offset,
                    len: 0,
                    check: None,
                },
                Some(
                    f @ Frame::Map {
                        key: Some(_),
                        indefinite: true,
                        ..
                    },
                ) => {
                    self.restore(f);
                    return Err(Error::at(ErrorKind::MissingMapValue, offset));
                }
                Some(f) => {
                    self.restore(f);
                    return Err(Error::at(ErrorKind::UnexpectedBreak, offset));
                }
                None => return Err(Error::at(ErrorKind::UnexpectedBreak, offset)),
            };
            self.pending = Some(done);
            return Ok(());
        }
        if let Some(major) = in_chunks {
            if ib >> 5 != major || ib & 0x1f == 31 {
                return Err(Error::at(ErrorKind::InvalidChunk, offset));
            }
            let h = self.read_head(input, opts)?;
            return self.start_string(input, opts, major, h.arg.unwrap_or(0), offset, true);
        }
        let h = self.read_head(input, opts)?;
        let leaf = match h.major {
            0 => Value::Unsigned(h.arg.unwrap_or(0)),
            1 => Value::Negative(h.arg.unwrap_or(0)),
            2 | 3 => {
                return match h.arg {
                    Some(len) => self.start_string(input, opts, h.major, len, offset, false),
                    None => {
                        let big = (h.major == 2 && self.under_bignum())
                            .then(|| BigAcc::new(self.seeds.as_ref()));
                        let dig = self.seeds.as_ref().map(|s| StrDig::new(s, h.major));
                        let check = self.tag_check(opts, h.major);
                        self.push_frame(
                            Frame::Chunks {
                                major: h.major,
                                offset,
                                bytes: Vec::new(),
                                texts: Vec::new(),
                                dig,
                                big,
                                check,
                                len: 0,
                            },
                            opts,
                        )
                    }
                };
            }
            4 => {
                // No capacity from the header: a hostile length would
                // reserve memory at every nesting level before any child is
                // read. Vectors grow as children arrive.
                let dig = self.seeds.as_ref().map(|s| Dig::new(s, 4));
                self.push_frame(
                    Frame::Array {
                        items: Vec::new(),
                        remaining: h.arg.unwrap_or(0),
                        indefinite: h.arg.is_none(),
                        offset,
                        dig,
                    },
                    opts,
                )?;
                if h.arg != Some(0) {
                    return Ok(());
                }
                let Some(Frame::Array { dig, .. }) = self.pop_frame() else {
                    return unreachable_frame();
                };
                self.pending = Some(Done {
                    digest: self.container_digest(4, 0, dig, 0),
                    value: Value::Array(Array::new()),
                    start: offset,
                    big: None,
                    len: 0,
                    check: None,
                });
                return Ok(());
            }
            5 => {
                self.push_frame(
                    Frame::Map {
                        entries: Vec::new(),
                        key: None,
                        remaining: h.arg.unwrap_or(0),
                        indefinite: h.arg.is_none(),
                        offset,
                        prev_key: None,
                        seen: BTreeSet::new(),
                        key_digest: 0,
                        sum: 0,
                    },
                    opts,
                )?;
                if h.arg != Some(0) {
                    return Ok(());
                }
                self.pop_frame();
                self.pending = Some(Done {
                    digest: self.container_digest(5, 0, None, 0),
                    value: Value::Map(Map::new()),
                    start: offset,
                    big: None,
                    len: 0,
                    check: None,
                });
                return Ok(());
            }
            6 => {
                return self.push_frame(
                    Frame::Tag {
                        number: h.arg.unwrap_or(0),
                        offset,
                    },
                    opts,
                );
            }
            _ => self.major7(h, offset, opts)?,
        };
        let digest = match &self.seeds {
            Some(seeds) => leaf_digest(seeds, &leaf),
            None => 0,
        };
        self.pending = Some(Done {
            value: leaf,
            digest,
            start: offset,
            big: None,
            len: 0,
            check: None,
        });
        Ok(())
    }

    /// Puts a frame back after an error (so its values are dismantled with
    /// the rest).
    fn restore(&mut self, f: Frame) {
        if !matches!(f, Frame::Chunks { .. }) {
            self.depth += 1;
        }
        self.stack.push(f);
    }

    /// Attaches a completed item to its parent (one level). Returns the
    /// top-level item when it is complete.
    fn attach(&mut self, done: Done, opts: &DecodeOptions) -> Result<Option<Value>, Error> {
        // A key of a deterministic map: its order against the previous key
        // is checked first, a piece at a time.
        if opts.deterministic() && !self.key_ordered {
            if let Some(Frame::Map {
                key: None,
                prev_key: Some(prev),
                ..
            }) = self.stack.last()
            {
                self.keycheck = Some(KeyOrderCheck {
                    prev: *prev,
                    cur: (done.start, self.pos),
                    at: 0,
                    done,
                });
                return Ok(None);
            }
        }
        self.key_ordered = false;
        let Done {
            value,
            digest,
            start,
            big,
            len,
            check,
        } = done;
        let Some(top) = self.stack.last_mut() else {
            return Ok(Some(value));
        };
        match top {
            Frame::Array {
                items,
                remaining,
                indefinite,
                dig,
                ..
            } => {
                items.push(value);
                if let Some(d) = dig {
                    d.u128(digest);
                }
                if !*indefinite {
                    *remaining -= 1;
                    if *remaining == 0 {
                        let Some(Frame::Array {
                            items, offset, dig, ..
                        }) = self.pop_frame()
                        else {
                            return unreachable_frame();
                        };
                        self.pending = Some(Done {
                            digest: self.container_digest(4, items.len(), dig, 0),
                            value: Value::Array(Array::from(items)),
                            start: offset,
                            big: None,
                            len: 0,
                            check: None,
                        });
                    }
                }
            }
            Frame::Map {
                entries,
                key,
                remaining,
                indefinite,
                prev_key,
                seen,
                key_digest,
                sum,
                ..
            } => match key.take() {
                None => {
                    let end = self.pos;
                    if opts.deterministic() {
                        // (The order was checked by `key_order_step`.)
                        *prev_key = Some((start, end));
                    }
                    let duplicate = self.seeds.is_some() && !seen.insert(digest);
                    *key = Some(value);
                    *key_digest = digest;
                    if duplicate {
                        return Err(Error::at(ErrorKind::DuplicateMapKey, start));
                    }
                }
                Some(k) => {
                    entries.push((k, value));
                    if let Some(seeds) = &self.seeds {
                        let mut d = Dig::new(seeds, 10);
                        d.u128(*key_digest);
                        d.u128(digest);
                        *sum = sum.wrapping_add(d.finish());
                    }
                    if !*indefinite {
                        *remaining -= 1;
                        if *remaining == 0 {
                            let Some(Frame::Map {
                                entries,
                                offset,
                                sum,
                                seen,
                                ..
                            }) = self.pop_frame()
                            else {
                                return unreachable_frame();
                            };
                            let _ = self.retire(seen);
                            self.pending = Some(Done {
                                digest: self.container_digest(5, entries.len(), None, sum),
                                value: Value::Map(Map::from(entries)),
                                start: offset,
                                big: None,
                                len: 0,
                                check: None,
                            });
                        }
                    }
                }
            },
            Frame::Tag { .. } => {
                let Some(Frame::Tag { number, offset }) = self.pop_frame() else {
                    return unreachable_frame();
                };
                if let Err(e) = self.check_bignum(number, big.as_ref(), offset, opts) {
                    self.rejected.push(value);
                    return Err(e);
                }
                let check = check.map(|c| c.finish());
                self.finish_tag(number, value, offset, digest, big, len, check, opts)?;
            }
            Frame::Chunks { .. } => return unreachable_frame(),
        }
        Ok(None)
    }

    /// Preferred-serialization checks of bignums (§3.4.3), from what was
    /// gathered while the magnitude was read.
    fn check_bignum(
        &self,
        number: u64,
        big: Option<&BigAcc>,
        offset: usize,
        opts: &DecodeOptions,
    ) -> Result<(), Error> {
        if !(opts.preferred() && (number == 2 || number == 3)) {
            return Ok(());
        }
        let Some(big) = big else {
            return Ok(());
        };
        if big.first == Some(0) {
            return Err(Error::at(
                ErrorKind::NotPreferred {
                    reason: "bignum with leading zero bytes",
                },
                offset,
            ));
        }
        if big.total <= 8 {
            return Err(Error::at(
                ErrorKind::NotPreferred {
                    reason: "bignum that fits a basic integer",
                },
                offset,
            ));
        }
        Ok(())
    }

    /// Validates a tag's content and makes the tag the pending item.
    #[allow(clippy::too_many_arguments)]
    fn finish_tag(
        &mut self,
        number: u64,
        content: Value,
        offset: usize,
        digest: u128,
        big: Option<BigAcc>,
        len: u64,
        check: Option<Result<(), &'static str>>,
        opts: &DecodeOptions,
    ) -> Result<(), Error> {
        if opts.validate_tags {
            match tags::validate(number, &content, len, check) {
                Ok(tags::Verdict::Valid) => {}
                Ok(tags::Verdict::Steps) => {
                    self.tagwork = Some(TagWork {
                        number,
                        offset,
                        content,
                        digest,
                        dims: 0,
                        product: Some(1),
                        chunks: 0,
                        bytes: 0,
                    });
                    return Ok(());
                }
                Err(reason) => {
                    self.rejected.push(content);
                    return Err(tag_error(number, reason, offset));
                }
            }
        }
        self.complete_tag(number, content, offset, digest, big, opts)
    }

    /// Runs the application's check and makes the tag the pending item.
    fn complete_tag(
        &mut self,
        number: u64,
        content: Value,
        offset: usize,
        digest: u128,
        big: Option<BigAcc>,
        opts: &DecodeOptions,
    ) -> Result<(), Error> {
        if let Some(check) = &opts.tag_validator {
            if let Err(reason) = check.validate(number, &content) {
                self.rejected.push(content);
                return Err(tag_error(number, reason, offset));
            }
        }
        let digest = match (&self.seeds, big) {
            (Some(seeds), Some(b)) if opts.numeric_bignums() => b.digest(seeds, number),
            (Some(seeds), _) => {
                let mut d = Dig::new(seeds, 6);
                d.u64(number);
                d.u128(digest);
                d.finish()
            }
            (None, _) => 0,
        };
        self.pending = Some(Done {
            value: Value::Tag(TaggedValue {
                number,
                content: Box::new(content),
            }),
            digest,
            start: offset,
            big: None,
            len: 0,
            check: None,
        });
        Ok(())
    }

    /// Compares the new key with the previous one, a piece at a time.
    fn key_order_step(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        budget: &mut usize,
    ) -> Result<(), Error> {
        let Some(k) = self.keycheck.as_mut() else {
            return Ok(());
        };
        let prev = &input[k.prev.0..k.prev.1];
        let cur = &input[k.cur.0..k.cur.1];
        let n = (*budget).clamp(1, PIECE * 16);
        *budget = budget.saturating_sub(n);
        let decided = if opts.conformance == Conformance::LengthFirstDeterministic
            && prev.len() != cur.len()
        {
            Some(prev.len() < cur.len())
        } else {
            let common = prev.len().min(cur.len());
            let stop = (k.at + n).min(common);
            match prev[k.at..stop]
                .iter()
                .zip(&cur[k.at..stop])
                .position(|(a, b)| a != b)
            {
                Some(i) => Some(prev[k.at + i] < cur[k.at + i]),
                None if stop == common => Some(prev.len() <= cur.len()),
                None => {
                    k.at = stop;
                    None
                }
            }
        };
        let Some(ordered) = decided else {
            return Ok(());
        };
        let Some(k) = self.keycheck.take() else {
            return Ok(());
        };
        // Equal keys pass here and fail as duplicates.
        if !ordered {
            let start = k.done.start;
            if let Some(Frame::Map { key, .. }) = self.stack.last_mut() {
                *key = Some(k.done.value);
            }
            return Err(Error::at(ErrorKind::UnsortedMapKeys, start));
        }
        self.key_ordered = true;
        self.pending = Some(k.done);
        Ok(())
    }

    /// Checks tags 40 and 1040 a piece at a time (RFC 8746 §3.1).
    fn tag_work_step(&mut self, opts: &DecodeOptions, budget: &mut usize) -> Result<(), Error> {
        let Some(w) = self.tagwork.as_mut() else {
            return Ok(());
        };
        let n = (*budget).clamp(1, PIECE);
        *budget = budget.saturating_sub(n);
        let verdict = tags::multi_dimensional_step(
            &w.content,
            &mut w.dims,
            &mut w.product,
            &mut w.chunks,
            &mut w.bytes,
            n,
        );
        let Some(r) = verdict else {
            return Ok(());
        };
        let Some(w) = self.tagwork.take() else {
            return Ok(());
        };
        match r {
            Ok(()) => self.complete_tag(w.number, w.content, w.offset, w.digest, None, opts),
            Err(reason) => {
                self.rejected.push(w.content);
                Err(tag_error(w.number, reason, w.offset))
            }
        }
    }

    fn major7(&mut self, h: Head, offset: usize, opts: &DecodeOptions) -> Result<Value, Error> {
        let arg = h.arg.unwrap_or(0);
        Ok(match h.ai {
            20 => Value::Bool(false),
            21 => Value::Bool(true),
            22 => Value::Null,
            23 => Value::Undefined,
            0..=19 => Value::Simple(Simple(h.ai)),
            24 => {
                let n = arg as u8;
                if n < 32 {
                    return Err(Error::at(
                        ErrorKind::InvalidSimpleEncoding { value: n },
                        offset,
                    ));
                }
                Value::Simple(Simple(n))
            }
            25 => Value::Float(float::f16_to_f64(arg as u16)),
            26 => {
                let f = float::f32_to_f64(arg as u32);
                if opts.preferred() && float::f64_to_f16(f).is_some() {
                    return Err(Error::at(
                        ErrorKind::NotPreferred {
                            reason: "float not in its shortest form",
                        },
                        offset,
                    ));
                }
                Value::Float(f)
            }
            27 => {
                let f = f64::from_bits(arg);
                if opts.preferred() && float::f64_to_f32(f).is_some() {
                    return Err(Error::at(
                        ErrorKind::NotPreferred {
                            reason: "float not in its shortest form",
                        },
                        offset,
                    ));
                }
                Value::Float(f)
            }
            // 28..=30 rejected in read_head; 31 is handled as break.
            _ => return Err(Error::at(ErrorKind::UnexpectedBreak, offset)),
        })
    }
}

fn tag_error(tag: u64, reason: &'static str, offset: usize) -> Error {
    Error::at(ErrorKind::InvalidTagContent { tag, reason }, offset)
}

/// Values to drop, taken apart a bounded number at a time (each value,
/// array item, map entry or string chunk is one unit), so that dropping a
/// large tree never takes one long step.
pub(crate) struct Junk {
    frames: alloc::vec::IntoIter<Frame>,
    values: Vec<Value>,
    iters: Vec<JunkIter>,
}

enum JunkIter {
    Items(alloc::vec::IntoIter<Value>),
    Entries(alloc::vec::IntoIter<(Value, Value)>),
    Bytes(alloc::vec::IntoIter<Vec<u8>>),
    Texts(alloc::vec::IntoIter<String>),
    Seen(alloc::collections::btree_set::IntoIter<u128>),
}

impl Junk {
    /// Junk holding `v`.
    pub(crate) fn of(v: Value) -> Junk {
        Junk {
            frames: Vec::new().into_iter(),
            values: alloc::vec![v],
            iters: Vec::new(),
        }
    }

    /// Takes apart one value (O(1): its children are kept for later).
    fn explode(&mut self, v: Value) {
        match v {
            Value::Array(a) | Value::IndefiniteArray(a) => {
                self.iters.push(JunkIter::Items(a.into_vec().into_iter()))
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                self.iters.push(JunkIter::Entries(m.into_vec().into_iter()))
            }
            Value::Tag(t) => self.values.push(t.into_content()),
            Value::IndefiniteBytes(c) => self.iters.push(JunkIter::Bytes(c.into_iter())),
            Value::IndefiniteText(c) => self.iters.push(JunkIter::Texts(c.into_iter())),
            other => drop(other),
        }
    }

    /// Drops about `n` units; returns whether everything is dropped.
    pub(crate) fn drop_some(&mut self, n: usize) -> bool {
        for _ in 0..n {
            if let Some(v) = self.values.pop() {
                self.explode(v);
                continue;
            }
            if let Some(it) = self.iters.last_mut() {
                let mut next: Option<(Value, Option<Value>)> = None;
                let more = match it {
                    JunkIter::Items(i) => i.next().map(|v| next = Some((v, None))).is_some(),
                    JunkIter::Entries(i) => {
                        i.next().map(|(k, v)| next = Some((k, Some(v)))).is_some()
                    }
                    JunkIter::Bytes(i) => i.next().is_some(),
                    JunkIter::Texts(i) => i.next().is_some(),
                    JunkIter::Seen(i) => i.next().is_some(),
                };
                if let Some((a, b)) = next {
                    self.values.push(a);
                    if let Some(b) = b {
                        self.values.push(b);
                    }
                }
                if !more {
                    self.iters.pop();
                }
                continue;
            }
            match self.frames.next() {
                Some(Frame::Array { items, .. }) => {
                    self.iters.push(JunkIter::Items(items.into_iter()))
                }
                Some(Frame::Map {
                    entries, key, seen, ..
                }) => {
                    self.iters.push(JunkIter::Seen(seen.into_iter()));
                    self.iters.push(JunkIter::Entries(entries.into_iter()));
                    if let Some(k) = key {
                        self.values.push(k);
                    }
                }
                Some(Frame::Chunks { bytes, texts, .. }) => {
                    self.iters.push(JunkIter::Bytes(bytes.into_iter()));
                    self.iters.push(JunkIter::Texts(texts.into_iter()));
                }
                Some(Frame::Tag { .. }) => {}
                None => return true,
            }
        }
        self.values.is_empty() && self.iters.is_empty() && self.frames.len() == 0
    }

    /// Drops everything (iteratively).
    pub(crate) fn drop_all(mut self) {
        while !self.drop_some(usize::MAX) {}
    }
}

/// Decodes the item at `pos` of `input` in one go; returns it and the
/// offset after it.
fn decode_at(input: &[u8], opts: &DecodeOptions, pos: usize) -> Result<(Value, usize), Error> {
    let mut m = Machine::new(opts, pos);
    let mut budget = usize::MAX;
    match m.step(input, opts, &mut budget) {
        Ok(Step::Done(v, end)) => Ok((v, end)),
        Ok(Step::Pending) => unreachable_frame(),
        Err(e) => {
            // Drop partially built values iteratively.
            m.into_junk().drop_all();
            Err(e)
        }
    }
}

/// Never happens: the frame on top of the stack was just matched.
fn unreachable_frame<T>() -> Result<T, Error> {
    debug_assert!(false, "decoder frame mismatch");
    Err(Error::at(ErrorKind::UnexpectedEof, 0))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;

    /// Capacity reserved by the open frames after a failed decode.
    fn reserved_after_error(input: &[u8]) -> usize {
        let opts = DecodeOptions::STRICT;
        let mut m = Machine::new(&opts, 0);
        let mut budget = usize::MAX;
        assert!(m.step(input, &opts, &mut budget).is_err());
        m.stack
            .iter()
            .map(|f| match f {
                Frame::Array { items, .. } => items.capacity() * size_of::<Value>(),
                Frame::Map { entries, .. } => entries.capacity() * size_of::<(Value, Value)>(),
                Frame::Tag { .. } | Frame::Chunks { .. } => 0,
            })
            .sum()
    }

    // Review finding: length headers used to reserve capacity from the
    // remaining input at every nesting level (input size × depth).
    #[test]
    fn hostile_lengths_reserve_nothing() {
        for head in [
            [0x9a, 0xff, 0xff, 0xff, 0xff],
            [0xba, 0xff, 0xff, 0xff, 0xff],
        ] {
            let mut input = head.repeat(256);
            input.resize(64 * 1024, 0xff); // a break: fails at once
            assert_eq!(reserved_after_error(&input), 0);
        }
    }
}
