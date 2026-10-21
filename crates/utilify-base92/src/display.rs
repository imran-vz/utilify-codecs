//! Encoding through `core::fmt`.

use core::fmt;

use crate::engine::{Encoder, Sink};
use crate::options::Options;

/// Formats bytes as base92 with [`Display`](fmt::Display), without
/// allocating.
///
/// Useful with `write!`, `format_args!` and any [`fmt::Write`], and in
/// `no_std` code.
///
/// ```
/// use utilify_base92::{Base92Display, Options};
///
/// assert_eq!(Base92Display::new(b"hello world").to_string(), "Fc_$aOTdKnsM*k");
/// let empty = Base92Display::with_options(b"", Options::SPEC.empty_marker(false));
/// assert_eq!(format!("[{empty}]"), "[]");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Base92Display<'a> {
    bytes: &'a [u8],
    options: Options,
}

impl<'a> Base92Display<'a> {
    /// Displays `bytes` encoded with [`Options::SPEC`].
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self::with_options(bytes, Options::SPEC)
    }

    /// Displays `bytes` encoded with `options`.
    #[must_use]
    pub const fn with_options(bytes: &'a [u8], options: Options) -> Self {
        Self { bytes, options }
    }
}

/// A small stack buffer of ASCII characters.
struct Chunk {
    buf: [u8; 64],
    len: usize,
}

impl Sink for Chunk {
    fn put(&mut self, byte: u8) {
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = byte;
            self.len += 1;
        }
    }
}

impl Chunk {
    fn flush(&mut self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.buf.get(..self.len).unwrap_or(&[]);
        let result = match core::str::from_utf8(text) {
            Ok(s) => f.write_str(s),
            Err(_) => Err(fmt::Error),
        };
        self.len = 0;
        result
    }
}

impl fmt::Display for Base92Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut encoder = Encoder::new(self.options);
        let mut chunk = Chunk {
            buf: [0; 64],
            len: 0,
        };
        // 32 input bytes make at most (16 * 32 + 24) / 13 = 41 characters.
        for part in self.bytes.chunks(32) {
            encoder.push(part, &mut chunk);
            chunk.flush(f)?;
        }
        encoder.finish(&mut chunk);
        chunk.flush(f)
    }
}
