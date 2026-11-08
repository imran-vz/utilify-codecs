//! The lenient structural walker (`RawWalker`), encapsulation detection and
//! raw OID subidentifiers.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use proptest::prelude::*;
use utilify_asn1::{
    Arc, Class, DEFAULT_MAX_DEPTH, DecodeOptions, ErrorKind, Event, Length, Oid, RawElement,
    RawWalker, Reader, Tag, is_element_sequence,
};

fn walk(input: &[u8]) -> Vec<RawElement<'_>> {
    RawWalker::new(input)
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

/// `(offset, depth, contents)` of each element.
fn shape(input: &[u8]) -> Vec<(usize, usize, std::ops::Range<usize>)> {
    walk(input)
        .into_iter()
        .map(|e| (e.offset, e.depth, e.contents))
        .collect()
}

fn err(input: &[u8]) -> (ErrorKind, Option<u64>) {
    err_depth(input, DEFAULT_MAX_DEPTH)
}

fn err_depth(input: &[u8], depth: usize) -> (ErrorKind, Option<u64>) {
    let mut w = RawWalker::new(input).max_depth(depth);
    for r in w.by_ref() {
        if let Err(e) = r {
            assert!(w.next().is_none(), "iteration continues after an error");
            return (e.kind(), e.offset());
        }
    }
    panic!("no error for {input:02x?}");
}

#[test]
fn x690_8_9_3_sequence_example() {
    // X.690 8.9.3: SEQUENCE { name IA5String "Smith", ok BOOLEAN TRUE }
    let der = b"\x30\x0a\x16\x05Smith\x01\x01\xff";
    let e = walk(der);
    assert_eq!(e.len(), 3);
    assert_eq!(e[0].tag(), Some(Tag::SEQUENCE));
    assert_eq!(e[0].length, Length::Definite(10));
    assert_eq!((e[0].header_len, e[0].contents.clone()), (2, 2..12));
    assert_eq!(e[1].tag(), Some(Tag::IA5_STRING));
    assert_eq!((e[1].offset, e[1].depth), (2, 1));
    assert_eq!(e[1].contents_bytes(), b"Smith");
    assert_eq!(e[2].raw(), b"\x01\x01\xff");
    assert_eq!(e[2].end(), 12);
}

#[test]
fn x690_8_1_3_length_forms() {
    // 8.1.3.4 short form, 8.1.3.5 long form (the 8.1.3.5 example: 201 as
    // 0x81 0xC9), and the non-minimal long form BER allows (8.1.3.5 note 2).
    let mut long = vec![0x04, 0x81, 0xc9];
    long.extend([0xaa; 201]);
    let e = walk(&long);
    assert_eq!((e[0].header_len, e[0].length), (3, Length::Definite(201)));
    assert_eq!(e[0].contents, 3..204);

    let padded = [0x04, 0x83, 0x00, 0x00, 0x02, 0x41, 0x42];
    let e = walk(&padded);
    assert_eq!((e[0].header_len, e[0].contents.clone()), (5, 5..7));

    // 8.1.3.6: indefinite form; contents stop before the end-of-contents.
    let indef = [0x30, 0x80, 0x05, 0x00, 0x00, 0x00];
    let e = walk(&indef);
    assert_eq!(e[0].length, Length::Indefinite);
    assert_eq!((e[0].contents.clone(), e[0].end()), (2..4, 6));
    assert_eq!(e[0].raw(), &indef);
}

