//! Streaming over `std::io`.

use std::fmt;
use std::io::{self, Read, Write};

use crate::engine::{ReadCore, ReadState, WriteCore};
use crate::options::Options;

/// An [`io::Write`] adapter that base92-encodes everything written to it
/// into an inner writer, in bounded memory (a 1 KiB buffer).
///
/// The final group can only be written once the input ends: call
/// [`finish`](EncoderWriter::finish). Dropping the writer unfinished also
/// finishes it, ignoring errors.
///
/// ```
/// use std::io::Write;
/// use utilify_base92::EncoderWriter;
///
/// let mut enc = EncoderWriter::new(Vec::new());
/// enc.write_all(b"hello ")?;
/// enc.write_all(b"world")?;
/// let out = enc.finish()?;
/// assert_eq!(out, b"Fc_$aOTdKnsM*k");
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct EncoderWriter<W: Write> {
    inner: Option<W>,
    core: Box<WriteCore>,
    /// Set while the inner writer is called, so `Drop` does not write again
    /// after a panic in it.
    panicked: bool,
}

impl<W: Write> EncoderWriter<W> {
    /// Encodes into `inner` with [`Options::SPEC`].
    pub fn new(inner: W) -> Self {
        Self::with_options(inner, Options::SPEC)
    }

    /// Encodes into `inner` with `options`.
    pub fn with_options(inner: W, options: Options) -> Self {
        Self {
            inner: Some(inner),
            core: Box::new(WriteCore::new(options)),
            panicked: false,
        }
    }

    /// The inner writer, `None` after a successful
    /// [`finish`](EncoderWriter::finish).
    pub fn get_ref(&self) -> Option<&W> {
        self.inner.as_ref()
    }

    /// The inner writer, `None` after a successful
    /// [`finish`](EncoderWriter::finish). Writing to it directly interleaves
    /// with buffered output.
    pub fn get_mut(&mut self) -> Option<&mut W> {
        self.inner.as_mut()
    }

    fn drain(&mut self) -> io::Result<()> {
        let Some(inner) = self.inner.as_mut() else {
            return Err(finished_error());
        };
        while !self.core.pending().is_empty() {
            self.panicked = true;
            let r = inner.write(self.core.pending());
            self.panicked = false;
            match r {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write the encoded base92 data",
                    ));
                }
                Ok(n) => self.core.consume(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Writes the final group, flushes, and returns the inner writer.
    ///
    /// Encoding cannot fail, so every error comes from the inner writer
    /// (as with [`std::io::BufWriter`]). Nothing is lost on such an error:
    /// buffered output stays buffered, and calling `finish` again writes
    /// all of it, the final group, and flushes the inner writer again,
    /// returning `Ok` only once every byte has been written and the flush
    /// succeeded. After it succeeds the adapter is spent and further writes
    /// fail. A failed [`Write::write`] has accepted none of that call's
    /// bytes.
    pub fn finish(&mut self) -> io::Result<W> {
        self.drain()?;
        self.core.finish();
        self.drain()?;
        if let Some(inner) = self.inner.as_mut() {
            self.panicked = true;
            let r = inner.flush();
            self.panicked = false;
            r?;
        }
        self.inner.take().ok_or_else(finished_error)
    }
}

fn finished_error() -> io::Error {
    io::Error::other("base92 encoder used after finish")
}

impl<W: Write> Write for EncoderWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.inner.is_none() || self.core.is_finished() {
            return Err(finished_error());
        }
        if buf.is_empty() {
            return Ok(0);
        }
        self.drain()?;
        Ok(self.core.encode(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain()?;
        match self.inner.as_mut() {
            Some(inner) => {
                self.panicked = true;
                let r = inner.flush();
                self.panicked = false;
                r
            }
            None => Err(finished_error()),
        }
    }
}

impl<W: Write> Drop for EncoderWriter<W> {
    fn drop(&mut self) {
        if self.inner.is_some() && !self.panicked {
            let _ = self.finish();
        }
    }
}

impl<W: Write + fmt::Debug> fmt::Debug for EncoderWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncoderWriter")
            .field("inner", &self.inner)
            .field("pending", &self.core.pending().len())
            .field("finished", &self.core.is_finished())
            .finish()
    }
}

/// An [`io::Read`] adapter that decodes base92 read from an inner reader, in
/// bounded memory (two 1 KiB buffers).
///
/// It yields exactly the bytes [`decode_with`](crate::decode_with) would
/// return, whatever the inner reader's chunking. On invalid input it first
/// yields the bytes decoded before the error, then fails with an
/// [`io::Error`] of kind [`InvalidData`](io::ErrorKind::InvalidData) whose
/// inner error is the [`Error`](crate::Error) (same kind and position as
/// `decode_with` reports), and keeps failing with it.
///
/// A `read` call returns once it has decoded output or reached the end of
/// input; every inner read in between consumes input (such as whitespace
/// skipped with [`Options::ignore_whitespace`]), so it never spins without
/// progress, but over an endless whitespace stream it blocks as long as
/// the stream does.
///
/// ```
/// use std::io::Read;
/// use utilify_base92::DecoderReader;
///
/// let mut out = Vec::new();
/// DecoderReader::new(&b"Fc_$aOTdKnsM*k"[..]).read_to_end(&mut out)?;
/// assert_eq!(out, b"hello world");
///
/// let err = DecoderReader::new(&b"Fc_$ aO"[..]).read_to_end(&mut out).unwrap_err();
/// let inner = err.get_ref().and_then(|e| e.downcast_ref::<utilify_base92::Error>());
/// assert_eq!(inner.map(|e| e.position()), Some(4));
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct DecoderReader<R: Read> {
    inner: R,
    core: Box<ReadCore>,
}

impl<R: Read> DecoderReader<R> {
    /// Decodes from `inner` with [`Options::SPEC`].
    pub fn new(inner: R) -> Self {
        Self::with_options(inner, Options::SPEC)
    }

    /// Decodes from `inner` with `options`.
    pub fn with_options(inner: R, options: Options) -> Self {
        Self {
            inner,
            core: Box::new(ReadCore::new(options)),
        }
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader. Reading from it directly skips that input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader. Input already read from it but not yet decoded is
    /// lost.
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
            let n = self.core.take(buf);
            if n > 0 {
                return Ok(n);
            }
            match self.core.state() {
                ReadState::Done => return Ok(0),
                ReadState::Failed(e) => return Err(e.into()),
                ReadState::Reading => {}
            }
            let got = match self.inner.read(&mut self.core.input) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            self.core.feed(got);
        }
    }
}

impl<R: Read + fmt::Debug> fmt::Debug for DecoderReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecoderReader")
            .field("inner", &self.inner)
            .field("state", &self.core.state())
            .finish()
    }
}
