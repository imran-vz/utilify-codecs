//! Wire-level access (spec "Formats"): [`TokenReader`] reports the format
//! every object was written in, and [`TokenWriter`] writes each object in a
//! format the caller picks, including ones larger than needed.

use alloc::vec::Vec;
use core::fmt;

use crate::decode::{DEFAULT_MAX_DEPTH, DecodeOptions, check_utf8, parse_timestamp};
use crate::encode::{EncodeOptions, Output, len32};
use crate::error::{DecodeError, DecodeErrorKind, EncodeError, EncodeErrorKind};
use crate::value::Integer;

/// One of the formats of the spec's "Formats / Overview" table: what the
/// first byte of an object says about how the rest is laid out.
///
/// The spec's table is complete (every byte but the unused `0xc1` is
/// assigned), so this enum is exhaustive.
///
/// ```
/// use utilify_msgpack::Format;
///
/// assert_eq!(Format::from_marker(0xd6), Some(Format::FixExt4));
/// assert_eq!(Format::from_marker(0xc1), None); // "(never used)"
/// assert_eq!(Format::Ext8.to_string(), "ext 8");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Format {
    /// positive fixint, `0x00`-`0x7f`: an integer 0..=127 in the first byte.
    PositiveFixint,
    /// fixmap, `0x80`-`0x8f`: up to 15 pairs.
    FixMap,
    /// fixarray, `0x90`-`0x9f`: up to 15 elements.
    FixArray,
    /// fixstr, `0xa0`-`0xbf`: up to 31 bytes.
    FixStr,
    /// nil, `0xc0`.
    Nil,
    /// false, `0xc2`.
    False,
    /// true, `0xc3`.
    True,
    /// bin 8, `0xc4`.
    Bin8,
    /// bin 16, `0xc5`.
    Bin16,
    /// bin 32, `0xc6`.
    Bin32,
    /// ext 8, `0xc7`: 8-bit length, type, payload.
    Ext8,
    /// ext 16, `0xc8`.
    Ext16,
    /// ext 32, `0xc9`.
    Ext32,
    /// float 32, `0xca`.
    Float32,
    /// float 64, `0xcb`.
    Float64,
    /// uint 8, `0xcc`.
    Uint8,
    /// uint 16, `0xcd`.
    Uint16,
    /// uint 32, `0xce`.
    Uint32,
    /// uint 64, `0xcf`.
    Uint64,
    /// int 8, `0xd0`.
    Int8,
    /// int 16, `0xd1`.
    Int16,
    /// int 32, `0xd2`.
    Int32,
    /// int 64, `0xd3`.
    Int64,
    /// fixext 1, `0xd4`: type and a 1-byte payload.
    FixExt1,
    /// fixext 2, `0xd5`.
    FixExt2,
    /// fixext 4, `0xd6`.
    FixExt4,
    /// fixext 8, `0xd7`.
    FixExt8,
    /// fixext 16, `0xd8`.
    FixExt16,
    /// str 8, `0xd9`.
    Str8,
    /// str 16, `0xda`.
    Str16,
    /// str 32, `0xdb`.
    Str32,
    /// array 16, `0xdc`.
    Array16,
    /// array 32, `0xdd`.
    Array32,
    /// map 16, `0xde`.
    Map16,
    /// map 32, `0xdf`.
    Map32,
    /// negative fixint, `0xe0`-`0xff`: an integer -32..=-1 in the first byte.
    NegativeFixint,
}

