//! The sans-IO decoding state machine shared by every reader.
//!
//! [`Core::step`] is given the bytes available from some absolute offset
//! (`base`) and whether the input ends there. It returns the next event, or
//! asks for more input. All checks of X.690 that span more than one element
//! (constructed string segments, nested BIT STRING unused bits, CER
//! fragments, SET order) live in the frame stack, so no decoder recurses.

use alloc::vec::Vec;

use crate::check::{self, SetOrder, Violation};
use crate::error::{Error, ErrorKind, Result};
use crate::header::{Header, Length, parse_header};
use crate::options::{DecodeOptions, Rules};
use crate::tag::{Class, Tag, universal};
use crate::validate::{VALIDATE_CHUNK, Validator};

/// A decoding event with contents as absolute offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Raw {
    Start(Header),
    End(Header),
    /// Whole primitive contents: `header.contents_offset()..+len`.
    Primitive(Header),
    PrimitiveStart(Header),
    Chunk(u64, u64),
    PrimitiveEnd(Header),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Event(Raw),
    /// More input is needed: at least up to this absolute offset.
    Need(u64),
    /// The input ended cleanly between top-level elements.
    Done,
    /// A bounded amount of work (validation) was done; call again.
    Busy,
}

/// Largest REAL and UTCTime / GeneralizedTime contents accepted (they are
/// checked in one pass): 64 KiB.
pub(crate) const MAX_SCALAR_LEN: usize = 64 * 1024;

/// What a constructed character string checks while its segments arrive.
#[derive(Clone, Debug)]
enum Acc {
    None,
    /// Incremental validation (the character strings).
    Val(Validator),
    /// The time types: the contents, checked as a whole at the end
    /// (bounded by [`MAX_SCALAR_LEN`]).
    Bytes(Vec<u8>),
}

/// A primitive whose contents are being validated in bounded slices.
#[derive(Clone, Debug)]
struct Pending {
    header: Header,
    end: u64,
    next: u64,
    own: Option<Validator>,
    to_parent: bool,
}

#[derive(Clone, Copy, Debug)]
struct Child {
    tag: Tag,
    start: u64,
    end: u64,
    /// Contents length of a primitive child (for CER fragments).
    prim_len: Option<usize>,
    /// Unused-bit count of the last primitive BIT STRING segment.
    trailing_unused: u8,
}

#[derive(Clone, Debug)]
enum Kind {
    Plain,
    /// A constructed string: segments carry `segment_tag` (8.6.4.1,
    /// 8.7.3.2, 8.23.3).
    Segments {
        segment_tag: u64,
        bit_string: bool,
        /// CER (9.2): primitive-equivalent contents length so far.
        cer_total: Option<u64>,
        /// A character string or time type: the check of the concatenated
        /// contents (8.23, X.680 41, 46, 47).
        acc: Acc,
    },
    /// A universal SET under CER or DER.
    Set(SetOrder),
}

#[derive(Clone, Debug)]
struct Frame {
    header: Header,
    end: Option<u64>,
    kind: Kind,
    last: Option<Child>,
}

#[derive(Clone, Copy, Debug)]
struct Prim {
    header: Header,
    end: u64,
    bit_string: bool,
    first: bool,
    last_byte: u8,
    unused: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct Core {
    opts: DecodeOptions,
    pos: u64,
    stack: Vec<Frame>,
    prim: Option<Prim>,
    /// Streaming mode: large primitives are chunked, buffers are limited.
    stream: bool,
    /// Index of the outermost canonical SET frame (for retention).
    outer_set: Option<usize>,
    /// A primitive being validated.
    pending: Option<Pending>,
    /// A SET OF order comparison in progress.
    compare: Option<Compare>,
}

/// Two consecutive SET components compared as zero-padded octet strings
/// (11.6), in bounded slices.
#[derive(Clone, Copy, Debug)]
struct Compare {
    frame: usize,
    a: (u64, u64),
    b: (u64, u64),
    done: u64,
}

impl Core {
    pub(crate) fn new(opts: DecodeOptions, start: u64, stream: bool) -> Core {
        Core {
            opts,
            pos: start,
            stack: Vec::new(),
            prim: None,
            stream,
            outer_set: None,
            pending: None,
            compare: None,
        }
    }

