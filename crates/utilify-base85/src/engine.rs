//! The sans-I/O encoder and decoder state machines. Every public entry
//! point drives these, so all of them agree on output and errors.

use crate::options::{Delimiters, Options};
use crate::{Error, ErrorKind, Result};

/// White space per PLRM 3rd ed. Table 3.1: NUL, TAB, LF, FF, CR, SP.
#[inline]
pub(crate) fn is_ps_whitespace(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

/// Where encoded or decoded bytes go.
pub(crate) trait Sink {
    fn put(&mut self, bytes: &[u8]) -> Result<()>;
}

/// Counts bytes.
pub(crate) struct CountSink(pub usize);

impl Sink for CountSink {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(())
    }
}

/// Writes into a fixed slice.
pub(crate) struct SliceSink<'a> {
    pub buf: &'a mut [u8],
    pub len: usize,
}

impl Sink for SliceSink<'_> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        let end = self.len + bytes.len();
        match self.buf.get_mut(self.len..end) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len = end;
                Ok(())
            }
            None => Err(Error::bare(ErrorKind::OutputTooSmall)),
        }
    }
}

#[cfg(feature = "alloc")]
impl Sink for alloc::vec::Vec<u8> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.extend_from_slice(bytes);
        Ok(())
    }
}

/// Collects decoded bytes in a small local buffer and appends them to the
/// caller's `Vec` only in chunks of validated output, so a failure early in
/// the input never grows (or reallocates) the caller's buffer.
#[cfg(feature = "alloc")]
pub(crate) struct StagedVec<'a> {
    pub out: &'a mut alloc::vec::Vec<u8>,
    buf: [u8; 4096],
    len: usize,
}

#[cfg(feature = "alloc")]
impl<'a> StagedVec<'a> {
    pub(crate) fn new(out: &'a mut alloc::vec::Vec<u8>) -> Self {
        StagedVec {
            out,
            buf: [0; 4096],
            len: 0,
        }
    }

    /// Appends what is staged.
    pub(crate) fn flush(&mut self) {
        self.out.extend_from_slice(&self.buf[..self.len]);
        self.len = 0;
    }
}

#[cfg(feature = "alloc")]
impl Sink for StagedVec<'_> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        if self.len + bytes.len() > self.buf.len() {
            self.flush();
        }
        // Decoder steps emit at most 4 bytes.
        let end = self.len + bytes.len();
        match self.buf.get_mut(self.len..end) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len = end;
            }
            None => self.out.extend_from_slice(bytes),
        }
        Ok(())
    }
}

#[cfg(feature = "alloc")]
impl Sink for alloc::string::String {
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        // The encoder only emits ASCII.
        let s = core::str::from_utf8(bytes)
            .map_err(|_| Error::bare(ErrorKind::NonAscii { byte: 0x80 }))?;
        self.push_str(s);
        Ok(())
    }
}

/// Writes ASCII into a `fmt::Write`. A formatter failure surfaces as an
/// error that the caller turns back into `fmt::Error`.
pub(crate) struct FmtSink<'a, W: core::fmt::Write + ?Sized> {
    pub out: &'a mut W,
}

impl<W: core::fmt::Write + ?Sized> Sink for FmtSink<'_, W> {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        for &b in bytes {
            if self.out.write_char(char::from(b)).is_err() {
                return Err(Error::bare(ErrorKind::OutputTooSmall));
            }
        }
        Ok(())
    }
}

