//! Message framing for streams: finds where one MessagePack object ends
//! without decoding it, resumably, so readers read exactly one message and
//! codecs scan each byte once however the input is split.

use alloc::vec::Vec;

use crate::decode::DecodeOptions;
use crate::error::{DecodeError, DecodeErrorKind};

/// Largest step by which a reader grows its buffer: declared lengths are
/// untrusted, so buffers grow only as bytes arrive.
pub(crate) const CHUNK: usize = 64 * 1024;

/// What the framer needs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The message is the first `n` bytes.
    Done(usize),
    /// At least `n` more bytes, all certainly part of the message.
    More(usize),
}

/// A resumable scan of one object (spec "Formats"): counts the objects
/// still expected and skips payloads, so it keeps no per-level state.
#[derive(Debug, Clone)]
pub(crate) struct Framer {
    /// Bytes of the message scanned so far.
    pos: usize,
    /// Objects still to come (saturating; a count beyond the message length
    /// limit is rejected at once).
    pending: u64,
    /// Payload bytes of the current object still to skip.
    skip: usize,
    /// Start of the object whose payload is being skipped.
    object: usize,
}

impl Default for Framer {
    fn default() -> Self {
        Framer {
            pos: 0,
            pending: 1,
            skip: 0,
            object: 0,
        }
    }
}

impl Framer {
    /// Continues the scan over `buf`, the message's bytes received so far
    /// (the same prefix as before, possibly longer).
    ///
    /// Before asking for more bytes it checks that the message can still fit
    /// in `max_len`: the end of the header being read, the payload being
    /// skipped, and at least one byte for every object still expected. So a
    /// reader never reads a byte past what a message within the limit could
    /// contain.
    pub(crate) fn advance(&mut self, buf: &[u8], max_len: usize) -> Result<Step, DecodeError> {
        loop {
            if self.skip > 0 {
                let k = self.skip.min(buf.len().saturating_sub(self.pos));
                self.pos += k;
                self.skip -= k;
                if self.skip > 0 {
                    return Ok(Step::More(self.skip));
                }
            }
            if self.pending == 0 {
                return Ok(Step::Done(self.pos));
            }
            let start = self.pos;
            // This object and the ones after it need a byte each.
            fits(start, 0, self.pending, start, max_len)?;
            let Some(&marker) = buf.get(start) else {
                return Ok(Step::More(1));
            };
            let (head, kind) = header(marker, start)?;
            // The whole header, then a byte for each later object.
            fits(start, head, self.pending - 1, start, max_len)?;
            if buf.len() < start + head {
                return Ok(Step::More(start + head - buf.len()));
            }
            let h = &buf[start..start + head];
            let (children, payload) = match kind {
                Kind::Fixed(n) => (0, n),
                Kind::Length { width, then } => {
                    let n = be(&h[1..=width]);
                    match then {
                        Then::Payload => (0, n),
                        Then::Array => (n as u64, 0),
                        Then::Map => ((n as u64) * 2, 0),
                    }
                }
                Kind::Array(n) => (n, 0),
                Kind::Map(n) => (n * 2, 0),
            };
            self.pos = start + head;
            self.pending = (self.pending - 1).saturating_add(children);
            self.skip = payload;
            self.object = start;
            // The payload, then a byte for each object still expected.
            fits(self.pos, payload, self.pending, start, max_len)?;
        }
    }

    /// Offset (in the message) of the object that the input ended inside.
    pub(crate) fn truncated_at(&self) -> usize {
        if self.skip > 0 { self.object } else { self.pos }
    }
}

enum Then {
    Payload,
    Array,
    Map,
}

enum Kind {
    /// Header only, then `n` payload bytes.
    Fixed(usize),
    /// A big-endian length of `width` bytes after the marker.
    Length {
        width: usize,
        then: Then,
    },
    Array(u64),
    Map(u64),
}

/// `Err(MessageTooLong)` (at `object`) unless `at + bytes + objects` fits
/// in `max_len`.
fn fits(
    at: usize,
    bytes: usize,
    objects: u64,
    object: usize,
    max_len: usize,
) -> Result<(), DecodeError> {
    let end = (at as u128) + (bytes as u128) + u128::from(objects);
    if end > max_len as u128 {
        return Err(DecodeError::new(
            DecodeErrorKind::MessageTooLong { limit: max_len },
            object,
        ));
    }
    Ok(())
}

