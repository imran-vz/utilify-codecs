//! The cores of the streaming adapters, shared by the `std::io`, `tokio` and
//! `futures-io` versions: an encoder turns bytes into text a bounded chunk
//! at a time, a decoder turns text into bytes a bounded chunk (or one line)
//! at a time, and the adapters only move bytes.

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, ErrorKind, Position};
use crate::format::Dumper;
use crate::hex;
use crate::layout::Layout;
use crate::parse::{DumpParser, LineScan, ParseOptions, Raw};

/// Input bytes taken per call, bounding the adapters' buffers.
pub(crate) const CHUNK: usize = 8 << 10;

/// The most text the `std::io` writers produce before writing it out:
/// their buffer holds at most this and one unit of a line (a text of the
/// layout, or a few characters).
pub(crate) const PIECE: usize = 64 << 10;

// ------------------------------------------------------------ encoding

/// Bytes in, text out, a bounded piece at a time.
pub(crate) trait Encode {
    /// Takes a prefix of `input` and writes its text to `out` until the
    /// bytes taken and the text written reach `limit` (and at most
    /// [`CHUNK`] bytes); text not written yet is held back. Takes at
    /// least one byte if `input` is not empty, `limit` is not 0 and no
    /// text is held back. Returns the bytes taken and the work done.
    fn encode(&mut self, input: &[u8], out: &mut String, limit: usize) -> (usize, usize);
    /// Writes about `limit` bytes of held-back text to `out` (at most a
    /// unit of a line more).
    fn render(&mut self, out: &mut String, limit: usize);
    /// Whether text is held back.
    fn held(&self) -> bool;
    /// Holds back the text the end of the input completes.
    fn finish(&mut self);
}

impl Encode for Dumper {
    fn encode(&mut self, input: &[u8], out: &mut String, limit: usize) -> (usize, usize) {
        let start = out.len();
        let mut used = 0;
        loop {
            let work = used + (out.len() - start);
            if work >= limit {
                break;
            }
            if self.has_queued() {
                self.render_queued(out, limit - work);
                if self.has_queued() {
                    break;
                }
                continue;
            }
            if used == input.len() || used >= CHUNK {
                break;
            }
            // No more than the chunk and the work allowance have left
            // (a byte at least: `work < limit`).
            let k = (input.len() - used).min(CHUNK - used).min(limit - work);
            match self.feed_line(&input[used..used + k]) {
                0 => break,
                k => used += k,
            }
        }
        (used, used + (out.len() - start))
    }
    fn render(&mut self, out: &mut String, limit: usize) {
        self.render_queued(out, limit);
    }
    fn held(&self) -> bool {
        self.has_queued()
    }
    fn finish(&mut self) {
        self.finish_queued();
    }
}

impl Encode for hex::Encoder {
    fn encode(&mut self, input: &[u8], out: &mut String, limit: usize) -> (usize, usize) {
        // A byte is at most seven characters (`0x48,` and a line break).
        let n = input.len().min(CHUNK).min((limit / 7).max(1));
        let start = out.len();
        // Writing to a `String` cannot fail.
        let _ = self.write(&input[..n], out);
        (n, n + (out.len() - start))
    }
    fn render(&mut self, _out: &mut String, _limit: usize) {}
    fn held(&self) -> bool {
        false
    }
    fn finish(&mut self) {}
}

/// An encoder with its pending output.
#[derive(Clone, Debug)]
pub(crate) struct WriteCore<E> {
    pub(crate) enc: E,
    buf: String,
    pos: usize,
    finished: bool,
}

impl<E: Encode> WriteCore<E> {
    pub(crate) fn new(enc: E) -> Self {
        WriteCore {
            enc,
            buf: String::new(),
            pos: 0,
            finished: false,
        }
    }

    /// Output not yet written to the inner writer.
    pub(crate) fn pending(&self) -> &[u8] {
        &self.buf.as_bytes()[self.pos..]
    }

