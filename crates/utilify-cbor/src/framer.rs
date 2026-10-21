//! The incremental framer behind every reader: finds where a data item
//! ends while its bytes arrive, without recursion and in bounded memory.
//!
//! It checks the structure of heads (well-formedness, Appendix F), the
//! nesting limit and the item size limit, and says how many more bytes it
//! needs, so readers never read past the end of an item. The complete item
//! is then decoded from the buffer by the slice decoder, which also
//! produces the canonical error for malformed or truncated input (see
//! [`Pump::error_for_prefix`]), so streaming and slice decoding agree.

#![cfg_attr(not(feature = "std"), allow(dead_code))]

use alloc::vec::Vec;

use crate::decode::DecodeOptions;
use crate::error::{Error, ErrorKind};

#[derive(Clone, Copy, Debug)]
enum Pending {
    /// A definite-length array or map, or a tag: items still to come.
    Items(u128),
    /// An indefinite-length array.
    IndefiniteArray,
    /// An indefinite-length map; `odd` after a key.
    IndefiniteMap { odd: bool },
    /// An indefinite-length string of major type 2 or 3.
    Chunks(u8),
}

/// What the framer needs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// At least this many more bytes.
    Need(usize),
    /// The item is the first `n` bytes of the buffer.
    Done(usize),
    /// The step's work budget ran out; call again (no input needed).
    Pending,
}

#[derive(Clone, Debug)]
pub(crate) struct Framer {
    max_depth: usize,
    max_size: usize,
    /// Bytes of the item scanned so far.
    pos: usize,
    /// Open containers, tags and indefinite-length strings.
    stack: Vec<Pending>,
    /// Arrays, maps and tags on the stack (the decoder's depth).
    depth: usize,
    /// The end of a string payload being waited for.
    payload_end: Option<usize>,
    /// Completing items: the open frames are updated a level at a time.
    closing: bool,
    /// Items still owed by definite-length frames (counting each frame's
    /// item in progress), the number of those frames, and the number of
    /// indefinite-length frames (each owes a "break"): a lower bound on
    /// the bytes still to come, checked against the size limit.
    owed_items: u128,
    items_frames: u128,
    open_frames: u128,
    /// For a text payload being waited for with `check_utf8`: how far it
    /// is checked, and the offset of its head.
    text: Option<(usize, usize)>,
    check_utf8: bool,
}

impl Framer {
    pub(crate) fn new(opts: &DecodeOptions) -> Framer {
        Framer {
            max_depth: opts.depth_limit(),
            max_size: opts.item_size_limit(),
            pos: 0,
            stack: Vec::new(),
            depth: 0,
            payload_end: None,
            closing: false,
            owed_items: 0,
            items_frames: 0,
            open_frames: 0,
            text: None,
            check_utf8: false,
        }
    }

    /// Also check that text strings are valid UTF-8.
    pub(crate) fn check_utf8(mut self, yes: bool) -> Self {
        self.check_utf8 = yes;
        self
    }

    /// Starts over for the next item.
    pub(crate) fn reset(&mut self) {
        self.pos = 0;
        self.stack.clear();
        self.depth = 0;
        self.payload_end = None;
        self.closing = false;
        self.owed_items = 0;
        self.items_frames = 0;
        self.open_frames = 0;
        self.text = None;
    }

    /// The fewest bytes the open frames still need after the item in
    /// progress.
    fn owed(&self) -> u128 {
        self.owed_items - self.items_frames + self.open_frames
    }

    /// Bytes certainly still needed: `n` for the current head or payload,
    /// plus what the open frames still need after it (so readers can read
    /// large pieces without ever reading past the item).
    fn need(&self, n: usize) -> usize {
        let owed = usize::try_from(self.owed()).unwrap_or(usize::MAX);
        n.saturating_add(owed)
    }