    pub(crate) fn options(&self) -> &DecodeOptions {
        &self.opts
    }

    /// Absolute offset of the next unread byte.
    pub(crate) fn position(&self) -> u64 {
        self.pos
    }

    /// Number of open constructed elements.
    pub(crate) fn depth(&self) -> usize {
        self.stack.len()
    }

    /// `true` between top-level elements.
    pub(crate) fn at_top(&self) -> bool {
        self.stack.is_empty()
            && self.prim.is_none()
            && self.pending.is_none()
            && self.compare.is_none()
    }

    /// The earliest absolute offset whose bytes are still needed (for SET
    /// order checks).
    pub(crate) fn retain_from(&self) -> u64 {
        let from = match self.outer_set.and_then(|i| self.stack.get(i)) {
            Some(f) => f
                .last
                .map_or(f.header.contents_offset(), |c| c.start)
                .min(self.pos),
            None => self.pos,
        };
        match self.compare {
            Some(c) => from.min(c.a.0),
            None => from,
        }
    }

    /// Compare the next slice of a pending SET component comparison.
    fn compare_step(&mut self, buf: &[u8], base: u64) -> Result<Step> {
        let Some(mut c) = self.compare.take() else {
            return Ok(Step::Busy);
        };
        let (la, lb) = (c.a.1 - c.a.0, c.b.1 - c.b.0);
        let n = la.max(lb);
        let upto = n.min(c.done + VALIDATE_CHUNK as u64);
        let at = |s: u64, k: u64, len: u64| -> Result<u8> {
            if k >= len {
                return Ok(0);
            }
            let p = s + k;
            if p < base || p >= base + buf.len() as u64 {
                return Err(Error::at(
                    ErrorKind::LengthLimit,
                    s,
                    "SET component not retained",
                ));
            }
            Ok(buf[(p - base) as usize])
        };
        let mut k = c.done;
        while k < upto {
            let (x, y) = (at(c.a.0, k, la)?, at(c.b.0, k, lb)?);
            if x != y {
                if x > y {
                    if let Some(Frame {
                        kind: Kind::Set(order),
                        ..
                    }) = self.stack.get_mut(c.frame)
                    {
                        order.encoding_broken_at.get_or_insert(c.b.0);
                    }
                }
                return Ok(Step::Busy);
            }
            k += 1;
        }
        c.done = upto;
        if c.done < n {
            self.compare = Some(c);
        }
        Ok(Step::Busy)
    }

    fn rules(&self) -> Rules {
        self.opts.rules
    }

    /// The nearest enclosing definite end.
    fn limit(&self) -> Option<u64> {
        self.stack.iter().rev().find_map(|f| f.end)
    }

    /// An element starting at `elem` that needs bytes past `limit`, the end
    /// of its parent.
    fn past_parent(&self, limit: u64, elem: u64, avail_end: u64, eof: bool) -> Error {
        if eof && avail_end == limit {
            Error::at(ErrorKind::UnexpectedEnd, limit, "")
        } else {
            Error::at(
                ErrorKind::InvalidLength,
                elem,
                "element extends past the end of its parent",
            )
        }
    }