    /// Whether output is left: pending, or held back by the encoder.
    pub(crate) fn has_output(&self) -> bool {
        self.pos < self.buf.len() || self.enc.held()
    }

    /// Marks `n` pending bytes as written.
    pub(crate) fn advance(&mut self, n: usize) {
        self.pos += n;
        if self.pos >= self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
    }

    /// With nothing pending, makes about `limit` bytes of held-back text
    /// pending; returns how many (the work done).
    pub(crate) fn refill(&mut self, limit: usize) -> usize {
        if !self.pending().is_empty() {
            return 0;
        }
        self.enc.render(&mut self.buf, limit);
        self.buf.len()
    }

    /// Encodes a prefix of `input` into the pending output, doing about
    /// `limit` bytes of work; returns its length and the work done. Takes
    /// at least one byte of a non-empty `input` when no output is left and
    /// `limit` is not 0.
    pub(crate) fn accept(&mut self, input: &[u8], limit: usize) -> (usize, usize) {
        self.enc.encode(input, &mut self.buf, limit)
    }

    /// Ends the input (once); the end is held back until written.
    pub(crate) fn finish(&mut self) {
        if !self.finished {
            self.finished = true;
            self.enc.finish();
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }
}

// ------------------------------------------------------------ decoding

/// Text in, bytes out.
pub(crate) trait Decode {
    /// Consumes a prefix of `input` (not empty) and returns its length and
    /// the work done (bytes examined, plus a line parsed), which the async
    /// readers charge to their poll budget. It may stage output, which must
    /// be drained before the next call.
    fn decode(&mut self, input: &[u8]) -> Result<(usize, usize), Error>;
    /// The input ended; returns the work done.
    fn end(&mut self) -> Result<usize, Error>;
    /// Moves staged output into `buf`; returns the number of bytes.
    fn read_output(&mut self, buf: &mut [u8]) -> usize;
    /// Whether output is staged.
    fn has_output(&self) -> bool;
}

/// A decoder with the error it hit, which is reported after the output
/// staged before it.
#[derive(Clone, Debug)]
pub(crate) struct ReadCore<D> {
    pub(crate) dec: D,
    failed: Option<Error>,
    ended: bool,
}

/// What a reader does next.
pub(crate) enum Next {
    /// Bytes were copied out.
    Read(usize),
    /// The end of the stream.
    Eof,
    /// An error (repeated on every later read).
    Fail(Error),
    /// Input is needed: fill the inner buffer and call
    /// [`ReadCore::feed`].
    Fill,
}

impl<D: Decode> ReadCore<D> {
    pub(crate) fn new(dec: D) -> Self {
        ReadCore {
            dec,
            failed: None,
            ended: false,
        }
    }

    /// Whether output is staged.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    pub(crate) fn has_output(&self) -> bool {
        self.dec.has_output()
    }

    pub(crate) fn next(&mut self, buf: &mut [u8]) -> Next {
        if buf.is_empty() {
            return Next::Read(0);
        }
        if self.dec.has_output() {
            return Next::Read(self.dec.read_output(buf));
        }
        if let Some(e) = &self.failed {
            return Next::Fail(e.clone());
        }
        if self.ended {
            return Next::Eof;
        }
        Next::Fill
    }

    /// Feeds the inner reader's buffer (empty at its end); returns how many
    /// bytes to consume from it and the work done (see [`Decode::decode`]).
    pub(crate) fn feed(&mut self, avail: &[u8]) -> (usize, usize) {
        if avail.is_empty() {
            self.ended = true;
            return match self.dec.end() {
                Ok(work) => (0, work),
                Err(e) => {
                    self.failed = Some(e);
                    (0, 0)
                }
            };
        }
        match self.dec.decode(avail) {
            Ok(r) => r,
            Err(e) => {
                self.failed = Some(e);
                (0, avail.len())
            }
        }
    }
}

