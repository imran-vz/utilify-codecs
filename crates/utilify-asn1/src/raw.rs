//! A lenient, non-validating walk over the identifier, length and contents
//! structure of BER (ITU-T X.690 8.1).

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::iter::FusedIterator;
use core::ops::Range;

use crate::error::{Error, ErrorKind, Result};
use crate::header::Length;
use crate::options::DEFAULT_MAX_DEPTH;
use crate::tag::{Class, Tag, universal};

/// One element seen by [`RawWalker`]: where it is and how its identifier,
/// length and contents octets are laid out (X.690 8.1.1). Nothing about
/// the contents has been checked.
///
/// Offsets are indices into the walker's whole input
/// ([`RawWalker::input`]), including for the walkers returned by
/// [`RawElement::encapsulated`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RawElement<'a> {
    /// Offset of the first identifier octet.
    pub offset: usize,
    /// Nesting depth: 0 for an element of the walker's top level (or, for
    /// an encapsulated walker, one more than the depth of the element that
    /// holds it).
    pub depth: usize,
    /// The identifier octets exactly as encoded (X.690 8.1.2), including a
    /// high-tag-number form with padding or a number below 31, which
    /// X.690 8.1.2.4.2 c and 8.1.2.2 forbid.
    pub identifier: &'a [u8],
    /// The class (bits 8–7 of the first identifier octet).
    pub class: Class,
    /// The constructed bit (bit 6 of the first identifier octet).
    pub constructed: bool,
    /// The tag number, or `None` if a high-tag-number form holds a value
    /// that does not fit in `u64` (re-read [`identifier`](Self::identifier)
    /// for it).
    pub number: Option<u64>,
    /// Number of identifier and length octets.
    pub header_len: usize,
    /// The length as encoded. A definite length may use more length octets
    /// than needed.
    pub length: Length,
    /// The contents octets: `offset + header_len` up to the end of the
    /// contents. For the indefinite form this stops before the
    /// end-of-contents octets.
    pub contents: Range<usize>,
    input: &'a [u8],
    max_depth: usize,
}

impl<'a> RawElement<'a> {
    /// The identifier as a [`Tag`], or `None` if the tag number does not
    /// fit in `u64`.
    #[must_use]
    pub fn tag(&self) -> Option<Tag> {
        self.number
            .map(|n| Tag::new(self.class, self.constructed, n))
    }

    /// The contents octets.
    #[must_use]
    pub fn contents_bytes(&self) -> &'a [u8] {
        &self.input[self.contents.clone()]
    }

    /// Offset just after the element, including the end-of-contents octets
    /// of the indefinite form.
    #[must_use]
    pub fn end(&self) -> usize {
        match self.length {
            Length::Definite(_) => self.contents.end,
            Length::Indefinite => self.contents.end + 2,
        }
    }

    /// The whole encoding of the element.
    #[must_use]
    pub fn raw(&self) -> &'a [u8] {
        &self.input[self.offset..self.end()]
    }

    /// `true` for the universal-class `number`, in either form.
    #[must_use]
    pub fn is_universal(&self, number: u64) -> bool {
        self.class == Class::Universal && self.number == Some(number)
    }

    /// For a primitive element whose contents are themselves a complete
    /// sequence of one or more elements (an "encapsulated" encoding, as
    /// OCTET STRING and BIT STRING values often carry), a walker over them.
    ///
    /// For a universal BIT STRING the first contents octet (the unused-bits
    /// count, X.690 8.6.2.2) is skipped and must be zero, so that the rest
    /// is whole octets. The test walks the candidate completely, under the
    /// same leniency and the same `max_depth` as the walker that produced
    /// this element (depths continue from this element's), and costs time
    /// linear in the contents. It is a heuristic: contents that happen to
    /// look like an encoding are reported too.
    ///
    /// `None` for constructed elements, empty candidates, and candidates
    /// with any structural error.
    #[must_use]
    pub fn encapsulated(&self) -> Option<RawWalker<'a>> {
        if self.constructed {
            return None;
        }
        let mut range = self.contents.clone();
        if self.is_universal(universal::BIT_STRING) {
            if self.input.get(range.start) != Some(&0) {
                return None;
            }
            range.start += 1;
        }
        if range.is_empty() {
            return None;
        }
        let walker = RawWalker {
            input: self.input,
            pos: range.start,
            end: range.end,
            base_depth: self.depth + 1,
            max_depth: self.max_depth,
            stack: Vec::new(),
            resolved: VecDeque::new(),
            state: State::Running,
        };
        let mut probe = walker.clone();
        probe.all(|r| r.is_ok()).then_some(walker)
    }
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    /// End of the contents (the end-of-contents octets' offset for the
    /// indefinite form).
    contents_end: usize,
    indefinite: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Running,
    Done,
}