    /// Advance. `buf` holds the bytes from absolute offset `base`; `eof`
    /// says the input ends after them.
    pub(crate) fn step(&mut self, buf: &[u8], base: u64, eof: bool) -> Result<Step> {
        let avail_end = base + buf.len() as u64;
        let at = |p: u64| (p - base) as usize;

        if self.stream {
            let retained = self.pos - self.retain_from();
            if retained > self.opts.max_buffered_len as u64 {
                return Err(Error::at(
                    ErrorKind::LengthLimit,
                    self.pos,
                    "SET component retained for the order check exceeds max_buffered_len",
                ));
            }
        }

        if self.compare.is_some() {
            return self.compare_step(buf, base);
        }
        if self.pending.is_some() {
            return self.validate_step(buf, base);
        }
        if let Some(p) = self.prim {
            return self.chunk(p, buf, base, eof);
        }

        // Close the innermost frame if its contents are complete.
        if let Some(top) = self.stack.last() {
            match top.end {
                Some(end) if self.pos == end => return self.close(buf, base),
                Some(_) => {}
                None => {
                    let limit = self.limit();
                    let window_end = limit.map_or(avail_end, |l| l.min(avail_end));
                    let rest = &buf[at(self.pos)..at(window_end)];
                    if rest.len() >= 2 && rest[0] == 0 && rest[1] == 0 {
                        self.pos += 2;
                        return self.close(buf, base);
                    }
                    let at_limit = limit == Some(window_end);
                    if !at_limit && !eof && (rest.is_empty() || (rest.len() == 1 && rest[0] == 0)) {
                        return Ok(Step::Need(self.pos + 2));
                    }
                    if rest.is_empty() {
                        return Err(Error::at(ErrorKind::UnexpectedEnd, self.pos, ""));
                    }
                }
            }
        } else if self.pos == avail_end {
            return Ok(if eof {
                Step::Done
            } else {
                Step::Need(self.pos + 1)
            });
        }

        let depth = self.stack.len();
        if depth > self.opts.max_depth {
            return Err(Error::new(
                ErrorKind::DepthLimit,
                Some(self.pos),
                "nesting deeper than max_depth",
            ));
        }

        let pos = self.pos;
        let limit = self.limit();
        let window_end = limit.map_or(avail_end, |l| l.min(avail_end));
        let window = &buf[at(pos)..at(window_end)];
        let Some(h) = parse_header(window, pos, self.rules())? else {
            if let Some(l) = limit {
                if window_end == l {
                    return Err(self.past_parent(l, pos, avail_end, eof));
                }
            }
            if eof {
                return Err(Error::at(ErrorKind::UnexpectedEnd, avail_end, ""));
            }
            return Ok(Step::Need(window_end + 1));
        };
        let tag = h.tag;
        if tag.is_universal(universal::END_OF_CONTENTS) {
            return Err(Error::at(
                ErrorKind::InvalidValue,
                pos,
                "end-of-contents octets outside an indefinite-length encoding (8.1.5)",
            ));
        }
        let cstart = h.contents_offset();
        let cend = match h.length {
            Length::Definite(n) => {
                let cend = cstart.checked_add(n as u64).ok_or(Error::at(
                    ErrorKind::InvalidLength,
                    pos,
                    "length too large",
                ))?;
                if let Some(l) = limit {
                    if cend > l {
                        return Err(self.past_parent(l, pos, avail_end, eof));
                    }
                }
                if eof && cend > avail_end {
                    return Err(Error::at(ErrorKind::UnexpectedEnd, avail_end, ""));
                }
                Some(cend)
            }
            Length::Indefinite => None,
        };

        check::check_form(tag).map_err(|v| v.at(pos))?;
        check::check_string_form(tag, h.length.definite(), self.rules()).map_err(|v| v.at(pos))?;
        self.child_start(&h)?;

        if tag.constructed {
            let kind = self.frame_kind(tag);
            if matches!(kind, Kind::Set(_)) && self.outer_set.is_none() {
                self.outer_set = Some(self.stack.len());
            }
            self.stack.push(Frame {
                header: h,
                end: cend,
                kind,
                last: None,
            });
            self.pos = cstart;
            return Ok(Step::Event(Raw::Start(h)));
        }

        let Some(cend) = cend else {
            // parse_header rejects indefinite primitives.
            return Err(Error::at(
                ErrorKind::InvalidLength,
                pos,
                "indefinite primitive",
            ));
        };
        let len = (cend - cstart) as usize;
        let whole = check::needs_whole_contents(tag);
        if self.stream && len > self.opts.max_buffered_len {
            if whole {
                return Err(Error::at(
                    ErrorKind::LengthLimit,
                    pos,
                    "primitive contents validated as a whole exceed max_buffered_len",
                ));
            }
            let bit_string = tag.is_universal(universal::BIT_STRING);
            let p = Prim {
                header: h,
                end: cend,
                bit_string,
                first: true,
                last_byte: 0,
                unused: 0,
            };
            self.prim = Some(p);
            self.pos = cstart;
            return Ok(Step::Event(Raw::PrimitiveStart(h)));
        }
        if cend > avail_end {
            // Not eof here (checked above).
            return Ok(Step::Need(cend));
        }
        let contents = &buf[at(cstart)..at(cend)];
        let mut own = None;
        if tag.class == Class::Universal {
            if Validator::is_incremental(tag.number) {
                own = Validator::for_type(tag.number, &self.opts);
            } else {
                if len > MAX_SCALAR_LEN && scalar(tag.number) {
                    return Err(Error::at(
                        ErrorKind::LengthLimit,
                        pos,
                        "REAL and time contents are limited to 64 KiB",
                    ));
                }
                check::check_primitive(tag.number, contents, &self.opts).map_err(|v| v.at(pos))?;
            }
        }
        let to_parent = self.string_ancestor();
        if own.is_some() || to_parent {
            self.pending = Some(Pending {
                header: h,
                end: cend,
                next: cstart,
                own,
                to_parent,
            });
            return self.validate_step(buf, base);
        }
        self.finish_primitive(h, cend, buf, base)
    }

