//! Byte sinks and the low-level streaming encoder.

#[cfg(not(feature = "std"))]
use alloc::vec::Vec;

use crate::encode::{EncodeOptions, float_bytes, head};
use crate::error::Error;
use crate::value::{Simple, Value};

/// Where encoders write: a `Vec<u8>`, or with the `std` feature any
/// [`std::io::Write`].
pub trait Write {
    /// Writes all of `buf`.
    fn write_all(&mut self, buf: &[u8]) -> Result<(), Error>;
}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> Write for W {
    fn write_all(&mut self, buf: &[u8]) -> Result<(), Error> {
        std::io::Write::write_all(self, buf).map_err(Error::from)
    }
}

#[cfg(not(feature = "std"))]
impl Write for Vec<u8> {
    fn write_all(&mut self, buf: &[u8]) -> Result<(), Error> {
        self.extend_from_slice(buf);
        Ok(())
    }
}

#[cfg(not(feature = "std"))]
impl<W: Write + ?Sized> Write for &mut W {
    fn write_all(&mut self, buf: &[u8]) -> Result<(), Error> {
        (**self).write_all(buf)
    }
}

/// A low-level streaming encoder: writes heads and items straight to a
/// sink, in preferred serialization (§4.1), in bounded memory.
///
/// Use it to produce output too large to hold as a [`Value`], or with
/// indefinite-length items whose content is produced piece by piece. The
/// encoder does not track nesting: the output is well-formed when the
/// caller writes the announced number of items (and a
/// [`end`](Self::end) for each indefinite-length item).
///
/// ```
/// use utilify_cbor::{decode, Encoder};
///
/// let mut e = Encoder::new(Vec::new());
/// e.begin_map()?;                       // {_
/// e.text("a")?.unsigned(1)?;            //   "a": 1,
/// e.text("b")?.array(2)?;               //   "b": [
/// e.int(-2)?.float(1.5)?;               //      -2, 1.5]
/// e.end()?;                             // }
/// let bytes = e.into_inner();
/// assert_eq!(bytes, [0xbf, 0x61, 0x61, 0x01, 0x61, 0x62, 0x82, 0x21, 0xf9, 0x3e, 0x00, 0xff]);
/// assert_eq!(decode(&bytes)?.to_string(), r#"{_ "a": 1, "b": [-2, 1.5]}"#);
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Encoder<W> {
    out: W,
    canonical_nan: bool,
}

impl<W: Write> Encoder<W> {
    /// An encoder writing to `out`.
    pub const fn new(out: W) -> Self {
        Encoder {
            out,
            canonical_nan: false,
        }
    }

    /// Write every NaN as `0xf97e00` (§4.2.2).
    #[must_use]
    pub fn canonical_nan(mut self, yes: bool) -> Self {
        self.canonical_nan = yes;
        self
    }

    /// The sink.
    pub fn into_inner(self) -> W {
        self.out
    }

    /// The sink.
    pub fn get_ref(&self) -> &W {
        &self.out
    }

    /// The sink.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    fn head(&mut self, major: u8, arg: u64) -> Result<&mut Self, Error> {
        let (b, n) = head(major, arg);
        self.out.write_all(&b[..n])?;
        Ok(self)
    }

    /// Writes bytes as they are (for content already encoded).
    pub fn raw(&mut self, bytes: &[u8]) -> Result<&mut Self, Error> {
        self.out.write_all(bytes)?;
        Ok(self)
    }

    /// An unsigned integer (major type 0).
    pub fn unsigned(&mut self, n: u64) -> Result<&mut Self, Error> {
        self.head(0, n)
    }

    /// The negative integer `-1 - n` (major type 1).
    pub fn negative(&mut self, n: u64) -> Result<&mut Self, Error> {
        self.head(1, n)
    }

    /// An integer.
    pub fn int(&mut self, n: i64) -> Result<&mut Self, Error> {
        if n >= 0 {
            self.head(0, n as u64)
        } else {
            self.head(1, !(n as u64))
        }
    }

    /// An integer, as a bignum (tag 2 or 3, §3.4.3) when it does not fit a
    /// basic integer.
    pub fn int128(&mut self, n: i128) -> Result<&mut Self, Error> {
        let v = Value::from(n);
        self.value(&v, &EncodeOptions::PREFERRED)
    }

    /// A definite-length byte string.
    pub fn bytes(&mut self, b: &[u8]) -> Result<&mut Self, Error> {
        self.head(2, b.len() as u64)?;
        self.raw(b)
    }

    /// A definite-length text string.
    pub fn text(&mut self, t: &str) -> Result<&mut Self, Error> {
        self.head(3, t.len() as u64)?;
        self.raw(t.as_bytes())
    }

    /// The head of a byte string of `len` bytes; write the bytes with
    /// [`raw`](Self::raw).
    pub fn bytes_header(&mut self, len: u64) -> Result<&mut Self, Error> {
        self.head(2, len)
    }

    /// The head of a text string of `len` bytes; write the UTF-8 bytes with
    /// [`raw`](Self::raw).
    pub fn text_header(&mut self, len: u64) -> Result<&mut Self, Error> {
        self.head(3, len)
    }

    /// Starts an indefinite-length byte string: write definite-length
    /// [`bytes`](Self::bytes) chunks, then [`end`](Self::end).
    pub fn begin_bytes(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0x5f])
    }

    /// Starts an indefinite-length text string: write definite-length
    /// [`text`](Self::text) chunks, then [`end`](Self::end).
    pub fn begin_text(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0x7f])
    }

    /// The head of an array of `len` items.
    pub fn array(&mut self, len: u64) -> Result<&mut Self, Error> {
        self.head(4, len)
    }

    /// Starts an indefinite-length array; finish with [`end`](Self::end).
    pub fn begin_array(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0x9f])
    }

    /// The head of a map of `len` entries (write `2 * len` items).
    pub fn map(&mut self, len: u64) -> Result<&mut Self, Error> {
        self.head(5, len)
    }

    /// Starts an indefinite-length map; finish with [`end`](Self::end).
    pub fn begin_map(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0xbf])
    }

    /// The "break" stop code that ends an indefinite-length item.
    pub fn end(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0xff])
    }

    /// A tag head; write the content next.
    pub fn tag(&mut self, number: u64) -> Result<&mut Self, Error> {
        self.head(6, number)
    }

    /// `false` or `true`.
    pub fn bool(&mut self, b: bool) -> Result<&mut Self, Error> {
        self.raw(&[if b { 0xf5 } else { 0xf4 }])
    }

    /// `null`.
    pub fn null(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0xf6])
    }

    /// `undefined`.
    pub fn undefined(&mut self) -> Result<&mut Self, Error> {
        self.raw(&[0xf7])
    }

    /// A simple value.
    pub fn simple(&mut self, s: Simple) -> Result<&mut Self, Error> {
        let n = s.get();
        if n < 24 {
            self.raw(&[0xe0 | n])
        } else {
            self.raw(&[0xf8, n])
        }
    }

    /// A float, in the shortest width that holds it exactly (§4.1).
    pub fn float(&mut self, f: f64) -> Result<&mut Self, Error> {
        let (b, n) = float_bytes(f, self.canonical_nan);
        self.raw(&b[..n])
    }

    /// A whole value, encoded and written in pieces of at most 64 KiB.
    pub fn value(&mut self, v: &Value, opts: &EncodeOptions) -> Result<&mut Self, Error> {
        opts.encode_to_writer(v, &mut self.out)?;
        Ok(self)
    }
}
