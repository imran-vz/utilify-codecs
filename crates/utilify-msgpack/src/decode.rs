//! Strict decoding (spec "Formats", "Deserialization: format to type
//! conversion"), iterative so nesting never uses the call stack.

use alloc::vec::Vec;

use crate::error::{DecodeError, DecodeErrorKind};
use crate::time::{MAX_NANOSECONDS, Timestamp};
use crate::value::{Array, Extension, Integer, Map, Str, Value};

/// Default nesting limit for arrays and maps (a top-level container is
/// depth 1).
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// Default for [`DecodeOptions::max_recursion`]: 128 levels, which serde
/// visitors fit in a 512 KiB stack even in unoptimised builds (they take
/// a few KiB per level there).
pub const DEFAULT_MAX_RECURSION: usize = 128;

/// Default for [`DecodeOptions::max_message_len`]: 16 MiB per message read
/// from a stream.
pub const DEFAULT_MAX_MESSAGE_LEN: usize = 16 * 1024 * 1024;

/// Decoder settings. The default is strict: valid UTF-8 strings, timestamps
/// validated, depth at most [`DEFAULT_MAX_DEPTH`], no trailing bytes.
///
/// ```
/// use utilify_msgpack::{DecodeErrorKind, DecodeOptions, Value};
///
/// // A string holding the byte 0xff.
/// let bytes = [0xa1, 0xff];
/// let e = utilify_msgpack::decode(&bytes).unwrap_err();
/// assert_eq!((e.kind(), e.offset()), (DecodeErrorKind::InvalidUtf8, Some(1)));
/// let lenient = DecodeOptions::new().allow_invalid_utf8(true);
/// let v = lenient.decode(&bytes).unwrap();
/// assert_eq!(v, Value::String(utilify_msgpack::Str::from_bytes(vec![0xff])));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DecodeOptions {
    max_depth: usize,
    max_recursion: usize,
    max_message_len: usize,
    allow_invalid_utf8: bool,
    timestamps: bool,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self::STRICT
    }
}

impl DecodeOptions {
    /// The strict default.
    pub const STRICT: DecodeOptions = DecodeOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        max_recursion: DEFAULT_MAX_RECURSION,
        max_message_len: DEFAULT_MAX_MESSAGE_LEN,
        allow_invalid_utf8: false,
        timestamps: true,
    };

    /// Same as [`DecodeOptions::STRICT`].
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Maximum nesting depth of arrays and maps (default
    /// [`DEFAULT_MAX_DEPTH`]) for the iterative decoders: [`decode`],
    /// readers, codecs, and [`Value`] or ignored content read through the
    /// serde [`Deserializer`]. They use no stack per level, so the limit
    /// bounds work, not stack use.
    ///
    /// [`Deserializer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Deserializer.html
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Maximum number of nested arrays, maps and enums the serde
    /// [`Deserializer`] visits recursively (default
    /// [`DEFAULT_MAX_RECURSION`]). Serde visitors recurse once per level,
    /// so this limit is what keeps hostile nesting off the call stack;
    /// raise it only with a stack to match.
    ///
    /// [`Deserializer`]: https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Deserializer.html
    #[must_use]
    pub const fn max_recursion(mut self, levels: usize) -> Self {
        self.max_recursion = levels;
        self
    }

    /// Maximum length in bytes of one message read from a stream (readers,
    /// async readers, codecs; default [`DEFAULT_MAX_MESSAGE_LEN`]). Declared
    /// lengths are checked against it before anything is read or reserved,
    /// so a hostile header cannot make a reader buffer more. Slice decoding
    /// does not use it: the input is already in memory.
    #[must_use]
    pub const fn max_message_len(mut self, bytes: usize) -> Self {
        self.max_message_len = bytes;
        self
    }

    /// Keep strings that are not valid UTF-8 as raw bytes instead of failing
    /// (the spec leaves this to the implementation; default `false`).
    #[must_use]
    pub const fn allow_invalid_utf8(mut self, yes: bool) -> Self {
        self.allow_invalid_utf8 = yes;
        self
    }

    /// Decode extension type `-1` as [`Value::Timestamp`] (default `true`).
    /// With `false` it stays a [`Value::Extension`] and is not validated.
    #[must_use]
    pub const fn timestamps(mut self, yes: bool) -> Self {
        self.timestamps = yes;
        self
    }

    /// The configured depth limit.
    #[must_use]
    pub const fn depth_limit(&self) -> usize {
        self.max_depth
    }

    /// The configured recursion limit.
    #[must_use]
    pub const fn recursion_limit(&self) -> usize {
        self.max_recursion
    }

    /// The configured message length limit.
    #[must_use]
    pub const fn message_len_limit(&self) -> usize {
        self.max_message_len
    }

    /// Whether invalid UTF-8 is kept.
    #[cfg(any(feature = "serde", feature = "tokio-util"))]
    pub(crate) const fn invalid_utf8_allowed(&self) -> bool {
        self.allow_invalid_utf8
    }

    /// Whether extension type -1 decodes as a timestamp.
    #[cfg(any(feature = "serde", feature = "tokio-util"))]
    pub(crate) const fn timestamps_enabled(&self) -> bool {
        self.timestamps
    }

    /// Decodes exactly one object; anything after it is
    /// [`DecodeErrorKind::TrailingBytes`].
    pub fn decode(&self, input: &[u8]) -> Result<Value, DecodeError> {
        let (v, end) = self.decode_prefix(input)?;
        if end != input.len() {
            return Err(DecodeError::new(DecodeErrorKind::TrailingBytes, end));
        }
        Ok(v)
    }

    /// Decodes the object at the start of `input` and returns it with the
    /// number of bytes it used (for streams of concatenated objects).
    pub fn decode_prefix(&self, input: &[u8]) -> Result<(Value, usize), DecodeError> {
        decode_core(input, self)
    }
}

