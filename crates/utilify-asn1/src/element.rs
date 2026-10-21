//! The decoded tree, built iteratively from [`Reader`] events.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::check;
use crate::error::{Error, ErrorKind, Result};
use crate::header::{Header, Length};
use crate::options::DecodeOptions;
use crate::reader::{Event, Reader};
use crate::tag::{Class, Tag, universal};
use crate::value::Value;

/// The contents of an element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content<'a> {
    /// Contents octets of a primitive encoding.
    Primitive(&'a [u8]),
    /// The nested elements of a constructed encoding (end-of-contents
    /// octets of an indefinite-length encoding are not included).
    Constructed(Vec<Element<'a>>),
    /// A primitive OCTET STRING, or a primitive BIT STRING with no unused
    /// bits, whose contents are themselves exactly one complete encoding.
    /// Only produced when [`DecodeOptions::detect_encapsulated`] is on. For
    /// a BIT STRING the leading "unused bits" octet (zero) is not part of
    /// the inner element.
    Encapsulated(Box<Element<'a>>),
}

/// One decoded TLV element, borrowing the input.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Element<'a> {
    /// Byte offset of the identifier octets in the parsed input.
    pub offset: usize,
    /// Number of identifier and length octets.
    pub header_len: usize,
    /// The identifier.
    pub tag: Tag,
    /// The length as encoded.
    pub length: Length,
    /// The contents.
    pub content: Content<'a>,
    /// The element's complete encoding as it appears in the input.
    pub raw: &'a [u8],
}

impl<'a> Element<'a> {
    /// The contents octets of a primitive element, or `None` when the
    /// element is constructed. For an encapsulating element this is `None`
    /// as well; use [`Element::encapsulated`].
    #[must_use]
    pub fn primitive_bytes(&self) -> Option<&'a [u8]> {
        match self.content {
            Content::Primitive(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// Nested elements of a constructed element (empty for primitives).
    #[must_use]
    pub fn children(&self) -> &[Element<'a>] {
        match &self.content {
            Content::Constructed(children) => children,
            _ => &[],
        }
    }

    /// The inner element of an encapsulating OCTET STRING or BIT STRING.
    #[must_use]
    pub fn encapsulated(&self) -> Option<&Element<'a>> {
        match &self.content {
            Content::Encapsulated(inner) => Some(inner),
            _ => None,
        }
    }

    /// The header.
    #[must_use]
    pub fn header(&self) -> Header {
        Header {
            tag: self.tag,
            length: self.length,
            offset: self.offset as u64,
            header_len: self.header_len,
        }
    }

    /// Number of contents octets as they appear in the input (for an
    /// indefinite-length element: excluding the end-of-contents octets).
    #[must_use]
    pub fn content_len(&self) -> usize {
        match self.length {
            Length::Definite(n) => n,
            Length::Indefinite => self.raw.len() - self.header_len - 2,
        }
    }

    /// Total number of octets the element occupies in the input, including
    /// end-of-contents octets.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        self.raw.len()
    }

    /// The typed value of a universal element (see [`Value`]).
    ///
    /// Constructed (BER) string encodings are concatenated, so their value
    /// owns its contents. Returns `None` for SEQUENCE, SET, non-universal
    /// tags and universal types that this crate does not interpret (those
    /// are best shown as raw bytes via [`Element::primitive_bytes`]).
    #[must_use]
    pub fn value(&self) -> Option<Value<'a>> {
        if self.tag.class != Class::Universal {
            return None;
        }
        match &self.content {
            Content::Primitive(c) => Value::from_primitive(self.tag, c),
            Content::Encapsulated(_) => {
                let c = &self.raw[self.header_len..];
                Value::from_primitive(self.tag.with_constructed(false), c)
            }
            Content::Constructed(_) if check::is_segmentable(self.tag.number) => {
                Value::from_contents(self.tag.number, Cow::Owned(self.string_contents()?))
            }
            Content::Constructed(_) => None,
        }
    }

    /// The contents of a constructed string encoding, concatenated (for a
    /// BIT STRING, the unused-bits octet of the last segment followed by all
    /// the bits). Iterative.
    fn string_contents(&self) -> Option<Vec<u8>> {
        let bit_string = self.tag.is_universal(universal::BIT_STRING);
        let mut out = Vec::new();
        if bit_string {
            out.push(0);
        }
        let mut unused = 0;
        let mut stack: Vec<&Element<'a>> = alloc::vec![self];
        while let Some(e) = stack.pop() {
            match &e.content {
                Content::Constructed(children) => stack.extend(children.iter().rev()),
                Content::Primitive(c) => {
                    if bit_string {
                        let (&u, bits) = c.split_first()?;
                        unused = u;
                        out.extend_from_slice(bits);
                    } else {
                        out.extend_from_slice(c);
                    }
                }
                Content::Encapsulated(_) => {
                    let c = &e.raw[e.header_len..];
                    out.extend_from_slice(if bit_string { c.get(1..)? } else { c });
                }
            }
        }
        if bit_string {
            out[0] = unused;
        }
        Some(out)
    }

    /// `true` if the element is a universal SEQUENCE or SET.
    #[must_use]
    pub fn is_sequence_or_set(&self) -> bool {
        self.tag.is_universal(universal::SEQUENCE) || self.tag.is_universal(universal::SET)
    }

    /// Encode the element again: definite lengths in the fewest octets,
    /// except that an element decoded with the indefinite form is written
    /// with the indefinite form again. Re-encoding a tree decoded under DER
    /// reproduces the input exactly (it is then [`Element::raw`]).
    /// Iterative.
    #[must_use]
    pub fn to_vec(&self) -> Vec<u8> {
        // Pre-order list of nodes with their parent's index.
        let mut nodes: Vec<(&Element<'a>, usize)> = Vec::new();
        let mut stack: Vec<(&Element<'a>, usize)> = alloc::vec![(self, usize::MAX)];
        while let Some((e, parent)) = stack.pop() {
            let me = nodes.len();
            nodes.push((e, parent));
            match &e.content {
                Content::Primitive(_) => {}
                Content::Constructed(children) => {
                    stack.extend(children.iter().rev().map(|c| (c, me)));
                }
                Content::Encapsulated(inner) => stack.push((inner, me)),
            }
        }
        // Body lengths, children before parents (reverse pre-order).
        let mut body = alloc::vec![0usize; nodes.len()];
        let mut total = alloc::vec![0usize; nodes.len()];
        for i in (0..nodes.len()).rev() {
            let (e, parent) = nodes[i];
            body[i] += match &e.content {
                Content::Primitive(c) => c.len(),
                Content::Encapsulated(_) => usize::from(e.tag.is_universal(universal::BIT_STRING)),
                Content::Constructed(_) => 0,
            };
            total[i] = e.tag.encoded_len()
                + match e.length {
                    Length::Indefinite => 1 + body[i] + 2,
                    Length::Definite(_) => Length::Definite(body[i]).to_bytes().len() + body[i],
                };
            if parent != usize::MAX {
                body[parent] += total[i];
            }
        }
        // Write in pre-order, closing indefinite elements on the way back.
        let mut out = Vec::with_capacity(total[0]);
        let mut open: Vec<(usize, usize)> = Vec::new(); // (node, remaining children)
        for (i, (e, _)) in nodes.iter().enumerate() {
            out.extend_from_slice(&e.tag.to_bytes());
            match e.length {
                Length::Indefinite => out.push(0x80),
                Length::Definite(_) => out.extend_from_slice(&Length::Definite(body[i]).to_bytes()),
            }
            let children = match &e.content {
                Content::Primitive(c) => {
                    out.extend_from_slice(c);
                    0
                }
                Content::Constructed(children) => children.len(),
                Content::Encapsulated(_) => {
                    if e.tag.is_universal(universal::BIT_STRING) {
                        out.push(0);
                    }
                    1
                }
            };
            if children > 0 {
                open.push((i, children));
                continue;
            }
            if e.length == Length::Indefinite {
                out.extend_from_slice(&[0, 0]);
            }
            // This node is complete: close finished ancestors.
            while let Some((node, remaining)) = open.last_mut() {
                *remaining -= 1;
                if *remaining > 0 {
                    break;
                }
                let node = *node;
                open.pop();
                if nodes[node].0.length == Length::Indefinite {
                    out.extend_from_slice(&[0, 0]);
                }
            }
        }
        out
    }

    /// Visit this element and all its descendants (pre-order), with depth
    /// (0 for `self`). Iterative, so it does not use the call stack.
    pub fn walk<F: FnMut(&Element<'a>, usize)>(&self, mut f: F) {
        let mut stack: Vec<(&Element<'a>, usize)> = alloc::vec![(self, 0)];
        while let Some((e, depth)) = stack.pop() {
            f(e, depth);
            match &e.content {
                Content::Primitive(_) => {}
                Content::Constructed(children) => {
                    for c in children.iter().rev() {
                        stack.push((c, depth + 1));
                    }
                }
                Content::Encapsulated(inner) => stack.push((inner, depth + 1)),
            }
        }
    }
}

/// Decode exactly one element that spans the whole input.
///
/// ```
/// use utilify_asn1::{parse, DecodeOptions, Value};
/// // X.690 8.9.3: SEQUENCE { name IA5String "Smith", ok BOOLEAN TRUE }
/// let der = b"\x30\x0a\x16\x05Smith\x01\x01\xff";
/// let seq = parse(der, &DecodeOptions::der())?;
/// assert_eq!(seq.children().len(), 2);
/// assert_eq!(seq.children()[1].value(), Some(Value::Boolean(true)));
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
pub fn parse<'a>(input: &'a [u8], options: &DecodeOptions) -> Result<Element<'a>> {
    let (e, next) = parse_prefix(input, options)?;
    if next != input.len() {
        return Err(Error::at(ErrorKind::TrailingData, next as u64, ""));
    }
    Ok(e)
}

/// Decode a concatenation of one or more elements spanning the whole input.
pub fn parse_all<'a>(input: &'a [u8], options: &DecodeOptions) -> Result<Vec<Element<'a>>> {
    if input.is_empty() {
        return Err(empty());
    }
    let mut reader = Reader::new(input, options);
    let mut out = Vec::new();
    while let Some(e) = read_tree(&mut reader)? {
        out.push(e);
    }
    Ok(out)
}