/// The length of encoded text: an optional 2-byte prefix, `body` 1-byte
/// tokens and an optional 2-byte suffix, broken into lines of `width`
/// (0: no breaks). Mirrors [`EncState::token`].
pub(crate) const fn wrapped_len(
    prefix: bool,
    body: usize,
    suffix: bool,
    width: usize,
) -> Option<usize> {
    let p = if prefix { 2 } else { 0 };
    let s = if suffix { 2 } else { 0 };
    let plain = match body.checked_add(p + s) {
        Some(x) => x,
        None => return None,
    };
    if width == 0 {
        return Some(plain);
    }
    // After the prefix, the first line has `room` more 1-byte tokens.
    let room = width.saturating_sub(p);
    let (mut breaks, col) = if body <= room {
        (0, p + body)
    } else {
        let rest = body - room;
        let b = rest.div_ceil(width);
        (b, rest - (b - 1) * width)
    };
    if suffix && col > 0 && col + 2 > width {
        breaks += 1;
    }
    plain.checked_add(breaks)
}

/// Incremental encoder.
#[derive(Debug, Clone)]
pub(crate) struct EncState {
    opts: Options,
    pend: [u8; 4],
    pend_len: usize,
    col: usize,
    /// Bytes fed so far, for the strict-length error message.
    total: u64,
    started: bool,
}

impl EncState {
    pub(crate) fn new(opts: &Options) -> Result<EncState> {
        opts.validate()?;
        Ok(EncState {
            opts: *opts,
            pend: [0; 4],
            pend_len: 0,
            col: 0,
            total: 0,
            started: false,
        })
    }

    /// Writes one token, breaking the line first if it would not fit.
    /// Delimiters are single tokens, so `<~` and `~>` are never split.
    #[inline]
    fn token<S: Sink>(&mut self, tok: &[u8], s: &mut S) -> Result<()> {
        let w = self.opts.line_width;
        if w != 0 && self.col > 0 && self.col + tok.len() > w {
            s.put(b"\n")?;
            self.col = 0;
        }
        s.put(tok)?;
        self.col = self.col.saturating_add(tok.len());
        Ok(())
    }

    #[inline]
    fn symbols<S: Sink>(&mut self, syms: &[u8], s: &mut S) -> Result<()> {
        if self.opts.line_width == 0 {
            return s.put(syms);
        }
        for b in syms {
            self.token(core::slice::from_ref(b), s)?;
        }
        Ok(())
    }

    fn start<S: Sink>(&mut self, s: &mut S) -> Result<()> {
        if !self.started {
            self.started = true;
            if self.opts.delimiters == Delimiters::Required {
                self.token(b"<~", s)?;
            }
        }
        Ok(())
    }

    #[inline]
    fn digits(&self, mut v: u32) -> [u8; 5] {
        let mut d = [0u8; 5];
        for x in d.iter_mut().rev() {
            *x = self.opts.alphabet.symbol(v % 85);
            v /= 85;
        }
        d
    }

    #[inline]
    fn group<S: Sink>(&mut self, g: [u8; 4], s: &mut S) -> Result<()> {
        let v = u32::from_be_bytes(g);
        match (self.opts.zero_group, self.opts.space_group) {
            (Some(z), _) if v == 0 => self.token(&[z], s),
            (_, Some(y)) if v == 0x2020_2020 => self.token(&[y], s),
            _ => {
                let d = self.digits(v);
                self.symbols(&d, s)
            }
        }
    }

    pub(crate) fn feed<S: Sink>(&mut self, mut data: &[u8], s: &mut S) -> Result<()> {
        self.start(s)?;
        self.total = self.total.saturating_add(data.len() as u64);
        if self.pend_len > 0 {
            let take = (4 - self.pend_len).min(data.len());
            self.pend[self.pend_len..self.pend_len + take].copy_from_slice(&data[..take]);
            self.pend_len += take;
            data = &data[take..];
            if self.pend_len < 4 {
                return Ok(());
            }
            self.pend_len = 0;
            self.group(self.pend, s)?;
        }
        let mut chunks = data.chunks_exact(4);
        for c in &mut chunks {
            self.group([c[0], c[1], c[2], c[3]], s)?;
        }
        let rest = chunks.remainder();
        self.pend[..rest.len()].copy_from_slice(rest);
        self.pend_len = rest.len();
        Ok(())
    }

