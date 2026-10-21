//! [`std::io`] adapters.
//!
//! Readers wrap a source of input bytes and yield transformed bytes; writers
//! accept input bytes and write transformed bytes to the wrapped writer.
//! Input must be UTF-8. Parse errors (with [`ErrorMode::Strict`]) and UTF-8
//! errors are returned as [`io::ErrorKind::InvalidData`] with this crate's
//! [`Error`](crate::Error) as the inner error:
//!
//! ```
//! use std::io::Read;
//! use utilify_html_entities::{io::DecoderReader, DecodeOptions, Error};
//! let mut r = DecoderReader::new(&b"&copy 2024"[..], DecodeOptions::STRICT);
//! let e = r.read_to_end(&mut Vec::new()).unwrap_err();
//! assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
//! let inner = e.get_ref().and_then(|e| e.downcast_ref::<Error>()).unwrap();
//! assert_eq!(inner.position().unwrap().offset, 0);
//! ```
//!
//! Memory use is bounded: a 4 KiB input buffer (readers) and the output of
//! one 4 KiB input chunk.
//!
//! [`ErrorMode::Strict`]: crate::ErrorMode::Strict

use std::io::{self, Read, Write};

use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::pipe::{Pipe, Transform};
use crate::stream::{StreamDecoder, StreamEncoder};

fn read_impl<R: Read, T: Transform>(
    inner: &mut R,
    pipe: &mut Pipe<T>,
    buf: &mut [u8],
) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        if !pipe.pending().is_empty() {
            return Ok(pipe.take(buf));
        }
        pipe.error()?;
        if pipe.is_finished() {
            return Ok(0);
        }
        let n = loop {
            match inner.read(&mut pipe.input) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => break r?,
            }
        };
        pipe.feed_input(n)?;
    }
}

fn drain<W: Write, T: Transform>(inner: &mut W, pipe: &mut Pipe<T>) -> io::Result<()> {
    while !pipe.pending().is_empty() {
        match inner.write(pipe.pending()) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => pipe.consume(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_impl<W: Write, T: Transform>(
    inner: &mut W,
    pipe: &mut Pipe<T>,
    buf: &[u8],
) -> io::Result<usize> {
    drain(inner, pipe)?;
    if pipe.is_finished() {
        return Err(io::Error::other("write after finish"));
    }
    let n = pipe.feed(buf)?;
    // The input is consumed, so this call succeeds; output that cannot be
    // handed on now goes on the next write, flush or finish (which report
    // the error if it persists).
    let _ = drain(inner, pipe);
    Ok(n)
}

macro_rules! reader {
    ($(#[$m:meta])* $name:ident, $transform:ty, $options:ty, $new:expr) => {
        $(#[$m])*
        #[derive(Debug)]
        pub struct $name<R> {
            inner: R,
            pipe: Pipe<$transform>,
        }

        impl<R> $name<R> {
            /// Wraps `inner`.
            pub fn new(inner: R, options: $options) -> Self {
                Self { inner, pipe: Pipe::reader($new(options)) }
            }
            /// The wrapped reader.
            pub fn get_ref(&self) -> &R {
                &self.inner
            }
            /// The wrapped reader. Reading from it directly loses data.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner
            }
            /// Unwraps the reader. Output not read yet is lost.
            pub fn into_inner(self) -> R {
                self.inner
            }
        }

        impl<R: Read> Read for $name<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                read_impl(&mut self.inner, &mut self.pipe, buf)
            }
        }
    };
}

macro_rules! writer {
    ($(#[$m:meta])* $name:ident, $transform:ty, $options:ty, $new:expr) => {
        $(#[$m])*
        #[derive(Debug)]
        pub struct $name<W> {
            inner: W,
            pipe: Pipe<$transform>,
        }

        impl<W: Write> $name<W> {
            /// Wraps `inner`.
            pub fn new(inner: W, options: $options) -> Self {
                Self { inner, pipe: Pipe::writer($new(options)) }
            }
            /// Ends the input: writes anything still pending and flushes
            /// `inner`. Further writes fail; calling `finish` again only
            /// flushes.
            pub fn finish(&mut self) -> io::Result<()> {
                self.pipe.finish()?;
                drain(&mut self.inner, &mut self.pipe)?;
                self.inner.flush()
            }
            /// The wrapped writer.
            pub fn get_ref(&self) -> &W {
                &self.inner
            }
            /// The wrapped writer. Writing to it directly interleaves with
            /// pending output.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.inner
            }
            /// Unwraps the writer. Call [`finish`](Self::finish) first, or
            /// pending output is lost.
            pub fn into_inner(self) -> W {
                self.inner
            }
        }

        impl<W: Write> Write for $name<W> {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                write_impl(&mut self.inner, &mut self.pipe, buf)
            }
            /// Writes pending output and flushes `inner`. A reference still
            /// open at the end of the input so far stays pending.
            fn flush(&mut self) -> io::Result<()> {
                drain(&mut self.inner, &mut self.pipe)?;
                self.inner.flush()
            }
        }
    };
}

reader!(
    /// Reads HTML text from `R` and yields it with character references
    /// decoded.
    ///
    /// ```
    /// use std::io::Read;
    /// use utilify_html_entities::{io::DecoderReader, DecodeOptions};
    /// let mut out = String::new();
    /// DecoderReader::new(&b"Tom &amp; Jerry"[..], DecodeOptions::STRICT)
    ///     .read_to_string(&mut out)
    ///     .unwrap();
    /// assert_eq!(out, "Tom & Jerry");
    /// ```
    DecoderReader,
    StreamDecoder,
    DecodeOptions,
    StreamDecoder::new
);

reader!(
    /// Reads text from `R` and yields it with characters escaped.
    ///
    /// ```
    /// use std::io::Read;
    /// use utilify_html_entities::{io::EncoderReader, EncodeOptions};
    /// let mut out = String::new();
    /// EncoderReader::new(&b"1 < 2"[..], EncodeOptions::DEFAULT)
    ///     .read_to_string(&mut out)
    ///     .unwrap();
    /// assert_eq!(out, "1 &lt; 2");
    /// ```
    EncoderReader,
    StreamEncoder,
    EncodeOptions,
    StreamEncoder::new
);

writer!(
    /// Accepts HTML text and writes it to `W` with character references
    /// decoded. Call [`finish`](DecoderWriter::finish) at the end: a
    /// reference at the very end of the input (`&amp`) is only decoded then.
    ///
    /// ```
    /// use std::io::Write;
    /// use utilify_html_entities::{io::DecoderWriter, DecodeOptions};
    /// let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::RECOVER);
    /// w.write_all(b"fish &amp chips &amp").unwrap();
    /// w.finish().unwrap();
    /// assert_eq!(w.into_inner(), b"fish & chips &");
    /// ```
    DecoderWriter,
    StreamDecoder,
    DecodeOptions,
    StreamDecoder::new
);

writer!(
    /// Accepts text and writes it to `W` with characters escaped. Call
    /// [`finish`](EncoderWriter::finish) at the end, which checks the input
    /// did not end inside a UTF-8 sequence.
    ///
    /// ```
    /// use std::io::Write;
    /// use utilify_html_entities::{io::EncoderWriter, EncodeOptions};
    /// let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::ASCII_ONLY);
    /// w.write_all("naïve".as_bytes()).unwrap();
    /// w.finish().unwrap();
    /// assert_eq!(w.into_inner(), b"na&#xef;ve");
    /// ```
    EncoderWriter,
    StreamEncoder,
    EncodeOptions,
    StreamEncoder::new
);