/// A lenient walk over BER/CER/DER structure: every element in order
/// (pre-order, parents before their contents), with its identifier, length
/// and contents range, for tools that render or inspect encodings
/// themselves.
///
/// Unlike [`Reader`](crate::Reader), the walker checks only what is needed
/// to delimit elements (X.690 8.1): it fails on truncated identifier or
/// length octets, contents that run past the end of the input or of the
/// enclosing element, the reserved length octet `0xFF` (8.1.3.5 c), the
/// indefinite length on a primitive element (8.1.3.2 a), an indefinite
/// length without its end-of-contents octets, and nesting deeper than
/// [`max_depth`](RawWalker::max_depth). Everything else is just bytes: a
/// BOOLEAN of three octets, a non-minimal INTEGER or OID subidentifier,
/// padded or short high tag numbers, non-minimal length octets, wrong
/// primitive/constructed forms, mismatched constructed-string segments,
/// unordered SETs.
///
/// Inside an indefinite-length element the first `00 00` at a child
/// position is its end-of-contents (8.1.5); anywhere else `00 00` is
/// reported as an element of universal tag 0 with no contents. Constructed
/// elements are descended into; primitive contents never are (see
/// [`RawElement::encapsulated`]).
///
/// The walker never recurses. Memory is one small frame per open
/// constructed element (bounded by `max_depth`) plus one entry per
/// indefinite-length element whose end has been found ahead of the walk;
/// time is linear in the input. After an error, iteration ends.
///
/// ```
/// use utilify_asn1::{Length, RawWalker};
/// // SEQUENCE (indefinite) { BOOLEAN of 3 octets, INTEGER 00 01 }
/// let ber = [0x30, 0x80, 0x01, 0x03, 1, 2, 3, 0x02, 0x02, 0x00, 0x01, 0x00, 0x00];
/// let elements: Vec<_> = RawWalker::new(&ber).collect::<Result<_, _>>()?;
/// assert_eq!(elements.len(), 3);
/// assert_eq!(elements[0].length, Length::Indefinite);
/// assert_eq!(elements[0].contents, 2..11);
/// assert_eq!((elements[1].offset, elements[1].depth, elements[1].number), (2, 1, Some(1)));
/// assert_eq!(elements[1].contents_bytes(), &[1, 2, 3]);
/// assert_eq!(elements[2].identifier, &[0x02]);
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct RawWalker<'a> {
    input: &'a [u8],
    pos: usize,
    end: usize,
    base_depth: usize,
    max_depth: usize,
    stack: Vec<Frame>,
    /// Indefinite-length elements ahead of `pos` whose end-of-contents
    /// offset is already known: `(offset, contents_end)`, in offset order.
    resolved: VecDeque<(usize, usize)>,
    state: State,
}

impl<'a> RawWalker<'a> {
    /// A walker over `input`: any number of concatenated elements, with
    /// [`DEFAULT_MAX_DEPTH`].
    #[must_use]
    pub fn new(input: &'a [u8]) -> RawWalker<'a> {
        RawWalker {
            input,
            pos: 0,
            end: input.len(),
            base_depth: 0,
            max_depth: DEFAULT_MAX_DEPTH,
            stack: Vec::new(),
            resolved: VecDeque::new(),
            state: State::Running,
        }
    }

    /// Set the maximum nesting depth (default [`DEFAULT_MAX_DEPTH`]): an
    /// element whose [`depth`](RawElement::depth) exceeds it is an
    /// [`ErrorKind::DepthLimit`] error, as for
    /// [`DecodeOptions::max_depth`](crate::DecodeOptions).
    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> RawWalker<'a> {
        self.max_depth = depth;
        self
    }

