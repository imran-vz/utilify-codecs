//! Input cursor shared by the decoders.
//!
//! The decoders are resumable: they read the input one token at a time,
//! and a token that runs past the end of the available bytes reports how
//! many more it needs ([`Short::More`]) instead of failing. Slice decoders
//! turn that into [`ErrorKind::UnexpectedEof`]; streaming decoders read the
//! missing bytes and resume.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Error, ErrorKind};

/// Why a token could not be read.
#[derive(Debug)]
#[cfg_attr(not(feature = "std"), allow(dead_code))]
pub(crate) enum Short {
    /// The field at absolute offset `at` needs `need` bytes beyond the end
    /// of the available input.
    More { at: u64, need: usize },
    /// The input is invalid.
    Fail(Error),
    /// The decoder did its share of work for now (nothing is lost; call it
    /// again with the same input).
    Pause,
}

impl From<Error> for Short {
    fn from(e: Error) -> Self {
        Short::Fail(e)
    }
}

impl Short {
    /// The error for input that ends here.
    pub(crate) fn into_error(self) -> Error {
        match self {
            Short::More { at, .. } => Error::at(ErrorKind::UnexpectedEof, at),
            Short::Fail(e) => e,
            Short::Pause => Error::message("decoder paused"),
        }
    }
}

pub(crate) type Step<T> = Result<T, Short>;

/// Available input, starting at absolute offset `base`.
pub(crate) struct Cursor<'b> {
    buf: &'b [u8],
    pos: usize,
    base: u64,
}

impl<'b> Cursor<'b> {
    pub(crate) fn new(buf: &'b [u8], base: u64) -> Self {
        Cursor { buf, pos: 0, base }
    }

    /// Bytes consumed (relative to the start of `buf`).
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    /// The absolute offset of the next byte.
    pub(crate) fn offset(&self) -> u64 {
        self.base + self.pos as u64
    }

    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn short(&self, n: usize) -> Short {
        Short::More {
            at: self.offset(),
            need: n - self.remaining(),
        }
    }

    /// The next byte, without consuming it.
    pub(crate) fn peek(&self) -> Step<u8> {
        match self.buf.get(self.pos) {
            Some(&b) => Ok(b),
            None => Err(self.short(1)),
        }
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Step<&'b [u8]> {
        if n > self.remaining() {
            return Err(self.short(n));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Step<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.bytes(N)?);
        Ok(out)
    }

    pub(crate) fn u8(&mut self) -> Step<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Step<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(crate) fn i16(&mut self) -> Step<i16> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Step<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(crate) fn f64(&mut self) -> Step<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    /// AMF 3 §1.3.1 variable-length unsigned 29-bit integer: up to three
    /// bytes of 7 bits with a continuation flag, then a fourth byte of 8.
    pub(crate) fn u29(&mut self) -> Step<u32> {
        let mut value = 0u32;
        for _ in 0..3 {
            let b = self.u8()?;
            value = (value << 7) | u32::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        let b = self.u8()?;
        Ok((value << 8) | u32::from(b))
    }

    /// UTF-8 (RFC 3629) text of `len` bytes, borrowed when valid; with
    /// `lossy`, invalid sequences become U+FFFD.
    pub(crate) fn utf8(&mut self, len: usize, lossy: bool) -> Step<Cow<'b, str>> {
        let start = self.offset();
        let bytes = self.bytes(len)?;
        match core::str::from_utf8(bytes) {
            Ok(s) => Ok(Cow::Borrowed(s)),
            Err(_) if lossy => Ok(Cow::Owned(String::from_utf8_lossy(bytes).into_owned())),
            Err(e) => Err(Error::at(ErrorKind::InvalidUtf8, start + e.valid_up_to() as u64).into()),
        }
    }

