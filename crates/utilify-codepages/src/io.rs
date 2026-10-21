//! `std::io` adapters, and the buffering shared with the async adapters.

use std::fmt;
use std::io::{self, BufRead, Read, Write};

use crate::{Decoder, Encoder, Error};

/// Default buffer size of the adapters.
pub(crate) const DEFAULT_CAPACITY: usize = 8 * 1024;
/// Smallest buffer size `with_capacity` accepts (smaller values are raised).
pub(crate) const MIN_CAPACITY: usize = 16;
/// Most input bytes converted in one step, whatever the buffer capacity, so
/// that the work of a step (and the output it buffers) stays bounded.
pub(crate) const STEP: usize = 64 * 1024;

fn not_utf8() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "stream is not valid UTF-8")
}

// ----------------------------------------------------------- decode core

/// A decoder with its input buffer and the decoded text not yet read.
///
/// Input read into the buffer is converted in steps of at most [`STEP`]
/// bytes (fewer when the caller's buffer is smaller), so the work of a step
/// does not grow with the buffer's capacity.
pub(crate) struct DecodeCore {
    pub(crate) decoder: Decoder,
    input: Box<[u8]>,
    /// `input[start..end]` is read but not yet converted.
    start: usize,
    end: usize,
    /// The wrapped reader reported the end of its input.
    eof: bool,
    text: String,
    pos: usize,
    done: bool,
    error: Option<Error>,
}

impl DecodeCore {
    pub(crate) fn new(capacity: usize, decoder: Decoder) -> Self {
        DecodeCore {
            decoder,
            input: vec![0; capacity.max(MIN_CAPACITY)].into_boxed_slice(),
            start: 0,
            end: 0,
            eof: false,
            text: String::new(),
            pos: 0,
            done: false,
            error: None,
        }
    }

    /// `Some` when text, the end, or an error can be delivered without
    /// converting or reading; `None` when a [`step`](Self::step) is needed.
    pub(crate) fn ready(&mut self) -> Option<io::Result<()>> {
        if self.pos < self.text.len() || (self.done && self.error.is_none()) {
            return Some(Ok(()));
        }
        if let Some(e) = self.error.take() {
            return Some(Err(e.into()));
        }
        None
    }

    /// Converts the next piece of read input: at most `limit` bytes,
    /// clamped to `MIN_CAPACITY..=STEP` (callers pass the room left in
    /// their buffer). Returns `false`, doing nothing, when all read input
    /// has been converted: read into [`input_buf`](Self::input_buf), then
    /// call [`feed`](Self::feed).
    pub(crate) fn step(&mut self, limit: usize) -> bool {
        if self.start == self.end && !self.eof {
            return false;
        }
        self.text.clear();
        self.pos = 0;
        let take = (self.end - self.start).min(limit.clamp(MIN_CAPACITY, STEP));
        let chunk = &self.input[self.start..self.start + take];
        // After the end of input (`feed(0)`) nothing is left to convert.
        let r = self.decoder.decode_partial(chunk, &mut self.text, self.eof);
        self.start += take;
        if self.eof {
            self.done = true;
        }
        if let Err(e) = r {
            self.error = Some(e);
            self.done = true;
        }
        true
    }

    /// The buffer to read into; only when [`step`](Self::step) returned
    /// `false`.
    pub(crate) fn input_buf(&mut self) -> &mut [u8] {
        &mut self.input
    }

    /// The first `n` bytes of the input buffer were read (`n == 0`: end of
    /// input). Nothing is converted yet.
    pub(crate) fn feed(&mut self, n: usize) {
        self.start = 0;
        self.end = n.min(self.input.len());
        if n == 0 {
            self.eof = true;
        }
    }

    pub(crate) fn available(&self) -> &[u8] {
        &self.text.as_bytes()[self.pos..]
    }

