//! Whole-input BER-TLV parsing into a flat tree, and validation.

use super::options::BerOptions;
use super::parse::{Tlv, next_object};
use super::tag::Tag;
use super::write::BerWriter;
use crate::error::Error;
use alloc::vec::Vec;
use core::fmt;
use core::iter::FusedIterator;

/// A pre-order walk event.
pub(crate) enum Event<'a> {
    /// An object; `true` when its children follow (until the matching
    /// `Close`).
    Open(Tlv<'a>, bool),
    /// End of the children of the innermost open object.
    Close,
}

/// Walks every object of `input` in pre-order, the top level being at
/// `depth0`. Iterative, with an explicit stack bounded by the depth reached.
pub(crate) fn walk<'a>(
    input: &'a [u8],
    depth0: usize,
    opts: &BerOptions,
    mut visit: impl FnMut(Event<'a>),
) -> Result<(), Error> {
    opts.validate()?;
    // Ends of the values of the open constructed objects.
    let mut stack: Vec<usize> = Vec::new();
    let mut pos = 0;
    loop {
        let end = stack.last().copied().unwrap_or(input.len());
        let depth = depth0 + stack.len();
        match next_object(input, &mut pos, end, depth, opts) {
            None => {
                if stack.pop().is_none() {
                    return Ok(());
                }
                visit(Event::Close);
            }
            Some(Err(e)) => return Err(e),
            Some(Ok(tlv)) => {
                let descend = tlv.is_constructed() && opts.parse_constructed;
                visit(Event::Open(tlv, descend));
                if descend {
                    pos = tlv.value_offset();
                    stack.push(tlv.value_offset() + tlv.length());
                }
            }
        }
    }
}

/// Checks a whole BER-TLV input, as [`parse`] does, without building a
/// tree.
///
/// ```
/// use utilify_tlv::ber::{self, BerOptions};
/// use utilify_tlv::ErrorKind;
///
/// assert!(ber::validate(&[0x70, 0x02, 0x5A, 0x00], &BerOptions::STRICT).is_ok());
/// let err = ber::validate(&[0x70, 0x02, 0x5A, 0x01], &BerOptions::STRICT).unwrap_err();
/// assert!(matches!(err.kind(), ErrorKind::TruncatedValue { length: 1, available: 0 }));
/// assert_eq!(err.offset(), Some(2));
/// ```
pub fn validate(input: &[u8], opts: &BerOptions) -> Result<(), Error> {
    walk(input, 0, opts, |_| {})
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NodeData {
    offset: usize,
    header_len: usize,
    value_end: usize,
    tag: Tag,
    depth: usize,
    /// Index one past the last descendant (pre-order).
    subtree_end: usize,
    /// Index of the parent, `usize::MAX` for top-level objects.
    parent: usize,
    parsed_children: bool,
}

/// A parsed BER-TLV input: a forest of objects.
///
/// Nodes are stored flat in pre-order, so building and dropping a tree
/// never recurses, whatever its depth. Values borrow the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BerTree<'a> {
    input: &'a [u8],
    nodes: Vec<NodeData>,
    opts: BerOptions,
}

/// Parses a whole BER-TLV input into a [`BerTree`].
///
/// The objects (and, with [`BerOptions::parse_constructed`], recursively
/// the children of constructed objects) must exactly fill the input apart
/// from padding allowed by the options. Only definite lengths are
/// supported, so the end-of-contents marker `00 00` (X.690 §8.1.5) and
/// every other universal tag 0 are rejected with
/// [`ErrorKind::ReservedTag`](crate::ErrorKind::ReservedTag) unless consumed
/// as padding. The first error in document order is reported.
///
/// ```
/// use utilify_tlv::ber::{self, BerOptions, Tag};
///
/// // EMV "Response Message Template Format 2" holding the AIP and AFL.
/// let data = [0x77, 0x0A, 0x82, 0x02, 0x19, 0x80, 0x94, 0x04, 0x08, 0x01, 0x01, 0x00];
/// let tree = ber::parse(&data, &BerOptions::EMV)?;
/// let template = tree.roots().next().unwrap();
/// assert_eq!(template.tag(), Tag::from_raw(0x77).unwrap());
/// let afl = template.find(Tag::from_raw(0x94).unwrap()).unwrap();
/// assert_eq!(afl.value(), [0x08, 0x01, 0x01, 0x00]);
/// assert_eq!(afl.parent().map(|p| p.offset()), Some(0));
/// # Ok::<(), utilify_tlv::Error>(())
/// ```
pub fn parse<'a>(input: &'a [u8], opts: &BerOptions) -> Result<BerTree<'a>, Error> {
    let mut nodes: Vec<NodeData> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    walk(input, 0, opts, |event| match event {
        Event::Open(tlv, descend) => {
            let index = nodes.len();
            nodes.push(NodeData {
                offset: tlv.offset(),
                header_len: tlv.header_len(),
                value_end: tlv.value_offset() + tlv.length(),
                tag: tlv.tag(),
                depth: tlv.depth(),
                subtree_end: index + 1,
                parent: open.last().copied().unwrap_or(usize::MAX),
                parsed_children: descend,
            });
            if descend {
                open.push(index);
            }
        }
        Event::Close => {
            if let Some(index) = open.pop() {
                nodes[index].subtree_end = nodes.len();
            }
        }
    })?;
    Ok(BerTree {
        input,
        nodes,
        opts: *opts,
    })
}