    /// The primitive with header `h` is complete and checked.
    fn finish_primitive(&mut self, h: Header, cend: u64, buf: &[u8], base: u64) -> Result<Step> {
        let cstart = h.contents_offset();
        let len = (cend - cstart) as usize;
        let trailing_unused = if h.tag.is_universal(universal::BIT_STRING) && len > 0 {
            buf[(cstart - base) as usize]
        } else {
            0
        };
        self.pos = cend;
        self.child_done(
            Child {
                tag: h.tag,
                start: h.offset,
                end: cend,
                prim_len: Some(len),
                trailing_unused,
            },
            buf,
            base,
        )?;
        Ok(Step::Event(Raw::Primitive(h)))
    }

    /// Validate the next slice of a pending primitive.
    fn validate_step(&mut self, buf: &[u8], base: u64) -> Result<Step> {
        let Some(mut p) = self.pending.take() else {
            return Ok(Step::Busy);
        };
        let off = p.header.offset;
        let upto = p.end.min(p.next + VALIDATE_CHUNK as u64);
        let bytes = &buf[(p.next - base) as usize..(upto - base) as usize];
        if let Some(v) = &mut p.own {
            v.feed(bytes).map_err(|e| e.at(off))?;
        }
        if p.to_parent {
            self.feed_parent(bytes)?;
        }
        p.next = upto;
        if p.next < p.end {
            self.pending = Some(p);
            return Ok(Step::Busy);
        }
        if let Some(v) = &p.own {
            v.finish().map_err(|e| e.at(off))?;
        }
        self.finish_primitive(p.header, p.end, buf, base)
    }

    /// `true` if the innermost open frames are segments of a constructed
    /// string whose contents are checked.
    fn string_ancestor(&self) -> bool {
        for f in self.stack.iter().rev() {
            match &f.kind {
                Kind::Segments { acc: Acc::None, .. } => {}
                Kind::Segments { .. } => return true,
                _ => return false,
            }
        }
        false
    }