    /// Fails if an item ending at `end` (plus `more` bytes it needs itself)
    /// cannot fit the size limit with what the open frames still need.
    fn fits(&self, end: u128, more: u128) -> Result<(), Error> {
        if end + more + self.owed() > self.max_size as u128 {
            return Err(self.too_large());
        }
        Ok(())
    }

    fn too_large(&self) -> Error {
        Error::at(
            ErrorKind::ItemTooLarge {
                limit: self.max_size,
            },
            0,
        )
    }

    fn push(&mut self, p: Pending, offset: usize) -> Result<(), Error> {
        if !matches!(p, Pending::Chunks(_)) {
            if self.depth >= self.max_depth {
                return Err(Error::at(
                    ErrorKind::DepthLimitExceeded {
                        limit: self.max_depth,
                    },
                    offset,
                ));
            }
            self.depth += 1;
        }
        match p {
            Pending::Items(n) => {
                self.owed_items += n;
                self.items_frames += 1;
            }
            _ => self.open_frames += 1,
        }
        self.stack.push(p);
        Ok(())
    }

    fn pop(&mut self) {
        if let Some(p) = self.stack.pop() {
            if !matches!(p, Pending::Chunks(_)) {
                self.depth -= 1;
            }
            match p {
                Pending::Items(_) => self.items_frames -= 1,
                _ => self.open_frames -= 1,
            }
        }
    }

    /// Records a completed item; returns whether the top-level item is
    /// complete.
    fn complete(&mut self) -> bool {
        // The enclosing frames are updated one level per unit of work, in
        // `advance_some`.
        self.closing = true;
        false
    }

    /// One level of completion; `Some(true)` when the top-level item is
    /// complete.
    fn close_one(&mut self) -> bool {
        match self.stack.last_mut() {
            None => {
                self.closing = false;
                return true;
            }
            Some(Pending::Items(n)) => {
                *n -= 1;
                self.owed_items -= 1;
                if *n > 0 {
                    self.closing = false;
                } else {
                    self.pop();
                }
            }
            Some(Pending::IndefiniteMap { odd }) => {
                *odd = !*odd;
                self.closing = false;
            }
            // A chunk of an indefinite-length string, or an item in an
            // indefinite-length array.
            Some(Pending::Chunks(_)) | Some(Pending::IndefiniteArray) => self.closing = false,
        }
        false
    }

    /// [`advance_some`](Self::advance_some) without a work limit.
    pub(crate) fn advance(&mut self, buf: &[u8]) -> Result<Progress, Error> {
        loop {
            let mut units = usize::MAX;
            match self.advance_some(buf, &mut units)? {
                Progress::Pending => continue,
                p => return Ok(p),
            }
        }
    }