impl Format {
    /// The format a first byte selects; `None` for `0xc1`, which the spec
    /// marks "(never used)".
    #[must_use]
    pub const fn from_marker(marker: u8) -> Option<Format> {
        Some(match marker {
            0x00..=0x7f => Format::PositiveFixint,
            0x80..=0x8f => Format::FixMap,
            0x90..=0x9f => Format::FixArray,
            0xa0..=0xbf => Format::FixStr,
            0xc0 => Format::Nil,
            0xc1 => return None,
            0xc2 => Format::False,
            0xc3 => Format::True,
            0xc4 => Format::Bin8,
            0xc5 => Format::Bin16,
            0xc6 => Format::Bin32,
            0xc7 => Format::Ext8,
            0xc8 => Format::Ext16,
            0xc9 => Format::Ext32,
            0xca => Format::Float32,
            0xcb => Format::Float64,
            0xcc => Format::Uint8,
            0xcd => Format::Uint16,
            0xce => Format::Uint32,
            0xcf => Format::Uint64,
            0xd0 => Format::Int8,
            0xd1 => Format::Int16,
            0xd2 => Format::Int32,
            0xd3 => Format::Int64,
            0xd4 => Format::FixExt1,
            0xd5 => Format::FixExt2,
            0xd6 => Format::FixExt4,
            0xd7 => Format::FixExt8,
            0xd8 => Format::FixExt16,
            0xd9 => Format::Str8,
            0xda => Format::Str16,
            0xdb => Format::Str32,
            0xdc => Format::Array16,
            0xdd => Format::Array32,
            0xde => Format::Map16,
            0xdf => Format::Map32,
            0xe0..=0xff => Format::NegativeFixint,
        })
    }

