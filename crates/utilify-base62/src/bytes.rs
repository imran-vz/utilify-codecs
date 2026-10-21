//! Byte-string encoding and decoding (big-integer radix conversion).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use num_bigint::BigUint;

use crate::error::{Error, ErrorKind, Result};
use crate::options::{LeadingZeros, Options};
use crate::width;

/// Encoded form of a byte string: `zeros` zero symbols, then `digits`.
struct Digits {
    zeros: usize,
    digits: Vec<u8>,
}

impl Digits {
    fn symbols(&self) -> usize {
        self.zeros + self.digits.len()
    }
}

/// Base-62 digits of `bytes` (most significant first; empty for zero).
fn radix_digits(bytes: &[u8]) -> Vec<u8> {
    if bytes.iter().all(|&b| b == 0) {
        return Vec::new();
    }
    BigUint::from_bytes_be(bytes).to_radix_be(62)
}

/// Minimal big-endian bytes of the base-62 `digits` (empty for zero).
fn radix_bytes(digits: &[u8]) -> Vec<u8> {
    let first = digits.iter().position(|&d| d != 0).unwrap_or(digits.len());
    let digits = digits.get(first..).unwrap_or_default();
    if digits.is_empty() {
        return Vec::new();
    }
    // Every digit is below 62, so the conversion cannot fail.
    BigUint::from_radix_be(digits, 62)
        .map(|n| n.to_bytes_be())
        .unwrap_or_default()
}

impl Options {
    fn digits(&self, input: &[u8]) -> Digits {
        let zeros = input.iter().take_while(|&&b| b == 0).count();
        let rest = input.get(zeros..).unwrap_or_default();
        let digits = radix_digits(rest);
        let zeros = match self.leading_zeros() {
            LeadingZeros::Preserve => zeros,
            LeadingZeros::Integer => usize::from(!input.is_empty() && digits.is_empty()),
            LeadingZeros::FixedWidth => {
                // `digits.len() <= w(n)` since the value is below 256^n.
                width::width(input.len())
                    .unwrap_or(0)
                    .saturating_sub(digits.len())
            }
        };
        Digits { zeros, digits }
    }

    fn write_digits(&self, d: &Digits, out: &mut impl fmt::Write) -> fmt::Result {
        let alphabet = self.alphabet();
        let zero = alphabet.sym(0);
        for _ in 0..d.zeros {
            out.write_char(zero)?;
        }
        for &digit in &d.digits {
            out.write_char(alphabet.sym(digit))?;
        }
        Ok(())
    }

    /// Encodes `input` (a big-endian unsigned integer) in base 62.
    ///
    /// Runs in time quadratic in the input length (radix conversion of a
    /// big integer); 100 KB takes tens of milliseconds.
    ///
    /// ```
    /// use utilify_base62::Options;
    /// assert_eq!(Options::new().encode(b"\0Hello"), "05TP3P3v");
    /// assert_eq!(Options::INTEGER.encode(b"\0Hello"), "5TP3P3v");
    /// assert_eq!(Options::FIXED_WIDTH.encode(b"\0Hello"), "005TP3P3v");
    /// ```
    #[must_use]
    pub fn encode(&self, input: &[u8]) -> String {
        let mut out = String::new();
        self.encode_into(input, &mut out);
        out
    }

    /// Encodes `input` and appends the text to `out`.
    pub fn encode_into(&self, input: &[u8], out: &mut String) {
        let d = self.digits(input);
        out.reserve(d.symbols() * self.alphabet().max_symbol_len());
        // Writing to a `String` cannot fail.
        let _ = self.write_digits(&d, out);
    }

