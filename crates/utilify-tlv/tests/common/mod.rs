//! Test helpers: hex decoding and cross-checks between the entry points.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use utilify_tlv::ber::{self, BerOptions, BerTree, Tag};
use utilify_tlv::fixed::{self, FixedOptions};
#[cfg(feature = "std")]
use utilify_tlv::io::{BerReader, FixedReader};
use utilify_tlv::{Error, ErrorKind};

pub fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Kind and offset of an error, for comparisons.
pub fn ko(e: Error) -> (ErrorKind, Option<u64>) {
    (e.kind(), e.offset())
}

/// One object of a tree in pre-order: (offset, tag, depth, value, parsed children).
pub type Shape = Vec<(usize, Tag, usize, Vec<u8>, bool)>;

pub fn tree_shape(tree: &BerTree<'_>) -> Shape {
    tree.iter()
        .map(|n| {
            (
                n.offset(),
                n.tag(),
                n.depth(),
                n.value().to_vec(),
                n.has_parsed_children(),
            )
        })
        .collect()
}

/// Walks the input with the lazy API only (explicit stack of iterators), as
/// `ber::parse` would.
pub fn lazy_walk(input: &[u8], opts: &BerOptions) -> Result<Shape, Error> {
    let mut out = Vec::new();
    let mut stack = vec![ber::iter(input, opts)];
    while let Some(top) = stack.last_mut() {
        match top.next() {
            None => {
                stack.pop();
            }
            Some(Err(e)) => return Err(e),
            Some(Ok(t)) => {
                let descend = t.is_constructed() && opts.parse_constructed;
                out.push((t.offset(), t.tag(), t.depth(), t.value().to_vec(), descend));
                if descend {
                    stack.push(t.children());
                }
            }
        }
    }
    Ok(out)
}

pub fn root_records(tree: &BerTree<'_>) -> Vec<ber::Record> {
    tree.roots().map(|n| n.tlv().to_record()).collect()
}

/// Reads the input with `io::BerReader`, one byte per `read`, collecting
/// every record up to the first error.
#[cfg(feature = "std")]
pub fn read_stream(input: &[u8], opts: &BerOptions) -> Result<Vec<ber::Record>, Error> {
    let mut reader = BerReader::new(OneByte(input), opts);
    let mut out = Vec::new();
    while let Some(rec) = reader.read_record()? {
        out.push(rec);
    }
    // The inner reader is exhausted exactly.
    assert_eq!(reader.position(), input.len() as u64);
    Ok(out)
}

#[cfg(feature = "std")]
pub fn read_fixed_stream(input: &[u8], opts: &FixedOptions) -> Result<Vec<fixed::Record>, Error> {
    FixedReader::new(OneByte(input), opts).collect()
}

/// `ber::parse`, cross-checked against `validate`, the lazy walk and the
/// stream reader (records and first error must agree; the stream reader
/// only with the `std` feature).
pub fn parse_ber<'a>(input: &'a [u8], opts: &BerOptions) -> Result<BerTree<'a>, Error> {
    let tree = ber::parse(input, opts);
    assert_eq!(
        ber::validate(input, opts).err(),
        tree.as_ref().err().cloned()
    );
    assert_eq!(
        lazy_walk(input, opts),
        tree.as_ref().map(tree_shape).map_err(Clone::clone)
    );
    #[cfg(feature = "std")]
    assert_eq!(
        read_stream(input, opts),
        tree.as_ref().map(root_records).map_err(Clone::clone)
    );
    tree
}

/// `fixed::parse`, cross-checked against the stream reader (with the `std`
/// feature).
pub fn parse_fixed<'a>(input: &'a [u8], opts: &FixedOptions) -> Result<Vec<fixed::Tlv<'a>>, Error> {
    let r = fixed::parse(input, opts);
    #[cfg(feature = "std")]
    assert_eq!(
        read_fixed_stream(input, opts),
        r.as_ref()
            .map(|v| v.iter().map(|t| t.to_record()).collect())
            .map_err(Clone::clone)
    );
    r
}

/// A reader that returns one byte per call.
pub struct OneByte<'a>(pub &'a [u8]);

impl std::io::Read for OneByte<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match (self.0.split_first(), buf.first_mut()) {
            (Some((&b, rest)), Some(slot)) => {
                *slot = b;
                self.0 = rest;
                Ok(1)
            }
            _ => Ok(0),
        }
    }
}
