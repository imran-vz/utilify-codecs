//! `std::io` adapters: [`DumpWriter`], [`DumpReader`] and the plain-hex
//! [`EncoderWriter`] and [`DecoderReader`].

use std::io::{self, BufRead, Read, Write};

use crate::format::Dumper;
use crate::hex::{self, Delimiter, EncodeOptions};
use crate::layout::Layout;
use crate::parse::ParseOptions;
use crate::stream::{Decode, Encode, HexDecoder, LineDecoder, Next, PIECE, ReadCore, WriteCore};

/// Writes all pending output of `core` to `w`, rendering held-back text a
/// piece at a time.
fn drain<E: Encode, W: Write>(core: &mut WriteCore<E>, w: &mut W) -> io::Result<()> {
    while core.has_output() {
        if core.pending().is_empty() {
            core.refill(PIECE);
            continue;
        }
        match w.write(core.pending()) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => core.advance(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// A writer's inner writer is taken only by `finish`, which consumes it, so
// it is present whenever a method can be called.
fn present<W>(w: &Option<W>) -> &W {
    match w {
        Some(w) => w,
        None => unreachable!("the inner writer is present until finish"),
    }
}

fn present_mut<W>(w: &mut Option<W>) -> &mut W {
    match w {
        Some(w) => w,
        None => unreachable!("the inner writer is present until finish"),
    }
}

fn finished_error() -> io::Error {
    io::Error::other("write after finish")
}

/// `io::Write::write` for an encoding writer: pending output first (so an
/// error consumes no input), then a bounded chunk of `buf`, whose output is
/// written eagerly (an error there resurfaces on the next call).
fn write<E: Encode, W: Write>(
    core: &mut WriteCore<E>,
    inner: Option<&mut W>,
    buf: &[u8],
) -> io::Result<usize> {
    let Some(w) = inner else {
        return Err(finished_error());
    };
    if core.is_finished() {
        return Err(finished_error());
    }
    drain(core, w)?;
    if buf.is_empty() {
        return Ok(0);
    }
    let (n, _) = core.accept(buf, PIECE);
    let _ = drain(core, w);
    Ok(n)
}

fn flush<E: Encode, W: Write>(core: &mut WriteCore<E>, inner: Option<&mut W>) -> io::Result<()> {
    match inner {
        Some(w) => {
            drain(core, w)?;
            w.flush()
        }
        None => Ok(()),
    }
}

fn finish<E: Encode, W: Write>(core: &mut WriteCore<E>, inner: Option<&mut W>) -> io::Result<()> {
    let Some(w) = inner else {
        return Ok(());
    };
    drain(core, w)?;
    core.finish();
    drain(core, w)?;
    w.flush()
}

fn read<D: Decode, R: BufRead>(
    core: &mut ReadCore<D>,
    r: &mut R,
    buf: &mut [u8],
) -> io::Result<usize> {
    loop {
        match core.next(buf) {
            Next::Read(n) => return Ok(n),
            Next::Eof => return Ok(0),
            Next::Fail(e) => return Err(e.into()),
            Next::Fill => {
                let (n, _) = core.feed(r.fill_buf()?);
                r.consume(n);
            }
        }
    }
}

/// A writer that formats the bytes written to it as a hex dump into an
/// inner [`Write`]: lines are written as they complete, offsets continue
/// across writes, and [`finish`](DumpWriter::finish) writes the short last
/// line and the final length line. The output is the same as
/// [`Layout::format_at`] on all the bytes.
///
/// Memory is bounded whatever is written: each `write` takes at most
/// 8 KiB, and the text is written out 64 KiB at a time (a line is at most
/// the layout's [`LayoutLimits::max_line_len`](crate::LayoutLimits::max_line_len),
/// by default [`Layout::MAX_LINE_LEN`]).
///
/// Dropping the writer finishes the dump, ignoring errors; call
/// [`finish`](DumpWriter::finish) to see them.
///
/// ```
/// use std::io::Write;
/// use utilify_hexdump::{DumpWriter, Layout};
/// let mut w = DumpWriter::new(Vec::new(), Layout::hexdump_canonical())?;
/// w.write_all(b"FreeBSD: ")?;
/// w.write_all(b"The power to serve\n")?;
/// let out = w.finish()?;
/// assert_eq!(out, Layout::hexdump_canonical().format(b"FreeBSD: The power to serve\n")?.as_bytes());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct DumpWriter<W: Write> {
    inner: Option<W>,
    core: WriteCore<Dumper>,
}

impl<W: Write> DumpWriter<W> {
    /// A writer dumping into `inner` in `layout`, starting at offset 0;
    /// fails, before anything is written, if the layout does not
    /// [validate](Layout::validate).
    pub fn new(inner: W, layout: Layout) -> Result<Self, crate::Error> {
        Ok(DumpWriter {
            inner: Some(inner),
            core: WriteCore::new(Dumper::new(layout)?),
        })
    }

    /// Starts the offsets at `start` (like `hexdump -s` or `xxd -o`); only
    /// before anything is written.
    #[must_use]
    pub fn with_start(mut self, start: u64) -> Self {
        self.core.enc.set_start(start);
        self
    }

    /// The offset of the next byte.
    pub fn offset(&self) -> u64 {
        self.core.enc.offset()
    }

    /// The inner writer.
    pub fn get_ref(&self) -> &W {
        present(&self.inner)
    }

    /// The inner writer. Writing to it directly interleaves with the dump.
    pub fn get_mut(&mut self) -> &mut W {
        present_mut(&mut self.inner)
    }

    /// Writes the end of the dump, flushes, and returns the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        finish(&mut self.core, self.inner.as_mut())?;
        self.inner.take().ok_or_else(finished_error)
    }
}

impl<W: Write> Write for DumpWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write(&mut self.core, self.inner.as_mut(), buf)
    }
    /// Writes the complete lines so far and flushes the inner writer (the
    /// incomplete last line waits for more bytes or `finish`).
    fn flush(&mut self) -> io::Result<()> {
        flush(&mut self.core, self.inner.as_mut())
    }
}