    /// A payload of `len` bytes. Long ones are read in pieces through
    /// `piece`: what arrived is copied (and validated) once, and the token
    /// asks for the rest.
    pub(crate) fn payload(
        &mut self,
        len: usize,
        kind: PayloadKind,
        piece: &mut Option<Piece>,
    ) -> Step<Payload> {
        if len <= LONG_PAYLOAD {
            return Ok(match kind {
                PayloadKind::Bytes => Payload::Bytes(self.bytes(len)?.to_vec()),
                PayloadKind::Text => Payload::Text(self.utf8_owned(len, false)?),
                PayloadKind::LossyText => Payload::Text(self.utf8_owned(len, true)?),
            });
        }
        let at = self.offset();
        if piece.as_ref().is_none_or(|p| p.at != at) {
            *piece = Some(Piece {
                at,
                done: 0,
                bytes: Vec::new(),
                text: String::new(),
                tail: Vec::new(),
            });
        }
        let Some(p) = piece.as_mut() else {
            return Err(Error::message("payload state lost").into());
        };
        // The bytes copied before are still available (the token is not
        // consumed until it completes).
        if self.remaining() < p.done {
            return Err(Short::More {
                at,
                need: len - self.remaining(),
            });
        }
        self.pos += p.done;
        let take = (len - p.done).min(self.remaining());
        let chunk = &self.buf[self.pos..self.pos + take];
        self.pos += take;
        if let Err(bad) = p.feed(kind, chunk) {
            *piece = None;
            return Err(Error::at(ErrorKind::InvalidUtf8, bad).into());
        }
        if p.done < len {
            return Err(Short::More {
                at,
                need: len - p.done,
            });
        }
        let Some(p) = piece.take() else {
            return Err(Error::message("payload state lost").into());
        };
        Ok(match kind {
            PayloadKind::Bytes => Payload::Bytes(p.bytes),
            PayloadKind::LossyText => {
                let mut text = p.text;
                if !p.tail.is_empty() {
                    // A sequence cut short by the end of the payload.
                    text.push(char::REPLACEMENT_CHARACTER);
                }
                Payload::Text(text)
            }
            PayloadKind::Text => {
                if !p.tail.is_empty() {
                    return Err(Error::at(
                        ErrorKind::InvalidUtf8,
                        at + (len - p.tail.len()) as u64,
                    )
                    .into());
                }
                Payload::Text(p.text)
            }
        })
    }

    /// Like [`Cursor::utf8`], always owned.
    pub(crate) fn utf8_owned(&mut self, len: usize, lossy: bool) -> Step<String> {
        Ok(self.utf8(len, lossy)?.into_owned())
    }
}

/// What one value may still take: decoding steps
/// ([`DecodeOptions::max_value_nodes`](crate::DecodeOptions::max_value_nodes))
/// and retained bytes
/// ([`DecodeOptions::max_value_bytes`](crate::DecodeOptions::max_value_bytes)).
/// Charged before the work it pays for; a token that runs out of input
/// puts it back (it is part of the token's snapshot), so a resumed token
/// is charged once.
#[derive(Clone, Copy)]
pub(crate) struct Quota {
    nodes: usize,
    max_nodes: usize,
    bytes: usize,
    max_bytes: usize,
}

impl Quota {
    pub(crate) fn new(options: &crate::DecodeOptions) -> Self {
        Quota {
            nodes: 0,
            max_nodes: options.max_value_nodes,
            bytes: 0,
            max_bytes: options.max_value_bytes,
        }
    }

    /// Back to nothing used (a new value).
    pub(crate) fn clear(&mut self) {
        self.nodes = 0;
        self.bytes = 0;
    }

    /// One decoding step starting at `at`.
    pub(crate) fn node(&mut self, at: u64) -> Step<()> {
        if self.nodes >= self.max_nodes {
            return Err(Error::at(
                ErrorKind::NodeLimitExceeded {
                    limit: self.max_nodes,
                },
                at,
            )
            .into());
        }
        self.nodes += 1;
        Ok(())
    }

    /// `n` more retained bytes, for something starting at `at`.
    pub(crate) fn bytes(&mut self, n: usize, at: u64) -> Step<()> {
        match self.bytes.checked_add(n) {
            Some(total) if total <= self.max_bytes => {
                self.bytes = total;
                Ok(())
            }
            _ => Err(Error::at(
                ErrorKind::ValueSizeLimitExceeded {
                    limit: self.max_bytes,
                },
                at,
            )
            .into()),
        }
    }
}

/// Payloads longer than this are read in pieces (see [`Cursor::payload`]).
pub(crate) const LONG_PAYLOAD: usize = 64 * 1024;

/// How a payload is checked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PayloadKind {
    Bytes,
    /// UTF-8, validated as it arrives.
    Text,
    /// UTF-8 with invalid sequences replaced (as
    /// `String::from_utf8_lossy` does), converted as it arrives.
    LossyText,
}

/// A decoded payload.
pub(crate) enum Payload {
    Bytes(Vec<u8>),
    Text(String),
}

impl Payload {
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        match self {
            Payload::Bytes(b) => b,
            Payload::Text(t) => t.into_bytes(),
        }
    }

    pub(crate) fn into_text(self) -> String {
        match self {
            Payload::Text(t) => t,
            Payload::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
        }
    }
}

/// A long payload partly read: kept by the decoder across retries of the
/// token, so each byte is copied and validated once however the input
/// arrives.
pub(crate) struct Piece {
    /// Offset of the payload's first byte.
    at: u64,
    done: usize,
    bytes: Vec<u8>,
    text: String,
    /// An incomplete UTF-8 sequence at the end of what arrived.
    tail: Vec<u8>,
}