    /// The format's name as the spec writes it (`"fixext 4"`, `"uint 64"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Format::PositiveFixint => "positive fixint",
            Format::FixMap => "fixmap",
            Format::FixArray => "fixarray",
            Format::FixStr => "fixstr",
            Format::Nil => "nil",
            Format::False => "false",
            Format::True => "true",
            Format::Bin8 => "bin 8",
            Format::Bin16 => "bin 16",
            Format::Bin32 => "bin 32",
            Format::Ext8 => "ext 8",
            Format::Ext16 => "ext 16",
            Format::Ext32 => "ext 32",
            Format::Float32 => "float 32",
            Format::Float64 => "float 64",
            Format::Uint8 => "uint 8",
            Format::Uint16 => "uint 16",
            Format::Uint32 => "uint 32",
            Format::Uint64 => "uint 64",
            Format::Int8 => "int 8",
            Format::Int16 => "int 16",
            Format::Int32 => "int 32",
            Format::Int64 => "int 64",
            Format::FixExt1 => "fixext 1",
            Format::FixExt2 => "fixext 2",
            Format::FixExt4 => "fixext 4",
            Format::FixExt8 => "fixext 8",
            Format::FixExt16 => "fixext 16",
            Format::Str8 => "str 8",
            Format::Str16 => "str 16",
            Format::Str32 => "str 32",
            Format::Array16 => "array 16",
            Format::Array32 => "array 32",
            Format::Map16 => "map 16",
            Format::Map32 => "map 32",
            Format::NegativeFixint => "negative fixint",
        }
    }

    /// The largest length (bytes, elements or pairs) the format can carry,
    /// for the str, bin, array, map and ext formats; a fixext's payload
    /// length is exactly this.
    const fn max_len(self) -> Option<u32> {
        Some(match self {
            Format::FixStr => 31,
            Format::FixArray | Format::FixMap => 15,
            Format::Bin8 | Format::Str8 | Format::Ext8 => 0xff,
            Format::Bin16 | Format::Str16 | Format::Ext16 | Format::Array16 | Format::Map16 => {
                0xffff
            }
            Format::Bin32 | Format::Str32 | Format::Ext32 | Format::Array32 | Format::Map32 => {
                u32::MAX
            }
            Format::FixExt1 => 1,
            Format::FixExt2 => 2,
            Format::FixExt4 => 4,
            Format::FixExt8 => 8,
            Format::FixExt16 => 16,
            _ => return None,
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The content of one object on the wire, without its format: a scalar,
/// a borrowed payload, or the header of an array or map (whose elements
/// follow as further tokens).
///
/// Integers are one variant whatever their format (an `int 64` holding 5
/// reads as `Integer(5)`, like a positive fixint); the [`Format`] next to
/// the token says which form was used. Float 32 and float 64 stay apart, so
/// a value never changes width on the way through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Token<'a> {
    /// nil.
    Nil,
    /// false or true.
    Bool(bool),
    /// Any of the int formats.
    Integer(Integer),
    /// float 32.
    Float32(f32),
    /// float 64.
    Float64(f64),
    /// A String's raw bytes (UTF-8 unless the options allow otherwise).
    Str(&'a [u8]),
    /// A Binary's bytes.
    Bin(&'a [u8]),
    /// An array header: this many elements follow.
    Array(u32),
    /// A map header: this many key/value pairs (twice as many objects)
    /// follow.
    Map(u32),
    /// An extension: its type and payload, as on the wire (type -1
    /// included; [`Timestamp`](crate::Timestamp) implements
    /// [`ExtensionType`](crate::ExtensionType) to read it).
    Ext {
        /// The extension type.
        type_id: i8,
        /// The payload.
        data: &'a [u8],
    },
}

impl Token<'_> {
    /// The format [`TokenWriter::write`] and the value encoder use for this
    /// token: the smallest one (spec "Serialization: type to format
    /// conversion"), fixext when an extension payload is 1, 2, 4, 8 or 16
    /// bytes. `None` when a payload is longer than `2^32 - 1` bytes.
    ///
    /// ```
    /// use utilify_msgpack::{Format, Token};
    ///
    /// assert_eq!(Token::Integer(200.into()).smallest_format(), Some(Format::Uint8));
    /// assert_eq!(Token::Ext { type_id: 1, data: &[0; 3] }.smallest_format(), Some(Format::Ext8));
    /// ```
    #[must_use]
    pub fn smallest_format(&self) -> Option<Format> {
        Some(match *self {
            Token::Nil => Format::Nil,
            Token::Bool(false) => Format::False,
            Token::Bool(true) => Format::True,
            Token::Integer(i) => match i.as_u64() {
                Some(0..=0x7f) => Format::PositiveFixint,
                Some(0x80..=0xff) => Format::Uint8,
                Some(0x100..=0xffff) => Format::Uint16,
                Some(0x1_0000..=0xffff_ffff) => Format::Uint32,
                Some(_) => Format::Uint64,
                None => match i.as_i128() {
                    -32..=-1 => Format::NegativeFixint,
                    -0x80..=-33 => Format::Int8,
                    -0x8000..=-0x81 => Format::Int16,
                    -0x8000_0000..=-0x8001 => Format::Int32,
                    _ => Format::Int64,
                },
            },
            Token::Float32(_) => Format::Float32,
            Token::Float64(_) => Format::Float64,
            Token::Str(s) => match u32::try_from(s.len()).ok()? {
                0..=31 => Format::FixStr,
                0x20..=0xff => Format::Str8,
                0x100..=0xffff => Format::Str16,
                _ => Format::Str32,
            },
            Token::Bin(b) => match u32::try_from(b.len()).ok()? {
                0..=0xff => Format::Bin8,
                0x100..=0xffff => Format::Bin16,
                _ => Format::Bin32,
            },
            Token::Array(n) => match n {
                0..=15 => Format::FixArray,
                16..=0xffff => Format::Array16,
                _ => Format::Array32,
            },
            Token::Map(n) => match n {
                0..=15 => Format::FixMap,
                16..=0xffff => Format::Map16,
                _ => Format::Map32,
            },
            Token::Ext { data, .. } => match u32::try_from(data.len()).ok()? {
                1 => Format::FixExt1,
                2 => Format::FixExt2,
                4 => Format::FixExt4,
                8 => Format::FixExt8,
                16 => Format::FixExt16,
                0..=0xff => Format::Ext8,
                0x100..=0xffff => Format::Ext16,
                _ => Format::Ext32,
            },
        })
    }
}

// ----------------------------------------------------------------- reader

/// A pull reader over a byte slice that yields one [`Token`] per object,
/// with the [`Format`] it was written in. Payloads borrow from the input.
///
/// Arrays and maps arrive as a header token followed by their elements
/// (map keys and values alternating), so a container's contents are read
/// as further tokens; [`depth`](Self::depth) says how many containers are
/// open. The input may hold several concatenated objects: the reader
/// returns `Ok(None)` at the end of the input once every container is
/// complete, and [`DecodeErrorKind::UnexpectedEnd`] if it ends inside one.
///
/// It checks what the value decoder checks, with the same
/// [`DecodeOptions`] and the same error kinds and offsets: the reserved
/// byte `0xc1`, truncation, UTF-8 in strings (unless
/// [`DecodeOptions::allow_invalid_utf8`]), extension type -1 payloads
/// (unless [`DecodeOptions::timestamps`]`(false)`; the token is an
/// [`Token::Ext`] either way) and [`DecodeOptions::max_depth`] (counted as
/// [`decode`](crate::decode) counts it). So the tokens of one object are
/// read without error exactly when [`DecodeOptions::decode_prefix`]
/// accepts it. It allocates only one `u64` per open container, at most
/// `max_depth` of them, and works in time linear in the input.
///
/// After an error the reader is stuck: every later call returns that
/// error again (the iterator ends instead).
///
/// ```
/// use utilify_msgpack::{Format, Token, TokenReader};
///
/// // [5 as uint 64, ext type 1 with 4 bytes as ext 8]
/// let bytes = [0x92, 0xcf, 0, 0, 0, 0, 0, 0, 0, 5, 0xc7, 4, 1, 1, 2, 3, 4];
/// let mut r = TokenReader::new(&bytes);
/// assert_eq!(r.next_token()?, Some((Format::FixArray, Token::Array(2))));
/// assert_eq!(r.next_token()?, Some((Format::Uint64, Token::Integer(5.into()))));
/// assert_eq!(r.position(), 10);
/// assert_eq!(
///     r.next_token()?,
///     Some((Format::Ext8, Token::Ext { type_id: 1, data: &[1, 2, 3, 4] })),
/// );
/// assert_eq!(r.depth(), 0);
/// assert_eq!(r.next_token()?, None);
/// # Ok::<(), utilify_msgpack::DecodeError>(())
/// ```
#[derive(Debug, Clone)]
pub struct TokenReader<'a> {
    input: &'a [u8],
    pos: usize,
    /// Objects still expected, per open container.
    stack: Vec<u64>,
    options: DecodeOptions,
    error: Option<DecodeError>,
}

impl<'a> TokenReader<'a> {
    /// A reader with the strict [`DecodeOptions`].
    #[must_use]
    pub fn new(input: &'a [u8]) -> Self {
        Self::with_options(input, &DecodeOptions::STRICT)
    }

    /// A reader with `options` (its depth limit, UTF-8 and timestamp
    /// checks; `max_recursion` and `max_message_len` do not apply).
    #[must_use]
    pub fn with_options(input: &'a [u8], options: &DecodeOptions) -> Self {
        TokenReader {
            input,
            pos: 0,
            stack: Vec::new(),
            options: *options,
            error: None,
        }
    }

    /// The offset of the next token (or the end of the input).
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// The bytes not read yet.
    #[must_use]
    pub fn remaining(&self) -> &'a [u8] {
        // `pos` never passes the end.
        self.input.get(self.pos..).unwrap_or_default()
    }

    /// The number of arrays and maps opened and not yet complete; `0`
    /// between top-level objects.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// Reads the next token with its format: `Ok(None)` at the end of the
    /// input between objects.
    pub fn next_token(&mut self) -> Result<Option<(Format, Token<'a>)>, DecodeError> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        match self.step() {
            Ok(t) => Ok(t),
            Err(e) => {
                self.error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn step(&mut self) -> Result<Option<(Format, Token<'a>)>, DecodeError> {
        if self.pos == self.input.len() {
            if self.stack.is_empty() {
                return Ok(None);
            }
            return Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, self.pos));
        }
        let start = self.pos;
        let (format, token, end) = read_token(self.input, start)?;
        match token {
            Token::Str(s) if !self.options.invalid_utf8_allowed() => {
                check_utf8(s, end - s.len())?;
            }
            Token::Ext { type_id: -1, data } if self.options.timestamps_enabled() => {
                parse_timestamp(data, start)?;
            }
            _ => {}
        }
        let children = match token {
            Token::Array(n) => Some(u64::from(n)),
            Token::Map(n) => Some(u64::from(n) * 2),
            _ => None,
        };
        if children.is_some() && self.stack.len() >= self.options.depth_limit() {
            return Err(DecodeError::new(
                DecodeErrorKind::DepthLimitExceeded {
                    limit: self.options.depth_limit(),
                },
                start,
            ));
        }
        self.pos = end;
        match children {
            Some(n) if n > 0 => self.stack.push(n),
            _ => complete(&mut self.stack),
        }
        Ok(Some((format, token)))
    }
}

impl<'a> Iterator for TokenReader<'a> {
    type Item = Result<(Format, Token<'a>), DecodeError>;

    /// The next token; after an error, `None`.
    fn next(&mut self) -> Option<Self::Item> {
        if self.error.is_some() {
            return None;
        }
        self.next_token().transpose()
    }
}

impl core::iter::FusedIterator for TokenReader<'_> {}

/// One object finished: count it against the open containers, closing
/// those it completes.
fn complete(stack: &mut Vec<u64>) {
    while let Some(top) = stack.last_mut() {
        *top -= 1;
        if *top > 0 {
            return;
        }
        stack.pop();
    }
}

/// Reads the object header at `start` (and its payload, for str, bin and
/// ext), returning the end offset. Errors are at `start`, as in the value
/// decoder.
fn read_token(input: &[u8], start: usize) -> Result<(Format, Token<'_>, usize), DecodeError> {
    let end_err = || DecodeError::new(DecodeErrorKind::UnexpectedEnd, start);
    let mut pos = start;
    let mut take = |n: usize| -> Result<&[u8], DecodeError> {
        let end = pos.checked_add(n).filter(|&e| e <= input.len());
        let end = end.ok_or_else(end_err)?;
        let s = &input[pos..end];
        pos = end;
        Ok(s)
    };
    let marker = take(1)?[0];
    let Some(format) = Format::from_marker(marker) else {
        return Err(DecodeError::new(DecodeErrorKind::ReservedMarker, start));
    };
    let be = |s: &[u8]| s.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b));
    let token = match format {
        Format::PositiveFixint => Token::Integer(Integer::from(marker)),
        Format::NegativeFixint => Token::Integer(Integer::from(marker as i8)),
        Format::FixMap => Token::Map(u32::from(marker & 0x0f)),
        Format::FixArray => Token::Array(u32::from(marker & 0x0f)),
        Format::FixStr => Token::Str(take(usize::from(marker & 0x1f))?),
        Format::Nil => Token::Nil,
        Format::False => Token::Bool(false),
        Format::True => Token::Bool(true),
        Format::Float32 => Token::Float32(f32::from_bits(be(take(4)?) as u32)),
        Format::Float64 => Token::Float64(f64::from_bits(be(take(8)?))),
        Format::Uint8 | Format::Uint16 | Format::Uint32 | Format::Uint64 => {
            let width = 1 << (marker - 0xcc);
            Token::Integer(Integer::from(be(take(width)?)))
        }
        Format::Int8 => Token::Integer(Integer::from(take(1)?[0] as i8)),
        Format::Int16 => Token::Integer(Integer::from(be(take(2)?) as u16 as i16)),
        Format::Int32 => Token::Integer(Integer::from(be(take(4)?) as u32 as i32)),
        Format::Int64 => Token::Integer(Integer::from(be(take(8)?) as i64)),
        Format::FixExt1
        | Format::FixExt2
        | Format::FixExt4
        | Format::FixExt8
        | Format::FixExt16 => {
            let type_id = take(1)?[0] as i8;
            let data = take(1 << (marker - 0xd4))?;
            Token::Ext { type_id, data }
        }
        Format::Ext8 | Format::Ext16 | Format::Ext32 => {
            let n = be(take(1 << (marker - 0xc7))?);
            let type_id = take(1)?[0] as i8;
            let data = take(usize::try_from(n).map_err(|_| end_err())?)?;
            Token::Ext { type_id, data }
        }
        Format::Bin8 | Format::Bin16 | Format::Bin32 => {
            let n = be(take(1 << (marker - 0xc4))?);
            Token::Bin(take(usize::try_from(n).map_err(|_| end_err())?)?)
        }
        Format::Str8 | Format::Str16 | Format::Str32 => {
            let n = be(take(1 << (marker - 0xd9))?);
            Token::Str(take(usize::try_from(n).map_err(|_| end_err())?)?)
        }
        Format::Array16 | Format::Array32 => {
            Token::Array(be(take(if marker == 0xdc { 2 } else { 4 })?) as u32)
        }
        Format::Map16 | Format::Map32 => {
            Token::Map(be(take(if marker == 0xde { 2 } else { 4 })?) as u32)
        }
    };
    Ok((format, token, pos))
}