/// Decode the first element of `input`; returns it with the number of bytes
/// it occupies. Anything after it is ignored.
pub fn parse_prefix<'a>(input: &'a [u8], options: &DecodeOptions) -> Result<(Element<'a>, usize)> {
    if input.is_empty() {
        return Err(empty());
    }
    let mut reader = Reader::new(input, options);
    match read_tree(&mut reader)? {
        Some(e) => Ok((e, reader.position())),
        None => Err(empty()),
    }
}

fn empty() -> Error {
    Error::at(ErrorKind::UnexpectedEnd, 0, "empty input")
}

impl<'a> Reader<'a> {
    /// Read the next complete element as a tree (with encapsulation
    /// detection if the options ask for it), or `None` if there is no next
    /// element at this level.
    pub fn read_element(&mut self) -> Result<Option<Element<'a>>> {
        match self.peek()? {
            None | Some(Event::End(_)) => Ok(None),
            Some(_) => read_tree(self),
        }
    }
}

/// One level of tree building: a reader and its partly built elements. The
/// outer level is the caller's reader; inner levels try to decode the
/// contents of an OCTET STRING or BIT STRING (encapsulation).
struct Level<'a> {
    reader: Reader<'a>,
    stack: Vec<(Header, usize, Vec<Element<'a>>)>,
    /// The primitive element whose contents this level decodes.
    candidate: Option<Element<'a>>,
    base_depth: usize,
    window_end: usize,
}