    /// Ends the encoding. Call once.
    pub(crate) fn finish<S: Sink>(&mut self, s: &mut S) -> Result<()> {
        // The pending partial group, not the (diagnostic) byte count,
        // decides alignment.
        if !self.opts.partial && self.pend_len != 0 {
            return Err(Error::bare(ErrorKind::InvalidInputLength {
                len: self.total,
            }));
        }
        self.start(s)?;
        if self.pend_len > 0 {
            let n = self.pend_len;
            let mut g = [0u8; 4];
            g[..n].copy_from_slice(&self.pend[..n]);
            self.pend_len = 0;
            // PLRM §3.13.3: `z` never stands for a partial group.
            let d = self.digits(u32::from_be_bytes(g));
            self.symbols(&d[..n + 1], s)?;
        }
        if self.opts.delimiters.writes_end() {
            self.token(b"~>", s)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Before the first significant byte (looking for `<~`).
    Start,
    /// Saw `<` at the start; the next byte decides whether it opens `<~`.
    StartLt(u64),
    Body,
    /// Saw `~` at this offset; `>` must follow.
    Tilde(u64),
    /// After `~>`.
    After,
}

/// Incremental decoder.
#[derive(Debug, Clone)]
pub(crate) struct DecState {
    opts: Options,
    phase: Phase,
    acc: u64,
    n: usize,
    group_start: u64,
    pos: u64,
    opened: bool,
}

/// The four bytes of a group value; values above 2^32 - 1 are an error.
#[inline]
fn group_bytes(acc: u64, position: u64) -> Result<[u8; 4]> {
    u32::try_from(acc)
        .map(u32::to_be_bytes)
        .map_err(|_| Error::at(ErrorKind::Overflow, position))
}

impl DecState {
    pub(crate) fn new(opts: &Options) -> Result<DecState> {
        opts.validate()?;
        Ok(DecState {
            opts: *opts,
            phase: if !opts.delimiters.reads_start() {
                Phase::Body
            } else {
                Phase::Start
            },
            acc: 0,
            n: 0,
            group_start: 0,
            pos: 0,
            opened: false,
        })
    }

    #[inline]
    fn body<S: Sink>(&mut self, b: u8, p: u64, s: &mut S) -> Result<()> {
        if let Some(v) = self.opts.alphabet.value(b) {
            if self.n == 0 {
                self.group_start = p;
            }
            self.acc = self.acc * 85 + u64::from(v);
            self.n += 1;
            if self.n == 5 {
                let g = group_bytes(self.acc, self.group_start)?;
                self.acc = 0;
                self.n = 0;
                s.put(&g)?;
            }
            return Ok(());
        }
        if b == b'~' && self.opts.delimiters != Delimiters::None {
            self.phase = Phase::Tilde(p);
            return Ok(());
        }
        let fill = if Some(b) == self.opts.zero_group {
            Some(0u8)
        } else if Some(b) == self.opts.space_group {
            Some(b' ')
        } else {
            None
        };
        if let Some(fill) = fill {
            if self.n != 0 {
                return Err(Error::at(ErrorKind::MisplacedShorthand { byte: b }, p));
            }
            return s.put(&[fill; 4]);
        }
        if (self.opts.whitespace && is_ps_whitespace(b)) || self.opts.skip_invalid {
            return Ok(());
        }
        Err(Error::at(ErrorKind::InvalidByte { byte: b }, p))
    }

    /// Flushes the final (partial) group.
    fn end_group<S: Sink>(&mut self, s: &mut S) -> Result<()> {
        let n = self.n;
        if n == 0 {
            return Ok(());
        }
        if !self.opts.partial {
            return Err(Error::at(ErrorKind::IncompleteGroup, self.group_start));
        }
        if n == 1 {
            return Err(Error::at(ErrorKind::TruncatedGroup, self.group_start));
        }
        // PLRM §3.13.3: pad with the highest digit, keep n - 1 bytes.
        let mut acc = self.acc;
        for _ in n..5 {
            acc = acc * 85 + 84;
        }
        let g = group_bytes(acc, self.group_start)?;
        self.acc = 0;
        self.n = 0;
        s.put(&g[..n - 1])
    }

    /// Decodes one byte. Emits at most 4 bytes into `s`.
    #[inline]
    pub(crate) fn step<S: Sink>(&mut self, b: u8, s: &mut S) -> Result<()> {
        let p = self.pos;
        self.pos = p.saturating_add(1);
        match self.phase {
            Phase::Body => self.body(b, p, s),
            Phase::Start => {
                if self.opts.whitespace && is_ps_whitespace(b) {
                    return Ok(());
                }
                if b == b'<' {
                    self.phase = Phase::StartLt(p);
                    return Ok(());
                }
                if self.opts.delimiters == Delimiters::Required {
                    return Err(Error::at(ErrorKind::MissingStartDelimiter, p));
                }
                self.phase = Phase::Body;
                self.body(b, p, s)
            }
            Phase::StartLt(lt) => {
                if b == b'~' {
                    self.opened = true;
                    self.phase = Phase::Body;
                    return Ok(());
                }
                if self.opts.delimiters == Delimiters::Required {
                    return Err(Error::at(ErrorKind::MissingStartDelimiter, lt));
                }
                self.phase = Phase::Body;
                // `<` is a symbol: at most one, and it starts a group, so
                // it emits nothing and this step still emits at most 4.
                self.body(b'<', lt, s)?;
                self.body(b, p, s)
            }
            Phase::Tilde(t) => {
                if b != b'>' {
                    return Err(Error::at(ErrorKind::InvalidEndDelimiter, t));
                }
                self.end_group(s)?;
                self.phase = Phase::After;
                Ok(())
            }
            Phase::After => {
                if self.opts.whitespace && is_ps_whitespace(b) {
                    Ok(())
                } else {
                    Err(Error::at(ErrorKind::TrailingData, p))
                }
            }
        }
    }

    pub(crate) fn feed<S: Sink>(&mut self, input: &[u8], s: &mut S) -> Result<()> {
        for &b in input {
            self.step(b, s)?;
        }
        Ok(())
    }

    /// Ends the input. Emits at most 3 bytes. Call once.
    pub(crate) fn finish<S: Sink>(&mut self, s: &mut S) -> Result<()> {
        let required = self.opts.delimiters == Delimiters::Required;
        match self.phase {
            Phase::Start if required => Err(Error::at(ErrorKind::MissingStartDelimiter, self.pos)),
            Phase::Start | Phase::After => Ok(()),
            Phase::StartLt(lt) => {
                if required {
                    return Err(Error::at(ErrorKind::MissingStartDelimiter, lt));
                }
                self.phase = Phase::Body;
                self.body(b'<', lt, s)?;
                self.end_group(s)
            }
            Phase::Body if self.opened || self.opts.delimiters.requires_end() => {
                Err(Error::at(ErrorKind::MissingEndDelimiter, self.pos))
            }
            Phase::Body => self.end_group(s),
            Phase::Tilde(t) => Err(Error::at(ErrorKind::InvalidEndDelimiter, t)),
        }
    }
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use super::*;

    /// Strict Z85 alignment comes from the pending group, so a byte count
    /// that saturates (or wraps a 32-bit `usize`) cannot reject a valid
    /// stream.
    #[test]
    fn strict_alignment_ignores_saturated_count() {
        let mut enc = EncState::new(&Options::Z85).unwrap_or_else(|_| unreachable!());
        enc.total = u64::MAX - 1;
        let mut out = alloc::vec::Vec::new();
        assert!(enc.feed(&[1, 2, 3, 4, 5, 6, 7, 8], &mut out).is_ok());
        assert_eq!(enc.total, u64::MAX);
        assert!(enc.finish(&mut out).is_ok());
        assert_eq!(out.len(), 10);
    }
}