    /// The whole input (offsets index into it).
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.input
    }

    /// Offset of the next unread byte.
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    fn fail(&mut self, e: Error) -> Option<Result<RawElement<'a>>> {
        self.state = State::Done;
        Some(Err(e))
    }

    /// The element at `pos`, whose enclosing contents end at `limit`.
    fn element(&mut self, limit: usize) -> Result<RawElement<'a>> {
        let pos = self.pos;
        let depth = self.base_depth + self.stack.len();
        if depth > self.max_depth {
            return Err(Error::at(
                ErrorKind::DepthLimit,
                pos as u64,
                "nesting deeper than max_depth",
            ));
        }
        let h = header(self.input, pos, limit)?;
        let cstart = pos + h.header_len;
        let contents = match h.length {
            Length::Definite(n) => {
                let cend = definite_end(self.input, pos, cstart, n, limit)?;
                cstart..cend
            }
            Length::Indefinite => {
                while self.resolved.front().is_some_and(|&(o, _)| o < pos) {
                    self.resolved.pop_front();
                }
                let cend = match self.resolved.front() {
                    Some(&(o, cend)) if o == pos => {
                        self.resolved.pop_front();
                        cend
                    }
                    _ => self.find_end(pos, cstart, limit, depth)?,
                };
                cstart..cend
            }
        };
        if h.constructed {
            self.stack.push(Frame {
                contents_end: contents.end,
                indefinite: h.length == Length::Indefinite,
            });
            self.pos = cstart;
        } else {
            self.pos = contents.end;
        }
        Ok(RawElement {
            offset: pos,
            depth,
            identifier: &self.input[pos..pos + h.id_len],
            class: Class::from_bits(self.input[pos]),
            constructed: h.constructed,
            number: h.number,
            header_len: h.header_len,
            length: h.length,
            contents,
            input: self.input,
            max_depth: self.max_depth,
        })
    }

    /// Find the end-of-contents octets of the indefinite-length element at
    /// `offset` (contents from `cstart`, enclosing contents ending at
    /// `limit`). Definite-length children are skipped by their length;
    /// nested indefinite-length ones are followed, and their ends recorded
    /// in `resolved` so that each byte is scanned at most once.
    fn find_end(
        &mut self,
        offset: usize,
        cstart: usize,
        limit: usize,
        depth: usize,
    ) -> Result<usize> {
        // Nested indefinite-length elements found, in offset order.
        let mut found: Vec<(usize, usize)> = Vec::new();
        // Indices into `found` of the open ones.
        let mut open: Vec<usize> = Vec::new();
        let mut p = cstart;
        loop {
            if p + 2 <= limit && self.input[p] == 0 && self.input[p + 1] == 0 {
                match open.pop() {
                    None => {
                        // Everything found lies before the entries already
                        // queued (those follow the definite-length element
                        // that holds this one, or this element).
                        for e in found.into_iter().rev() {
                            self.resolved.push_front(e);
                        }
                        return Ok(p);
                    }
                    Some(idx) => {
                        found[idx].1 = p;
                        p += 2;
                        continue;
                    }
                }
            }
            if p >= limit {
                let at = open.last().map_or(offset, |&i| found[i].0);
                return Err(unterminated(self.input, at, limit));
            }
            if depth + 1 + open.len() > self.max_depth {
                return Err(Error::at(
                    ErrorKind::DepthLimit,
                    p as u64,
                    "nesting deeper than max_depth",
                ));
            }
            let h = header(self.input, p, limit)?;
            let c = p + h.header_len;
            match h.length {
                Length::Definite(n) => p = definite_end(self.input, p, c, n, limit)?,
                Length::Indefinite => {
                    open.push(found.len());
                    found.push((p, 0));
                    p = c;
                }
            }
        }
    }
}

impl<'a> Iterator for RawWalker<'a> {
    type Item = Result<RawElement<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.state == State::Done {
            return None;
        }
        // Close the constructed elements that are complete.
        while let Some(top) = self.stack.last().copied() {
            if self.pos != top.contents_end {
                break;
            }
            if top.indefinite {
                self.pos += 2;
            }
            self.stack.pop();
        }
        let limit = self.stack.last().map_or(self.end, |f| f.contents_end);
        if self.stack.is_empty() && self.pos == self.end {
            self.state = State::Done;
            return None;
        }
        match self.element(limit) {
            Ok(e) => Some(Ok(e)),
            Err(e) => self.fail(e),
        }
    }
}

impl FusedIterator for RawWalker<'_> {}

