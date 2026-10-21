//! Whole-input encoding and decoding.

#[cfg(feature = "alloc")]
use crate::engine::Sink;
use crate::engine::{Decoder, Encoder, SliceSink, bytes_for_chars, tail_len};
use crate::error::{Error, ErrorKind, Result};
use crate::options::Options;
#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

/// Counts output bytes.
#[cfg(feature = "alloc")]
struct CountSink(usize);

#[cfg(feature = "alloc")]
impl Sink for CountSink {
    fn put(&mut self, _: u8) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Length of the encoding of `n` bytes, or `None` if it overflows `usize`.
///
/// README, DESIGN DECISIONS ¶8: "base92 maps 13 bytes to 16 characters".
///
/// ```
/// use utilify_base92::{Options, encoded_len};
///
/// assert_eq!(encoded_len(11, Options::SPEC), Some(14));
/// assert_eq!(encoded_len(13, Options::SPEC), Some(16));
/// assert_eq!(encoded_len(0, Options::SPEC), Some(1)); // "~"
/// assert_eq!(encoded_len(0, Options::SPEC.empty_marker(false)), Some(0));
/// ```
#[must_use]
pub const fn encoded_len(n: usize, options: Options) -> Option<usize> {
    if n == 0 {
        return Some(if options.empty_marker { 1 } else { 0 });
    }
    match (n / 13).checked_mul(16) {
        // `tail_len` of a value below 13 is at most 15.
        Some(full) => full.checked_add(tail_len((n % 13) as u64) as usize),
        None => None,
    }
}

/// The most bytes `input_len` input bytes can decode to.
///
/// Exact for every input that decodes without skipped whitespace (and is
/// not `"~"`, which decodes to nothing); an upper bound otherwise. Always
/// less than `input_len` for non-empty input.
///
/// ```
/// use utilify_base92::max_decoded_len;
///
/// assert_eq!(max_decoded_len(14), 11); // "Fc_$aOTdKnsM*k" is "hello world"
/// assert_eq!(max_decoded_len(16), 13);
/// ```
#[must_use]
pub const fn max_decoded_len(input_len: usize) -> usize {
    // At most input_len * 13 / 16, so it fits back into usize.
    bytes_for_chars(input_len as u64) as usize
}

/// Encodes `input` with [`Options::SPEC`].
///
/// ```
/// assert_eq!(utilify_base92::encode(b"hello world"), "Fc_$aOTdKnsM*k");
/// assert_eq!(utilify_base92::encode(b""), "~");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(input: &[u8]) -> String {
    encode_with(input, Options::SPEC)
}

/// Encodes `input`.
///
/// The input is read as a bit string, most significant bit first. Each
/// 13 bits `v` become two characters, `v / 91` then `v % 91` (README,
/// DESIGN DECISIONS ¶5: "take 13 bits at a time and produce two output
/// characters with them, using a division and modulo scheme"; ¶9: "the
/// high divisor product as the first bytes"). Up to 6 leftover bits are
/// zero-padded to 6 bits and become one character; 7 to 12 leftover bits
/// are zero-padded to 13 and become two (the README leaves this open; see
/// the crate docs).
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode_with(input: &[u8], options: Options) -> String {
    let mut out = String::new();
    encode_into(input, &mut out, options);
    out
}

/// Encodes `input`, appending to `out`.
///
/// ```
/// let mut s = String::from("data: ");
/// utilify_base92::encode_into(b"hello world", &mut s, Default::default());
/// assert_eq!(s, "data: Fc_$aOTdKnsM*k");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn encode_into(input: &[u8], out: &mut String, options: Options) {
    out.reserve(encoded_len(input.len(), options).unwrap_or(0));
    let mut encoder = Encoder::new(options);
    encoder.push(input, out);
    encoder.finish(out);
}

