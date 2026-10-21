//! Encoding and decoding options, and the operations that take them.

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};
use core::fmt;

use crate::alphabet::Alphabet;
use crate::display::Base45Display;
use crate::engine::{self, SliceOutput};
use crate::error::{Error, ErrorKind};

/// What to do with characters that are not in the alphabet when decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum NonAlphabet {
    /// Fail with [`ErrorKind::InvalidCharacter`], as RFC 9285, Section 6
    /// requires.
    #[default]
    Reject,
    /// Ignore them, and form groups from the remaining symbols. Bytes that
    /// are not valid UTF-8 are ignored too. Useful for input that has been
    /// wrapped, indented or otherwise mixed with separators. This goes beyond
    /// RFC 9285, which says a decoder MUST reject such input (Section 6); the
    /// group checks still apply to what remains.
    Skip,
}

/// Encoding and decoding options: an [`Alphabet`] and a [`NonAlphabet`]
/// policy. Every operation of the crate is available as a method, so a
/// configured `Options` works like an engine.
///
/// ```
/// use utilify_base45::{Alphabet, NonAlphabet, Options};
///
/// const LENIENT: Options = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
/// assert_eq!(LENIENT.decode("%69 VD92\nEX0")?, b"Hello!!");
///
/// let lower = Alphabet::new("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS")?;
/// let custom = Options::rfc9285().with_alphabet(lower);
/// assert_eq!(custom.encode(b"AB"), "lli");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Options {
    alphabet: Alphabet,
    non_alphabet: NonAlphabet,
}

impl Options {
    /// Strict RFC 9285 with the Table 1 alphabet (the default).
    pub const RFC9285: Options = Options {
        alphabet: Alphabet::RFC9285,
        non_alphabet: NonAlphabet::Reject,
    };

    /// Same as [`Options::RFC9285`].
    #[must_use]
    pub const fn rfc9285() -> Options {
        Options::RFC9285
    }

    /// Uses `alphabet` instead of the RFC 9285 alphabet.
    #[must_use]
    pub const fn with_alphabet(mut self, alphabet: Alphabet) -> Options {
        self.alphabet = alphabet;
        self
    }

    /// Sets how decoding treats characters outside the alphabet.
    #[must_use]
    pub const fn with_non_alphabet(mut self, non_alphabet: NonAlphabet) -> Options {
        self.non_alphabet = non_alphabet;
        self
    }

    /// The alphabet.
    #[must_use]
    pub const fn alphabet(&self) -> &Alphabet {
        &self.alphabet
    }

    /// The non-alphabet policy.
    #[must_use]
    pub const fn non_alphabet(&self) -> NonAlphabet {
        self.non_alphabet
    }

    /// Exact length in bytes of the UTF-8 encoding of `input`, or `None` on
    /// overflow. Constant time when every symbol of the alphabet has the
    /// same UTF-8 width (always for the RFC 9285 alphabet, where it equals
    /// [`encoded_len`](crate::encoded_len)), linear otherwise.
    ///
    /// ```
    /// use utilify_base45::{Alphabet, Options};
    ///
    /// assert_eq!(Options::RFC9285.encoded_byte_len(b"Hello!!"), Some(11));
    /// let a = Alphabet::new("é123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:")?;
    /// assert_eq!(Options::RFC9285.with_alphabet(a).encoded_byte_len(&[0]), Some(4));
    /// # Ok::<(), utilify_base45::AlphabetError>(())
    /// ```
    #[must_use]
    pub fn encoded_byte_len(&self, input: &[u8]) -> Option<usize> {
        let symbols = crate::encoded_len(input.len())?;
        if let Some(w) = self.alphabet.uniform_width() {
            return symbols.checked_mul(w);
        }
        let mut total = 0usize;
        let mut buf = [0u8; 512];
        let mut rest = input;
        while !rest.is_empty() {
            let (consumed, written) = engine::encode_some(&self.alphabet, rest, &mut buf, true);
            total = total.checked_add(written)?;
            rest = &rest[consumed..];
            if consumed == 0 {
                break;
            }
        }
        Some(total)
    }

    /// Encodes `input` (RFC 9285, Section 4).
    #[cfg(feature = "alloc")]
    #[must_use]
    pub fn encode(&self, input: &[u8]) -> String {
        let mut out = String::new();
        self.encode_into(input, &mut out);
        out
    }