    pub(crate) fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.text.len());
    }

    /// Copies available text into `buf`.
    pub(crate) fn copy_to(&mut self, buf: &mut [u8]) -> usize {
        let avail = self.available();
        let n = avail.len().min(buf.len());
        buf[..n].copy_from_slice(&avail[..n]);
        self.consume(n);
        n
    }

    fn buffered(&self) -> usize {
        self.text.len() - self.pos
    }
}

// ----------------------------------------------------------- encode core

/// Why finishing failed because of the data; kept so that every retry
/// fails the same way. (Errors of the wrapped writer are not kept: a retry
/// redoes the outstanding work.)
#[derive(Clone)]
enum DataError {
    NotUtf8,
    Codec(Error),
}

impl DataError {
    fn to_io(&self) -> io::Error {
        match self {
            DataError::NotUtf8 => not_utf8(),
            DataError::Codec(e) => e.clone().into(),
        }
    }
}

#[derive(Clone)]
enum Phase {
    Open,
    /// Finishing was requested: the closing bytes are queued after the
    /// pending output, and writes are rejected.
    Finishing,
    /// Finishing failed because of the data.
    Failed(DataError),
}

/// An encoder with the incomplete UTF-8 character carried between writes
/// and the encoded bytes not yet written.
pub(crate) struct EncodeCore {
    pub(crate) encoder: Encoder,
    tail: [u8; 4],
    tail_len: usize,
    out: Vec<u8>,
    written: usize,
    capacity: usize,
    phase: Phase,
}

impl EncodeCore {
    pub(crate) fn new(capacity: usize, encoder: Encoder) -> Self {
        EncodeCore {
            encoder,
            tail: [0; 4],
            tail_len: 0,
            out: Vec::new(),
            written: 0,
            capacity: capacity.clamp(MIN_CAPACITY, STEP),
            phase: Phase::Open,
        }
    }

    /// Encoded bytes waiting to be written.
    pub(crate) fn pending(&self) -> &[u8] {
        &self.out[self.written..]
    }

    /// `n` pending bytes were written.
    pub(crate) fn advance(&mut self, n: usize) {
        self.written = (self.written + n).min(self.out.len());
        if self.written == self.out.len() {
            self.out.clear();
            self.written = 0;
        }
    }

    /// Encodes the UTF-8 text at the start of `input` (at most `capacity`
    /// bytes of it, and at most [`STEP`], plus what completes a carried
    /// character); returns how
    /// many bytes were accepted. An error means no byte of `input` was
    /// accepted and nothing changed: when the text has an unencodable
    /// character or invalid UTF-8 after some good text, the good prefix is
    /// accepted and the error comes with the next call.
    pub(crate) fn accept(&mut self, input: &[u8]) -> io::Result<usize> {
        if !matches!(self.phase, Phase::Open) {
            return Err(io::Error::other("write after the encoder was finished"));
        }
        // The text to encode: the carried character once complete, then
        // the valid UTF-8 of this chunk.
        let mut tail = self.tail;
        let mut tail_len = self.tail_len;
        let mut from_tail = 0;
        let mut first: &str = "";
        let mut used = 0;
        if tail_len > 0 {
            while tail_len < 4 && used < input.len() {
                tail[tail_len] = input[used];
                tail_len += 1;
                used += 1;
                match std::str::from_utf8(&tail[..tail_len]) {
                    Ok(_) => break,
                    Err(e) if e.error_len().is_some() => return Err(not_utf8()),
                    Err(_) => {}
                }
            }
            match std::str::from_utf8(&tail[..tail_len]) {
                Ok(_) => from_tail = tail_len,
                Err(_) => {
                    // Still incomplete: carry it.
                    self.tail = tail;
                    self.tail_len = tail_len;
                    return Ok(used);
                }
            }
        }
        let tail_text = std::str::from_utf8(&tail[..from_tail]).unwrap_or_default();
        if from_tail > 0 {
            first = tail_text;
        }
        let end = input.len().min(used + self.capacity);
        let chunk = &input[used..end];
        let (text, rest_tail, bad) = match std::str::from_utf8(chunk) {
            Ok(t) => (t, &[][..], false),
            Err(e) => {
                let good = e.valid_up_to();
                let t = std::str::from_utf8(&chunk[..good]).unwrap_or_default();
                match e.error_len() {
                    Some(_) => (t, &[][..], true),
                    None => (t, &chunk[good..], false),
                }
            }
        };
        if bad && first.is_empty() && text.is_empty() {
            return Err(not_utf8());
        }
        let saved = self.encoder.clone();
        let mark = self.out.len();
        let base = self.encoder.position();
        let r = self
            .encoder
            .encode_partial(first, &mut self.out, false)
            .and_then(|()| self.encoder.encode_partial(text, &mut self.out, false));
        match r {
            Ok(()) => {
                self.tail_len = rest_tail.len();
                self.tail[..rest_tail.len()].copy_from_slice(rest_tail);
                Ok(if bad { used + text.len() } else { end })
            }
            Err(e) => {
                // Roll back, then accept the text before the character.
                self.encoder = saved;
                self.out.truncate(mark);
                let at = e.position().and_then(|p| p.checked_sub(base));
                match at {
                    Some(at) if at >= first.len() && used + (at - first.len()) > 0 => {
                        let prefix = &text[..at - first.len()];
                        self.encoder.encode_partial(first, &mut self.out, false)?;
                        self.encoder.encode_partial(prefix, &mut self.out, false)?;
                        self.tail_len = 0;
                        Ok(used + prefix.len())
                    }
                    _ => Err(e.into()),
                }
            }
        }
    }