/// Encodes `input` into `out`, returning the number of bytes written.
///
/// Needs no allocator. Fails with [`ErrorKind::OutputTooSmall`] (and writes
/// nothing) if `out` is shorter than [`encoded_len`].
///
/// ```
/// use utilify_base92::{encode_to_slice, ErrorKind, Options};
///
/// let mut buf = [0u8; 16];
/// let n = encode_to_slice(b"hello world", &mut buf, Options::SPEC)?;
/// assert_eq!(&buf[..n], b"Fc_$aOTdKnsM*k");
///
/// let err = encode_to_slice(b"hello world", &mut buf[..4], Options::SPEC).unwrap_err();
/// assert_eq!(err.kind(), ErrorKind::OutputTooSmall { needed: 14 });
/// # Ok::<(), utilify_base92::Error>(())
/// ```
pub fn encode_to_slice(input: &[u8], out: &mut [u8], options: Options) -> Result<usize> {
    let needed = encoded_len(input.len(), options).unwrap_or(usize::MAX);
    if out.len() < needed {
        return Err(Error::new(ErrorKind::OutputTooSmall { needed }, 0));
    }
    let mut sink = SliceSink::new(out);
    let mut encoder = Encoder::new(options);
    encoder.push(input, &mut sink);
    encoder.finish(&mut sink);
    Ok(sink.len())
}

/// Decodes `input` with [`Options::SPEC`].
///
/// ```
/// assert_eq!(utilify_base92::decode("Fc_$aOTdKnsM*k")?, b"hello world");
/// assert_eq!(utilify_base92::decode("~")?, b"");
/// assert!(utilify_base92::decode("Fc_$aOTdKnsM*l").is_err()); // padding bits set
/// # Ok::<(), utilify_base92::Error>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    decode_with(input, Options::SPEC)
}

/// Decodes `input`.
///
/// The empty string always decodes to empty (README, DESIGN DECISIONS ¶6:
/// "passing an empty string to decode will not cause it to barf"); so does
/// `"~"` when [`Options::empty_marker`] is on.
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_with(input: impl AsRef<[u8]>, options: Options) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decode_into(input, &mut out, options)?;
    Ok(out)
}

/// Decodes `input`, appending to `out`; returns the number of bytes
/// appended. On error `out` is left exactly as it was, capacity included:
/// the input is validated before `out` grows, and then `out` grows only by
/// what the input decodes to.
///
/// ```
/// let mut buf = b"> ".to_vec();
/// let n = utilify_base92::decode_into("Fc_$aOTdKnsM*k", &mut buf, Default::default())?;
/// assert_eq!((n, buf.as_slice()), (11, b"> hello world".as_slice()));
/// # Ok::<(), utilify_base92::Error>(())
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub fn decode_into(input: impl AsRef<[u8]>, out: &mut Vec<u8>, options: Options) -> Result<usize> {
    let input = input.as_ref();
    // Reserve from validated work: a first pass validates the whole input
    // and counts its output without touching `out`, so on error `out` is
    // unchanged, capacity included, and nothing is allocated; the second
    // pass reserves exactly what the valid input decodes to.
    let mut count = CountSink(0);
    let mut decoder = Decoder::new(options);
    decoder.push(input, &mut count)?;
    decoder.finish(&mut count)?;
    out.reserve(count.0);
    let start = out.len();
    let mut decoder = Decoder::new(options);
    let result = decoder.push(input, out).and_then(|()| decoder.finish(out));
    match result {
        Ok(()) => Ok(out.len() - start),
        Err(e) => {
            // Unreachable: the first pass accepted the same input.
            out.truncate(start);
            Err(e)
        }
    }
}

/// Decodes `input` into `out`, returning the number of bytes written.
///
/// Needs no allocator. [`max_decoded_len`] of the input length is always
/// enough. Decoding errors take precedence; if the input is valid but `out`
/// is too short, fails with [`ErrorKind::OutputTooSmall`] giving the exact
/// size. On error the contents of `out` are unspecified: it may already
/// hold bytes decoded before the error was found (for example before
/// [`ErrorKind::NonZeroPadding`] or [`ErrorKind::OutputTooSmall`]).
///
/// ```
/// use utilify_base92::{decode_to_slice, Options};
///
/// let mut buf = [0u8; 16];
/// let n = decode_to_slice("Fc_$aOTdKnsM*k", &mut buf, Options::SPEC)?;
/// assert_eq!(&buf[..n], b"hello world");
/// # Ok::<(), utilify_base92::Error>(())
/// ```
pub fn decode_to_slice(input: impl AsRef<[u8]>, out: &mut [u8], options: Options) -> Result<usize> {
    let mut sink = SliceSink::new(out);
    let mut decoder = Decoder::new(options);
    decoder.push(input.as_ref(), &mut sink)?;
    decoder.finish(&mut sink)?;
    if sink.overflowed() {
        return Err(Error::new(
            ErrorKind::OutputTooSmall { needed: sink.len() },
            0,
        ));
    }
    Ok(sink.len())
}