/// Header size (marker, length, extension type) and shape of a marker.
fn header(marker: u8, at: usize) -> Result<(usize, Kind), DecodeError> {
    let len = |width: usize, then: Then| (1 + width, Kind::Length { width, then });
    Ok(match marker {
        0x00..=0x7f | 0xc0 | 0xc2 | 0xc3 | 0xe0..=0xff => (1, Kind::Fixed(0)),
        0x80..=0x8f => (1, Kind::Map(u64::from(marker & 0x0f))),
        0x90..=0x9f => (1, Kind::Array(u64::from(marker & 0x0f))),
        0xa0..=0xbf => (1, Kind::Fixed(usize::from(marker & 0x1f))),
        0xc1 => return Err(DecodeError::new(DecodeErrorKind::ReservedMarker, at)),
        0xc4 => len(1, Then::Payload),
        0xc5 => len(2, Then::Payload),
        0xc6 => len(4, Then::Payload),
        // ext 8/16/32: the type byte follows the length; counted as header.
        0xc7 => (
            3,
            Kind::Length {
                width: 1,
                then: Then::Payload,
            },
        ),
        0xc8 => (
            4,
            Kind::Length {
                width: 2,
                then: Then::Payload,
            },
        ),
        0xc9 => (
            6,
            Kind::Length {
                width: 4,
                then: Then::Payload,
            },
        ),
        0xca => (1, Kind::Fixed(4)),
        0xcb => (1, Kind::Fixed(8)),
        0xcc | 0xd0 => (1, Kind::Fixed(1)),
        0xcd | 0xd1 => (1, Kind::Fixed(2)),
        0xce | 0xd2 => (1, Kind::Fixed(4)),
        0xcf | 0xd3 => (1, Kind::Fixed(8)),
        // fixext 1..16: type byte, then the data.
        0xd4..=0xd8 => (2, Kind::Fixed(1 << (marker - 0xd4))),
        0xd9 => len(1, Then::Payload),
        0xda => len(2, Then::Payload),
        0xdb => len(4, Then::Payload),
        0xdc => len(2, Then::Array),
        0xdd => len(4, Then::Array),
        0xde => len(2, Then::Map),
        0xdf => len(4, Then::Map),
    })
}

fn be(bytes: &[u8]) -> usize {
    bytes.iter().fold(0usize, |n, &b| n << 8 | usize::from(b))
}

/// The bytes of one message read so far, for readers that must not read
/// past it.
#[derive(Debug)]
pub(crate) struct MessageBuf {
    /// `buf[..filled]` is the message so far; the rest is zeroed spare room
    /// (kept between reads, so short reads do not re-zero it).
    buf: Vec<u8>,
    filled: usize,
    framer: Framer,
    max_len: usize,
}

impl MessageBuf {
    pub(crate) fn new(opts: &DecodeOptions) -> Self {
        MessageBuf {
            buf: Vec::new(),
            filled: 0,
            framer: Framer::default(),
            max_len: opts.message_len_limit(),
        }
    }

    /// `None` once the message is complete; else a buffer to read up to
    /// that many bytes into (all of them belong to the message).
    pub(crate) fn want(&mut self) -> Result<Option<&mut [u8]>, DecodeError> {
        match self
            .framer
            .advance(&self.buf[..self.filled], self.max_len)?
        {
            Step::Done(_) => Ok(None),
            Step::More(n) => {
                if self.buf.len() == self.filled {
                    // Grow by at most CHUNK: declared lengths are untrusted.
                    self.buf.resize(self.filled + n.min(CHUNK), 0);
                }
                let end = self.buf.len().min(self.filled + n);
                Ok(Some(&mut self.buf[self.filled..end]))
            }
        }
    }

    /// Records that `got` bytes were read into the buffer from [`want`].
    pub(crate) fn got(&mut self, got: usize) {
        self.filled += got;
    }

    /// Bytes of the message received.
    pub(crate) fn len(&self) -> usize {
        self.filled
    }