impl Piece {
    fn feed(&mut self, kind: PayloadKind, chunk: &[u8]) -> core::result::Result<(), u64> {
        match kind {
            PayloadKind::Bytes => self.bytes.extend_from_slice(chunk),
            PayloadKind::LossyText => {
                let mut data = core::mem::take(&mut self.tail);
                data.extend_from_slice(chunk);
                self.text.reserve(data.len());
                let mut rest = data.utf8_chunks().peekable();
                while let Some(c) = rest.next() {
                    self.text.push_str(c.valid());
                    let bad = c.invalid();
                    if bad.is_empty() {
                        continue;
                    }
                    // A sequence cut short by the end of this piece may
                    // complete with the next one: keep it. Every other
                    // ill-formed part is decided by the bytes already here,
                    // so the result matches converting the whole payload.
                    let cut = rest.peek().is_none()
                        && core::str::from_utf8(bad).is_err_and(|e| e.error_len().is_none());
                    if cut {
                        self.tail = bad.to_vec();
                    } else {
                        self.text.push(char::REPLACEMENT_CHARACTER);
                    }
                }
            }
            PayloadKind::Text => {
                let start = self.at + self.done as u64 - self.tail.len() as u64;
                let mut data = core::mem::take(&mut self.tail);
                data.extend_from_slice(chunk);
                match core::str::from_utf8(&data) {
                    Ok(s) => self.text.push_str(s),
                    Err(e) => {
                        let valid = e.valid_up_to();
                        if e.error_len().is_some() {
                            return Err(start + valid as u64);
                        }
                        if let Ok(s) = core::str::from_utf8(&data[..valid]) {
                            self.text.push_str(s);
                        }
                        self.tail = data[valid..].to_vec();
                    }
                }
            }
        }
        self.done += chunk.len();
        Ok(())
    }
}

/// Largest number of elements a decoder reserves room for when it opens a
/// container. A container's declared count is only a claim: nested
/// containers each check it against the same remaining input, so reserving
/// for it would multiply allocations with nesting depth. Containers start
/// with at most this capacity and grow as elements actually decode.
pub(crate) const MAX_INITIAL_CAPACITY: usize = 16;

/// Initial capacity for a container that declares `count` elements.
pub(crate) fn initial_capacity(count: usize) -> usize {
    count.min(MAX_INITIAL_CAPACITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Feeds `bytes` to a lossy piece in the given pieces and finishes it.
    fn lossy_in_pieces(bytes: &[u8], cuts: &[usize]) -> String {
        let mut p = Piece {
            at: 0,
            done: 0,
            bytes: Vec::new(),
            text: String::new(),
            tail: Vec::new(),
        };
        let mut cuts: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
        cuts.sort_unstable();
        let mut from = 0;
        for c in cuts.into_iter().chain([bytes.len()]) {
            assert!(p.feed(PayloadKind::LossyText, &bytes[from..c]).is_ok());
            from = c;
        }
        if !p.tail.is_empty() {
            p.text.push(char::REPLACEMENT_CHARACTER);
        }
        p.text
    }

    fn utf8ish() -> impl Strategy<Value = Vec<u8>> {
        // Mostly fragments of valid and invalid sequences.
        let atom = prop_oneof![
            Just(vec![b'a']),
            Just("é".as_bytes().to_vec()),
            Just("€".as_bytes().to_vec()),
            Just("😀".as_bytes().to_vec()),
            Just(vec![0xE2, 0x82]),
            Just(vec![0xF0, 0x9F, 0x98]),
            Just(vec![0xED, 0xA0, 0x80]),
            Just(vec![0xC0, 0x80]),
            Just(vec![0xF4, 0x90, 0x80, 0x80]),
            any::<u8>().prop_map(|b| vec![b]),
            Just(vec![0x80]),
            Just(vec![0xFF]),
        ];
        prop::collection::vec(atom, 0..40).prop_map(|v| v.concat())
    }

    proptest! {
        #[test]
        fn lossy_pieces_match_whole(bytes in utf8ish(), cuts in prop::collection::vec(any::<usize>(), 0..12)) {
            prop_assert_eq!(lossy_in_pieces(&bytes, &cuts), String::from_utf8_lossy(&bytes));
        }
    }

    #[test]
    fn lossy_every_single_split() {
        let bytes = b"a\xE2\x82\xACb\xF0\x9F\x98\x80\xE2\x82c\xF0\x9F\x98\xED\xA0\x80\xFF\xC3";
        let whole = String::from_utf8_lossy(bytes);
        for i in 0..=bytes.len() {
            for j in i..=bytes.len() {
                assert_eq!(lossy_in_pieces(bytes, &[i, j]), whole, "cuts {i} {j}");
            }
        }
        let one_by_one: Vec<usize> = (0..bytes.len()).collect();
        assert_eq!(lossy_in_pieces(bytes, &one_by_one), whole);
    }
}