    /// Scans `buf` (the item's bytes so far, starting at the item) as far as
    /// it goes, at most `units` heads, frame closures or 1,024-byte text
    /// checks. `buf` must only grow between calls.
    pub(crate) fn advance_some(
        &mut self,
        buf: &[u8],
        units: &mut usize,
    ) -> Result<Progress, Error> {
        loop {
            if *units == 0 {
                return Ok(Progress::Pending);
            }
            *units -= 1;
            if self.closing {
                if self.close_one() {
                    return Ok(Progress::Done(self.pos));
                }
                continue;
            }
            if let Some(end) = self.payload_end {
                // Text is checked as it arrives, carrying a code point split
                // across pieces to the next call.
                // At most 1,024 bytes per unit of work.
                if let Some((from, head)) = self.text.as_mut() {
                    let limit = buf.len().min(end);
                    if *from < limit {
                        let before = *from;
                        let avail = limit.min(*from + 1024);
                        match core::str::from_utf8(&buf[*from..avail]) {
                            Ok(_) => *from = avail,
                            Err(e) if e.error_len().is_none() && avail < end => {
                                *from += e.valid_up_to();
                            }
                            Err(_) => return Err(Error::at(ErrorKind::InvalidUtf8, *head)),
                        }
                        // More to check (an incomplete code point at the end
                        // of the input makes no progress and waits).
                        if *from < limit && *from > before {
                            continue;
                        }
                    }
                }
                if buf.len() < end {
                    return Ok(Progress::Need(self.need(end - buf.len())));
                }
                self.payload_end = None;
                self.text = None;
                self.pos = end;
                self.complete();
                continue;
            }
            let start = self.pos;
            let Some(&ib) = buf.get(start) else {
                return Ok(Progress::Need(self.need(1)));
            };
            let major = ib >> 5;
            let ai = ib & 0x1f;
            if let Some(&Pending::Chunks(m)) = self.stack.last() {
                if ib != 0xff && (major != m || ai == 31) {
                    return Err(Error::at(ErrorKind::InvalidChunk, start));
                }
            }
            let arg_len = match ai {
                0..=23 | 31 => 0,
                24..=27 => 1usize << (ai - 24),
                _ => {
                    return Err(Error::at(
                        ErrorKind::ReservedAdditionalInfo { byte: ib },
                        start,
                    ));
                }
            };
            let head_end = start + 1 + arg_len;
            // A "break" is the byte its frame owes: not owed twice.
            self.fits(head_end as u128 - (ib == 0xff) as u128, 0)?;
            if buf.len() < head_end {
                return Ok(Progress::Need(self.need(head_end - buf.len())));
            }
            let arg = buf[start + 1..head_end]
                .iter()
                .fold(0u64, |a, &b| (a << 8) | b as u64);
            let arg = if ai < 24 { ai as u64 } else { arg };
            self.pos = head_end;
            let done = if ai == 31 {
                match major {
                    0 | 1 | 6 => {
                        return Err(Error::at(
                            ErrorKind::InvalidIndefiniteLength { major },
                            start,
                        ));
                    }
                    2 | 3 => {
                        // It needs its "break" at least.
                        self.fits(head_end as u128, 1)?;
                        self.push(Pending::Chunks(major), start)?;
                        false
                    }
                    4 => {
                        // It needs its "break" at least.
                        self.fits(head_end as u128, 1)?;
                        self.push(Pending::IndefiniteArray, start)?;
                        false
                    }
                    5 => {
                        // It needs its "break" at least.
                        self.fits(head_end as u128, 1)?;
                        self.push(Pending::IndefiniteMap { odd: false }, start)?;
                        false
                    }
                    _ => match self.stack.last() {
                        Some(Pending::IndefiniteMap { odd: true }) => {
                            return Err(Error::at(ErrorKind::MissingMapValue, start));
                        }
                        Some(
                            Pending::IndefiniteArray
                            | Pending::IndefiniteMap { odd: false }
                            | Pending::Chunks(_),
                        ) => {
                            self.pop();
                            self.complete()
                        }
                        _ => return Err(Error::at(ErrorKind::UnexpectedBreak, start)),
                    },
                }
            } else {
                match major {
                    0 | 1 => self.complete(),
                    2 | 3 => {
                        let end = (head_end as u64).saturating_add(arg);
                        self.fits(end as u128, 0)?;
                        self.payload_end = Some(end as usize);
                        if major == 3 && self.check_utf8 {
                            self.text = Some((head_end, start));
                        }
                        continue;
                    }
                    4 | 5 => {
                        let items = if major == 4 {
                            arg as u128
                        } else {
                            2 * arg as u128
                        };
                        if items == 0 {
                            // An empty container is a nesting level too.
                            if self.depth >= self.max_depth {
                                return Err(Error::at(
                                    ErrorKind::DepthLimitExceeded {
                                        limit: self.max_depth,
                                    },
                                    start,
                                ));
                            }
                            self.complete()
                        } else {
                            // Each child needs a byte at least.
                            self.fits(head_end as u128, items)?;
                            self.push(Pending::Items(items), start)?;
                            false
                        }
                    }
                    6 => {
                        // The tag content needs a byte at least.
                        self.fits(head_end as u128, 1)?;
                        self.push(Pending::Items(1), start)?;
                        false
                    }
                    _ => {
                        if ai == 24 && arg < 32 {
                            return Err(Error::at(
                                ErrorKind::InvalidSimpleEncoding { value: arg as u8 },
                                start,
                            ));
                        }
                        self.complete()
                    }
                }
            };
            let _ = done;
        }
    }
}

