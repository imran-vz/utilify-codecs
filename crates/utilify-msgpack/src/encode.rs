//! Encoding (spec "Serialization: type to format conversion"): each object
//! in the format with the fewest bytes, iteratively.

use alloc::vec;
use alloc::vec::Vec;

use crate::error::{EncodeError, EncodeErrorKind};
use crate::time::Timestamp;
use crate::value::{Children, Value};

/// How floats are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FloatFormat {
    /// float 32 when the value converts to single precision and back
    /// unchanged (bit for bit, so NaN payloads and `-0.0` are kept), else
    /// float 64. This is the smallest representation the spec asks for.
    #[default]
    Smallest,
    /// Always float 64 (serde `f32` values are widened exactly).
    Float64,
}

/// How the serde [`Serializer`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Serializer.html) writes structs (and
/// struct variants). The deserializer reads both forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum StructRepr {
    /// A map from field names to values (self-describing; fields may be
    /// skipped, reordered or added).
    #[default]
    Map,
    /// An array of the values in declaration order (compact; the reader
    /// needs the same field order, and `skip_serializing_if` is an error).
    Array,
}

/// How the serde [`Serializer`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Serializer.html) identifies enum
/// variants. The deserializer reads both forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum VariantRepr {
    /// The variant name as a string.
    #[default]
    Name,
    /// The variant index (declaration order, from 0) as an integer.
    Index,
}

/// Encoder settings.
///
/// ```
/// use utilify_msgpack::{EncodeOptions, FloatFormat, Value};
///
/// let v = Value::Float(1.5);
/// assert_eq!(utilify_msgpack::encode(&v).unwrap(), [0xca, 0x3f, 0xc0, 0, 0]);
/// let wide = EncodeOptions::new().float_format(FloatFormat::Float64);
/// assert_eq!(wide.encode(&v).unwrap(), [0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    pub(crate) float: FloatFormat,
    pub(crate) structs: StructRepr,
    pub(crate) variants: VariantRepr,
    pub(crate) allow_invalid_utf8: bool,
    pub(crate) timestamps: bool,
    pub(crate) max_message_len: usize,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::SMALLEST
    }
}

impl EncodeOptions {
    /// Smallest representation for everything; serde structs as maps and
    /// variants by name.
    pub const SMALLEST: EncodeOptions = EncodeOptions {
        float: FloatFormat::Smallest,
        structs: StructRepr::Map,
        variants: VariantRepr::Name,
        allow_invalid_utf8: false,
        timestamps: true,
        max_message_len: crate::decode::DEFAULT_MAX_MESSAGE_LEN,
    };

    /// [`SMALLEST`](Self::SMALLEST) with serde structs as arrays and
    /// variants by index: the most compact form, for readers that share the
    /// type definitions.
    pub const COMPACT: EncodeOptions = EncodeOptions {
        float: FloatFormat::Smallest,
        structs: StructRepr::Array,
        variants: VariantRepr::Index,
        allow_invalid_utf8: false,
        timestamps: true,
        max_message_len: crate::decode::DEFAULT_MAX_MESSAGE_LEN,
    };

    /// Same as [`EncodeOptions::SMALLEST`].
    #[must_use]
    pub const fn new() -> Self {
        Self::SMALLEST
    }

    /// How to write floats.
    #[must_use]
    pub const fn float_format(mut self, f: FloatFormat) -> Self {
        self.float = f;
        self
    }

    /// How serde structs are written.
    #[must_use]
    pub const fn struct_repr(mut self, r: StructRepr) -> Self {
        self.structs = r;
        self
    }

    /// How serde enum variants are identified.
    #[must_use]
    pub const fn variant_repr(mut self, r: VariantRepr) -> Self {
        self.variants = r;
        self
    }

    /// Write Strings that are not valid UTF-8 as they are (default `false`:
    /// an [`EncodeErrorKind::InvalidUtf8`] error, since the default decoder
    /// rejects them). Pair with [`DecodeOptions::allow_invalid_utf8`] on the
    /// reading side.
    ///
    /// [`DecodeOptions::allow_invalid_utf8`]: crate::DecodeOptions::allow_invalid_utf8
    #[must_use]
    pub const fn allow_invalid_utf8(mut self, yes: bool) -> Self {
        self.allow_invalid_utf8 = yes;
        self
    }