/// Decodes one MessagePack object with the strict [`DecodeOptions`].
///
/// ```
/// use utilify_msgpack::{decode, DecodeError, DecodeErrorKind, Value};
///
/// assert_eq!(decode(&[0x92, 0x01, 0xc0]).unwrap(), Value::from(vec![Value::from(1), Value::Nil]));
/// assert_eq!(decode(&[0x92, 0x01]), Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 2)));
/// assert_eq!(decode(&[0xc1]), Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 0)));
/// assert_eq!(decode(&[0xc0, 0xc0]), Err(DecodeError::new(DecodeErrorKind::TrailingBytes, 1)));
/// ```
pub fn decode(input: &[u8]) -> Result<Value, DecodeError> {
    DecodeOptions::STRICT.decode(input)
}

// ------------------------------------------------------------------- core

/// A non-container object as read from the wire.
pub(crate) enum Leaf<'a> {
    Nil,
    Bool(bool),
    Unsigned(u64),
    Signed(i64),
    F32(f32),
    F64(f64),
    /// String data at `input[data..data + len]`.
    Str {
        data: usize,
        len: usize,
    },
    Bin(&'a [u8]),
    Ext {
        type_id: i8,
        data: &'a [u8],
    },
}

#[derive(Debug)]
struct Frame {
    is_map: bool,
    remaining: u64,
    items: Vec<Value>,
}

