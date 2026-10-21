//! `std::io` adapters.

use std::io::{self, Read, Write};

use crate::buffer::{DecodeBuffer, EncodeBuffer, Step};
use crate::options::{DecodeOptions, EncodeOptions};

pub(crate) fn after_finish() -> io::Error {
    io::Error::other("write to a Quoted-Printable encoder after finish")
}

/// Encodes everything written to it as Quoted-Printable into `W`.
///
/// Call [`finish`](Self::finish) when done: the last octet of the input is
/// only written then, because rule 3 of RFC 2045 §6.7 depends on whether it
/// ends a line. Dropping the writer without finishing loses it.
///
/// ```
/// use std::io::Write;
/// use utilify_quoted_printable::EncoderWriter;
///
/// let mut writer = EncoderWriter::new(Vec::new());
/// writer.write_all(b"caf\xE9 au lait ")?;
/// writer.finish()?;
/// assert_eq!(writer.into_inner(), b"caf=E9 au lait=20");
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// Memory use is bounded: each `write` encodes at most 8 KiB of its input,
/// and that output is written to `W` before more input is taken.
#[derive(Debug)]
pub struct EncoderWriter<W: Write> {
    inner: W,
    buffer: EncodeBuffer,
}

impl<W: Write> EncoderWriter<W> {
    /// Encodes into `inner` with [`EncodeOptions::RFC2045`].
    pub const fn new(inner: W) -> Self {
        Self::with_options(inner, EncodeOptions::RFC2045)
    }

    /// Encodes into `inner` with the given options.
    pub const fn with_options(inner: W, options: EncodeOptions) -> Self {
        Self {
            inner,
            buffer: EncodeBuffer::new(options),
        }
    }

    /// The options in use.
    pub const fn options(&self) -> &EncodeOptions {
        self.buffer.options()
    }

    /// Writes the end of the encoding and flushes `W`. Further writes fail.
    ///
    /// Encoding has no data errors, so a failure always comes from `W`;
    /// like [`std::io::BufWriter`], calling `finish` again retries: it
    /// writes whatever is still pending and flushes, and returns `Ok` only
    /// once every encoded octet has been accepted by `W`.
    ///
    /// # Errors
    ///
    /// Errors from `W`.
    pub fn finish(&mut self) -> io::Result<()> {
        self.buffer.finish();
        self.drain()?;
        self.inner.flush()
    }

    /// The underlying writer.
    pub const fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The underlying writer. Writing to it directly interleaves with the
    /// encoded output.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Returns the underlying writer. Encoded output not yet written to it
    /// (see [`finish`](Self::finish)) is lost.
    pub fn into_inner(self) -> W {
        self.inner
    }

    fn drain(&mut self) -> io::Result<()> {
        while !self.buffer.pending().is_empty() {
            match self.inner.write(self.buffer.pending()) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.buffer.advance(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl<W: Write> Write for EncoderWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.buffer.is_finished() {
            return Err(after_finish());
        }
        if buf.is_empty() {
            return Ok(0);
        }
        self.drain()?;
        Ok(self.buffer.accept(buf))
    }

    /// Writes all encoded output so far and flushes `W`. Octets the encoder
    /// holds back (at most two) stay held; see [`EncoderWriter::finish`].
    fn flush(&mut self) -> io::Result<()> {
        self.drain()?;
        self.inner.flush()
    }
}

/// Decodes the Quoted-Printable read from `R`.
///
/// Decoding errors are returned as [`std::io::Error`]s of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) wrapping the crate's
/// [`Error`](crate::Error); octets decoded before the error are returned
/// first.
///
/// ```
/// use std::io::Read;
/// use utilify_quoted_printable::{DecoderReader, Error};
///
/// let mut decoded = Vec::new();
/// DecoderReader::new(&b"caf=E9 =\r\nau lait"[..]).read_to_end(&mut decoded)?;
/// assert_eq!(decoded, b"caf\xE9 au lait");
///
/// let error = DecoderReader::new(&b"bad=zz"[..]).read_to_end(&mut decoded).unwrap_err();
/// let inner = error.get_ref().and_then(|e| e.downcast_ref::<Error>());
/// assert_eq!(inner, Some(&Error::InvalidEscape { position: 3 }));
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// Memory use is bounded: input is read 8 KiB at a time.
#[derive(Debug)]
pub struct DecoderReader<R: Read> {
    inner: R,
    buffer: DecodeBuffer,
}

impl<R: Read> DecoderReader<R> {
    /// Decodes from `inner` with [`DecodeOptions::STRICT`].
    pub fn new(inner: R) -> Self {
        Self::with_options(inner, DecodeOptions::STRICT)
    }

    /// Decodes from `inner` with the given options.
    pub fn with_options(inner: R, options: DecodeOptions) -> Self {
        Self {
            inner,
            buffer: DecodeBuffer::new(options),
        }
    }

    /// The options in use.
    pub const fn options(&self) -> &DecodeOptions {
        self.buffer.options()
    }

    /// The underlying reader.
    pub const fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The underlying reader. Reading from it directly skips that input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Returns the underlying reader. Input already read from it but not
    /// yet returned decoded is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for DecoderReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            match self.buffer.step() {
                Step::Output => return Ok(self.buffer.copy_to(buf)),
                Step::Failed(error) => return Err(error.into()),
                Step::Done => return Ok(0),
                Step::NeedInput => {
                    let n = self.inner.read(self.buffer.input())?;
                    self.buffer.consume(n);
                }
            }
        }
    }
}