/// How much a reader asks for at once.
pub(crate) const READ_CHUNK: usize = 64 * 1024;

/// The buffer and framer state shared by every item reader (sync, async,
/// codec).
#[derive(Clone, Debug)]
pub(crate) struct Pump {
    framer: Framer,
    /// Bytes of the current item.
    pub(crate) buf: Vec<u8>,
    /// Stream offset of `buf[0]`.
    pub(crate) offset: u64,
}

impl Pump {
    pub(crate) fn new(opts: &DecodeOptions) -> Pump {
        Pump {
            framer: Framer::new(opts),
            buf: Vec::new(),
            offset: 0,
        }
    }

    /// What to do next: read at least (and at most) `Need(n)` bytes, or take
    /// the item that is complete.
    pub(crate) fn progress(&mut self, opts: &DecodeOptions) -> Result<Progress, Error> {
        match self.framer.advance(&self.buf) {
            Ok(p) => Ok(p),
            Err(e) => Err(self.canonical(e, opts)),
        }
    }

    /// Frame-only progress: the framer's own error (not the canonical
    /// one), for adapters that produce the canonical error cooperatively.
    pub(crate) fn advance(&mut self, units: &mut usize) -> Result<Progress, Error> {
        self.framer.advance_some(&self.buf, units)
    }

    /// Takes the bytes read so far (after an error or at the end of the
    /// stream) with their stream offset.
    pub(crate) fn take_all(&mut self) -> (Vec<u8>, u64) {
        let at = self.offset;
        self.offset += self.buf.len() as u64;
        self.framer.reset();
        (core::mem::take(&mut self.buf), at)
    }

    /// The number of bytes to read next (at most [`READ_CHUNK`]).
    pub(crate) fn read_size(need: usize) -> usize {
        need.clamp(1, READ_CHUNK)
    }

    /// The error the slice decoder reports for the bytes so far (it agrees
    /// with decoding the whole input as a slice), or `fallback`.
    fn canonical(&self, fallback: Error, opts: &DecodeOptions) -> Error {
        match self.error_for_prefix(opts) {
            // The size limit is found from a head, before its payload
            // arrives; an error earlier in the item still comes first.
            Some(e) if e.is_eof() && matches!(fallback.kind(), ErrorKind::ItemTooLarge { .. }) => {
                fallback.shifted(self.offset)
            }
            Some(e) => e,
            None => fallback.shifted(self.offset),
        }
    }

    /// The slice decoder's error for the (incomplete or malformed) bytes
    /// read so far, with stream offsets.
    pub(crate) fn error_for_prefix(&self, opts: &DecodeOptions) -> Option<Error> {
        match opts.decode_prefix(&self.buf) {
            Err(e) => Some(e.shifted(self.offset)),
            Ok(_) => None,
        }
    }

    /// The stream ended. `Ok(false)` at a clean end between items.
    pub(crate) fn eof(&self, opts: &DecodeOptions) -> Result<(), Error> {
        if self.buf.is_empty() {
            return Ok(());
        }
        Err(self
            .error_for_prefix(opts)
            .unwrap_or(Error::new(ErrorKind::UnexpectedEof, self.offset)))
    }

    /// Takes the first `n` bytes (a complete item) out of the buffer and
    /// returns them with their stream offset.
    pub(crate) fn take(&mut self, n: usize) -> (Vec<u8>, u64) {
        let rest = self.buf.split_off(n);
        let item = core::mem::replace(&mut self.buf, rest);
        let at = self.offset;
        self.offset += n as u64;
        self.framer.reset();
        (item, at)
    }
}