    fn chunk(&mut self, mut p: Prim, buf: &[u8], base: u64, eof: bool) -> Result<Step> {
        let off = p.header.offset;
        if self.pos == p.end {
            if p.bit_string {
                check::check_bit_string_final(p.unused, p.last_byte, self.rules().is_canonical())
                    .map_err(|v| v.at(off))?;
            }
            self.prim = None;
            self.child_done(
                Child {
                    tag: p.header.tag,
                    start: off,
                    end: p.end,
                    prim_len: Some((p.end - p.header.contents_offset()) as usize),
                    trailing_unused: p.unused,
                },
                buf,
                base,
            )?;
            return Ok(Step::Event(Raw::PrimitiveEnd(p.header)));
        }
        let avail_end = base + buf.len() as u64;
        let upto = p.end.min(avail_end);
        if upto <= self.pos {
            if eof {
                return Err(Error::at(ErrorKind::UnexpectedEnd, avail_end, ""));
            }
            return Ok(Step::Need(self.pos + 1));
        }
        let start = self.pos;
        let bytes = &buf[(start - base) as usize..(upto - base) as usize];
        if p.bit_string && p.first {
            let len = (p.end - p.header.contents_offset()) as usize;
            check::check_bit_string_initial(bytes.first().copied(), len).map_err(|v| v.at(off))?;
            p.unused = bytes[0];
        }
        p.first = false;
        self.feed_parent(bytes)?;
        if let Some(&b) = bytes.last() {
            p.last_byte = b;
        }
        self.pos = upto;
        self.prim = Some(p);
        Ok(Step::Event(Raw::Chunk(start, upto)))
    }

    fn frame_kind(&self, tag: Tag) -> Kind {
        if tag.class != Class::Universal {
            return Kind::Plain;
        }
        if tag.number == universal::SET && self.rules().is_canonical() {
            return Kind::Set(SetOrder::default());
        }
        if check::is_segmentable(tag.number) {
            let bit_string = tag.number == universal::BIT_STRING;
            return Kind::Segments {
                segment_tag: if bit_string {
                    universal::BIT_STRING
                } else {
                    universal::OCTET_STRING
                },
                bit_string,
                cer_total: (self.rules() == Rules::Cer).then_some(u64::from(bit_string)),
                acc: if tag.number == universal::OCTET_STRING || bit_string {
                    Acc::None
                } else if tag.number == universal::UTC_TIME
                    || tag.number == universal::GENERALIZED_TIME
                {
                    if self.opts.checks_string_validity() {
                        Acc::Bytes(Vec::new())
                    } else {
                        Acc::None
                    }
                } else {
                    Validator::for_type(tag.number, &self.opts).map_or(Acc::None, Acc::Val)
                },
            };
        }
        Kind::Plain
    }

    /// Checks on a new child of the innermost frame, at its header.
    fn child_start(&self, h: &Header) -> Result<()> {
        let Some(parent) = self.stack.last() else {
            return Ok(());
        };
        if let Kind::Segments {
            segment_tag,
            bit_string,
            cer_total,
            ..
        } = parent.kind
        {
            if !h.tag.is_universal(segment_tag) {
                return Err(Error::at(
                    ErrorKind::InvalidValue,
                    h.offset,
                    "segment of a constructed string has the wrong tag (8.7.3.2, 8.6.4.1)",
                ));
            }
            if let Some(prev) = parent.last {
                if bit_string && prev.trailing_unused != 0 {
                    return Err(Error::at(
                        ErrorKind::InvalidValue,
                        prev.start,
                        "only the last segment of a BIT STRING may have unused bits (8.6.4)",
                    ));
                }
                if cer_total.is_some() && prev.prim_len != Some(check::CER_FRAGMENT) {
                    return Err(Violation::not_canonical(
                        "string fragment other than the last without 1000 contents octets (9.2)",
                    )
                    .at(prev.start));
                }
            }
            if cer_total.is_some() && h.tag.constructed {
                return Err(
                    Violation::not_canonical("string fragments must be primitive (9.2)")
                        .at(h.offset),
                );
            }
        }
        Ok(())
    }