    /// Encodes `input`, appending to `out`.
    #[cfg(feature = "alloc")]
    pub fn encode_into(&self, input: &[u8], out: &mut String) {
        // Reserve the exact output size (or, if it would overflow, the lower
        // bound of one byte per symbol and let pushes grow it) when the
        // whole string stays within `isize::MAX`, the most a `String` can
        // hold: reserving past that panics even when the actual output fits.
        let symbols = crate::encoded_len(input.len()).unwrap_or(usize::MAX);
        let upper = symbols.checked_mul(self.alphabet.max_width());
        let fits = |extra: usize| {
            out.len()
                .checked_add(extra)
                .is_some_and(|total| total <= isize::MAX as usize)
        };
        match upper {
            Some(upper) if fits(upper) => out.reserve(upper),
            _ if fits(symbols) => out.reserve(symbols),
            _ => {}
        }
        let _ = engine::encode_chunked::<core::convert::Infallible>(&self.alphabet, input, |s| {
            out.push_str(s);
            Ok(())
        });
    }

    /// Encodes `input` into `out` as UTF-8, returning the number of bytes
    /// written. Needs no allocation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::OutputTooSmall`] if `out` is shorter than
    /// [`encoded_byte_len`](Options::encoded_byte_len); its position is the
    /// offset of the first input byte that did not fit. `out` holds the
    /// encoding of the bytes before it.
    pub fn encode_to_slice(&self, input: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        let (consumed, written) = engine::encode_some(&self.alphabet, input, out, true);
        if consumed < input.len() {
            return Err(Error::new(ErrorKind::OutputTooSmall, consumed));
        }
        Ok(written)
    }

    /// Encodes `input` to a [`fmt::Write`] (a `String`, a `Formatter`, ...).
    ///
    /// # Errors
    ///
    /// Only those of `out`.
    pub fn encode_to_fmt<W: fmt::Write + ?Sized>(&self, input: &[u8], out: &mut W) -> fmt::Result {
        engine::encode_chunked(&self.alphabet, input, |s| out.write_str(s))
    }

    /// A [`Display`](fmt::Display) wrapper that encodes `input` lazily when
    /// formatted.
    #[must_use]
    pub const fn display<'a>(&'a self, input: &'a [u8]) -> Base45Display<'a> {
        Base45Display::new(input, self)
    }

    /// Decodes `input`, text in UTF-8 (RFC 9285, Section 4, with the checks
    /// of Section 6). Bytes that are not valid UTF-8 are treated as
    /// characters outside the alphabet.
    ///
    /// # Errors
    ///
    /// See [`ErrorKind`]; the error carries the byte offset.
    #[cfg(feature = "alloc")]
    pub fn decode(&self, input: impl AsRef<[u8]>) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.decode_into(input.as_ref(), &mut out)?;
        Ok(out)
    }

    /// Decodes `input`, appending to `out`, and returns the number of bytes
    /// appended. On error `out` is left exactly as it was (length, contents
    /// and capacity): the input is validated in a first pass that allocates
    /// nothing, then `out` grows once by the exact decoded length.
    ///
    /// # Errors
    ///
    /// As for [`decode`](Options::decode).
    #[cfg(feature = "alloc")]
    pub fn decode_into(&self, input: &[u8], out: &mut Vec<u8>) -> Result<usize, Error> {
        // Reserve from validated work only (pass 1 checks everything and
        // counts the output; Base45 decoding is cheap and linear).
        let mut count = engine::CountOutput(0);
        engine::decode_all(self, input, &mut count)?;
        let start = out.len();
        out.reserve_exact(count.0);
        match engine::decode_all(self, input, out) {
            Ok(()) => Ok(out.len() - start),
            Err(e) => {
                // Unreachable: pass 1 accepted the same input.
                out.truncate(start);
                Err(e)
            }
        }
    }

    /// Decodes `input` into `out`, returning the number of bytes written.
    /// Needs no allocation; an `out` of
    /// [`decoded_len_estimate`](crate::decoded_len_estimate)`(input.len())`
    /// bytes is always enough.
    ///
    /// # Errors
    ///
    /// Any [`ErrorKind`] of a malformed input (as for `decode`), plus
    /// [`ErrorKind::OutputTooSmall`]
    /// (at the offset of the group that did not fit) if `out` is too short.
    /// Input is checked up to that point only. On error the contents of
    /// `out` are unspecified.
    pub fn decode_to_slice(&self, input: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        let mut sink = SliceOutput { buf: out, len: 0 };
        engine::decode_all(self, input, &mut sink)?;
        Ok(sink.len)
    }
}

impl Default for Options {
    fn default() -> Self {
        Options::RFC9285
    }
}

impl From<Alphabet> for Options {
    fn from(alphabet: Alphabet) -> Options {
        Options::RFC9285.with_alphabet(alphabet)
    }
}