/// Staged output: `count` copies of `rep` (from `rep_pos` in the current
/// copy), then `data` from `data_pos`.
#[derive(Clone, Debug, Default)]
struct Staged {
    rep: Vec<u8>,
    rep_left: u64,
    rep_pos: usize,
    data: Vec<u8>,
    data_pos: usize,
}

impl Staged {
    fn has_output(&self) -> bool {
        (self.rep_left > 0 && !self.rep.is_empty()) || self.data_pos < self.data.len()
    }

    fn read(&mut self, buf: &mut [u8]) -> usize {
        let mut n = 0;
        while n < buf.len() && self.rep_left > 0 && !self.rep.is_empty() {
            let len = self.rep.len();
            let whole = ((buf.len() - n) / len) as u64;
            let k = whole.min(self.rep_left) as usize;
            if self.rep_pos == 0 && k > 1 {
                // Whole copies, doubling what is already copied.
                buf[n..n + len].copy_from_slice(&self.rep);
                let mut done = 1;
                while done < k {
                    let c = done.min(k - done);
                    buf.copy_within(n..n + c * len, n + done * len);
                    done += c;
                }
                n += k * len;
                self.rep_left -= k as u64;
                continue;
            }
            let src = &self.rep[self.rep_pos..];
            let k = src.len().min(buf.len() - n);
            buf[n..n + k].copy_from_slice(&src[..k]);
            n += k;
            self.rep_pos += k;
            if self.rep_pos == self.rep.len() {
                self.rep_pos = 0;
                self.rep_left -= 1;
            }
        }
        if self.rep_left == 0 || n < buf.len() {
            let src = &self.data[self.data_pos..];
            let k = src.len().min(buf.len() - n);
            buf[n..n + k].copy_from_slice(&src[..k]);
            n += k;
            self.data_pos += k;
        }
        n
    }
}

/// Dump text in, bytes out, a line at a time.
///
/// A line is scanned as it arrives, and only its first bytes (what the
/// parser looks at: as many characters as a line of the layout can have,
/// at most the layout's [`LayoutLimits::max_line_len`](crate::LayoutLimits::max_line_len), four bytes each) are kept, so neither
/// memory nor the work of parsing it grows with the line's length, which
/// [`ParseOptions::max_line_len`] still limits.
#[derive(Clone, Debug)]
pub(crate) struct LineDecoder {
    pub(crate) parser: DumpParser,
    /// The first bytes of the line being read (without its `\n`), at most
    /// [`DumpParser::head_bytes`].
    head: Vec<u8>,
    /// The length of the line being read so far, and its last byte.
    len: usize,
    last: Option<u8>,
    /// Byte offset of the line in the input.
    line_start: u64,
    /// What the parser needs of the line, scanned as it arrives.
    scan: LineScan,
    utf8: Utf8Check,
    out: Staged,
}

/// UTF-8 checking of a line arriving in pieces: a character split between
/// pieces waits in `carry`.
#[derive(Clone, Copy, Debug, Default)]
struct Utf8Check {
    carry: [u8; 4],
    carry_len: usize,
    /// Bytes of the line checked (whole characters).
    checked: usize,
    /// The first byte that is not UTF-8 and its column, if any.
    bad: Option<(usize, usize)>,
}