#[test]
fn identifier_octets_are_kept_raw() {
    // 8.1.2.4 high tag number [APPLICATION 201] (0x81 0x49), constructed.
    let e = walk(&[0x7f, 0x81, 0x49, 0x00]);
    assert_eq!(e[0].identifier, &[0x7f, 0x81, 0x49]);
    assert_eq!(e[0].class, Class::Application);
    assert!(e[0].constructed);
    assert_eq!(e[0].number, Some(201));
    assert_eq!(e[0].header_len, 4);

    // Padded high tag number (8.1.2.4.2 c) and a number below 31 in the
    // high form (8.1.2.2): accepted, value as encoded.
    let e = walk(&[0x9f, 0x80, 0x05, 0x00, 0x9f, 0x02, 0x00]);
    assert_eq!((e[0].identifier.len(), e[0].number), (3, Some(5)));
    assert_eq!(e[0].class, Class::ContextSpecific);
    assert_eq!(e[1].number, Some(2));

    // A tag number wider than 64 bits: `number` is None, octets kept.
    let mut big = vec![0x1f];
    big.extend([0xff; 10]);
    big.extend([0x7f, 0x01, 0x00]);
    let e = walk(&big);
    assert_eq!(e[0].number, None);
    assert_eq!(e[0].tag(), None);
    assert_eq!(e[0].identifier.len(), 12);
    assert_eq!(e[0].contents_bytes(), &[0x00]);
}

#[test]
fn contents_are_not_validated() {
    let cases: &[&[u8]] = &[
        &[0x01, 0x03, 0x01, 0x02, 0x03], // BOOLEAN of 3 octets (8.2.1)
        &[0x01, 0x01, 0x01],             // BOOLEAN TRUE other than FF (11.1)
        &[0x02, 0x02, 0x00, 0x01],       // non-minimal INTEGER (8.3.2)
        &[0x02, 0x00],                   // empty INTEGER
        &[0x06, 0x02, 0x80, 0x01],       // padded OID subidentifier (8.19.2)
        &[0x06, 0x01, 0x81],             // incomplete OID subidentifier
        &[0x05, 0x01, 0x00],             // NULL with contents (8.8.2)
        &[0x03, 0x01, 0x09],             // BIT STRING unused count > 7
        &[0x10, 0x00],                   // primitive SEQUENCE (8.9.1)
        &[0x21, 0x00],                   // constructed BOOLEAN
        &[0x24, 0x03, 0x02, 0x01, 0x00], // OCTET STRING segment with a wrong tag
        &[0x0c, 0x02, 0xc3, 0x28],       // ill-formed UTF-8
        &[0x31, 0x06, 0x02, 0x01, 0x02, 0x02, 0x01, 0x01], // unordered SET
        &[0x00, 0x00],                   // 00 00 outside an indefinite length
        &[0x00, 0x01, 0x07],             // universal 0 with contents
    ];
    for &c in cases {
        let e = walk(c);
        assert_eq!(e[0].offset, 0, "{c:02x?}");
        assert_eq!(e.last().unwrap().end(), c.len(), "{c:02x?}");
        assert!(
            Reader::new(c, &DecodeOptions::der()).skip().is_err(),
            "{c:02x?}"
        );
    }
    // 00 00 outside an indefinite length is an element of tag 0.
    let e = walk(&[0x00, 0x00]);
    assert_eq!((e[0].number, e[0].length), (Some(0), Length::Definite(0)));
}

#[test]
fn nested_indefinite_and_definite_lengths() {
    // X (indefinite) { D (definite) { Y (indefinite) { NULL } }, Z (indefinite) {} }
    let ber = [
        0x30, 0x80, // X
        0x30, 0x06, // D
        0x30, 0x80, 0x05, 0x00, 0x00, 0x00, // Y
        0x30, 0x80, 0x00, 0x00, // Z
        0x00, 0x00, // end of X
        0x05, 0x00, // a second top-level element
    ];
    assert_eq!(
        shape(&ber),
        [
            (0, 0, 2..14),
            (2, 1, 4..10),
            (4, 2, 6..8),
            (6, 3, 8..8),
            (10, 1, 12..12),
            (16, 0, 18..18),
        ]
    );
    // Deeply nested indefinite lengths resolve in one pass.
    let n = 50;
    let mut v = Vec::new();
    v.extend(std::iter::repeat_n([0x30, 0x80], n).flatten());
    v.extend([0x05, 0x00]);
    v.extend(std::iter::repeat_n([0x00, 0x00], n).flatten());
    let s = shape(&v);
    for (i, (off, depth, contents)) in s.iter().take(n).enumerate() {
        assert_eq!((*off, *depth), (2 * i, i));
        assert_eq!(contents.clone(), 2 * i + 2..v.len() - 2 * i - 2);
    }
}