    /// Queues the characters the encoder holds back (`Encoder::flush`).
    pub(crate) fn flush_encoder(&mut self) -> io::Result<()> {
        if let Phase::Failed(e) = &self.phase {
            return Err(e.to_io());
        }
        if matches!(self.phase, Phase::Open) {
            self.encoder.flush(&mut self.out)?;
        }
        Ok(())
    }

    /// Requests finishing: queues what ends the encoding's shift state
    /// after the pending output, and from then on rejects writes. Calling it
    /// again does nothing; a data error (an incomplete UTF-8 character,
    /// unencodable held-back text) is returned on every call.
    pub(crate) fn finish_encoding(&mut self) -> io::Result<()> {
        match &self.phase {
            Phase::Failed(e) => return Err(e.to_io()),
            Phase::Finishing => return Ok(()),
            Phase::Open => {}
        }
        if self.tail_len > 0 {
            self.phase = Phase::Failed(DataError::NotUtf8);
            return Err(not_utf8());
        }
        if let Err(e) = self.encoder.encode_partial("", &mut self.out, true) {
            self.phase = Phase::Failed(DataError::Codec(e.clone()));
            return Err(e.into());
        }
        self.phase = Phase::Finishing;
        Ok(())
    }

    fn buffered(&self) -> usize {
        self.out.len() - self.written
    }
}

// ------------------------------------------------------------ DecodeReader

/// Reads bytes in a code page from `R` and yields them as UTF-8 text.
///
/// Implements [`Read`] and [`BufRead`] (so `read_to_string` and `lines`
/// work). Memory is bounded: the reader reads one buffer of input (8 KiB by
/// default) at a time and decodes it in steps of at most 64 KiB, and no
/// more than the caller's buffer holds (at least 16 bytes) for `read`; a
/// step buffers at most 4 bytes of text per input byte. A decoding error is returned once the text
/// before it has been read; it is an [`io::Error`] of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) whose inner error is the
/// [`Error`] (`e.get_ref().and_then(|e| e.downcast_ref::<Error>())`).
/// Errors of `R` are returned as they are.
///
/// ```
/// use std::io::Read;
/// use utilify_codepages::{CodePage, DecodeReader, Options};
///
/// let cp866 = CodePage::from_name("cp866").unwrap();
/// let input: &[u8] = b"\x8f\xe0\xa8\xa2\xa5\xe2";
/// let mut text = String::new();
/// DecodeReader::new(input, cp866.decoder(Options::STRICT)).read_to_string(&mut text)?;
/// assert_eq!(text, "Привет");
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct DecodeReader<R> {
    inner: R,
    core: DecodeCore,
}