pub(crate) struct Reader<'a> {
    pub(crate) input: &'a [u8],
    pub(crate) pos: usize,
    /// Start of the object being read (error offsets).
    pub(crate) start: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.input.len())
            .ok_or_else(|| DecodeError::new(DecodeErrorKind::UnexpectedEnd, self.start))?;
        let s = &self.input[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let s = self.take(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    fn len(&mut self, width: u8) -> Result<usize, DecodeError> {
        let n = match width {
            1 => u32::from(self.u8()?),
            2 => u32::from(self.u16()?),
            _ => self.u32()?,
        };
        usize::try_from(n).map_err(|_| DecodeError::new(DecodeErrorKind::UnexpectedEnd, self.start))
    }
}

pub(crate) enum Item<'a> {
    Leaf(Leaf<'a>),
    Container { is_map: bool, len: u64 },
}

pub(crate) fn read_item<'a>(r: &mut Reader<'a>) -> Result<Item<'a>, DecodeError> {
    let marker = r.u8()?;
    let leaf = match marker {
        0x00..=0x7f => Leaf::Unsigned(u64::from(marker)),
        0x80..=0x8f => {
            return Ok(Item::Container {
                is_map: true,
                len: u64::from(marker & 0x0f),
            });
        }
        0x90..=0x9f => {
            return Ok(Item::Container {
                is_map: false,
                len: u64::from(marker & 0x0f),
            });
        }
        0xa0..=0xbf => str_leaf(r, usize::from(marker & 0x1f))?,
        0xc0 => Leaf::Nil,
        0xc1 => {
            return Err(DecodeError::new(DecodeErrorKind::ReservedMarker, r.start));
        }
        0xc2 => Leaf::Bool(false),
        0xc3 => Leaf::Bool(true),
        0xc4..=0xc6 => {
            let n = r.len(1 << (marker - 0xc4))?;
            Leaf::Bin(r.take(n)?)
        }
        0xc7..=0xc9 => {
            let n = r.len(1 << (marker - 0xc7))?;
            let type_id = r.u8()? as i8;
            Leaf::Ext {
                type_id,
                data: r.take(n)?,
            }
        }
        0xca => Leaf::F32(f32::from_bits(r.u32()?)),
        0xcb => Leaf::F64(f64::from_bits(r.u64()?)),
        0xcc => Leaf::Unsigned(u64::from(r.u8()?)),
        0xcd => Leaf::Unsigned(u64::from(r.u16()?)),
        0xce => Leaf::Unsigned(u64::from(r.u32()?)),
        0xcf => Leaf::Unsigned(r.u64()?),
        0xd0 => Leaf::Signed(i64::from(r.u8()? as i8)),
        0xd1 => Leaf::Signed(i64::from(r.u16()? as i16)),
        0xd2 => Leaf::Signed(i64::from(r.u32()? as i32)),
        0xd3 => Leaf::Signed(r.u64()? as i64),
        0xd4..=0xd8 => {
            let type_id = r.u8()? as i8;
            Leaf::Ext {
                type_id,
                data: r.take(1 << (marker - 0xd4))?,
            }
        }
        0xd9..=0xdb => {
            let n = r.len(1 << (marker - 0xd9))?;
            str_leaf(r, n)?
        }
        0xdc | 0xdd => {
            let n = r.len(if marker == 0xdc { 2 } else { 4 })?;
            return Ok(Item::Container {
                is_map: false,
                len: n as u64,
            });
        }
        0xde | 0xdf => {
            let n = r.len(if marker == 0xde { 2 } else { 4 })?;
            return Ok(Item::Container {
                is_map: true,
                len: n as u64,
            });
        }
        0xe0..=0xff => Leaf::Signed(i64::from(marker as i8)),
    };
    Ok(Item::Leaf(leaf))
}

fn str_leaf<'a>(r: &mut Reader<'a>, n: usize) -> Result<Leaf<'a>, DecodeError> {
    let data = r.pos;
    r.take(n)?;
    Ok(Leaf::Str { data, len: n })
}

/// Decodes one object at the start of `input`, returning it and its length.
fn decode_core(input: &[u8], opts: &DecodeOptions) -> Result<(Value, usize), DecodeError> {
    let mut r = Reader {
        input,
        pos: 0,
        start: 0,
    };
    let mut stack: Vec<Frame> = Vec::new();
    #[cfg(all(test, feature = "std"))]
    let mut slots = test_support::Slots::default();
    loop {
        r.start = r.pos;
        let start = r.pos;
        let mut done = match read_item(&mut r)? {
            Item::Leaf(leaf) => leaf_value(input, start, leaf, opts)?,
            Item::Container { is_map, len } => {
                if stack.len() >= opts.max_depth {
                    return Err(DecodeError::new(
                        DecodeErrorKind::DepthLimitExceeded {
                            limit: opts.max_depth,
                        },
                        start,
                    ));
                }
                let remaining = if is_map { len * 2 } else { len };
                if remaining > 0 {
                    // The declared length is untrusted: reserve nothing and
                    // let the buffer grow with the items actually decoded.
                    // (Reserving even `min(len, bytes left)` per frame
                    // counts the same bytes once per nesting level, which
                    // hostile headers turn into quadratic memory.)
                    stack.push(Frame {
                        is_map,
                        remaining,
                        items: Vec::new(),
                    });
                    continue;
                }
                container(is_map, Vec::new())
            }
        };
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok((done, r.pos));
            };
            #[cfg(all(test, feature = "std"))]
            let before = top.items.capacity();
            top.items.push(done);
            #[cfg(all(test, feature = "std"))]
            slots.add(top.items.capacity() - before);
            top.remaining -= 1;
            if top.remaining > 0 {
                break;
            }
            let f = stack.pop().expect("frame");
            #[cfg(all(test, feature = "std"))]
            slots.remove(f.items.capacity());
            done = container(f.is_map, f.items);
        }
    }
}