/// Build the next element from `reader` iteratively.
fn read_tree<'a>(reader: &mut Reader<'a>) -> Result<Option<Element<'a>>> {
    let input = reader.input();
    let opts = *reader.options();
    let base_depth = reader.depth();
    let mut inner: Vec<Level<'a>> = Vec::new();
    let mut outer_stack: Vec<(Header, usize, Vec<Element<'a>>)> = Vec::new();
    loop {
        let (r, stack, depth0) = match inner.last_mut() {
            Some(l) => (&mut l.reader, &mut l.stack, l.base_depth),
            None => (&mut *reader, &mut outer_stack, base_depth),
        };
        let event = match r.next() {
            Ok(e) => e,
            Err(e) => {
                let Some(level) = inner.pop() else {
                    return Err(e);
                };
                // Not an encapsulation: keep the candidate as it is.
                let Some(cand) = level.candidate else {
                    return Err(e);
                };
                if let Some(done) = complete(&mut inner, &mut outer_stack, cand) {
                    return Ok(Some(done));
                }
                continue;
            }
        };
        let Some(event) = event else {
            if inner.is_empty() {
                if outer_stack.is_empty() {
                    return Ok(None);
                }
                return Err(Error::at(ErrorKind::UnexpectedEnd, input.len() as u64, ""));
            }
            // An inner level ran out without an element: fail it.
            let level = inner.pop();
            if let Some(cand) = level.and_then(|l| l.candidate) {
                if let Some(done) = complete(&mut inner, &mut outer_stack, cand) {
                    return Ok(Some(done));
                }
            }
            continue;
        };
        let element = match event {
            Event::Start(h) => {
                let start = h.offset as usize;
                stack.push((h, start, Vec::new()));
                continue;
            }
            Event::End(h) => {
                let Some((_, start, children)) = stack.pop() else {
                    return Err(Error::at(
                        ErrorKind::InvalidValue,
                        h.offset,
                        "unbalanced end",
                    ));
                };
                let end = r.position();
                Element {
                    offset: start,
                    header_len: h.header_len,
                    tag: h.tag,
                    length: h.length,
                    content: Content::Constructed(children),
                    raw: &input[start..end],
                }
            }
            Event::Primitive(h, contents) => {
                let start = h.offset as usize;
                let end = start + h.header_len + contents.len();
                let e = Element {
                    offset: start,
                    header_len: h.header_len,
                    tag: h.tag,
                    length: h.length,
                    content: Content::Primitive(contents),
                    raw: &input[start..end],
                };
                let depth = depth0 + stack.len();
                if opts.detect_encapsulated {
                    if let Some(skip) = encapsulation_skip(&e) {
                        if depth < opts.max_depth {
                            let cstart = start + h.header_len + skip;
                            let inner_opts = opts.max_depth(opts.max_depth - depth - 1);
                            inner.push(Level {
                                reader: Reader::window(input, cstart, end, &inner_opts),
                                stack: Vec::new(),
                                candidate: Some(e),
                                base_depth: depth + 1,
                                window_end: end,
                            });
                            continue;
                        }
                    }
                }
                e
            }
            // The slice reader does not chunk.
            Event::PrimitiveStart(h) | Event::PrimitiveEnd(h) => {
                return Err(Error::at(
                    ErrorKind::InvalidValue,
                    h.offset,
                    "unexpected chunk",
                ));
            }
            Event::Chunk(_) => {
                return Err(Error::new(
                    ErrorKind::InvalidValue,
                    None,
                    "unexpected chunk",
                ));
            }
        };
        if let Some(done) = add(&mut inner, &mut outer_stack, element) {
            return Ok(Some(done));
        }
    }
}