#[test]
fn structural_errors() {
    use ErrorKind::*;
    // Truncated identifier, high tag number, length octets, contents.
    assert_eq!(err(&[0x1f, 0x81]), (UnexpectedEnd, Some(2)));
    assert_eq!(err(&[0x30]), (UnexpectedEnd, Some(1)));
    assert_eq!(err(&[0x04, 0x82, 0x01]), (UnexpectedEnd, Some(3)));
    assert_eq!(err(&[0x04, 0x03, 0x01]), (UnexpectedEnd, Some(3)));
    // A child past the end of its parent.
    assert_eq!(
        err(&[0x30, 0x03, 0x04, 0x02, 0x00, 0x00]),
        (InvalidLength, Some(2))
    );
    assert_eq!(err(&[0x30, 0x01, 0x04, 0x00]), (InvalidLength, Some(2)));
    // Reserved 0xFF length octet, indefinite primitive.
    assert_eq!(err(&[0x04, 0xff]), (InvalidLength, Some(1)));
    assert_eq!(err(&[0x04, 0x80, 0x00, 0x00]), (InvalidLength, Some(1)));
    // A length that cannot fit in memory.
    let mut huge = vec![0x04, 0x89];
    huge.extend([0xff; 9]);
    assert_eq!(err(&huge).0, UnexpectedEnd);
    // Unterminated indefinite length, at the end of the input and inside a
    // definite-length parent; a lone 00 is not an end-of-contents.
    assert_eq!(err(&[0x30, 0x80, 0x05, 0x00]), (UnexpectedEnd, Some(4)));
    assert_eq!(
        err(&[0x30, 0x80, 0x30, 0x80, 0x00, 0x00]),
        (UnexpectedEnd, Some(6))
    );
    assert_eq!(
        err(&[0x30, 0x04, 0x30, 0x80, 0x05, 0x00, 0x00, 0x00]),
        (InvalidLength, Some(2))
    );
    assert_eq!(err(&[0x30, 0x80, 0x00]), (UnexpectedEnd, Some(3)));
    // Errors after earlier elements: the earlier ones are still yielded.
    let input = [0x05, 0x00, 0x04, 0x05, 0x00];
    let items: Vec<_> = RawWalker::new(&input).collect();
    assert_eq!(items.len(), 2);
    assert!(items[0].is_ok() && items[1].is_err());
}

#[test]
fn depth_limit() {
    let nested = |n: usize, indefinite: bool| {
        let mut v = Vec::new();
        if indefinite {
            v.extend(std::iter::repeat_n([0x30, 0x80], n).flatten());
            v.extend([0x05, 0x00]);
            v.extend(std::iter::repeat_n([0x00, 0x00], n).flatten());
        } else {
            v = vec![0x05, 0x00];
            for _ in 0..n {
                let mut o = vec![0x30];
                utilify_asn1::encode_length(v.len(), &mut o);
                o.extend(v);
                v = o;
            }
        }
        v
    };
    for indefinite in [false, true] {
        // n SEQUENCEs around a NULL: the NULL has depth n.
        let ok = nested(5, indefinite);
        assert_eq!(
            RawWalker::new(&ok)
                .max_depth(5)
                .filter(Result::is_ok)
                .count(),
            6
        );
        let deep = nested(6, indefinite);
        assert_eq!(err_depth(&deep, 5).0, ErrorKind::DepthLimit);
        assert!(!is_element_sequence(&deep, 5));
        assert!(is_element_sequence(&deep, 6));
    }
}

