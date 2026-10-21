//! The bit-level encoder and decoder every entry point runs on.
//!
//! Both are incremental with a few words of state, so the slice, streaming
//! and async APIs produce the same bytes and the same errors whatever the
//! chunking.

use crate::alphabet::{DECODE_TABLE, EMPTY_MARKER, INVALID, char_for};
use crate::error::{Error, ErrorKind};
use crate::options::Options;

/// Where engine output goes.
pub(crate) trait Sink {
    fn put(&mut self, byte: u8);
}

/// Writes into a slice; counts (but drops) bytes past its end, so the
/// caller can report the size it needed.
pub(crate) struct SliceSink<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> SliceSink<'a> {
    pub(crate) fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    /// Bytes put, including any that did not fit.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn overflowed(&self) -> bool {
        self.len > self.buf.len()
    }
}

impl Sink for SliceSink<'_> {
    #[inline]
    fn put(&mut self, byte: u8) {
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = byte;
        }
        self.len = self.len.saturating_add(1);
    }
}

#[cfg(feature = "alloc")]
impl Sink for alloc::vec::Vec<u8> {
    #[inline]
    fn put(&mut self, byte: u8) {
        self.push(byte);
    }
}

#[cfg(feature = "alloc")]
impl Sink for alloc::string::String {
    #[inline]
    fn put(&mut self, byte: u8) {
        // The engine only puts ASCII characters into text sinks.
        self.push(char::from(byte));
    }
}

/// Characters needed for the last `m` bytes, `0 <= m < 13`.
///
/// README, DESIGN DECISIONS ¶5: 13 bits make a pair. The README leaves the
/// final partial group open; this crate encodes up to 6 leftover bits as one
/// character (6 bits is the most one of 91 values holds) and 7 to 12 as a
/// pair, the shortest rule consistent with ¶7, ¶8 and the USAGE vectors.
pub(crate) const fn tail_len(m: u64) -> u64 {
    let bits = 8 * m;
    let rem = bits % 13;
    2 * (bits / 13)
        + if rem == 0 {
            0
        } else if rem <= 6 {
            1
        } else {
            2
        }
}

/// Bytes carried by `chars` alphabet characters: 13 bits per pair, 6 for a
/// final single character, leftover bits short of a byte dropped. Never
/// overflows: the result is at most `chars * 13 / 16`.
pub(crate) const fn bytes_for_chars(chars: u64) -> u64 {
    let tail = chars % 16;
    (chars / 16) * 13 + (13 * (tail / 2) + 6 * (tail % 2)) / 8
}

/// Whether some byte string encodes to exactly `chars` characters.
pub(crate) const fn is_valid_len(chars: u64) -> bool {
    tail_len(bytes_for_chars(chars) % 13) == chars % 16
}

/// Incremental encoder (README, DESIGN DECISIONS ¶5, ¶8, ¶9).
///
/// The input is a bit string, most significant bit first; every 13 bits `v`
/// become `ALPHABET[v / 91]`, `ALPHABET[v % 91]`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Encoder {
    options: Options,
    acc: u32,
    nbits: u32,
    empty: bool,
}

impl Encoder {
    pub(crate) const fn new(options: Options) -> Self {
        Self {
            options,
            acc: 0,
            nbits: 0,
            empty: true,
        }
    }

    /// Encodes `input`, putting at most `(16 * input.len() + 24) / 13`
    /// characters.
    pub(crate) fn push(&mut self, input: &[u8], out: &mut impl Sink) {
        if !input.is_empty() {
            self.empty = false;
        }
        for &b in input {
            self.acc = (self.acc << 8) | u32::from(b);
            self.nbits += 8;
            if self.nbits >= 13 {
                self.nbits -= 13;
                let v = self.acc >> self.nbits;
                out.put(char_for(v / 91));
                out.put(char_for(v % 91));
                self.acc &= (1 << self.nbits) - 1;
            }
        }
    }

    /// Ends the input, putting at most two characters, and resets the
    /// encoder.
    pub(crate) fn finish(&mut self, out: &mut impl Sink) {
        if self.empty {
            if self.options.empty_marker {
                out.put(EMPTY_MARKER);
            }
        } else if self.nbits > 6 {
            let v = self.acc << (13 - self.nbits);
            out.put(char_for(v / 91));
            out.put(char_for(v % 91));
        } else if self.nbits > 0 {
            out.put(char_for(self.acc << (6 - self.nbits)));
        }
        *self = Self::new(self.options);
    }
}