/// A decoder that works in bounded steps and keeps its state between
/// them (for async readers, which must not decode a whole message in one
/// poll). Its input is a message already framed in full (every declared
/// length checked against bytes received), so unlike [`decode_core`] it
/// reserves containers at their declared size. It decodes one complete object held in memory, like
/// [`decode_core`]: at most `items` objects per step, and strings,
/// binaries and extensions longer than `chunk` in pieces of `chunk` bytes
/// (UTF-8 checked across piece boundaries).
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug, Default)]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
pub(crate) struct Stepper {
    pos: usize,
    stack: Vec<StepFrame>,
    big: Option<Big>,
    /// A completed value not yet placed in its parent (unwinding ran out of
    /// budget).
    carry: Option<Value>,
    /// The validation pass, run first over the whole framed message.
    check: Check,
}

/// State of the validation pass: everything that can fail is checked
/// (UTF-8, timestamps, depth, trailing bytes) before anything is built.
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug, Default)]
struct Check {
    done: bool,
    pos: usize,
    /// Objects still expected, per open container.
    open: Vec<u64>,
    /// A long string being checked: (data offset, length, bytes checked).
    text: Option<(usize, usize, usize)>,
    /// An object completed whose parent count is not yet decremented.
    pending: bool,
}

/// A container being built: maps collect their pairs as they complete, so
/// finishing one costs no pass over its items.
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug)]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
struct StepFrame {
    remaining: u64,
    items: StepItems,
}

#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug)]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
enum StepItems {
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>, Option<Value>),
}

/// A large leaf being copied piece by piece.
#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug)]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
struct Big {
    kind: BigKind,
    /// Offset of the payload in the input.
    data: usize,
    len: usize,
    /// Payload bytes copied, and (for strings) checked as UTF-8.
    done: usize,
    valid: usize,
    bytes: Vec<u8>,
}

#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
enum BigKind {
    Str,
    Bin,
    Ext(i8),
}