// ----------------------------------------------------------------- writer

/// A writer that emits one [`Token`] at a time, in its smallest format
/// ([`write`](Self::write)) or in one the caller chooses
/// ([`write_as`](Self::write_as)): the spec allows any format whose range
/// holds the value, so `5` may go out as `uint 64` or `int 64`, a
/// three-element array as `array 16`, a 4-byte extension as `ext 8`.
///
/// Each token is checked before anything is written: the format must
/// belong to the token's type and hold its value or length
/// ([`EncodeErrorKind::UnsuitableFormat`] otherwise), payloads must be at
/// most `2^32 - 1` bytes, strings must be UTF-8 and type -1 payloads valid
/// timestamps unless the [`EncodeOptions`] allow otherwise, and arrays and
/// maps may nest at most [`max_depth`](Self::max_depth) deep (default
/// [`DEFAULT_MAX_DEPTH`], the decoder's default). The writer counts the
/// elements each array and map header promises; [`finish`](Self::finish)
/// refuses to end inside one. So everything it writes, once finished, is
/// accepted by the decoder with the matching options. A token that fails
/// these checks writes nothing and leaves the writer usable. Only an I/O
/// error can leave a partial token (header and payload are two writes;
/// wrap unbuffered writers in a `BufWriter`); after one, every call returns
/// that error again.
///
/// Memory: one `u64` per open container, at most `max_depth`.
/// [`EncodeOptions::float_format`] does not apply: a token's float width is
/// its own.
///
/// ```
/// use utilify_msgpack::{Format, Token, TokenWriter, Value};
///
/// let mut w = TokenWriter::new(Vec::new());
/// w.write_as(Format::Array16, Token::Array(3))?;
/// w.write_as(Format::Uint64, Token::Integer(5.into()))?;
/// w.write_as(Format::Ext8, Token::Ext { type_id: 1, data: &[1, 2, 3, 4] })?;
/// w.write(Token::Str(b"hi"))?; // fixstr
/// let bytes = w.finish()?;
/// assert_eq!(bytes[..3], [0xdc, 0, 3]);
/// assert_eq!(utilify_msgpack::decode(&bytes)?.as_array().unwrap()[0], Value::from(5));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct TokenWriter<W> {
    out: W,
    options: EncodeOptions,
    max_depth: usize,
    /// Objects still owed, per open container.
    stack: Vec<u64>,
    /// The I/O error that interrupted a token, returned from then on.
    failed: Option<EncodeError>,
}