#[test]
fn deep_nesting_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let n = DEFAULT_MAX_DEPTH;
            let mut v = Vec::new();
            v.extend(std::iter::repeat_n([0x30, 0x80], n).flatten());
            v.extend([0x05, 0x00]);
            v.extend(std::iter::repeat_n([0x00, 0x00], n).flatten());
            assert_eq!(walk(&v).len(), n + 1);
            let n = 100_000;
            let mut v = Vec::new();
            v.extend(std::iter::repeat_n([0x30, 0x80], n).flatten());
            let w = RawWalker::new(&v).max_depth(usize::MAX);
            assert!(w.last().unwrap().is_err());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn encapsulated_contents() {
    // OCTET STRING { SEQUENCE { INTEGER 00 05 (non-minimal) } }
    let input = [0x04, 0x06, 0x30, 0x04, 0x02, 0x02, 0x00, 0x05];
    let outer = &walk(&input)[0];
    let inner: Vec<_> = outer
        .encapsulated()
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(inner.len(), 2);
    assert_eq!((inner[0].offset, inner[0].depth), (2, 1));
    assert_eq!((inner[1].offset, inner[1].depth), (4, 2));
    assert_eq!(inner[1].contents_bytes(), &[0x00, 0x05]);

    // BIT STRING: the unused-bits octet is skipped and must be zero.
    let bits = [0x03, 0x03, 0x00, 0x05, 0x00];
    let inner: Vec<_> = walk(&bits)[0]
        .encapsulated()
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!((inner[0].offset, inner[0].number), (3, Some(5)));
    assert!(
        walk(&[0x03, 0x03, 0x01, 0x05, 0x00])[0]
            .encapsulated()
            .is_none()
    );
    // An OCTET STRING keeps its first octet.
    assert!(
        walk(&[0x04, 0x03, 0x00, 0x05, 0x00])[0]
            .encapsulated()
            .is_none()
    );
    assert!(walk(&[0x04, 0x02, 0x05, 0x00])[0].encapsulated().is_some());
    // Context-specific primitive contents are tested whole.
    assert!(walk(&[0x80, 0x02, 0x05, 0x00])[0].encapsulated().is_some());

    // Not encapsulating: empty, only the unused-bits octet, trailing bytes,
    // truncated, constructed.
    for c in [
        &[0x04, 0x00][..],
        &[0x03, 0x01, 0x00],
        &[0x04, 0x03, 0x05, 0x00, 0x01],
        &[0x04, 0x02, 0x04, 0x05],
        &[0x30, 0x02, 0x05, 0x00],
        &[0x04, 0x04, 0x30, 0x80, 0x05, 0x00],
    ] {
        assert!(walk(c)[0].encapsulated().is_none(), "{c:02x?}");
    }

    // The depth budget continues from the holder.
    let input = [0x30, 0x04, 0x04, 0x02, 0x05, 0x00];
    let e = RawWalker::new(&input)
        .max_depth(1)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(e[1].encapsulated().is_none());
    let e = RawWalker::new(&input)
        .max_depth(2)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        e[1].encapsulated().unwrap().next().unwrap().unwrap().depth,
        2
    );
}

#[test]
fn element_sequences() {
    assert!(is_element_sequence(&[0x05, 0x00, 0x01, 0x03, 1, 2, 3], 10));
    assert!(is_element_sequence(&[0x30, 0x80, 0x00, 0x00], 10));
    assert!(!is_element_sequence(&[], 10));
    assert!(!is_element_sequence(&[0x05], 10));
    assert!(!is_element_sequence(&[0x05, 0x01], 10));
    assert!(!is_element_sequence(&[0x30, 0x80, 0x05, 0x00], 10));
    assert!(is_element_sequence(&[0x05, 0x00], 0));
    assert!(!is_element_sequence(&[0x30, 0x02, 0x05, 0x00], 0));
}