    /// The error for an end of input now: `None` before the first byte (a
    /// clean end between messages).
    pub(crate) fn eof(&self) -> Option<DecodeError> {
        (self.filled > 0)
            .then(|| DecodeError::new(DecodeErrorKind::UnexpectedEnd, self.framer.truncated_at()))
    }

    pub(crate) fn into_bytes(mut self) -> Vec<u8> {
        self.buf.truncate(self.filled);
        self.buf
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn frame(bytes: &[u8]) -> Result<Step, DecodeError> {
        Framer::default().advance(bytes, usize::MAX)
    }

    #[test]
    fn complete_objects() {
        for (bytes, len) in [
            (&b"\xc0"[..], 1),
            (b"\x92\x01\x02\xff", 3),
            (b"\x81\xa1a\x91\xc3", 5),
            (b"\xc4\x02ab", 4),
            (b"\xc7\x01\x05x", 4),
            (b"\xd6\xff\x00\x00\x00\x00", 6),
            (b"\xdc\x00\x01\xcb\x00\x00\x00\x00\x00\x00\x00\x00", 12),
        ] {
            assert_eq!(frame(bytes), Ok(Step::Done(len)), "{bytes:02x?}");
        }
    }

    #[test]
    fn needs_exactly_the_missing_bytes() {
        assert_eq!(frame(b""), Ok(Step::More(1)));
        assert_eq!(frame(b"\xc5"), Ok(Step::More(2)));
        assert_eq!(frame(b"\xc5\x01\x00"), Ok(Step::More(256)));
        assert_eq!(frame(b"\x92\x01"), Ok(Step::More(1)));
        assert_eq!(frame(b"\xc9\x00"), Ok(Step::More(4)));
        assert_eq!(
            frame(b"\xc1").map_err(|e| e.kind()),
            Err(DecodeErrorKind::ReservedMarker)
        );
    }

    #[test]
    fn resumes_byte_by_byte() {
        let msg = b"\x83\xa1a\xc4\x03xyz\xa1b\x92\xcd\x01\x00\xc7\x02\x01ab\xc0\xd7\xff12345678";
        let mut f = Framer::default();
        for n in 0..msg.len() {
            assert!(
                matches!(f.advance(&msg[..n], usize::MAX), Ok(Step::More(k)) if n + k <= msg.len())
            );
        }
        assert_eq!(f.advance(msg, usize::MAX), Ok(Step::Done(msg.len())));
    }

    #[test]
    fn limits_declared_lengths() {
        let e = Framer::default()
            .advance(b"\xc6\xff\xff\xff\xff", 1000)
            .unwrap_err();
        assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit: 1000 });
        assert_eq!(e.offset(), Some(0));
        // Nested huge counts saturate instead of overflowing.
        let input = [0xdf, 0xff, 0xff, 0xff, 0xff].repeat(10);
        assert_eq!(frame(&input), Ok(Step::More(1)));
    }

    /// The limit is checked before asking for any byte a message within it
    /// could not contain: header ends, payloads, and one byte per pending
    /// object.
    #[test]
    fn limits_are_checked_before_reading() {
        let too_long = |buf: &[u8], limit| {
            Framer::default()
                .advance(buf, limit)
                .map_err(|e| (e.kind(), e.offset()))
        };
        let e = |limit| Err((DecodeErrorKind::MessageTooLong { limit }, Some(0)));
        // bin 32: the 5-byte header does not fit in 4, known from the marker.
        assert_eq!(too_long(b"\xc6", 4), e(4));
        assert_eq!(too_long(b"\xc6", 5), Ok(Step::More(4)));
        // ext 8: a 3-byte header.
        assert_eq!(too_long(b"\xc7", 2), e(2));
        // array 32 of 2^32-1 items needs at least that many more bytes.
        assert_eq!(too_long(b"\xdd\xff\xff\xff\xff", 100), e(100));
        assert_eq!(too_long(b"\x93", 3), e(3));
        assert_eq!(too_long(b"\x93", 4), Ok(Step::More(1)));
        assert_eq!(too_long(b"\x93\x01\x02", 4), Ok(Step::More(1)));
        // A pending sibling counts against a later header.
        assert_eq!(
            too_long(b"\x92\xc5", 4).map_err(|e| e.0),
            Err(DecodeErrorKind::MessageTooLong { limit: 4 })
        );
    }
}
