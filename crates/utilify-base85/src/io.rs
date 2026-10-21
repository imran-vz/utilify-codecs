//! Streaming over `std::io`.

use std::io::{self, Read, Write};

use crate::stream::{DecodeBuffer, EncodeBuffer};
use crate::{Options, Result};

/// A writer that encodes the bytes written to it and writes the text to an
/// inner writer, in bounded memory.
///
/// Call [`finish`](Self::finish) to write the final partial group and the
/// `~>` delimiter and to see any error (strict Z85 rejects a total length
/// that is not a multiple of 4). Dropping the writer without `finish` makes
/// a best-effort attempt and ignores errors.
///
/// Codec errors are returned as [`io::Error`]s carrying an
/// [`Error`](crate::Error); recover it with `Error::try_from`.
///
/// ```
/// use std::io::Write;
/// use utilify_base85::{EncoderWriter, Options};
/// let mut w = EncoderWriter::new(Vec::new(), Options::ADOBE)?;
/// w.write_all(b"Hello ")?;
/// w.write_all(b"World!")?;
/// assert_eq!(w.finish()?, b"<~87cURD]i,\"Ebo80~>");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct EncoderWriter<W: Write> {
    inner: Option<W>,
    core: EncodeBuffer,
}

impl<W: Write> EncoderWriter<W> {
    /// Wraps `inner`. Fails if `options` are invalid.
    pub fn new(inner: W, options: Options) -> Result<Self> {
        Ok(EncoderWriter {
            inner: Some(inner),
            core: EncodeBuffer::new(&options)?,
        })
    }

    fn drain(&mut self) -> io::Result<()> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        while !self.core.pending().is_empty() {
            match inner.write(self.core.pending()) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write encoded output",
                    ));
                }
                Ok(n) => self.core.consume(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn finish_inner(&mut self) -> io::Result<()> {
        self.drain()?;
        self.core.finish()?;
        self.drain()?;
        match self.inner.as_mut() {
            Some(w) => w.flush(),
            None => Ok(()),
        }
    }

    /// Writes the end of the encoding and flushes, keeping the writer.
    /// After the first call no more data can be written. A codec failure
    /// (strict Z85 with a length that is not a multiple of 4) is terminal:
    /// every later call returns the same error. I/O errors from the inner
    /// writer can be retried.
    pub fn try_finish(&mut self) -> io::Result<()> {
        self.finish_inner()
    }

    /// Writes the end of the encoding, flushes, and returns the inner
    /// writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.finish_inner()?;
        self.inner
            .take()
            .ok_or_else(|| io::Error::other("encoder already finished"))
    }

    /// The inner writer.
    pub fn get_ref(&self) -> Option<&W> {
        self.inner.as_ref()
    }

    /// The inner writer. Writing to it directly interleaves with the
    /// encoded output.
    pub fn get_mut(&mut self) -> Option<&mut W> {
        self.inner.as_mut()
    }
}

impl<W: Write> Write for EncoderWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.core.is_finished() {
            return Err(io::Error::other("write after finish"));
        }
        if buf.is_empty() {
            return Ok(0);
        }
        self.drain()?;
        Ok(self.core.absorb(buf)?)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain()?;
        match self.inner.as_mut() {
            Some(w) => w.flush(),
            None => Ok(()),
        }
    }
}

impl<W: Write> Drop for EncoderWriter<W> {
    fn drop(&mut self) {
        if self.inner.is_some() && !std::thread::panicking() {
            let _ = self.finish_inner();
        }
    }
}

/// A reader that reads base-85 text from an inner reader and yields the
/// decoded bytes, in bounded memory (a 4 KiB input buffer).
///
/// The input must be complete and valid by the same rules as
/// [`Options::decode`]: the reader reads the inner reader to its end, and
/// an error is reported at the same offset (counted from the first byte
/// read). Codec errors are [`io::ErrorKind::InvalidData`] errors carrying
/// an [`Error`](crate::Error); recover it with `Error::try_from`.
///
/// ```
/// use std::io::Read;
/// use utilify_base85::{DecoderReader, Options};
/// let mut r = DecoderReader::new(&b"<~87cURD]i,\n\"Ebo80~>"[..], Options::ADOBE)?;
/// let mut out = Vec::new();
/// r.read_to_end(&mut out)?;
/// assert_eq!(out, b"Hello World!");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct DecoderReader<R: Read> {
    inner: R,
    core: DecodeBuffer,
}

impl<R: Read> DecoderReader<R> {
    /// Wraps `inner`. Fails if `options` are invalid.
    pub fn new(inner: R, options: Options) -> Result<Self> {
        Ok(DecoderReader {
            inner,
            core: DecodeBuffer::new(&options)?,
        })
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader. Reading from it directly skips input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Unwraps the inner reader; buffered input is lost.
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
            let n = self.core.decode(buf)?;
            if n > 0 {
                return Ok(n);
            }
            if self.core.is_done() {
                return Ok(0);
            }
            if self.core.needs_input() {
                let m = self.inner.read(self.core.input_buf())?;
                self.core.filled(m);
            }
        }
    }
}