    /// A lower bound on the number of symbols `input` encodes to, computed
    /// from its length and leading zeros only (no conversion).
    fn min_symbols(&self, input: &[u8]) -> Option<usize> {
        let zeros = input.iter().take_while(|&&b| b == 0).count();
        let rest = input.len() - zeros;
        // A value with `rest` significant bytes is at least 256^(rest-1),
        // which needs at least w(rest - 1) digits (and at least one).
        let digits = match rest {
            0 => 0,
            r => width::width(r - 1)?.max(1),
        };
        match self.leading_zeros() {
            LeadingZeros::Preserve => zeros.checked_add(digits),
            LeadingZeros::Integer if input.is_empty() => Some(0),
            LeadingZeros::Integer => Some(digits.max(1)),
            LeadingZeros::FixedWidth => width::width(input.len()),
        }
    }

    /// Encodes `input` if the text fits in [`max_input_len`](Options::max_input_len),
    /// so that the decoder with the same options accepts it. Rejects
    /// clearly oversized input before converting it.
    pub(crate) fn encode_limited(&self, input: &[u8]) -> Result<String> {
        let limit = self.max_input_len();
        let too_long = Error::new(ErrorKind::OutputTooLong { limit }, None);
        match self.min_symbols(input) {
            Some(min) if min <= limit => {}
            _ => return Err(too_long),
        }
        let text = self.encode(input);
        if text.len() > limit {
            return Err(too_long);
        }
        Ok(text)
    }

    /// Encodes `input` into `out` as UTF-8 and returns the number of bytes
    /// written. [`max_encoded_len`](Options::max_encoded_len) gives a
    /// buffer size that always suffices.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::OutputTooLong`] if the text would be longer than
    /// [`max_input_len`](Options::max_input_len) (so that the decoder with
    /// the same options accepts everything this writes; checked before any
    /// conversion where the length alone decides), then
    /// [`ErrorKind::BufferTooSmall`] (with the size needed) if `out` is too
    /// short. On error `out` is unchanged.
    pub fn encode_to_slice(&self, input: &[u8], out: &mut [u8]) -> Result<usize> {
        let text = self.encode_limited(input)?;
        copy_to(text.as_bytes(), out)
    }

    /// Encodes `input` into any [`fmt::Write`] sink.
    ///
    /// # Errors
    ///
    /// Whatever the sink returns.
    pub fn encode_to_fmt<W: fmt::Write + ?Sized>(&self, input: &[u8], out: &mut W) -> fmt::Result {
        let d = self.digits(input);
        let mut sink = Sink(out);
        self.write_digits(&d, &mut sink)
    }

    /// A [`fmt::Display`] adapter that encodes `input` when formatted.
    ///
    /// ```
    /// use utilify_base62::Options;
    /// let opts = Options::new();
    /// assert_eq!(format!("id={}", opts.display(b"Hello")), "id=5TP3P3v");
    /// ```
    #[must_use]
    pub fn display<'a>(&'a self, input: &'a [u8]) -> Display<'a> {
        Display {
            options: self,
            input,
        }
    }

    /// Decodes base-62 text into bytes.
    ///
    /// Accepts `&str`, `String`, `&[u8]` or anything else that is bytes.
    /// The input is read as UTF-8 text.
    ///
    /// # Errors
    ///
    /// In this order:
    /// - [`ErrorKind::InputTooLong`] above [`max_input_len`](Options::max_input_len);
    /// - [`ErrorKind::InvalidSymbol`] for the first character outside the
    ///   alphabet, unless [`InvalidSymbols::Skip`](crate::InvalidSymbols::Skip)
    ///   is set, or [`ErrorKind::InvalidUtf8`] if the bytes are not valid
    ///   UTF-8 (in every mode), whichever comes first;
    /// - with [`LeadingZeros::FixedWidth`], [`ErrorKind::InvalidLength`] for
    ///   a symbol count that is no byte length's width, then
    ///   [`ErrorKind::Overflow`] for a value that does not fit.
    ///
    /// ```
    /// use utilify_base62::{ErrorKind, InvalidSymbols, Options};
    ///
    /// let skip = Options::new().with_invalid_symbols(InvalidSymbols::Skip);
    /// assert_eq!(skip.decode("5TP 3P3v\n")?, b"Hello");
    /// assert_eq!(skip.decode(b"5T\xff").unwrap_err().kind(), ErrorKind::InvalidUtf8);
    /// # Ok::<(), utilify_base62::Error>(())
    /// ```
    pub fn decode(&self, input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decode_into(input, &mut out)?;
        Ok(out)
    }