impl<R: Read> DecodeReader<R> {
    /// Wraps `inner`, decoding with `decoder`.
    pub fn new(inner: R, decoder: Decoder) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, inner, decoder)
    }

    /// As [`DecodeReader::new`], reading `capacity` bytes (at least 16) of
    /// input at a time; they are decoded in steps of at most 64 KiB.
    pub fn with_capacity(capacity: usize, inner: R, decoder: Decoder) -> Self {
        DecodeReader {
            inner,
            core: DecodeCore::new(capacity, decoder),
        }
    }
}

impl<R> DecodeReader<R> {
    /// The wrapped reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The wrapped reader (reading from it directly loses sync with the
    /// decoder).
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The decoder (its position, BOM, code page).
    pub fn decoder(&self) -> &Decoder {
        &self.core.decoder
    }

    /// Unwraps the reader; text decoded but not yet read is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> DecodeReader<R> {
    /// Fills the text buffer, converting at most `limit` bytes of input
    /// per step.
    fn fill(&mut self, limit: usize) -> io::Result<&[u8]> {
        loop {
            if let Some(r) = self.core.ready() {
                r?;
                return Ok(self.core.available());
            }
            if !self.core.step(limit) {
                let n = self.inner.read(self.core.input_buf())?;
                self.core.feed(n);
            }
        }
    }
}

impl<R: Read> BufRead for DecodeReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.fill(STEP)
    }

    fn consume(&mut self, amt: usize) {
        self.core.consume(amt);
    }
}

impl<R: Read> Read for DecodeReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.fill(buf.len())?;
        Ok(self.core.copy_to(buf))
    }
}

impl<R> fmt::Debug for DecodeReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodeReader")
            .field("decoder", &self.core.decoder)
            .field("buffered", &self.core.buffered())
            .finish_non_exhaustive()
    }
}

// ------------------------------------------------------------ EncodeWriter

/// Takes UTF-8 text (through [`Write`] or [`fmt::Write`]) and writes it to
/// `W` encoded in a code page.
///
/// Writes may split UTF-8 characters anywhere. Call
/// [`finish`](EncodeWriter::finish), or [`try_finish`](EncodeWriter::try_finish)
/// (which can be retried), at the end: it ends any shift state of the
/// encoding (ISO-2022, HZ, UTF-7), writes everything and flushes `W`.
/// Dropping the writer finishes it too, ignoring errors. [`flush`](Write::flush) also
/// writes the characters the encoder holds back (see [`Encoder::flush`]).
/// Memory is bounded: at most one buffer (8 KiB by default, never more than
/// 64 KiB) of input is encoded per call.
///
/// Invalid UTF-8 input and encoding errors are [`io::Error`]s of kind
/// [`InvalidData`](io::ErrorKind::InvalidData) (for encoding errors the
/// inner error is the [`Error`]). A `write` that fails has accepted none of
/// its bytes: when a buffer has good text before the bad character, `write`
/// returns the length of that text and the next call fails.
///
/// ```
/// use std::io::Write;
/// use utilify_codepages::{CodePage, EncodeWriter, Options};
///
/// let jis = CodePage::new(50220).unwrap();
/// let mut w = EncodeWriter::new(Vec::new(), jis.encoder(Options::STRICT));
/// w.write_all("日本".as_bytes())?;
/// let bytes = w.finish()?;
/// assert_eq!(bytes, b"\x1b$BF|K\\\x1b(B");
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct EncodeWriter<W: Write> {
    inner: Option<W>,
    core: EncodeCore,
    /// `try_finish` succeeded.
    done: bool,
}