impl Utf8Check {
    /// Checks the next bytes of the line, counting its characters in
    /// `chars`.
    fn push(&mut self, mut bytes: &[u8], chars: &mut usize) {
        if self.bad.is_some() {
            return;
        }
        if self.carry_len > 0 {
            // The lead byte of an incomplete character gives its width.
            let width = match self.carry[0] {
                b if b >= 0xf0 => 4,
                b if b >= 0xe0 => 3,
                _ => 2,
            };
            let take = (width - self.carry_len).min(bytes.len());
            self.carry[self.carry_len..self.carry_len + take].copy_from_slice(&bytes[..take]);
            self.carry_len += take;
            bytes = &bytes[take..];
            match core::str::from_utf8(&self.carry[..self.carry_len]) {
                Ok(_) => {
                    *chars += 1;
                    self.checked += self.carry_len;
                    self.carry_len = 0;
                }
                // Still incomplete: `bytes` is used up.
                Err(e) if e.error_len().is_none() => return,
                Err(_) => {
                    self.bad = Some((self.checked, *chars + 1));
                    return;
                }
            }
        }
        let (ok, rest) = match core::str::from_utf8(bytes) {
            Ok(_) => (bytes.len(), None),
            Err(e) => (e.valid_up_to(), Some(e.error_len().is_some())),
        };
        // `bytes[..ok]` is UTF-8.
        *chars += core::str::from_utf8(&bytes[..ok]).map_or(0, |t| t.chars().count());
        self.checked += ok;
        match rest {
            None => {}
            Some(true) => self.bad = Some((self.checked, *chars + 1)),
            Some(false) => {
                // An incomplete character at the end: at most three bytes.
                let tail = &bytes[ok..];
                self.carry[..tail.len()].copy_from_slice(tail);
                self.carry_len = tail.len();
            }
        }
    }

    /// The line ended: an incomplete character at the end is not UTF-8.
    fn end(&mut self, chars: usize) -> Option<(usize, usize)> {
        if self.bad.is_none() && self.carry_len > 0 {
            self.bad = Some((self.checked, chars + 1));
        }
        self.bad
    }
}

impl LineDecoder {
    /// Fails if the layout is over the size limits (see
    /// [`DumpParser::new`]).
    pub(crate) fn new(layout: Layout, opts: ParseOptions) -> Result<Self, Error> {
        Ok(LineDecoder {
            parser: DumpParser::new(layout, opts)?,
            head: Vec::new(),
            len: 0,
            last: None,
            line_start: 0,
            scan: LineScan::new(),
            utf8: Utf8Check::default(),
            out: Staged::default(),
        })
    }

    fn line_error(&self, kind: ErrorKind, column: usize, offset: u64) -> Error {
        Error::new(
            kind,
            Some(Position::new(self.parser.lines() + 1, column, offset)),
        )
    }

    /// Takes the next bytes of the line (not its `\n`).
    fn push(&mut self, bytes: &[u8]) {
        let keep = self.parser.head_bytes().saturating_sub(self.head.len());
        self.head.extend_from_slice(&bytes[..bytes.len().min(keep)]);
        self.len += bytes.len();
        if let Some(&b) = bytes.last() {
            self.last = Some(b);
        }
        self.scan.bytes(self.parser.radix(), bytes);
        self.utf8.push(bytes, &mut self.scan.chars);
    }

    /// The length of the line without its terminator (`\n` or `\r\n`, if
    /// `terminated`).
    fn body_len(&self, terminated: bool) -> usize {
        Raw {
            bytes: &self.head,
            len: self.len,
            last: self.last,
        }
        .body_len(terminated)
    }

    /// Parses the line read (which had a `\n` if `terminated`).
    fn parse(&mut self, terminated: bool) -> Result<(), Error> {
        let bad = self.utf8.end(self.scan.chars);
        // Before the UTF-8 check, as the parser checks it first.
        if self.body_len(terminated) > self.parser.options().max_line_len {
            return Err(self.line_error(ErrorKind::LineTooLong, 1, self.line_start));
        }
        if let Some((at, column)) = bad {
            return Err(self.line_error(
                ErrorKind::InvalidUtf8,
                column,
                self.line_start + at as u64,
            ));
        }
        let len = (self.len + usize::from(terminated)) as u64;
        let raw = Raw {
            bytes: &self.head,
            len: self.len,
            last: self.last,
        };
        let l = self.parser.parse_scanned(raw, terminated, &self.scan)?;
        self.out.rep.clear();
        self.out.rep_left = 0;
        self.out.rep_pos = 0;
        if let Some((rep, count)) = l.repeat() {
            self.out.rep.extend_from_slice(rep);
            self.out.rep_left = count;
        }
        self.out.data.clear();
        self.out.data.extend_from_slice(l.data());
        self.out.data_pos = 0;
        self.head.clear();
        self.len = 0;
        self.last = None;
        self.line_start += len;
        self.scan = LineScan::new();
        self.utf8 = Utf8Check::default();
        Ok(())
    }
}