#[cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
impl Stepper {
    /// One piece of the partial tree, for dismantling in bounded steps:
    /// the values of one open container (or a carried value), or `None`
    /// when nothing is left.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    pub(crate) fn pop_part(&mut self) -> Option<crate::async_io::Pending> {
        use crate::async_io::Pending;
        if let Some(v) = self.carry.take() {
            return Some(Pending::Values(alloc::vec![v]));
        }
        let f = self.stack.pop()?;
        Some(match f.items {
            StepItems::Array(list) => Pending::Values(list),
            StepItems::Map(pairs, key) => {
                // A key waiting for its value comes out next.
                self.carry = key;
                Pending::Pairs(pairs)
            }
        })
    }

    /// Continues decoding `input` (the same bytes every call); `Some` with
    /// the value once complete. One step handles at most `items` objects
    /// and about `chunk` bytes of payload.
    pub(crate) fn step(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        items: usize,
        chunk: usize,
    ) -> Result<Option<Value>, DecodeError> {
        if !self.check.done {
            self.validate(input, opts, items, chunk)?;
            return Ok(None);
        }
        // Validated: building cannot fail on UTF-8, so it is not checked
        // twice.
        let opts = opts.allow_invalid_utf8(true);
        self.build(input, &opts, items, chunk)
    }

    /// One bounded step of the validation pass.
    fn validate(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        mut items: usize,
        chunk: usize,
    ) -> Result<(), DecodeError> {
        let chunk = chunk.max(4);
        let mut bytes_left = chunk;
        let c = &mut self.check;
        while items > 0 && bytes_left > 0 && !c.done {
            items -= 1;
            if !c.pending {
                if let Some((data, len, valid)) = &mut c.text {
                    let before = *valid;
                    let end = (*len).min(*valid + chunk);
                    match core::str::from_utf8(&input[*data + *valid..*data + end]) {
                        Ok(_) => *valid = end,
                        Err(e) if e.error_len().is_none() && end < *len => {
                            *valid += e.valid_up_to()
                        }
                        Err(e) => {
                            return Err(DecodeError::new(
                                DecodeErrorKind::InvalidUtf8,
                                *data + *valid + e.valid_up_to(),
                            ));
                        }
                    }
                    bytes_left = bytes_left.saturating_sub(end - before);
                    if *valid < *len {
                        continue;
                    }
                    c.text = None;
                } else {
                    let start = c.pos;
                    let mut r = Reader {
                        input,
                        pos: start,
                        start,
                    };
                    let item = read_item(&mut r)?;
                    c.pos = r.pos;
                    bytes_left = bytes_left.saturating_sub(c.pos - start);
                    match item {
                        Item::Leaf(Leaf::Str { data, len }) if !opts.allow_invalid_utf8 => {
                            if len > chunk {
                                c.text = Some((data, len, 0));
                                continue;
                            }
                            check_utf8(&input[data..data + len], data)?;
                        }
                        Item::Leaf(Leaf::Ext { type_id: -1, data }) if opts.timestamps => {
                            parse_timestamp(data, start)?;
                        }
                        Item::Leaf(_) => {}
                        Item::Container { is_map, len } => {
                            if c.open.len() >= opts.max_depth {
                                return Err(DecodeError::new(
                                    DecodeErrorKind::DepthLimitExceeded {
                                        limit: opts.max_depth,
                                    },
                                    start,
                                ));
                            }
                            let n = if is_map { len * 2 } else { len };
                            if n > 0 {
                                c.open.push(n);
                                continue;
                            }
                        }
                    }
                }
            }
            // An object completed: count it in its parent, unwinding the
            // containers it completes (each unwound one costs an item).
            c.pending = false;
            loop {
                let Some(top) = c.open.last_mut() else {
                    if c.pos != input.len() {
                        return Err(DecodeError::new(DecodeErrorKind::TrailingBytes, c.pos));
                    }
                    c.done = true;
                    return Ok(());
                };
                *top -= 1;
                if *top > 0 {
                    break;
                }
                c.open.pop();
                if items == 0 {
                    c.pending = true;
                    return Ok(());
                }
                items -= 1;
            }
        }
        Ok(())
    }

    /// One bounded step of building the validated message.
    fn build(
        &mut self,
        input: &[u8],
        opts: &DecodeOptions,
        mut items: usize,
        chunk: usize,
    ) -> Result<Option<Value>, DecodeError> {
        let chunk = chunk.max(4);
        let mut bytes_left = chunk;
        while items > 0 && bytes_left > 0 {
            items -= 1;
            let before = self.pos;
            let done = if let Some(v) = self.carry.take() {
                v
            } else if let Some(big) = &mut self.big {
                let end = big.len.min(big.done + chunk);
                big.bytes
                    .extend_from_slice(&input[big.data + big.done..big.data + end]);
                bytes_left = bytes_left.saturating_sub(end - big.done);
                big.done = end;
                if matches!(big.kind, BigKind::Str) && !opts.allow_invalid_utf8 {
                    let piece = &input[big.data + big.valid..big.data + end];
                    match core::str::from_utf8(piece) {
                        Ok(_) => big.valid = end,
                        // A sequence cut by the piece boundary: check it
                        // with the next piece.
                        Err(e) if e.error_len().is_none() && end < big.len => {
                            big.valid += e.valid_up_to();
                        }
                        Err(e) => {
                            return Err(DecodeError::new(
                                DecodeErrorKind::InvalidUtf8,
                                big.data + big.valid + e.valid_up_to(),
                            ));
                        }
                    }
                }
                if big.done < big.len {
                    continue;
                }
                let big = self.big.take().expect("big leaf");
                match big.kind {
                    BigKind::Str => Value::String(Str::from_bytes(big.bytes)),
                    BigKind::Bin => Value::Binary(big.bytes),
                    BigKind::Ext(type_id) => Value::Extension(Extension {
                        type_id,
                        data: big.bytes,
                    }),
                }
            } else {
                let start = self.pos;
                let mut r = Reader {
                    input,
                    pos: start,
                    start,
                };
                let item = read_item(&mut r)?;
                self.pos = r.pos;
                // Small leaves cost their size (the header and payload).
                bytes_left = bytes_left.saturating_sub(self.pos - before);
                // Payload position and length of a large leaf.
                let large = match &item {
                    Item::Leaf(Leaf::Str { data, len }) if *len > chunk => {
                        Some((BigKind::Str, *data, *len))
                    }
                    Item::Leaf(Leaf::Bin(b)) if b.len() > chunk => {
                        Some((BigKind::Bin, r.pos - b.len(), b.len()))
                    }
                    Item::Leaf(Leaf::Ext { type_id, data })
                        if data.len() > chunk && !(*type_id == -1 && opts.timestamps) =>
                    {
                        Some((BigKind::Ext(*type_id), r.pos - data.len(), data.len()))
                    }
                    _ => None,
                };
                if let Some((kind, data, len)) = large {
                    self.big = Some(Big {
                        kind,
                        data,
                        len,
                        done: 0,
                        valid: 0,
                        // Present in the framed input.
                        bytes: Vec::with_capacity(len),
                    });
                    continue;
                }
                match item {
                    Item::Leaf(leaf) => leaf_value(input, start, leaf, opts)?,
                    Item::Container { is_map, len } => {
                        if self.stack.len() >= opts.max_depth {
                            return Err(DecodeError::new(
                                DecodeErrorKind::DepthLimitExceeded {
                                    limit: opts.max_depth,
                                },
                                start,
                            ));
                        }
                        let remaining = if is_map { len * 2 } else { len };
                        if remaining > 0 {
                            // The message was framed in full before decoding,
                            // so every declared item is present in `input`
                            // (at least a byte each): reserving the declared
                            // count is reserving validated work, linear in
                            // the message, and avoids reallocating large
                            // containers in a single step.
                            let n = usize::try_from(len)
                                .unwrap_or(0)
                                .min(input.len() - self.pos);
                            self.stack.push(StepFrame {
                                remaining,
                                items: if is_map {
                                    StepItems::Map(Vec::with_capacity(n), None)
                                } else {
                                    StepItems::Array(Vec::with_capacity(n))
                                },
                            });
                            continue;
                        }
                        container(is_map, Vec::new())
                    }
                }
            };
            let mut done = done;
            loop {
                let Some(top) = self.stack.last_mut() else {
                    if self.pos != input.len() {
                        return Err(DecodeError::new(DecodeErrorKind::TrailingBytes, self.pos));
                    }
                    return Ok(Some(done));
                };
                match &mut top.items {
                    StepItems::Array(list) => list.push(done),
                    StepItems::Map(pairs, key) => match key.take() {
                        None => *key = Some(done),
                        Some(k) => pairs.push((k, done)),
                    },
                }
                top.remaining -= 1;
                if top.remaining > 0 {
                    break;
                }
                let f = self.stack.pop().expect("frame");
                done = match f.items {
                    StepItems::Array(list) => Value::Array(Array::from(list)),
                    StepItems::Map(pairs, _) => Value::Map(Map::from(pairs)),
                };
                // Each completed container costs an item: deep nesting
                // unwinds across steps.
                if items == 0 {
                    self.carry = Some(done);
                    return Ok(None);
                }
                items -= 1;
            }
        }
        Ok(None)
    }
}