impl<W: Write> EncodeWriter<W> {
    /// Wraps `inner`, encoding with `encoder`.
    pub fn new(inner: W, encoder: Encoder) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, inner, encoder)
    }

    /// As [`EncodeWriter::new`], encoding at most `capacity` bytes (at
    /// least 16, at most 64 KiB) of input per write.
    pub fn with_capacity(capacity: usize, inner: W, encoder: Encoder) -> Self {
        EncodeWriter {
            inner: Some(inner),
            core: EncodeCore::new(capacity, encoder),
            done: false,
        }
    }

    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        self.inner_ref()
    }

    /// The wrapped writer (writing to it directly may interleave with
    /// buffered output).
    pub fn get_mut(&mut self) -> &mut W {
        match self.inner.as_mut() {
            Some(w) => w,
            None => unreachable_inner(),
        }
    }

    fn inner_ref(&self) -> &W {
        match self.inner.as_ref() {
            Some(w) => w,
            None => unreachable_inner(),
        }
    }

    /// The encoder (its position and code page).
    pub fn encoder(&self) -> &Encoder {
        &self.core.encoder
    }

    fn write_pending(&mut self) -> io::Result<()> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        while !self.core.pending().is_empty() {
            match inner.write(self.core.pending()) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.core.advance(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Ends the text: writes what ends the encoding's shift state and
    /// everything still pending, then flushes the wrapped writer. From the
    /// first call on, writes are rejected.
    ///
    /// After an error of the wrapped writer the outstanding bytes are kept,
    /// and the next call writes them, returning `Ok` only once all of them
    /// have been written and flushed. An error caused by the data
    /// ([`InvalidData`](io::ErrorKind::InvalidData): the text ended inside a
    /// UTF-8 character, or held-back text could not be encoded) is returned
    /// again by every call.
    ///
    /// # Errors
    ///
    /// As described above.
    pub fn try_finish(&mut self) -> io::Result<()> {
        self.core.finish_encoding()?;
        self.write_pending()?;
        if let Some(inner) = self.inner.as_mut() {
            inner.flush()?;
        }
        self.done = true;
        Ok(())
    }

    /// [`try_finish`](EncodeWriter::try_finish), then returns the wrapped
    /// writer. On error the adapter (with any output not yet written) is
    /// dropped; call `try_finish` first to be able to retry.
    ///
    /// # Errors
    ///
    /// As [`EncodeWriter::try_finish`].
    pub fn finish(mut self) -> io::Result<W> {
        self.try_finish()?;
        match self.inner.take() {
            Some(w) => Ok(w),
            None => unreachable_inner(),
        }
    }
}

/// `inner` is `None` only inside `finish` and `drop`.
fn unreachable_inner() -> ! {
    unreachable!("EncodeWriter used after finish")
}

impl<W: Write> Write for EncodeWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_pending()?;
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.core.accept(buf)?;
        // Output is written now when possible; an error of the wrapped
        // writer is reported by the next call (this input was accepted).
        let _ = self.write_pending();
        Ok(n)
    }

    /// Writes everything encoded so far, including characters the encoder
    /// holds back (see [`Encoder::flush`]), and flushes `W`.
    fn flush(&mut self) -> io::Result<()> {
        self.write_pending()?;
        self.core.flush_encoder()?;
        self.write_pending()?;
        match self.inner.as_mut() {
            Some(inner) => inner.flush(),
            None => Ok(()),
        }
    }
}

impl<W: Write> fmt::Write for EncodeWriter<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_all(s.as_bytes()).map_err(|_| fmt::Error)
    }
}

impl<W: Write> Drop for EncodeWriter<W> {
    /// Finishes the writer if that has not succeeded yet, ignoring errors.
    fn drop(&mut self) {
        if self.inner.is_some() && !self.done {
            let _ = self.try_finish();
        }
    }
}

impl<W: Write> fmt::Debug for EncodeWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodeWriter")
            .field("encoder", &self.core.encoder)
            .field("buffered", &self.core.buffered())
            .finish_non_exhaustive()
    }
}