    /// Bookkeeping in the parent once a child is complete.
    fn child_done(&mut self, child: Child, buf: &[u8], base: u64) -> Result<()> {
        let Some(parent) = self.stack.last_mut() else {
            return Ok(());
        };
        match &mut parent.kind {
            Kind::Plain => {}
            Kind::Segments {
                bit_string,
                cer_total: Some(total),
                ..
            } if child.prim_len.is_some() => {
                let len = child.prim_len.unwrap_or(0) as u64;
                *total += if *bit_string {
                    len.saturating_sub(1)
                } else {
                    len
                };
            }
            Kind::Segments { .. } => {}
            Kind::Set(order) => {
                if let Some(prev) = parent.last {
                    if prev.tag.canonical_cmp(&child.tag) != core::cmp::Ordering::Less {
                        order.tags_broken = true;
                    }
                    if order.encoding_broken_at.is_none() {
                        // Compared in bounded slices by the next steps.
                        let frame = self.stack.len() - 1;
                        self.compare = Some(Compare {
                            frame,
                            a: (prev.start, prev.end),
                            b: (child.start, child.end),
                            done: 0,
                        });
                    }
                }
            }
        }
        if let Some(parent) = self.stack.last_mut() {
            parent.last = Some(child);
        }
        let _ = (buf, base);
        Ok(())
    }

    /// Feed primitive contents to the innermost enclosing constructed
    /// string's check, if any.
    fn feed_parent(&mut self, bytes: &[u8]) -> Result<()> {
        for f in self.stack.iter_mut().rev() {
            let off = f.header.offset;
            match &mut f.kind {
                Kind::Segments {
                    acc: Acc::Val(v), ..
                } => {
                    return v.feed(bytes).map_err(|e| e.at(off));
                }
                Kind::Segments {
                    acc: Acc::Bytes(acc),
                    ..
                } => {
                    if acc.len() + bytes.len() > MAX_SCALAR_LEN {
                        return Err(Error::at(
                            ErrorKind::LengthLimit,
                            off,
                            "REAL and time contents are limited to 64 KiB",
                        ));
                    }
                    acc.extend_from_slice(bytes);
                    return Ok(());
                }
                Kind::Segments { .. } => {}
                _ => return Ok(()),
            }
        }
        Ok(())
    }

    /// Pop the innermost frame at its end.
    fn close(&mut self, buf: &[u8], base: u64) -> Result<Step> {
        let Some(frame) = self.stack.pop() else {
            return Err(Error::at(
                ErrorKind::InvalidValue,
                self.pos,
                "no open element",
            ));
        };
        if self.outer_set == Some(self.stack.len()) {
            self.outer_set = None;
        }
        let off = frame.header.offset;
        let mut trailing = 0;
        match &frame.kind {
            Kind::Plain => {}
            Kind::Set(order) => order.finish()?,
            Kind::Segments {
                bit_string,
                cer_total,
                acc,
                ..
            } => {
                match acc {
                    Acc::None => {}
                    Acc::Val(v) => v.finish().map_err(|v| v.at(off))?,
                    Acc::Bytes(b) => {
                        check::check_string_value(frame.header.tag.number, b, &self.opts)
                            .map_err(|v| v.at(off))?
                    }
                }
                if *bit_string {
                    trailing = frame.last.map_or(0, |c| c.trailing_unused);
                }
                if let Some(total) = cer_total {
                    if *total <= check::CER_FRAGMENT as u64 {
                        return Err(Violation::not_canonical(
                            "string of at most 1000 contents octets in the constructed form (9.2)",
                        )
                        .at(off));
                    }
                    // 9.2: every fragment has 1..=1000 contents octets (for a
                    // BIT STRING the unused-bits octet counts).
                    let empty_last = 0u64;
                    if frame
                        .last
                        .is_some_and(|c| c.prim_len.unwrap_or(0) as u64 <= empty_last)
                    {
                        return Err(Violation::not_canonical("empty last string fragment (9.2)")
                            .at(frame.last.map_or(off, |c| c.start)));
                    }
                }
            }
        }
        self.child_done(
            Child {
                tag: frame.header.tag,
                start: off,
                end: self.pos,
                prim_len: None,
                trailing_unused: trailing,
            },
            buf,
            base,
        )?;
        Ok(Step::Event(Raw::End(frame.header)))
    }
}

/// REAL and the time types, checked in one pass.
pub(crate) fn scalar(number: u64) -> bool {
    matches!(
        number,
        universal::REAL | universal::UTC_TIME | universal::GENERALIZED_TIME
    )
}