/// The number of contents octets before an encapsulated encoding could
/// start, if `e` is a candidate.
fn encapsulation_skip(e: &Element<'_>) -> Option<usize> {
    let skip = if e.tag == Tag::universal(universal::OCTET_STRING, false) {
        0
    } else if e.tag == Tag::universal(universal::BIT_STRING, false) {
        1
    } else {
        return None;
    };
    let bytes = e.primitive_bytes()?;
    if bytes.len() < skip + 2 || (skip == 1 && bytes[0] != 0) {
        return None;
    }
    Some(skip)
}

/// Add a finished element to the innermost level. Returns the element when
/// the outermost level is complete.
fn add<'a>(
    inner: &mut Vec<Level<'a>>,
    outer_stack: &mut Vec<(Header, usize, Vec<Element<'a>>)>,
    mut element: Element<'a>,
) -> Option<Element<'a>> {
    loop {
        let Some(level) = inner.last_mut() else {
            match outer_stack.last_mut() {
                Some((_, _, children)) => {
                    children.push(element);
                    return None;
                }
                None => return Some(element),
            }
        };
        if let Some((_, _, children)) = level.stack.last_mut() {
            children.push(element);
            return None;
        }
        // The level's single element is complete: it must span the window.
        let level = inner.pop()?;
        let mut cand = level.candidate?;
        if level.reader.position() == level.window_end {
            cand.content = Content::Encapsulated(Box::new(element));
        }
        element = cand;
    }
}

/// Finish a candidate whose level failed: it stays primitive.
fn complete<'a>(
    inner: &mut Vec<Level<'a>>,
    outer_stack: &mut Vec<(Header, usize, Vec<Element<'a>>)>,
    cand: Element<'a>,
) -> Option<Element<'a>> {
    add(inner, outer_stack, cand)
}