/// Incremental decoder.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Decoder {
    options: Options,
    acc: u32,
    nbits: u32,
    /// The first character of an unfinished pair: (value, position).
    pending: Option<(u8, u64)>,
    /// Alphabet characters seen.
    chars: u64,
    /// Offset of the next input byte.
    pos: u64,
    /// Position of a leading `~`.
    marker: Option<u64>,
    /// Position of the last complete group.
    last_group: u64,
}

impl Decoder {
    pub(crate) const fn new(options: Options) -> Self {
        Self {
            options,
            acc: 0,
            nbits: 0,
            pending: None,
            chars: 0,
            pos: 0,
            marker: None,
            last_group: 0,
        }
    }

    #[inline]
    fn group(&mut self, value: u32, width: u32, position: u64, out: &mut impl Sink) {
        self.acc = (self.acc << width) | value;
        self.nbits += width;
        while self.nbits >= 8 {
            self.nbits -= 8;
            out.put((self.acc >> self.nbits) as u8);
        }
        self.acc &= (1 << self.nbits) - 1;
        self.last_group = position;
    }

    /// Decodes `input`, putting at most `(13 * input.len() + 20) / 16`
    /// bytes. After an error the decoder must not be used again.
    pub(crate) fn push(&mut self, input: &[u8], out: &mut impl Sink) -> Result<(), Error> {
        for &b in input {
            let p = self.pos;
            self.pos = self.pos.saturating_add(1);
            let v = DECODE_TABLE[b as usize];
            if v == INVALID {
                if self.options.ignore_whitespace && b.is_ascii_whitespace() {
                    continue;
                }
                if let Some(m) = self.marker {
                    return Err(Error::new(ErrorKind::MisplacedEmptyMarker, m));
                }
                if b == EMPTY_MARKER && self.options.empty_marker {
                    if self.chars == 0 {
                        // README, DESIGN DECISIONS ¶3: `~` alone is empty.
                        self.marker = Some(p);
                        continue;
                    }
                    return Err(Error::new(ErrorKind::MisplacedEmptyMarker, p));
                }
                return Err(Error::new(ErrorKind::InvalidCharacter { byte: b }, p));
            }
            if let Some(m) = self.marker {
                return Err(Error::new(ErrorKind::MisplacedEmptyMarker, m));
            }
            self.chars += 1;
            match self.pending.take() {
                None => self.pending = Some((v, p)),
                Some((hi, hp)) => {
                    // README, DESIGN DECISIONS ¶9: the high part comes first.
                    let value = u32::from(hi) * 91 + u32::from(v);
                    if value >= 1 << 13 {
                        return Err(Error::new(
                            ErrorKind::GroupOutOfRange {
                                value: value as u16,
                            },
                            hp,
                        ));
                    }
                    self.group(value, 13, hp, out);
                }
            }
        }
        Ok(())
    }

    /// Ends the input, putting at most one byte.
    pub(crate) fn finish(&mut self, out: &mut impl Sink) -> Result<(), Error> {
        if self.marker.is_some() {
            return Ok(());
        }
        let strict = self.options.strict;
        if strict && !is_valid_len(self.chars) {
            return Err(Error::new(
                ErrorKind::InvalidLength { length: self.chars },
                self.pos,
            ));
        }
        if let Some((v, p)) = self.pending.take() {
            if v >= 1 << 6 {
                return Err(Error::new(
                    ErrorKind::GroupOutOfRange { value: v.into() },
                    p,
                ));
            }
            self.group(v.into(), 6, p, out);
        }
        if strict && self.acc != 0 {
            return Err(Error::new(ErrorKind::NonZeroPadding, self.last_group));
        }
        Ok(())
    }
}

#[cfg(feature = "std")]
/// Buffer size of the streaming adapters.
const BUF: usize = 1024;
#[cfg(feature = "std")]
/// Input bytes encoded per step: at most `(16 * 768 + 24) / 13 = 946`
/// characters, plus two from `finish`, fit in [`BUF`].
const ENCODE_CHUNK: usize = 768;

#[cfg(feature = "std")]
/// The state of an encoding writer, shared by the sync and async adapters.
#[derive(Clone, Debug)]
pub(crate) struct WriteCore {
    encoder: Encoder,
    buf: [u8; BUF],
    start: usize,
    end: usize,
    finished: bool,
}