/// Decodes a complete item read from a stream at stream offset `at`.
pub(crate) fn decode_item(
    opts: &DecodeOptions,
    item: &[u8],
    at: u64,
) -> Result<crate::Value, Error> {
    opts.decode(item).map_err(|e| e.shifted(at))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // test code
mod tests {
    use super::*;

    /// Feeds `input` one byte at a time and returns the item ends.
    fn frame_bytewise(input: &[u8], opts: &DecodeOptions) -> Result<Vec<usize>, Error> {
        let mut ends = Vec::new();
        let mut f = Framer::new(opts);
        let mut start = 0;
        let mut len = 0;
        while start < input.len() {
            match f.advance(&input[start..start + len])? {
                Progress::Pending => {}
                Progress::Done(n) => {
                    ends.push(start + n);
                    start += n;
                    len = 0;
                    f.reset();
                }
                Progress::Need(_) => {
                    if start + len >= input.len() {
                        return Err(Error::new(ErrorKind::UnexpectedEof, start as u64));
                    }
                    len += 1;
                }
            }
        }
        Ok(ends)
    }

    #[test]
    fn finds_item_ends() {
        let seq = [
            0x01, // 1
            0x82, 0x01, 0x9f, 0x02, 0xff, // [1, [_ 2]]
            0x5f, 0x41, 0xaa, 0x40, 0xff, // (_ h'aa', h'')
            0xbf, 0x61, 0x61, 0xc1, 0x00, 0xff, // {_ "a": 1(0)}
            0xa0, // {}
            0xf8, 0x20, // simple(32)
            0xfb, 0, 0, 0, 0, 0, 0, 0, 0, // 0.0
        ];
        let ends = frame_bytewise(&seq, &DecodeOptions::STRICT).unwrap();
        assert_eq!(ends, [1, 6, 11, 17, 18, 20, 29]);
    }

    /// Closing a million levels takes many bounded calls.
    #[test]
    fn closures_are_bounded_per_call() {
        let depth = 1_000_000;
        let mut input = alloc::vec![0x81; depth];
        input.push(0x00);
        let mut f = Framer::new(&DecodeOptions::LENIENT.max_depth(usize::MAX));
        let mut calls = 0;
        loop {
            calls += 1;
            let mut units = 1024;
            match f.advance_some(&input, &mut units).unwrap() {
                Progress::Done(n) => {
                    assert_eq!(n, depth + 1);
                    break;
                }
                Progress::Pending => {}
                Progress::Need(_) => panic!("need"),
            }
        }
        // Heads and closures, 1,024 per call.
        assert!(calls >= 2 * depth / 1024, "{calls} calls");
    }

    #[test]
    fn structural_errors() {
        for (input, kind) in [
            (&[0xff][..], ErrorKind::UnexpectedBreak),
            (&[0x81, 0xff], ErrorKind::UnexpectedBreak),
            (&[0xbf, 0x01, 0xff], ErrorKind::MissingMapValue),
            (&[0x5f, 0x61, 0x61], ErrorKind::InvalidChunk),
            (&[0x1c], ErrorKind::ReservedAdditionalInfo { byte: 0x1c }),
            (&[0x1f], ErrorKind::InvalidIndefiniteLength { major: 0 }),
            (&[0xf8, 0x01], ErrorKind::InvalidSimpleEncoding { value: 1 }),
        ] {
            let e = frame_bytewise(input, &DecodeOptions::STRICT).unwrap_err();
            assert_eq!(e.kind(), &kind, "{input:02x?}");
        }
        // Depth and size limits.
        let e =
            frame_bytewise(&[0x81, 0x81, 0x00], &DecodeOptions::STRICT.max_depth(1)).unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::DepthLimitExceeded { limit: 1 });
        assert_eq!(e.offset(), Some(1));
        let e =
            frame_bytewise(&[0x5a, 0xff, 0xff, 0xff, 0xff], &DecodeOptions::STRICT).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::ItemTooLarge {
                limit: crate::DEFAULT_MAX_ITEM_SIZE
            }
        );
    }
}
