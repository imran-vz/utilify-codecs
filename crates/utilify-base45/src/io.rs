//! Streaming over `std::io`.

use std::boxed::Box;
use std::io::{self, Read, Write};

use crate::options::Options;
use crate::stream::{DecodeCore, EncodeCore, Next};

/// Encodes everything written to it and writes the Base45 text to an inner
/// [`Write`], in bounded memory (a 1 KiB buffer).
///
/// Call [`finish`](EncoderWriter::finish) at the end: it writes the last
/// symbols (those of an odd final byte) and returns the inner writer. If the
/// encoder is dropped unfinished it finishes on a best-effort basis,
/// ignoring errors. [`flush`](Write::flush) writes out the buffered text but
/// cannot encode an odd byte that may still be paired with the next write.
///
/// ```
/// use std::io::Write;
/// use utilify_base45::EncoderWriter;
///
/// let mut enc = EncoderWriter::new(Vec::new());
/// enc.write_all(b"Hello")?;
/// enc.write_all(b"!!")?;
/// let out = enc.finish()?;
/// assert_eq!(out, b"%69 VD92EX0");
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug)]
pub struct EncoderWriter<W: Write> {
    core: Box<EncodeCore>,
    inner: Option<W>,
}

impl<W: Write> EncoderWriter<W> {
    /// An encoder with the RFC 9285 alphabet.
    pub fn new(inner: W) -> EncoderWriter<W> {
        EncoderWriter::with_options(inner, Options::RFC9285)
    }

    /// An encoder with the given options.
    pub fn with_options(inner: W, options: Options) -> EncoderWriter<W> {
        EncoderWriter {
            core: Box::new(EncodeCore::new(options)),
            inner: Some(inner),
        }
    }

    /// The options.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The inner writer, or `None` after a successful
    /// [`finish`](EncoderWriter::finish).
    pub fn get_ref(&self) -> Option<&W> {
        self.inner.as_ref()
    }

    /// The inner writer, mutably. Writing to it directly interleaves with
    /// the encoded output.
    pub fn get_mut(&mut self) -> Option<&mut W> {
        self.inner.as_mut()
    }

    fn write_out(&mut self) -> io::Result<()> {
        let Some(inner) = self.inner.as_mut() else {
            return Err(finished_error());
        };
        while !self.core.output().is_empty() {
            match inner.write(self.core.output()) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write the buffered Base45 output",
                    ));
                }
                Ok(n) => self.core.consume(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Encodes the final odd byte, if any, writes all buffered output and
    /// returns the inner writer (which is not flushed). After this,
    /// writing fails.
    ///
    /// Encoding itself cannot fail, so every error comes from the inner
    /// writer. As with [`std::io::BufWriter`], `write`, `flush` and `finish`
    /// may be retried after such an error: nothing is lost or written twice,
    /// the retry writes all output still outstanding, and `finish` returns
    /// `Ok` only once every byte has been accepted by the inner writer.
    ///
    /// # Errors
    ///
    /// Those of the inner writer, or an error if already finished.
    pub fn finish(&mut self) -> io::Result<W> {
        self.write_out()?;
        self.core.finish();
        self.write_out()?;
        self.inner.take().ok_or_else(finished_error)
    }
}

fn finished_error() -> io::Error {
    io::Error::other("Base45 encoder already finished")
}

impl<W: Write> Write for EncoderWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_out()?;
        if self.core.is_finished() {
            return Err(finished_error());
        }
        Ok(self.core.encode(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.write_out()?;
        match self.inner.as_mut() {
            Some(inner) => inner.flush(),
            None => Err(finished_error()),
        }
    }
}

impl<W: Write> Drop for EncoderWriter<W> {
    fn drop(&mut self) {
        if self.inner.is_some() && !std::thread::panicking() {
            let _ = self.finish();
        }
    }
}

/// Decodes Base45 text read from an inner [`Read`], in bounded memory
/// (fixed buffers of under 1.5 KiB), with the same checks and error
/// positions as [`decode`](crate::decode).
///
/// A decoding error is returned as an [`io::Error`] of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) whose inner error is the
/// crate's [`Error`](crate::Error), with the byte offset in the stream; the
/// bytes decoded before it are returned first, and later reads return the
/// same error. Errors of the inner reader are passed through.
///
/// ```
/// use std::io::Read;
/// use utilify_base45::{DecoderReader, Error, ErrorKind};
///
/// let mut out = Vec::new();
/// DecoderReader::new(&b"%69 VD92EX0"[..]).read_to_end(&mut out)?;
/// assert_eq!(out, b"Hello!!");
///
/// let err = DecoderReader::new(&b"BB8A"[..]).read_to_end(&mut out).unwrap_err();
/// let inner = err.get_ref().and_then(|e| e.downcast_ref::<Error>()).unwrap();
/// assert_eq!((inner.kind(), inner.position()), (ErrorKind::DanglingSymbol, 3));
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug)]
pub struct DecoderReader<R: Read> {
    core: Box<DecodeCore>,
    inner: R,
}

impl<R: Read> DecoderReader<R> {
    /// A strict RFC 9285 decoder.
    pub fn new(inner: R) -> DecoderReader<R> {
        DecoderReader::with_options(inner, Options::RFC9285)
    }

    /// A decoder with the given options.
    pub fn with_options(inner: R, options: Options) -> DecoderReader<R> {
        DecoderReader {
            core: Box::new(DecodeCore::new(options)),
            inner,
        }
    }

    /// The options.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader, mutably. Reading from it directly skips input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader. Buffered input and output are lost.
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
            if self.core.has_output() {
                return Ok(self.core.take_output(buf));
            }
            match self.core.next() {
                Next::Error(e) => return Err(e.into()),
                Next::Eof => return Ok(0),
                Next::Read => {
                    let n = self.inner.read(self.core.input_buf())?;
                    self.core.decode_read(n);
                }
            }
        }
    }
}