impl<W: Write> Drop for DumpWriter<W> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = finish(&mut self.core, self.inner.as_mut());
        }
    }
}

/// A reader of the bytes a hex dump read from an inner [`BufRead`]
/// describes: lines are parsed as they arrive, and `*` repeats are expanded
/// lazily. It accepts what [`Layout::parse_with`] accepts.
///
/// Memory is bounded by the layout's line length whatever the dump
/// describes: a line is scanned as it arrives and only its first bytes
/// (what a line of the layout can have) are kept, with the line a `*`
/// repeats. [`ParseOptions::max_line_len`] limits how long a line may be;
/// [`ParseOptions::max_len`] still caps the output
/// ([`ErrorKind::TooLarge`](crate::ErrorKind::TooLarge) at the line that
/// crosses it). Errors come in input order, after the bytes of the lines
/// before them, as an [`io::Error`] of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) wrapping the crate's
/// [`Error`](crate::Error) (convert back with `Error::from`).
///
/// ```
/// use std::io::Read;
/// use utilify_hexdump::{DumpReader, Layout, ParseOptions};
/// let dump = "00000000: 4865 6c6c 6f0a                           Hello.\n";
/// let mut r = DumpReader::new(dump.as_bytes(), Layout::xxd(), ParseOptions::new())?;
/// let mut out = Vec::new();
/// r.read_to_end(&mut out)?;
/// assert_eq!(out, b"Hello\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct DumpReader<R: BufRead> {
    inner: R,
    core: ReadCore<LineDecoder>,
}

impl<R: BufRead> DumpReader<R> {
    /// A reader of the dump in `layout` read from `inner`. Fails
    /// ([`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout)) if
    /// the layout is over the size limits (see [`DumpParser::new`](crate::DumpParser::new)).
    pub fn new(inner: R, layout: Layout, opts: ParseOptions) -> Result<Self, crate::Error> {
        Ok(DumpReader {
            inner,
            core: ReadCore::new(LineDecoder::new(layout, opts)?),
        })
    }

    /// The offset of the first byte, once the first line is read (0 unless
    /// [`ParseOptions::any_start_offset`] is on).
    pub fn start(&self) -> Option<u64> {
        self.core.dec.parser.start()
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: BufRead> Read for DumpReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        read(&mut self.core, &mut self.inner, buf)
    }
}

/// A writer that encodes the bytes written to it as a plain hex string
/// into an inner [`Write`]; the output is the same as [`hex::encode`] on
/// all the bytes.
///
/// ```
/// use std::io::Write;
/// use utilify_hexdump::hex::{Delimiter, EncodeOptions, EncoderWriter};
/// let mut w = EncoderWriter::new(Vec::new(), EncodeOptions::new(Delimiter::Colon));
/// w.write_all(b"\xde\xad")?;
/// w.write_all(b"\xbe\xef")?;
/// assert_eq!(w.finish()?, b"de:ad:be:ef");
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug)]
pub struct EncoderWriter<W: Write> {
    inner: Option<W>,
    core: WriteCore<hex::Encoder>,
}

impl<W: Write> EncoderWriter<W> {
    /// A writer encoding into `inner` with `opts`.
    pub fn new(inner: W, opts: EncodeOptions) -> Self {
        EncoderWriter {
            inner: Some(inner),
            core: WriteCore::new(hex::Encoder::new(opts)),
        }
    }

    /// The inner writer.
    pub fn get_ref(&self) -> &W {
        present(&self.inner)
    }

    /// The inner writer.
    pub fn get_mut(&mut self) -> &mut W {
        present_mut(&mut self.inner)
    }

    /// Writes pending output, flushes, and returns the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        finish(&mut self.core, self.inner.as_mut())?;
        self.inner.take().ok_or_else(finished_error)
    }
}

impl<W: Write> Write for EncoderWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write(&mut self.core, self.inner.as_mut(), buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        flush(&mut self.core, self.inner.as_mut())
    }
}

impl<W: Write> Drop for EncoderWriter<W> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = finish(&mut self.core, self.inner.as_mut());
        }
    }
}

/// A reader of the bytes a plain hex string read from an inner [`BufRead`]
/// encodes, decoded strictly as [`hex::decode`] does (errors included, as
/// an [`io::Error`] wrapping the crate's [`Error`](crate::Error)).
///
/// ```
/// use std::io::Read;
/// use utilify_hexdump::hex::DecoderReader;
/// let mut r = DecoderReader::new("48 65\n6c 6c 6f".as_bytes(), None);
/// let mut out = String::new();
/// r.read_to_string(&mut out)?;
/// assert_eq!(out, "Hello");
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug)]
pub struct DecoderReader<R: BufRead> {
    inner: R,
    core: ReadCore<HexDecoder>,
}

impl<R: BufRead> DecoderReader<R> {
    /// A reader decoding `inner`; `delimiter` `None` detects it from the
    /// first bytes, as [`hex::decode`] does.
    pub fn new(inner: R, delimiter: Option<Delimiter>) -> Self {
        DecoderReader {
            inner,
            core: ReadCore::new(HexDecoder::new(delimiter)),
        }
    }

    /// The inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The inner reader.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The inner reader.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: BufRead> Read for DecoderReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        read(&mut self.core, &mut self.inner, buf)
    }
}