#[test]
fn oid_subidentifiers() {
    // X.690 8.19.5: {2 999 3} is encoded with subidentifiers 1079 and 3.
    let oid = Oid::from_contents(&[0x88, 0x37, 0x03]);
    assert_eq!(oid.subidentifiers(), [Arc::Small(1079), Arc::Small(3)]);
    assert_eq!(oid.arcs(), [Arc::Small(2), Arc::Small(999), Arc::Small(3)]);
    // rsaEncryption 1.2.840.113549.1.1.1: first subidentifier 42.
    let rsa: Oid = "1.2.840.113549.1.1.1".parse().unwrap();
    let subs: Vec<String> = rsa.subidentifiers().iter().map(Arc::to_string).collect();
    assert_eq!(subs, ["42", "840", "113549", "1", "1", "1"]);
    // Padding is read through; an incomplete trailing group is dropped.
    assert_eq!(
        Oid::from_contents(&[0x80, 0x80, 0x01, 0x81]).subidentifiers(),
        [Arc::Small(1)]
    );
    assert!(Oid::from_contents(&[]).subidentifiers().is_empty());
    // A 140-bit subidentifier is given in decimal (Arc::Big).
    let mut big = vec![0x80 | 0x7f; 19];
    big.push(0x7f);
    match &Oid::from_contents(&big).subidentifiers()[..] {
        [Arc::Big(s)] => assert_eq!(s, &dec_pow2m1(140)),
        other => panic!("{other:?}"),
    }
}

/// `2^bits - 1` in decimal.
fn dec_pow2m1(bits: u32) -> String {
    let mut digits = vec![1u8];
    for _ in 0..bits {
        let mut carry = 0;
        for d in digits.iter_mut() {
            let v = *d * 2 + carry;
            *d = v % 10;
            carry = v / 10;
        }
        if carry > 0 {
            digits.push(carry);
        }
    }
    digits[0] -= 1;
    digits.iter().rev().map(|d| char::from(b'0' + d)).collect()
}

/// A generated element: a random identifier, and either random contents or
/// children with a definite or indefinite length.
#[derive(Clone, Debug)]
enum Node {
    Prim {
        id: Vec<u8>,
        body: Vec<u8>,
        pad: u8,
    },
    Cons {
        id: Vec<u8>,
        kids: Vec<Node>,
        indefinite: bool,
    },
}

fn identifier(constructed: bool) -> impl Strategy<Value = Vec<u8>> {
    (any::<u8>(), prop::collection::vec(any::<u8>(), 0..3)).prop_map(move |(first, more)| {
        let first = (first & 0xdf) | if constructed { 0x20 } else { 0 };
        if first & 0x1f != 0x1f {
            // Universal tag 0 with length 0 would read as end-of-contents.
            return vec![if first & 0xdf == 0 { first | 1 } else { first }];
        }
        let mut id = vec![first];
        let n = more.len();
        for (i, b) in more.into_iter().enumerate() {
            id.push(if i + 1 == n { b & 0x7f } else { b | 0x80 });
        }
        if n == 0 {
            id.push(0x21);
        }
        id
    })
}

fn node() -> impl Strategy<Value = Node> {
    let leaf = (
        identifier(false),
        prop::collection::vec(any::<u8>(), 0..6),
        0u8..3,
    )
        .prop_map(|(id, body, pad)| Node::Prim { id, body, pad });
    leaf.prop_recursive(4, 32, 4, |inner| {
        (
            identifier(true),
            prop::collection::vec(inner, 0..4),
            any::<bool>(),
        )
            .prop_map(|(id, kids, indefinite)| Node::Cons {
                id,
                kids,
                indefinite,
            })
    })
}

fn length(n: usize, pad: u8, out: &mut Vec<u8>) {
    if pad == 0 && n < 0x80 {
        out.push(n as u8);
        return;
    }
    let bytes = (n as u64).to_be_bytes();
    let skip = bytes.iter().take_while(|&&b| b == 0).count();
    let count = bytes.len() - skip + usize::from(pad);
    out.push(0x80 | count as u8);
    out.extend(std::iter::repeat_n(0, usize::from(pad)));
    out.extend(&bytes[skip..]);
}