impl<'a> BerTree<'a> {
    /// The top-level objects.
    #[must_use]
    pub fn roots(&self) -> Children<'_, 'a> {
        Children {
            tree: self,
            next: 0,
            end: self.nodes.len(),
        }
    }

    /// All objects in pre-order (document order).
    #[must_use]
    pub fn iter(&self) -> Nodes<'_, 'a> {
        Nodes {
            tree: self,
            range: 0..self.nodes.len(),
        }
    }

    /// Number of objects at all levels.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the input held no objects.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The first object (in pre-order, at any depth) with the given tag.
    #[must_use]
    pub fn find(&self, tag: Tag) -> Option<Node<'_, 'a>> {
        self.iter().find(|n| n.tag() == tag)
    }

    /// The input the tree was parsed from.
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.input
    }

    /// The options the tree was parsed with.
    #[must_use]
    pub fn options(&self) -> &BerOptions {
        &self.opts
    }

    /// Encodes the tree again with minimal lengths and without padding.
    ///
    /// For input that used minimal lengths and no padding this returns the
    /// input unchanged. Iterative, like the parser, and linear in the size
    /// of the output.
    #[must_use]
    pub fn reencode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.reencode_into(&mut out);
        out
    }

    /// As [`reencode`](Self::reencode), appending to `out`.
    pub fn reencode_into(&self, out: &mut Vec<u8>) {
        let mut w = BerWriter::new();
        let mut open: Vec<usize> = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            while open.last().is_some_and(|&end| end <= i) {
                open.pop();
                // Balanced by construction.
                let _ = w.end();
            }
            if node.parsed_children {
                w.begin(node.tag);
                open.push(node.subtree_end);
            } else {
                let value = &self.input[node.offset + node.header_len..node.value_end];
                w.primitive(node.tag, value);
            }
        }
        for _ in open {
            let _ = w.end();
        }
        // Balanced by construction.
        let _ = w.finish_into(out);
    }
}

impl<'t, 'a> IntoIterator for &'t BerTree<'a> {
    type Item = Node<'t, 'a>;
    type IntoIter = Nodes<'t, 'a>;

    fn into_iter(self) -> Nodes<'t, 'a> {
        self.iter()
    }
}

/// A handle to one object in a [`BerTree`].
#[derive(Clone, Copy)]
pub struct Node<'t, 'a> {
    tree: &'t BerTree<'a>,
    index: usize,
}