/// Checks that `input` is exactly one object the decoder with `opts`
/// accepts (UTF-8, timestamps, depth, trailing bytes), building nothing.
#[cfg(feature = "tokio-util")]
pub(crate) fn validate_message(input: &[u8], opts: &DecodeOptions) -> Result<(), DecodeError> {
    let mut st = Stepper::default();
    while !st.check.done {
        st.validate(input, opts, usize::MAX, usize::MAX)?;
    }
    Ok(())
}

/// An array, or a map from interleaved keys and values.
fn container(is_map: bool, items: Vec<Value>) -> Value {
    if is_map {
        crate::value::finish_container(&Value::Map(Map::new()), items)
    } else {
        Value::Array(Array::from(items))
    }
}

/// Spec "Deserialization: format to type conversion" for one non-container
/// object starting at `start`.
fn leaf_value(
    input: &[u8],
    start: usize,
    leaf: Leaf<'_>,
    opts: &DecodeOptions,
) -> Result<Value, DecodeError> {
    Ok(match leaf {
        Leaf::Nil => Value::Nil,
        Leaf::Bool(b) => Value::Bool(b),
        Leaf::Unsigned(n) => Value::Integer(Integer::from(n)),
        Leaf::Signed(n) => Value::Integer(Integer::from(n)),
        Leaf::F32(f) => Value::Float(f64::from(f)),
        Leaf::F64(f) => Value::Float(f),
        Leaf::Str { data, len } => {
            let bytes = &input[data..data + len];
            if !opts.allow_invalid_utf8 {
                check_utf8(bytes, data)?;
            }
            Value::String(Str::from_bytes(bytes.to_vec()))
        }
        Leaf::Bin(b) => Value::Binary(b.to_vec()),
        Leaf::Ext { type_id: -1, data } if opts.timestamps => {
            Value::Timestamp(parse_timestamp(data, start)?)
        }
        Leaf::Ext { type_id, data } => Value::Extension(Extension {
            type_id,
            data: data.to_vec(),
        }),
    })
}