/// Encode, recording `(offset, depth, contents)` in pre-order.
fn build(
    n: &Node,
    depth: usize,
    out: &mut Vec<u8>,
    rec: &mut Vec<(usize, usize, std::ops::Range<usize>)>,
) {
    let offset = out.len();
    match n {
        Node::Prim { id, body, pad } => {
            out.extend(id);
            length(body.len(), *pad, out);
            let c = out.len();
            out.extend(body);
            rec.push((offset, depth, c..out.len()));
        }
        Node::Cons {
            id,
            kids,
            indefinite,
        } => {
            let i = rec.len();
            rec.push((offset, depth, 0..0));
            let mut body = Vec::new();
            let mut sub = Vec::new();
            for k in kids {
                build(k, depth + 1, &mut body, &mut sub);
            }
            out.extend(id);
            if *indefinite {
                out.push(0x80);
            } else {
                length(body.len(), 0, out);
            }
            let c = out.len();
            out.extend(&body);
            rec[i].2 = c..out.len();
            if *indefinite {
                out.extend([0, 0]);
            }
            rec.extend(
                sub.into_iter()
                    .map(|(o, d, r)| (o + c, d, r.start + c..r.end + c)),
            );
        }
    }
}

fn reader_offsets(input: &[u8]) -> Option<Vec<usize>> {
    let mut r = Reader::new(input, &DecodeOptions::ber());
    let mut out = Vec::new();
    loop {
        match r.next() {
            Ok(Some(Event::Start(h) | Event::Primitive(h, _))) => out.push(h.offset as usize),
            Ok(Some(_)) => {}
            Ok(None) => return Some(out),
            Err(_) => return None,
        }
    }
}

proptest! {
    #[test]
    fn walks_generated_structures(nodes in prop::collection::vec(node(), 1..4)) {
        let mut input = Vec::new();
        let mut want = Vec::new();
        for n in &nodes {
            let mut rec = Vec::new();
            build(n, 0, &mut input, &mut rec);
            want.extend(rec);
        }
        prop_assert_eq!(shape(&input), want.clone());
        prop_assert!(is_element_sequence(&input, DEFAULT_MAX_DEPTH));
        // Where the validating reader accepts the input, it sees the same
        // elements.
        if let Some(offsets) = reader_offsets(&input) {
            let ours: Vec<usize> = want.iter().map(|w| w.0).collect();
            prop_assert_eq!(offsets, ours);
        }
    }

    #[test]
    fn never_panics_and_ranges_are_consistent(bytes in prop::collection::vec(any::<u8>(), 0..300), depth in 0usize..8) {
        let mut last_offset = None;
        for r in RawWalker::new(&bytes).max_depth(depth) {
            let Ok(e) = r else { break };
            prop_assert!(e.depth <= depth);
            prop_assert!(e.offset + e.header_len == e.contents.start);
            prop_assert!(e.contents.end <= bytes.len() && e.end() <= bytes.len());
            prop_assert!(last_offset < Some(e.offset));
            last_offset = Some(e.offset);
            prop_assert_eq!(e.raw().len(), e.end() - e.offset);
            if let Some(inner) = e.encapsulated() {
                for i in inner {
                    let i = i.unwrap();
                    prop_assert!(i.offset >= e.contents.start && i.end() <= e.contents.end);
                }
            }
        }
    }

    #[test]
    fn walker_accepts_whatever_the_reader_accepts(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        if let Some(offsets) = reader_offsets(&bytes) {
            let ours: Vec<usize> = walk(&bytes).iter().map(|e| e.offset).collect();
            prop_assert_eq!(offsets, ours);
        }
    }

    #[test]
    fn subidentifiers_match_relative_arcs(arcs in prop::collection::vec(any::<u128>(), 1..6)) {
        let rel = Oid::relative_from_arcs(&arcs).unwrap();
        let subs = Oid::from_contents(rel.as_bytes()).subidentifiers();
        let want: Vec<Arc> = arcs.iter().map(|&a| Arc::Small(a)).collect();
        prop_assert_eq!(subs, want);
    }
}