#[cfg(feature = "std")]
impl WriteCore {
    pub(crate) const fn new(options: Options) -> Self {
        Self {
            encoder: Encoder::new(options),
            buf: [0; BUF],
            start: 0,
            end: 0,
            finished: false,
        }
    }

    /// Encoded characters not yet written to the inner writer.
    pub(crate) fn pending(&self) -> &[u8] {
        self.buf.get(self.start..self.end).unwrap_or(&[])
    }

    /// Marks `n` pending characters as written.
    pub(crate) fn consume(&mut self, n: usize) {
        self.start = self.start.saturating_add(n).min(self.end);
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// Encodes a prefix of `input` into the (empty) buffer and returns its
    /// length. Call only when nothing is pending.
    pub(crate) fn encode(&mut self, input: &[u8]) -> usize {
        let take = input.len().min(ENCODE_CHUNK);
        let mut sink = SliceSink::new(&mut self.buf);
        self.encoder
            .push(input.get(..take).unwrap_or(&[]), &mut sink);
        self.start = 0;
        self.end = sink.len().min(BUF);
        take
    }

    /// Encodes the final group into the (empty) buffer, once.
    pub(crate) fn finish(&mut self) {
        if self.finished {
            return;
        }
        let mut sink = SliceSink::new(&mut self.buf);
        self.encoder.finish(&mut sink);
        self.start = 0;
        self.end = sink.len().min(BUF);
        self.finished = true;
    }
}

#[cfg(feature = "std")]
/// Where a decoding reader is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ReadState {
    Reading,
    Done,
    Failed(Error),
}

#[cfg(feature = "std")]
/// The state of a decoding reader, shared by the sync and async adapters.
#[derive(Clone, Debug)]
pub(crate) struct ReadCore {
    decoder: Decoder,
    /// Input read from the inner reader.
    pub(crate) input: [u8; BUF],
    out: [u8; BUF],
    start: usize,
    end: usize,
    state: ReadState,
}

#[cfg(feature = "std")]
impl ReadCore {
    pub(crate) const fn new(options: Options) -> Self {
        Self {
            decoder: Decoder::new(options),
            input: [0; BUF],
            out: [0; BUF],
            start: 0,
            end: 0,
            state: ReadState::Reading,
        }
    }

    /// Copies decoded bytes into `dst`; returns how many (0 if none are
    /// buffered).
    pub(crate) fn take(&mut self, dst: &mut [u8]) -> usize {
        let avail = self.out.get(self.start..self.end).unwrap_or(&[]);
        let n = avail.len().min(dst.len());
        if let (Some(d), Some(s)) = (dst.get_mut(..n), avail.get(..n)) {
            d.copy_from_slice(s);
        }
        self.start += n;
        n
    }

    pub(crate) fn state(&self) -> ReadState {
        self.state
    }

    /// Decodes the first `n` bytes of [`ReadCore::input`]; `n == 0` means
    /// the inner reader is at its end. Call only when nothing is buffered.
    /// Bytes decoded before an error are still delivered by `take`.
    pub(crate) fn feed(&mut self, n: usize) {
        let mut sink = SliceSink::new(&mut self.out);
        let result = if n == 0 {
            self.decoder.finish(&mut sink).map(|()| ReadState::Done)
        } else {
            let n = n.min(BUF);
            self.decoder
                .push(self.input.get(..n).unwrap_or(&[]), &mut sink)
                .map(|()| ReadState::Reading)
        };
        self.start = 0;
        self.end = sink.len().min(BUF);
        self.state = match result {
            Ok(state) => state,
            Err(e) => ReadState::Failed(e),
        };
    }
}

/// Inner I/O calls one public async `poll_*` call may make (reads, writes,
/// `Interrupted` retries, the final flush or close) before it yields.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) const POLL_BUDGET: u32 = 32;

/// A per-poll work budget, created once per public `poll_*` call and
/// shared by every loop in it.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) struct Budget(u32);

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl Budget {
    pub(crate) const fn new() -> Self {
        Self(POLL_BUDGET)
    }

    /// Charges one inner call; when the budget is spent, wakes the task and
    /// returns `Pending` (the caller keeps all its state in the adapter).
    pub(crate) fn charge(&mut self, cx: &mut core::task::Context<'_>) -> core::task::Poll<()> {
        if self.0 == 0 {
            cx.waker().wake_by_ref();
            return core::task::Poll::Pending;
        }
        self.0 -= 1;
        core::task::Poll::Ready(())
    }
}