impl<W: Output> TokenWriter<W> {
    /// A writer with [`EncodeOptions::SMALLEST`] (UTF-8 and timestamps
    /// checked).
    #[must_use]
    pub fn new(out: W) -> Self {
        Self::with_options(out, &EncodeOptions::SMALLEST)
    }

    /// A writer with `options` (their UTF-8 and timestamp checks).
    #[must_use]
    pub fn with_options(out: W, options: &EncodeOptions) -> Self {
        TokenWriter {
            out,
            options: *options,
            max_depth: DEFAULT_MAX_DEPTH,
            stack: Vec::new(),
            failed: None,
        }
    }

    /// The deepest nesting of arrays and maps allowed (default
    /// [`DEFAULT_MAX_DEPTH`]; a top-level container is depth 1). Match it
    /// to the readers' [`DecodeOptions::max_depth`].
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Writes `token` in its [smallest format](Token::smallest_format).
    pub fn write(&mut self, token: Token<'_>) -> Result<(), EncodeError> {
        // `None` only for payloads longer than 2^32 - 1, which `write_as`
        // refuses with `TooLong` before looking at the format.
        let format = token.smallest_format().unwrap_or(Format::Bin32);
        self.write_as(format, token)
    }

    /// Writes `token` in `format`, which must be one of the token type's
    /// formats and hold its value (integers: any int format whose range
    /// holds it) or length (fixext: exactly its length).
    pub fn write_as(&mut self, format: Format, token: Token<'_>) -> Result<(), EncodeError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let (header, len) = header(format, &token)?;
        match token {
            Token::Str(s) => self.options.check_str(s)?,
            Token::Ext { type_id, data } => self.options.check_ext(type_id, data)?,
            _ => {}
        }
        let children = match token {
            Token::Array(n) => Some(u64::from(n)),
            Token::Map(n) => Some(u64::from(n) * 2),
            _ => None,
        };
        if children.is_some() && self.stack.len() >= self.max_depth {
            return Err(EncodeError::new(EncodeErrorKind::DepthLimitExceeded {
                limit: self.max_depth,
            }));
        }
        let payload = match token {
            Token::Str(p) | Token::Bin(p) | Token::Ext { data: p, .. } => p,
            _ => &[],
        };
        let written = self.out.write_bytes(&header[..len]).and_then(|()| {
            if payload.is_empty() {
                Ok(())
            } else {
                self.out.write_bytes(payload)
            }
        });
        if let Err(e) = written {
            self.failed = Some(e.clone());
            return Err(e);
        }
        match children {
            Some(n) if n > 0 => self.stack.push(n),
            _ => complete(&mut self.stack),
        }
        Ok(())
    }