/// `Err(InvalidUtf8)` at the first bad byte; `data` is the offset of
/// `bytes` in the input.
pub(crate) fn check_utf8(bytes: &[u8], data: usize) -> Result<&str, DecodeError> {
    core::str::from_utf8(bytes)
        .map_err(|e| DecodeError::new(DecodeErrorKind::InvalidUtf8, data + e.valid_up_to()))
}

/// Spec "Timestamp extension type", deserialization pseudo code; `start`
/// is the offset of the extension object.
pub(crate) fn parse_timestamp(data: &[u8], start: usize) -> Result<Timestamp, DecodeError> {
    let be32 = |s: &[u8]| u32::from_be_bytes([s[0], s[1], s[2], s[3]]);
    let (seconds, nanoseconds) = match data.len() {
        4 => (i64::from(be32(data)), 0),
        8 => {
            let d = u64::from(be32(&data[..4])) << 32 | u64::from(be32(&data[4..]));
            ((d & 0x3_ffff_ffff) as i64, (d >> 34) as u32)
        }
        12 => {
            let hi = u64::from(be32(&data[4..8]));
            let lo = u64::from(be32(&data[8..]));
            ((hi << 32 | lo) as i64, be32(&data[..4]))
        }
        length => {
            return Err(DecodeError::new(
                DecodeErrorKind::InvalidTimestampLength { length },
                start,
            ));
        }
    };
    if nanoseconds > MAX_NANOSECONDS {
        return Err(DecodeError::new(
            DecodeErrorKind::TimestampNanosecondsOutOfRange { nanoseconds },
            start,
        ));
    }
    Ok(Timestamp::new_unchecked(seconds, nanoseconds))
}

#[cfg(all(test, feature = "std"))]
mod test_support {
    use core::cell::Cell;

    thread_local! {
        /// Most `Value` slots reserved at once by container frames during
        /// the last decode on this thread.
        pub static PEAK_SLOTS: Cell<usize> = const { Cell::new(0) };
    }

    #[derive(Default)]
    pub struct Slots {
        now: usize,
    }

    impl Slots {
        pub fn add(&mut self, n: usize) {
            self.now += n;
            PEAK_SLOTS.with(|p| p.set(p.get().max(self.now)));
        }

        pub fn remove(&mut self, n: usize) {
            self.now -= n;
        }
    }
}