impl<'t, 'a> Node<'t, 'a> {
    fn data(&self) -> &'t NodeData {
        &self.tree.nodes[self.index]
    }

    /// The tag.
    #[must_use]
    pub fn tag(&self) -> Tag {
        self.data().tag
    }

    /// Offset of the first tag byte in the input.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.data().offset
    }

    /// Offset of the first value byte in the input.
    #[must_use]
    pub fn value_offset(&self) -> usize {
        let d = self.data();
        d.offset + d.header_len
    }

    /// Size of the tag and length fields.
    #[must_use]
    pub fn header_len(&self) -> usize {
        self.data().header_len
    }

    /// The decoded length (number of value bytes).
    #[must_use]
    pub fn length(&self) -> usize {
        self.data().value_end - self.value_offset()
    }

    /// The value bytes (for constructed objects, the encoded children).
    #[must_use]
    pub fn value(&self) -> &'a [u8] {
        &self.tree.input[self.value_offset()..self.data().value_end]
    }

    /// The whole encoded object (tag, length and value).
    #[must_use]
    pub fn raw(&self) -> &'a [u8] {
        let d = self.data();
        &self.tree.input[d.offset..d.value_end]
    }

    /// Number of enclosing constructed objects (0 for top-level objects).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.data().depth
    }

    /// Whether the tag marks the object as constructed.
    #[must_use]
    pub fn is_constructed(&self) -> bool {
        self.data().tag.is_constructed()
    }

    /// Whether the value was parsed into children (constructed objects
    /// when [`BerOptions::parse_constructed`] is set).
    #[must_use]
    pub fn has_parsed_children(&self) -> bool {
        self.data().parsed_children
    }

    /// The enclosing constructed object, `None` at the top level.
    #[must_use]
    pub fn parent(&self) -> Option<Node<'t, 'a>> {
        let parent = self.data().parent;
        (parent != usize::MAX).then_some(Node {
            tree: self.tree,
            index: parent,
        })
    }

    /// The direct children (empty unless
    /// [`has_parsed_children`](Self::has_parsed_children)).
    #[must_use]
    pub fn children(&self) -> Children<'t, 'a> {
        Children {
            tree: self.tree,
            next: self.index + 1,
            end: self.data().subtree_end,
        }
    }

    /// The first direct child with the given tag.
    #[must_use]
    pub fn find(&self, tag: Tag) -> Option<Node<'t, 'a>> {
        self.children().find(|n| n.tag() == tag)
    }

    /// The same object as a lazy [`Tlv`] view.
    #[must_use]
    pub fn tlv(&self) -> Tlv<'a> {
        let d = self.data();
        Tlv::from_parts(
            self.tree.input,
            d.offset,
            d.header_len,
            d.value_end,
            d.tag,
            d.depth,
            self.tree.opts,
        )
    }
}

impl fmt::Debug for Node<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("offset", &self.offset())
            .field("tag", &self.tag())
            .field("length", &self.length())
            .field("depth", &self.depth())
            .finish_non_exhaustive()
    }
}

/// Iterator over sibling objects of a [`BerTree`].
#[derive(Clone)]
pub struct Children<'t, 'a> {
    tree: &'t BerTree<'a>,
    next: usize,
    end: usize,
}

impl<'t, 'a> Iterator for Children<'t, 'a> {
    type Item = Node<'t, 'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next = self.tree.nodes[index].subtree_end;
        Some(Node {
            tree: self.tree,
            index,
        })
    }
}

impl FusedIterator for Children<'_, '_> {}

impl fmt::Debug for Children<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// Iterator over all objects of a [`BerTree`] in pre-order.
#[derive(Clone)]
pub struct Nodes<'t, 'a> {
    tree: &'t BerTree<'a>,
    range: core::ops::Range<usize>,
}

impl<'t, 'a> Iterator for Nodes<'t, 'a> {
    type Item = Node<'t, 'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.range.next().map(|index| Node {
            tree: self.tree,
            index,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.range.size_hint()
    }
}

impl DoubleEndedIterator for Nodes<'_, '_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.range.next_back().map(|index| Node {
            tree: self.tree,
            index,
        })
    }
}

impl ExactSizeIterator for Nodes<'_, '_> {}

impl FusedIterator for Nodes<'_, '_> {}

impl fmt::Debug for Nodes<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// Checks that `tag` and `value` encode (with a minimal length) as one
/// top-level object that the decoders accept under `opts`: valid options,
/// a first tag byte that is not padding, the tag and length rules, depth
/// and value limits, and (with [`BerOptions::parse_constructed`]) the
/// nested objects of a constructed value. Errors about the header carry no
/// offset; errors inside a constructed value carry the offset within it.
#[cfg(feature = "std")]
pub(crate) fn check_record(tag: Tag, value: &[u8], opts: &BerOptions) -> Result<(), Error> {
    if check_header(tag, value.len(), opts)? {
        validate_children(value, opts)?;
    }
    Ok(())
}

/// The constant-time part of [`check_record`]: everything but the nested
/// objects. Returns whether the value must then be checked as nested
/// objects ([`ChildCheck`]).
#[cfg(feature = "std")]
pub(crate) fn check_header(tag: Tag, value_len: usize, opts: &BerOptions) -> Result<bool, Error> {
    use super::header::{self, Step};
    use crate::error::ErrorKind;
    opts.validate()?;
    let t = tag.to_bytes();
    if opts.skips(t[0], 0) {
        return Err(Error::new(ErrorKind::InvalidTagByte { byte: t[0] }));
    }
    let l = super::encode_length(value_len);
    let mut head = [0u8; header::MAX_ENCODED_HEADER_LEN];
    head[..t.len()].copy_from_slice(&t);
    head[t.len()..t.len() + l.len()].copy_from_slice(&l);
    let n = t.len() + l.len();
    let h = match header::step(&head[..n], opts).map_err(Error::without_offset)? {
        Step::Done(h) => h,
        // Unreachable: a whole header was given.
        Step::Need { field, .. } => return Err(Error::new(ErrorKind::UnexpectedEnd { field })),
    };
    header::check(&h, 0, opts).map_err(Error::without_offset)?;
    Ok(tag.is_constructed() && opts.parse_constructed)
}