/// `true` if `bytes` is a complete sequence of one or more elements that
/// covers it exactly, under the leniency of [`RawWalker`] with the given
/// nesting limit: the test for encapsulated contents, for any bytes. See
/// also [`RawElement::encapsulated`], which also skips a BIT STRING's
/// unused-bits octet.
///
/// ```
/// use utilify_asn1::is_element_sequence;
/// // INTEGER with non-minimal contents, then NULL: structurally fine.
/// assert!(is_element_sequence(&[0x02, 0x02, 0x00, 0x01, 0x05, 0x00], 10));
/// assert!(!is_element_sequence(&[0x02, 0x02, 0x00], 10)); // truncated
/// assert!(!is_element_sequence(&[], 10));
/// ```
#[must_use]
pub fn is_element_sequence(bytes: &[u8], max_depth: usize) -> bool {
    !bytes.is_empty()
        && RawWalker::new(bytes)
            .max_depth(max_depth)
            .all(|r| r.is_ok())
}

struct RawHeader {
    id_len: usize,
    constructed: bool,
    number: Option<u64>,
    header_len: usize,
    length: Length,
}

/// The input ends (or the enclosing element does) at `limit`, inside the
/// element at `elem`.
fn short(input: &[u8], elem: usize, limit: usize) -> Error {
    if limit == input.len() {
        Error::at(ErrorKind::UnexpectedEnd, limit as u64, "")
    } else {
        Error::at(
            ErrorKind::InvalidLength,
            elem as u64,
            "element extends past the end of its parent",
        )
    }
}

fn unterminated(input: &[u8], elem: usize, limit: usize) -> Error {
    if limit == input.len() {
        Error::at(
            ErrorKind::UnexpectedEnd,
            limit as u64,
            "indefinite length without end-of-contents octets (8.1.5)",
        )
    } else {
        Error::at(
            ErrorKind::InvalidLength,
            elem as u64,
            "indefinite length without end-of-contents octets before the end of its parent (8.1.5)",
        )
    }
}

fn definite_end(input: &[u8], elem: usize, cstart: usize, n: usize, limit: usize) -> Result<usize> {
    match cstart.checked_add(n) {
        Some(end) if end <= limit => Ok(end),
        _ => Err(short(input, elem, limit)),
    }
}

/// Lenient identifier and length octets at `pos`, within `input[..limit]`.
fn header(input: &[u8], pos: usize, limit: usize) -> Result<RawHeader> {
    let b = &input[..limit];
    let Some(&first) = b.get(pos) else {
        return Err(short(input, pos, limit));
    };
    let constructed = first & 0x20 != 0;
    let mut p = pos + 1;
    let number = if first & 0x1f != 0x1f {
        Some(u64::from(first & 0x1f))
    } else {
        // 8.1.2.4: base-128 groups, bit 8 set on all but the last.
        let mut n: Option<u64> = Some(0);
        loop {
            let Some(&octet) = b.get(p) else {
                return Err(short(input, pos, limit));
            };
            p += 1;
            n = n
                .and_then(|v| v.checked_mul(128))
                .map(|v| v | u64::from(octet & 0x7f));
            if octet & 0x80 == 0 {
                break;
            }
        }
        n
    };
    let id_len = p - pos;
    let Some(&lb) = b.get(p) else {
        return Err(short(input, pos, limit));
    };
    let len_off = p;
    p += 1;
    let length = if lb < 0x80 {
        Length::Definite(usize::from(lb))
    } else if lb == 0x80 {
        if !constructed {
            return Err(Error::at(
                ErrorKind::InvalidLength,
                len_off as u64,
                "indefinite length on a primitive encoding (8.1.3.2 a)",
            ));
        }
        Length::Indefinite
    } else if lb == 0xff {
        return Err(Error::at(
            ErrorKind::InvalidLength,
            len_off as u64,
            "length initial octet 0xFF is reserved (8.1.3.5 c)",
        ));
    } else {
        let count = usize::from(lb & 0x7f);
        let Some(octets) = b.get(p..p + count) else {
            return Err(short(input, pos, limit));
        };
        p += count;
        let mut n: usize = 0;
        for &octet in octets {
            n = match n.checked_mul(256) {
                Some(v) => v | usize::from(octet),
                // Necessarily past the end of any input.
                None => return Err(short(input, pos, limit)),
            };
        }
        Length::Definite(n)
    };
    Ok(RawHeader {
        id_len,
        constructed,
        number,
        header_len: p - pos,
        length,
    })
}