    /// Check extensions of type -1 (default `true`): their payload must be
    /// a valid timestamp (spec "Timestamp extension type"), as the default
    /// decoder requires, else [`EncodeErrorKind::InvalidTimestamp`]. With
    /// `false` they are written as given; pair with
    /// [`DecodeOptions::timestamps`]`(false)` on the reading side.
    ///
    /// [`DecodeOptions::timestamps`]: crate::DecodeOptions::timestamps
    #[must_use]
    pub const fn timestamps(mut self, yes: bool) -> Self {
        self.timestamps = yes;
        self
    }

    /// Most bytes serde serialization holds in memory (default
    /// [`DEFAULT_MAX_MESSAGE_LEN`](crate::DEFAULT_MAX_MESSAGE_LEN), 16 MiB):
    /// all staging buffers of sequences and maps of unknown length
    /// together, and for the async serde writers (`tokio::to_writer`,
    /// `futures_io::to_writer`, which serialize into memory first because
    /// serde is synchronous) the whole encoding. Past it:
    /// [`EncodeErrorKind::MessageTooLong`], refused before allocating.
    /// `Value` encoding streams and does not use it.
    #[must_use]
    pub const fn max_message_len(mut self, bytes: usize) -> Self {
        self.max_message_len = bytes;
        self
    }

    /// Encodes `value` into a new buffer.
    pub fn encode(&self, value: &Value) -> Result<Vec<u8>, EncodeError> {
        let mut out = Vec::new();
        self.encode_into(&mut out, value)?;
        Ok(out)
    }

    /// Appends the encoding of `value` to `out`; on error `out` is left as
    /// it was.
    pub fn encode_into(&self, out: &mut Vec<u8>, value: &Value) -> Result<(), EncodeError> {
        self.check(value)?;
        self.write_all(out, value)
    }

    /// Writes the encoding of `value` to `out` (any `std::io::Write` with
    /// the `std` feature), one `write_all` per object: wrap unbuffered
    /// writers in a `BufWriter`. Iterative, so any depth is fine. The value
    /// is checked (lengths, UTF-8, timestamps) before anything is written,
    /// so only an I/O error can leave a partial encoding.
    pub fn encode_to_writer<W: Output + ?Sized>(
        &self,
        out: &mut W,
        value: &Value,
    ) -> Result<(), EncodeError> {
        self.check(value)?;
        self.write_all(out, value)
    }