impl Decode for LineDecoder {
    fn decode(&mut self, input: &[u8]) -> Result<(usize, usize), Error> {
        // Examine no more than the longest allowed line still needs: the
        // rest of its body, a `\r` and the `\n`.
        let allow = (self.parser.options().max_line_len)
            .saturating_sub(self.len)
            .saturating_add(2);
        let input = &input[..input.len().min(allow)];
        let nl = input.iter().position(|&b| b == b'\n');
        let take = nl.unwrap_or(input.len());
        // The limit excludes the terminator: a last `\r` is not counted
        // while it may be the start of `\r\n` (with `\n` next, it is), so
        // the line read is at most one byte longer than the limit.
        let last = match take {
            0 => self.last,
            k => Some(input[k - 1]),
        };
        let len = self.len.saturating_add(take) - usize::from(last == Some(b'\r'));
        if len > self.parser.options().max_line_len {
            return Err(self.line_error(ErrorKind::LineTooLong, 1, self.line_start));
        }
        self.push(&input[..take]);
        match nl {
            Some(_) => {
                // Parsing looks at no more than the bytes kept.
                let work = self.head.len();
                self.parse(true)?;
                Ok((take + 1, input.len().saturating_add(work)))
            }
            None => Ok((take, input.len())),
        }
    }

    fn end(&mut self) -> Result<usize, Error> {
        let mut work = 0;
        if self.len > 0 {
            work = self.head.len();
            self.parse(false)?;
        }
        self.parser.finish()?;
        Ok(work)
    }

    fn read_output(&mut self, buf: &mut [u8]) -> usize {
        self.out.read(buf)
    }

    fn has_output(&self) -> bool {
        self.out.has_output()
    }
}

/// Plain hex text in, bytes out.
#[derive(Clone, Debug)]
pub(crate) struct HexDecoder {
    dec: hex::Decoder,
    /// Input not yet consumed by the decoder (look-ahead).
    carry: Vec<u8>,
    out: Vec<u8>,
    out_pos: usize,
}

impl HexDecoder {
    pub(crate) fn new(delimiter: Option<hex::Delimiter>) -> Self {
        HexDecoder {
            dec: hex::Decoder::new(delimiter),
            carry: Vec::new(),
            out: Vec::new(),
            out_pos: 0,
        }
    }

    fn run(&mut self, eof: bool) -> Result<(), Error> {
        self.out.clear();
        self.out_pos = 0;
        let r = self.dec.step(&self.carry, eof, &mut self.out);
        let n = *r.as_ref().unwrap_or(&0);
        self.carry.drain(..n);
        r.map(|_| ())
    }
}

impl Decode for HexDecoder {
    fn decode(&mut self, input: &[u8]) -> Result<(usize, usize), Error> {
        let n = input.len().min(CHUNK);
        self.carry.extend_from_slice(&input[..n]);
        self.run(false)?;
        Ok((n, n))
    }

    fn end(&mut self) -> Result<usize, Error> {
        let work = self.carry.len();
        self.run(true)?;
        Ok(work)
    }

    fn read_output(&mut self, buf: &mut [u8]) -> usize {
        let src = &self.out[self.out_pos..];
        let k = src.len().min(buf.len());
        buf[..k].copy_from_slice(&src[..k]);
        self.out_pos += k;
        k
    }

    fn has_output(&self) -> bool {
        self.out_pos < self.out.len()
    }
}