    /// The number of arrays and maps opened and not yet complete.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The writer's sink.
    #[must_use]
    pub fn get_ref(&self) -> &W {
        &self.out
    }

    /// The writer's sink, mutably (bytes written to it directly bypass the
    /// element counting).
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// The sink, whether or not the last object is complete.
    #[must_use]
    pub fn into_inner(self) -> W {
        self.out
    }

    /// The sink, or [`EncodeErrorKind::Incomplete`] if an array or map is
    /// still owed elements (or the I/O error that stopped the writer).
    pub fn finish(self) -> Result<W, EncodeError> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.stack.is_empty() {
            return Ok(self.out);
        }
        let missing = self.stack.iter().fold(0u64, |a, &n| a.saturating_add(n));
        Err(EncodeError::new(EncodeErrorKind::Incomplete { missing }))
    }
}

/// The header bytes of `token` in `format`, after checking that the format
/// suits it.
fn header(format: Format, token: &Token<'_>) -> Result<([u8; 9], usize), EncodeError> {
    let unsuitable = || EncodeError::new(EncodeErrorKind::UnsuitableFormat { format });
    let mut buf = [0u8; 9];
    let mut put = |bytes: &[u8]| {
        buf[..bytes.len()].copy_from_slice(bytes);
        bytes.len()
    };
    // Payload tokens: the length must fit both the spec and the format.
    let payload_len = match *token {
        Token::Str(p) | Token::Bin(p) | Token::Ext { data: p, .. } => Some(payload_len(token, p)?),
        Token::Array(n) | Token::Map(n) => Some(n),
        _ => None,
    };
    if let (Some(n), Some(max)) = (payload_len, format.max_len()) {
        if n > max {
            return Err(unsuitable());
        }
    }
    let len = match (format, *token) {
        (Format::Nil, Token::Nil) => put(&[0xc0]),
        (Format::False, Token::Bool(false)) => put(&[0xc2]),
        (Format::True, Token::Bool(true)) => put(&[0xc3]),
        (Format::Float32, Token::Float32(f)) => {
            let b = f.to_bits().to_be_bytes();
            put(&[0xca, b[0], b[1], b[2], b[3]])
        }
        (Format::Float64, Token::Float64(f)) => {
            let mut b = [0xcb; 9];
            b[1..].copy_from_slice(&f.to_bits().to_be_bytes());
            put(&b)
        }
        (_, Token::Integer(i)) => {
            let v = i.as_i128();
            let (marker, width, lo, hi): (u8, usize, i128, i128) = match format {
                Format::PositiveFixint => (0, 0, 0, 0x7f),
                Format::NegativeFixint => (0, 0, -32, -1),
                Format::Uint8 => (0xcc, 1, 0, 0xff),
                Format::Uint16 => (0xcd, 2, 0, 0xffff),
                Format::Uint32 => (0xce, 4, 0, 0xffff_ffff),
                Format::Uint64 => (0xcf, 8, 0, i128::from(u64::MAX)),
                Format::Int8 => (0xd0, 1, -0x80, 0x7f),
                Format::Int16 => (0xd1, 2, -0x8000, 0x7fff),
                Format::Int32 => (0xd2, 4, -0x8000_0000, 0x7fff_ffff),
                Format::Int64 => (0xd3, 8, i128::from(i64::MIN), i128::from(i64::MAX)),
                _ => return Err(unsuitable()),
            };
            if v < lo || v > hi {
                return Err(unsuitable());
            }
            if width == 0 {
                // The value is the byte (two's complement for negatives).
                put(&[v as i8 as u8])
            } else {
                // Big-endian two's complement in `width` bytes.
                let all = (v as u64).to_be_bytes();
                let mut b = [marker; 9];
                b[1..=width].copy_from_slice(&all[8 - width..]);
                put(&b[..=width])
            }
        }
        (Format::FixStr, Token::Str(_)) => put(&[0xa0 | n8(payload_len)]),
        (Format::FixArray, Token::Array(_)) => put(&[0x90 | n8(payload_len)]),
        (Format::FixMap, Token::Map(_)) => put(&[0x80 | n8(payload_len)]),
        (Format::Str8 | Format::Str16 | Format::Str32, Token::Str(_))
        | (Format::Bin8 | Format::Bin16 | Format::Bin32, Token::Bin(_))
        | (Format::Array16 | Format::Array32, Token::Array(_))
        | (Format::Map16 | Format::Map32, Token::Map(_)) => {
            let (marker, width) = sized(format);
            put(&with_len(marker, width, payload_len)[..=width])
        }
        (
            Format::FixExt1
            | Format::FixExt2
            | Format::FixExt4
            | Format::FixExt8
            | Format::FixExt16,
            Token::Ext { type_id, .. },
        ) => {
            if payload_len != format.max_len() {
                return Err(unsuitable());
            }
            let marker = match format {
                Format::FixExt1 => 0xd4,
                Format::FixExt2 => 0xd5,
                Format::FixExt4 => 0xd6,
                Format::FixExt8 => 0xd7,
                _ => 0xd8,
            };
            put(&[marker, type_id as u8])
        }
        (Format::Ext8 | Format::Ext16 | Format::Ext32, Token::Ext { type_id, .. }) => {
            let (marker, width) = sized(format);
            let mut b = with_len(marker, width, payload_len);
            b[1 + width] = type_id as u8;
            put(&b[..2 + width])
        }
        _ => return Err(unsuitable()),
    };
    Ok((buf, len))
}