    /// Everything `write_all` could reject, checked without writing.
    pub(crate) fn check(&self, value: &Value) -> Result<(), EncodeError> {
        self.check_one(value)?;
        let Some(children) = Children::of(value) else {
            return Ok(());
        };
        let mut stack = vec![children];
        while let Some(top) = stack.last_mut() {
            match top.next() {
                Some(child) => {
                    self.check_one(child)?;
                    if let Some(c) = Children::of(child) {
                        stack.push(c);
                    }
                }
                None => {
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    /// Checks one value (not its children).
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    pub(crate) fn check_node(&self, v: &Value) -> Result<(), EncodeError> {
        self.check_one(v)
    }

    fn check_one(&self, v: &Value) -> Result<(), EncodeError> {
        match v {
            Value::String(s) => {
                len32("string", s.len())?;
                self.check_str(s.as_bytes())
            }
            Value::Binary(b) => len32("binary", b.len()).map(drop),
            Value::Array(a) => len32("array", a.len()).map(drop),
            Value::Map(m) => len32("map", m.len()).map(drop),
            Value::Extension(e) => {
                len32("extension", e.data.len())?;
                self.check_ext(e.type_id, &e.data)
            }
            _ => Ok(()),
        }
    }

    /// Invalid UTF-8 unless allowed.
    pub(crate) fn check_str(&self, s: &[u8]) -> Result<(), EncodeError> {
        if !self.allow_invalid_utf8 && core::str::from_utf8(s).is_err() {
            return Err(EncodeError::new(EncodeErrorKind::InvalidUtf8));
        }
        Ok(())
    }

    /// A type -1 payload that is not a timestamp, unless unchecked.
    pub(crate) fn check_ext(&self, type_id: i8, data: &[u8]) -> Result<(), EncodeError> {
        if type_id == -1 && self.timestamps && crate::decode::parse_timestamp(data, 0).is_err() {
            return Err(EncodeError::new(EncodeErrorKind::InvalidTimestamp));
        }
        Ok(())
    }

    /// Writes a checked value.
    fn write_all<W: Output + ?Sized>(&self, out: &mut W, value: &Value) -> Result<(), EncodeError> {
        self.write_one(out, value)?;
        let Some(children) = Children::of(value) else {
            return Ok(());
        };
        let mut stack = vec![children];
        while let Some(top) = stack.last_mut() {
            match top.next() {
                Some(child) => {
                    self.write_one(out, child)?;
                    if let Some(c) = Children::of(child) {
                        stack.push(c);
                    }
                }
                None => {
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    /// Writes a leaf, or a container's header.
    fn write_one<W: Output + ?Sized>(&self, out: &mut W, v: &Value) -> Result<(), EncodeError> {
        let payload = self.write_head(out, v)?;
        if payload.is_empty() {
            Ok(())
        } else {
            out.write_bytes(payload)
        }
    }

    /// Writes a leaf or a container header, except the bytes of a string,
    /// binary or extension, which it returns (so streaming writers can
    /// pass them on without copying).
    pub(crate) fn write_head<'v, W: Output + ?Sized>(
        &self,
        out: &mut W,
        v: &'v Value,
    ) -> Result<&'v [u8], EncodeError> {
        match v {
            Value::String(s) => {
                write_str_header(out, len32("string", s.len())?)?;
                Ok(s.as_bytes())
            }
            Value::Binary(b) => {
                write_sized(out, [0xc4, 0xc5, 0xc6], len32("binary", b.len())?)?;
                Ok(b)
            }
            Value::Extension(e) => {
                write_ext_header(out, e.type_id, len32("extension", e.data.len())?)?;
                Ok(&e.data)
            }
            _ => self.write_scalar(out, v).map(|()| &[][..]),
        }
    }

    fn write_scalar<W: Output + ?Sized>(&self, out: &mut W, v: &Value) -> Result<(), EncodeError> {
        match v {
            Value::Nil => out.write_bytes(&[0xc0]),
            Value::Bool(b) => out.write_bytes(&[if *b { 0xc3 } else { 0xc2 }]),
            Value::Integer(n) => match n.as_u64() {
                Some(u) => write_uint(out, u),
                None => write_int(out, n.as_i64().unwrap_or(i64::MIN)),
            },
            Value::Float(f) => write_f64(out, *f, self.float),
            Value::Array(a) => write_array_header(out, len32("array", a.len())?),
            Value::Map(m) => write_map_header(out, len32("map", m.len())?),
            Value::Timestamp(t) => write_timestamp(out, *t),
            // Strings, binaries and extensions are written by `write_head`.
            Value::String(_) | Value::Binary(_) | Value::Extension(_) => Ok(()),
        }
    }
}

/// Encodes `value` with the smallest representation of every object.
///
/// ```
/// use utilify_msgpack::{encode, Value};
///
/// assert_eq!(encode(&Value::from(-33)).unwrap(), [0xd0, 0xdf]);
/// assert_eq!(encode(&Value::from(255u8)).unwrap(), [0xcc, 0xff]);
/// assert_eq!(encode(&Value::from("a")).unwrap(), [0xa1, 0x61]);
/// ```
pub fn encode(value: &Value) -> Result<Vec<u8>, EncodeError> {
    EncodeOptions::SMALLEST.encode(value)
}

/// Appends the smallest encoding of `value` to `out` (left as it was on
/// error).
///
/// ```
/// let mut out = vec![0x92];
/// utilify_msgpack::encode_into(&mut out, &true.into()).unwrap();
/// utilify_msgpack::encode_into(&mut out, &().into()).unwrap();
/// assert_eq!(out, [0x92, 0xc3, 0xc0]);
/// ```
pub fn encode_into(out: &mut Vec<u8>, value: &Value) -> Result<(), EncodeError> {
    EncodeOptions::SMALLEST.encode_into(out, value)
}

/// Writes the smallest encoding of `value` to `out` (see
/// [`EncodeOptions::encode_to_writer`]).
pub fn encode_to_writer<W: Output + ?Sized>(out: &mut W, value: &Value) -> Result<(), EncodeError> {
    EncodeOptions::SMALLEST.encode_to_writer(out, value)
}

mod sealed {
    pub trait Sealed {}
}

/// A byte sink the encoder writes to: every `std::io::Write` with the
/// `std` feature; `Vec<u8>` (and `&mut` of a sink) without it. Sealed.
pub trait Output: sealed::Sealed {
    /// Writes all of `bytes`.
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), EncodeError>;

    /// The staging budget left, for the serializer's internal buffers.
    #[doc(hidden)]
    fn staging_left(&self) -> Option<usize> {
        None
    }

    /// Takes over the budget a nested staging buffer left.
    #[doc(hidden)]
    fn adopt_staging(&mut self, _left: usize) {}

    /// Appends bytes a nested staging buffer already paid for.
    #[doc(hidden)]
    fn append_staged(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        self.write_bytes(bytes)
    }
}

/// An in-memory buffer with a byte budget shared by every buffer the
/// serializer stages: a write past it is refused before allocating.
#[cfg(feature = "serde")]
#[derive(Debug)]
pub(crate) struct Staged {
    pub(crate) bytes: Vec<u8>,
    pub(crate) left: usize,
    limit: usize,
}

#[cfg(feature = "serde")]
impl Staged {
    pub(crate) fn new(left: usize, limit: usize) -> Self {
        Staged {
            bytes: Vec::new(),
            left,
            limit,
        }
    }
}

#[cfg(feature = "serde")]
impl sealed::Sealed for Staged {}

#[cfg(feature = "serde")]
impl Output for Staged {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        if bytes.len() > self.left {
            return Err(EncodeError::new(EncodeErrorKind::MessageTooLong {
                limit: self.limit,
            }));
        }
        self.left -= bytes.len();
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn staging_left(&self) -> Option<usize> {
        Some(self.left)
    }

    fn adopt_staging(&mut self, left: usize) {
        self.left = left;
    }

    fn append_staged(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> sealed::Sealed for W {}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> Output for W {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        self.write_all(bytes).map_err(EncodeError::from)
    }
}

#[cfg(not(feature = "std"))]
impl sealed::Sealed for Vec<u8> {}

#[cfg(not(feature = "std"))]
impl Output for Vec<u8> {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        self.extend_from_slice(bytes);
        Ok(())
    }
}

#[cfg(not(feature = "std"))]
impl<T: Output + ?Sized> sealed::Sealed for &mut T {}

#[cfg(not(feature = "std"))]
impl<T: Output + ?Sized> Output for &mut T {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        (**self).write_bytes(bytes)
    }

    fn staging_left(&self) -> Option<usize> {
        (**self).staging_left()
    }

    fn adopt_staging(&mut self, left: usize) {
        (**self).adopt_staging(left);
    }

    fn append_staged(&mut self, bytes: &[u8]) -> Result<(), EncodeError> {
        (**self).append_staged(bytes)
    }
}

/// Counts the bytes an encoding takes, writing nothing.
#[cfg(feature = "tokio-util")]
pub(crate) struct Counter(pub(crate) usize);

#[cfg(feature = "tokio-util")]
impl std::io::Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl EncodeOptions {
    /// Options that refuse whatever either these options or `decode`
    /// refuse: what is encoded with them, the decoder accepts.
    #[cfg(feature = "tokio-util")]
    pub(crate) fn for_decoder(mut self, decode: &crate::decode::DecodeOptions) -> Self {
        self.allow_invalid_utf8 = self.allow_invalid_utf8 && decode.invalid_utf8_allowed();
        self.timestamps = self.timestamps || decode.timestamps_enabled();
        self.max_message_len = self.max_message_len.min(decode.message_len_limit());
        self
    }
}

/// FNV-1a offset basis (64-bit).
#[cfg(any(feature = "serde", feature = "tokio", feature = "futures-io"))]
pub(crate) const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a (64-bit) over `bytes`, continuing from `hash`: a cheap check
/// that a producer called twice gave the same bytes (detection, not proof).
#[cfg(any(feature = "serde", feature = "tokio", feature = "futures-io"))]
pub(crate) fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

pub(crate) fn len32(what: &'static str, length: usize) -> Result<u32, EncodeError> {
    u32::try_from(length).map_err(|_| EncodeError::too_long(what, length))
}

/// Smallest unsigned form (spec "int format family").
pub(crate) fn write_uint<W: Output + ?Sized>(out: &mut W, u: u64) -> Result<(), EncodeError> {
    if u < 0x80 {
        out.write_bytes(&[u as u8])
    } else if u <= 0xff {
        out.write_bytes(&[0xcc, u as u8])
    } else if u <= 0xffff {
        let b = (u as u16).to_be_bytes();
        out.write_bytes(&[0xcd, b[0], b[1]])
    } else if u <= 0xffff_ffff {
        let b = (u as u32).to_be_bytes();
        out.write_bytes(&[0xce, b[0], b[1], b[2], b[3]])
    } else {
        let mut buf = [0xcf; 9];
        buf[1..].copy_from_slice(&u.to_be_bytes());
        out.write_bytes(&buf)
    }
}

/// Smallest form of any `i64` (non-negative values use the unsigned forms).
pub(crate) fn write_int<W: Output + ?Sized>(out: &mut W, i: i64) -> Result<(), EncodeError> {
    if i >= 0 {
        write_uint(out, i as u64)
    } else if i >= -32 {
        out.write_bytes(&[i as u8])
    } else if i >= i64::from(i8::MIN) {
        out.write_bytes(&[0xd0, i as u8])
    } else if i >= i64::from(i16::MIN) {
        let b = (i as i16).to_be_bytes();
        out.write_bytes(&[0xd1, b[0], b[1]])
    } else if i >= i64::from(i32::MIN) {
        let b = (i as i32).to_be_bytes();
        out.write_bytes(&[0xd2, b[0], b[1], b[2], b[3]])
    } else {
        let mut buf = [0xd3; 9];
        buf[1..].copy_from_slice(&i.to_be_bytes());
        out.write_bytes(&buf)
    }
}

/// A double: float 32 when exact and allowed, else float 64.
pub(crate) fn write_f64<W: Output + ?Sized>(
    out: &mut W,
    f: f64,
    format: FloatFormat,
) -> Result<(), EncodeError> {
    let narrow = f as f32;
    if format == FloatFormat::Smallest && f64::from(narrow).to_bits() == f.to_bits() {
        write_f32_raw(out, narrow)
    } else {
        let mut buf = [0xcb; 9];
        buf[1..].copy_from_slice(&f.to_bits().to_be_bytes());
        out.write_bytes(&buf)
    }
}

pub(crate) fn write_f32_raw<W: Output + ?Sized>(out: &mut W, f: f32) -> Result<(), EncodeError> {
    let b = f.to_bits().to_be_bytes();
    out.write_bytes(&[0xca, b[0], b[1], b[2], b[3]])
}

/// 8-, 16- or 32-bit length after one of three markers.
fn write_sized<W: Output + ?Sized>(
    out: &mut W,
    markers: [u8; 3],
    n: u32,
) -> Result<(), EncodeError> {
    if n <= 0xff {
        out.write_bytes(&[markers[0], n as u8])
    } else if n <= 0xffff {
        let b = (n as u16).to_be_bytes();
        out.write_bytes(&[markers[1], b[0], b[1]])
    } else {
        let b = n.to_be_bytes();
        out.write_bytes(&[markers[2], b[0], b[1], b[2], b[3]])
    }
}

/// 16- or 32-bit length after one of two markers.
fn write_wide<W: Output + ?Sized>(
    out: &mut W,
    markers: [u8; 2],
    n: u32,
) -> Result<(), EncodeError> {
    if n <= 0xffff {
        let b = (n as u16).to_be_bytes();
        out.write_bytes(&[markers[0], b[0], b[1]])
    } else {
        let b = n.to_be_bytes();
        out.write_bytes(&[markers[1], b[0], b[1], b[2], b[3]])
    }
}

pub(crate) fn write_str_header<W: Output + ?Sized>(out: &mut W, n: u32) -> Result<(), EncodeError> {
    if n < 32 {
        out.write_bytes(&[0xa0 | n as u8])
    } else {
        write_sized(out, [0xd9, 0xda, 0xdb], n)
    }
}

/// A string (header and bytes).
#[cfg(feature = "serde")]
pub(crate) fn write_str<W: Output + ?Sized>(out: &mut W, s: &[u8]) -> Result<(), EncodeError> {
    write_str_header(out, len32("string", s.len())?)?;
    out.write_bytes(s)
}

/// A binary (header and bytes).
#[cfg(feature = "serde")]
pub(crate) fn write_bin<W: Output + ?Sized>(out: &mut W, b: &[u8]) -> Result<(), EncodeError> {
    write_sized(out, [0xc4, 0xc5, 0xc6], len32("binary", b.len())?)?;
    out.write_bytes(b)
}

pub(crate) fn write_array_header<W: Output + ?Sized>(
    out: &mut W,
    n: u32,
) -> Result<(), EncodeError> {
    if n < 16 {
        out.write_bytes(&[0x90 | n as u8])
    } else {
        write_wide(out, [0xdc, 0xdd], n)
    }
}

pub(crate) fn write_map_header<W: Output + ?Sized>(out: &mut W, n: u32) -> Result<(), EncodeError> {
    if n < 16 {
        out.write_bytes(&[0x80 | n as u8])
    } else {
        write_wide(out, [0xde, 0xdf], n)
    }
}

/// An extension (header, type and payload; fixext when the length fits).
pub(crate) fn write_ext<W: Output + ?Sized>(
    out: &mut W,
    type_id: i8,
    data: &[u8],
) -> Result<(), EncodeError> {
    write_ext_header(out, type_id, len32("extension", data.len())?)?;
    out.write_bytes(data)
}

/// An extension header (marker, length, type) for `n` payload bytes.
pub(crate) fn write_ext_header<W: Output + ?Sized>(
    out: &mut W,
    type_id: i8,
    n: u32,
) -> Result<(), EncodeError> {
    let t = type_id as u8;
    match n {
        1 => out.write_bytes(&[0xd4, t])?,
        2 => out.write_bytes(&[0xd5, t])?,
        4 => out.write_bytes(&[0xd6, t])?,
        8 => out.write_bytes(&[0xd7, t])?,
        16 => out.write_bytes(&[0xd8, t])?,
        _ => {
            write_sized(out, [0xc7, 0xc8, 0xc9], n)?;
            out.write_bytes(&[t])?;
        }
    }
    Ok(())
}

/// The payload of a timestamp (spec "Timestamp extension type",
/// serialization pseudo code): 4, 8 or 12 bytes in `buf`, returned as a
/// slice.
pub(crate) fn timestamp_payload(t: Timestamp, buf: &mut [u8; 12]) -> &[u8] {
    let (sec, nsec) = (t.seconds(), t.nanoseconds());
    if sec >> 34 == 0 {
        let data64 = u64::from(nsec) << 34 | sec as u64;
        if data64 & 0xffff_ffff_0000_0000 == 0 {
            buf[..4].copy_from_slice(&(data64 as u32).to_be_bytes());
            &buf[..4]
        } else {
            buf[..8].copy_from_slice(&data64.to_be_bytes());
            &buf[..8]
        }
    } else {
        buf[..4].copy_from_slice(&nsec.to_be_bytes());
        buf[4..].copy_from_slice(&sec.to_be_bytes());
        &buf[..]
    }
}

/// A timestamp as extension type -1 in its smallest form.
pub(crate) fn write_timestamp<W: Output + ?Sized>(
    out: &mut W,
    t: Timestamp,
) -> Result<(), EncodeError> {
    let mut buf = [0u8; 12];
    write_ext(out, -1, timestamp_payload(t, &mut buf))
}