    /// Decodes `input` and appends the bytes to `out`, returning how many
    /// were appended. On error `out` is unchanged.
    ///
    /// # Errors
    ///
    /// As [`decode`](Options::decode).
    pub fn decode_into(&self, input: impl AsRef<[u8]>, out: &mut Vec<u8>) -> Result<usize> {
        let input = input.as_ref();
        // Validate first (limit, UTF-8, symbols) without allocating, then
        // reserve exactly the validated digit count.
        let count = self.scan(input, |_| {})?;
        // The fixed-width length is known from the count alone.
        let fixed_len = match self.leading_zeros() {
            LeadingZeros::FixedWidth => match width::byte_len(count) {
                Some(n) => Some(n),
                None => return Err(Error::new(ErrorKind::InvalidLength { len: count }, None)),
            },
            _ => None,
        };
        let mut digits = Vec::with_capacity(count);
        self.scan(input, |d| digits.push(d))?;
        let start = out.len();
        match self.leading_zeros() {
            LeadingZeros::Preserve => {
                let zeros = digits.iter().take_while(|&&d| d == 0).count();
                let value = radix_bytes(&digits);
                out.reserve(zeros + value.len());
                out.resize(start + zeros, 0);
                out.extend_from_slice(&value);
            }
            LeadingZeros::Integer => {
                if count > 0 {
                    let value = radix_bytes(&digits);
                    if value.is_empty() {
                        out.push(0);
                    } else {
                        out.extend_from_slice(&value);
                    }
                }
            }
            LeadingZeros::FixedWidth => {
                let n = fixed_len.unwrap_or_default();
                let value = radix_bytes(&digits);
                if value.len() > n {
                    return Err(Error::new(ErrorKind::Overflow, None));
                }
                out.reserve(n);
                out.resize(start + n - value.len(), 0);
                out.extend_from_slice(&value);
            }
        }
        Ok(out.len() - start)
    }

    /// Decodes `input` into `out` and returns the number of bytes written.
    /// [`max_decoded_len`](Options::max_decoded_len) gives a buffer size
    /// that always suffices.
    ///
    /// # Errors
    ///
    /// As [`decode`](Options::decode), and [`ErrorKind::BufferTooSmall`]
    /// (with the size needed) if `out` is too short; `out` is then
    /// unchanged.
    pub fn decode_to_slice(&self, input: impl AsRef<[u8]>, out: &mut [u8]) -> Result<usize> {
        let bytes = self.decode(input)?;
        copy_to(&bytes, out)
    }
}

fn copy_to(src: &[u8], out: &mut [u8]) -> Result<usize> {
    match out.get_mut(..src.len()) {
        Some(dst) => {
            dst.copy_from_slice(src);
            Ok(src.len())
        }
        None => Err(Error::new(
            ErrorKind::BufferTooSmall { needed: src.len() },
            None,
        )),
    }
}

/// Lets `encode_to_fmt` accept unsized writers.
struct Sink<'a, W: fmt::Write + ?Sized>(&'a mut W);

impl<W: fmt::Write + ?Sized> fmt::Write for Sink<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.write_str(s)
    }

    fn write_char(&mut self, c: char) -> fmt::Result {
        self.0.write_char(c)
    }
}

/// Formats bytes as base-62 text; made by [`Options::display`] and
/// [`display`](crate::display).
///
/// The conversion runs each time the value is formatted. Width, fill and
/// alignment are honoured.
#[derive(Debug, Clone, Copy)]
pub struct Display<'a> {
    options: &'a Options,
    input: &'a [u8],
}

impl fmt::Display for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if f.width().is_none() && f.precision().is_none() {
            self.options.encode_to_fmt(self.input, f)
        } else {
            f.pad(&self.options.encode(self.input))
        }
    }
}