/// Marker and length width of a format with an explicit length field.
fn sized(format: Format) -> (u8, usize) {
    match format {
        Format::Bin8 => (0xc4, 1),
        Format::Bin16 => (0xc5, 2),
        Format::Bin32 => (0xc6, 4),
        Format::Ext8 => (0xc7, 1),
        Format::Ext16 => (0xc8, 2),
        Format::Ext32 => (0xc9, 4),
        Format::Str8 => (0xd9, 1),
        Format::Str16 => (0xda, 2),
        Format::Str32 => (0xdb, 4),
        Format::Array16 => (0xdc, 2),
        Format::Array32 => (0xdd, 4),
        Format::Map16 => (0xde, 2),
        _ => (0xdf, 4),
    }
}

/// `marker` then `n` big-endian in `width` bytes (the rest zero).
fn with_len(marker: u8, width: usize, n: Option<u32>) -> [u8; 6] {
    let mut b = [0u8; 6];
    b[0] = marker;
    let all = n.unwrap_or(0).to_be_bytes();
    b[1..=width].copy_from_slice(&all[4 - width..]);
    b
}

fn n8(n: Option<u32>) -> u8 {
    n.unwrap_or(0) as u8
}

/// A payload's length, if the spec allows it (at most `2^32 - 1`).
fn payload_len(token: &Token<'_>, payload: &[u8]) -> Result<u32, EncodeError> {
    let what = match token {
        Token::Str(_) => "string",
        Token::Bin(_) => "binary",
        _ => "extension",
    };
    len32(what, payload.len())
}