/// Checks the nested objects of a constructed value read from a stream (the
/// value starts one level below the top), with offsets relative to `value`.
#[cfg(feature = "std")]
pub(crate) fn validate_children(value: &[u8], opts: &BerOptions) -> Result<(), Error> {
    let mut check = ChildCheck::default();
    loop {
        let mut units = usize::MAX;
        if check.run(value, opts, &mut units)? {
            return Ok(());
        }
    }
}

/// Padding bytes skipped per work unit by [`ChildCheck::run`].
#[cfg(feature = "std")]
const PADDING_PER_UNIT: usize = 8;

/// A resumable [`validate_children`]: the same checks, in the same order,
/// with the same errors, done a bounded amount at a time so that async
/// readers and writers can yield between steps. The value must be the same
/// slice on every call.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Default)]
pub(crate) struct ChildCheck {
    /// Ends of the values of the open constructed objects.
    stack: Vec<usize>,
    pos: usize,
}

#[cfg(feature = "std")]
impl ChildCheck {
    /// Checks objects until the value is done (`Ok(true)`) or `units` runs
    /// out (`Ok(false)`; call again to resume). Each object and each end of
    /// a constructed value costs one unit, each [`PADDING_PER_UNIT`]
    /// padding bytes one unit (rounded up).
    pub(crate) fn run(
        &mut self,
        value: &[u8],
        opts: &BerOptions,
        units: &mut usize,
    ) -> Result<bool, Error> {
        loop {
            if *units == 0 {
                return Ok(false);
            }
            let end = self.stack.last().copied().unwrap_or(value.len());
            let depth = 1 + self.stack.len();
            // Padding, charged; `next_object` then finds none to skip.
            let limit = units.saturating_mul(PADDING_PER_UNIT);
            let from = self.pos;
            while self.pos < end && self.pos - from < limit && opts.skips(value[self.pos], depth) {
                self.pos += 1;
            }
            let skipped = self.pos - from;
            *units -= skipped.div_ceil(PADDING_PER_UNIT).min(*units);
            if *units == 0 {
                // The allowance was spent on padding; resume after it.
                continue;
            }
            *units -= 1;
            match next_object(value, &mut self.pos, end, depth, opts) {
                None => {
                    if self.stack.pop().is_none() {
                        return Ok(true);
                    }
                }
                Some(Err(e)) => return Err(e),
                Some(Ok(tlv)) => {
                    if tlv.is_constructed() && opts.parse_constructed {
                        self.pos = tlv.value_offset();
                        self.stack.push(tlv.value_offset() + tlv.length());
                    }
                }
            }
        }
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::ber::Padding;
    use proptest::prelude::*;

    fn opts() -> impl Strategy<Value = BerOptions> {
        (0usize..6, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(d, p, pic, mt)| {
            BerOptions::STRICT
                .max_depth(d)
                .padding(if p { Padding::Zero } else { Padding::None })
                .padding_in_constructed(pic)
                .require_minimal_tag(mt)
        })
    }

    fn value() -> impl Strategy<Value = Vec<u8>> {
        let byte = prop::sample::select(alloc::vec![
            0x00u8, 0x5A, 0x70, 0x9F, 0x02, 0x01, 0x04, 0x81
        ]);
        prop::collection::vec(byte, 0..96)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]

        /// Resumed with any per-call allowance, the check gives the
        /// result of the one-shot walk, and each call stays within it.
        #[test]
        fn resumable_check_agrees_with_walk(v in value(), o in opts(), step in 1usize..5) {
            let want = walk(&v, 1, &o, |_| {});
            let mut check = ChildCheck::default();
            let mut calls = 0;
            let got = loop {
                calls += 1;
                prop_assert!(calls <= 2 * v.len() + 2);
                let mut units = step;
                match check.run(&v, &o, &mut units) {
                    Ok(true) => break Ok(()),
                    Ok(false) => prop_assert_eq!(units, 0),
                    Err(e) => break Err(e),
                }
            };
            prop_assert_eq!(got, want);
        }
    }
}