#[cfg(all(test, feature = "std"))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::test_support::PEAK_SLOTS;
    use super::*;

    fn peak_slots(input: &[u8]) -> (Result<Value, DecodeError>, usize) {
        PEAK_SLOTS.with(|p| p.set(0));
        let r = DecodeOptions::new().max_depth(usize::MAX).decode(input);
        (r, PEAK_SLOTS.with(Cell::get))
    }

    use core::cell::Cell;

    /// Hostile length prefixes must not reserve memory: nested array32
    /// headers declaring 2^32-1 items each, then a reserved byte.
    #[test]
    fn declared_lengths_reserve_nothing() {
        for depth in [1usize, 16, 1024, 4096] {
            let mut input = [0xdd, 0xff, 0xff, 0xff, 0xff].repeat(depth);
            input.push(0xc1);
            let (r, peak) = peak_slots(&input);
            assert_eq!(
                r,
                Err(DecodeError::new(DecodeErrorKind::ReservedMarker, 5 * depth))
            );
            assert!(peak <= depth, "depth {depth}: {peak} slots reserved");
        }
        // Same with map32 (two slots per declared pair).
        let mut input = [0xdf, 0xff, 0xff, 0xff, 0xff].repeat(1024);
        input.push(0xc1);
        let (_, peak) = peak_slots(&input);
        assert!(peak <= 1024, "{peak} slots reserved");
    }

    /// Reservations follow the items actually decoded: at most twice the
    /// number of values in the input (amortised growth).
    #[test]
    fn reservations_track_decoded_items() {
        // [[0, 0, ..., 0] x 3] with 1000 zeros each.
        let mut input = vec![0x93];
        for _ in 0..3 {
            input.extend([0xdc, 0x03, 0xe8]);
            input.extend([0x00; 1000]);
        }
        let (r, peak) = peak_slots(&input);
        assert!(r.is_ok());
        assert!(peak <= 2 * 1003, "{peak} slots reserved");
        // A truncated array32 declaring 2^32-1 items holding 10 of them.
        let mut input = vec![0xdd, 0xff, 0xff, 0xff, 0xff];
        input.extend([0x00; 10]);
        let (r, peak) = peak_slots(&input);
        assert_eq!(r, Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 15)));
        assert!(peak <= 20, "{peak} slots reserved");
    }

    /// The stepped decoder agrees with `decode` whatever the step sizes,
    /// including pieces that cut UTF-8 sequences.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    #[test]
    fn stepper_matches_decode() {
        use alloc::string::String;
        let text: String = "aé€😀".repeat(5000);
        let inputs: Vec<Vec<u8>> = vec![
            vec![0xc0],
            vec![0x92, 0x01, 0x91, 0xa1, b'x'],
            crate::encode(&Value::from(vec![
                Value::from(text.as_str()),
                Value::Binary(vec![7; 70_000]),
                Value::Extension(Extension::new(3, vec![1; 9000])),
                Value::from(vec![Value::Nil; 3000]),
            ]))
            .unwrap(),
            // Invalid UTF-8 deep inside a long string.
            {
                let mut b = vec![0xdb, 0, 0, 0x27, 0x10];
                b.extend(core::iter::repeat_n(b'a', 9999));
                b.push(0xff);
                b
            },
            vec![0x92, 0x01],
            vec![0xc0, 0xc0],
        ];
        for input in &inputs {
            let want = DecodeOptions::new().decode(input);
            for (items, chunk) in [
                (1, 4),
                (1, 5),
                (3, 7),
                (1024, 65536),
                (usize::MAX, usize::MAX),
            ] {
                let mut st = Stepper::default();
                let got = loop {
                    match st.step(input, &DecodeOptions::new(), items, chunk) {
                        Ok(Some(v)) => break Ok(v),
                        Ok(None) => {}
                        Err(e) => break Err(e),
                    }
                };
                assert_eq!(got, want, "items {items} chunk {chunk}");
            }
        }
    }

    /// Unwinding deep nesting is charged: completing a million nested
    /// arrays takes many steps, not one.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    #[test]
    fn stepper_unwinds_in_steps() {
        let depth = 1_000_000;
        let mut input = alloc::vec![0x91; depth];
        input.push(0xc0);
        let opts = DecodeOptions::new().max_depth(depth);
        let mut st = Stepper::default();
        let mut steps = 0;
        let v = loop {
            steps += 1;
            if let Some(v) = st.step(&input, &opts, 1024, 65536).unwrap() {
                break v;
            }
        };
        assert!(steps >= 2 * depth / 1024, "{steps} steps");
        assert_eq!(crate::encode(&v).unwrap(), input);
    }
}
