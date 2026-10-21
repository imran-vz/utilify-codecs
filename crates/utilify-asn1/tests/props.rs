//! Property tests: round trips over generated DER/BER trees, and "never
//! panics" on arbitrary input.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use proptest::prelude::*;
mod common;

use common::encode_oid;
use utilify_asn1::{
    DecodeOptions as Options, DumpOptions, Value, dump, encode_length, parse, parse_all,
    parse_prefix,
};

#[derive(Clone, Debug)]
enum Node {
    Bool(bool),
    Int(Vec<u8>),
    Null,
    Octets(Vec<u8>),
    Bits(u8, Vec<u8>),
    Oid(Vec<u64>),
    Utf8(String),
    Printable(String),
    Tagged {
        class: u8,
        number: u64,
        bytes: Vec<u8>,
    },
    Seq(Vec<Node>),
    Set(Vec<Node>),
    Explicit {
        number: u64,
        inner: Box<Node>,
    },
}

fn tag_octets(class: u8, constructed: bool, number: u64) -> Vec<u8> {
    let first = (class << 6) | if constructed { 0x20 } else { 0 };
    if number < 31 {
        return vec![first | number as u8];
    }
    let mut out = vec![first | 0x1f];
    let mut groups = vec![(number & 0x7f) as u8];
    let mut n = number >> 7;
    while n > 0 {
        groups.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    groups.reverse();
    out.extend(groups);
    out
}

fn tlv(tag: &[u8], body: &[u8], indefinite: bool) -> Vec<u8> {
    let mut out = tag.to_vec();
    if indefinite {
        out.push(0x80);
        out.extend_from_slice(body);
        out.extend_from_slice(&[0, 0]);
    } else {
        encode_length(body.len(), &mut out);
        out.extend_from_slice(body);
    }
    out
}

fn minimal_int(mut b: Vec<u8>) -> Vec<u8> {
    if b.is_empty() {
        b.push(0);
    }
    while b.len() > 1 && ((b[0] == 0 && b[1] & 0x80 == 0) || (b[0] == 0xff && b[1] & 0x80 != 0)) {
        b.remove(0);
    }
    b
}

/// DER bytes for the tree. With `ber`, constructed elements use the
/// indefinite form.
fn build(n: &Node, ber: bool) -> Vec<u8> {
    match n {
        Node::Bool(b) => tlv(&[0x01], &[if *b { 0xff } else { 0 }], false),
        Node::Int(b) => tlv(&[0x02], &minimal_int(b.clone()), false),
        Node::Null => vec![0x05, 0x00],
        Node::Octets(b) => tlv(&[0x04], b, false),
        Node::Bits(unused, b) => {
            let mut body = vec![if b.is_empty() { 0 } else { *unused }];
            body.extend(b);
            if let Some(last) = body.last_mut() {
                if !b.is_empty() {
                    *last &= !((1u8 << unused) - 1);
                }
            }
            tlv(&[0x03], &body, false)
        }
        Node::Oid(arcs) => {
            let dotted: Vec<String> = arcs.iter().map(u64::to_string).collect();
            tlv(&[0x06], &encode_oid(&dotted.join(".")).unwrap(), false)
        }
        Node::Utf8(s) => tlv(&[0x0c], s.as_bytes(), false),
        Node::Printable(s) => tlv(&[0x13], s.as_bytes(), false),
        Node::Tagged {
            class,
            number,
            bytes,
        } => tlv(&tag_octets(*class, false, *number), bytes, false),
        Node::Seq(children) => {
            let body: Vec<u8> = children.iter().flat_map(|c| build(c, ber)).collect();
            tlv(&[0x30], &body, ber)
        }
        Node::Set(children) => {
            // DER SET OF order (X.690 11.6) when all tags agree; here we
            // only generate same-tag SETs, sorted by encoding.
            let mut encs: Vec<Vec<u8>> = children.iter().map(|c| build(c, ber)).collect();
            encs.sort_by(|a, b| {
                let n = a.len().max(b.len());
                let pa = a.iter().copied().chain(std::iter::repeat(0)).take(n);
                let pb = b.iter().copied().chain(std::iter::repeat(0)).take(n);
                pa.cmp(pb)
            });
            tlv(&[0x31], &encs.concat(), ber)
        }
        Node::Explicit { number, inner } => {
            tlv(&tag_octets(2, true, *number), &build(inner, ber), ber)
        }
    }
}

fn leaf() -> impl Strategy<Value = Node> {
    prop_oneof![
        any::<bool>().prop_map(Node::Bool),
        prop::collection::vec(any::<u8>(), 0..24).prop_map(Node::Int),
        Just(Node::Null),
        prop::collection::vec(any::<u8>(), 0..40).prop_map(Node::Octets),
        (0u8..8, prop::collection::vec(any::<u8>(), 0..10)).prop_map(|(u, b)| Node::Bits(u, b)),
        (0u64..3, 0u64..40, prop::collection::vec(any::<u64>(), 0..6)).prop_map(
            |(a, b, mut rest)| {
                let mut arcs = vec![a, if a == 2 { b * 1000 } else { b }];
                arcs.append(&mut rest);
                Node::Oid(arcs)
            }
        ),
        // X.690 8.23.10, ISO/IEC 10646 clause 15: no ESC and no ISO 2022
        // shifts (SO, SI, SS2, SS3) in UTF8String.
        ".{0,12}".prop_map(|s: String| Node::Utf8(
            s.replace(['\u{1b}', '\u{0e}', '\u{0f}', '\u{8e}', '\u{8f}'], "")
        )),
        "[A-Za-z0-9 '()+,./:=?-]{0,12}".prop_map(Node::Printable),
        (
            1u8..4,
            prop_oneof![0u64..31, 31u64..100_000, Just(u64::MAX)],
            prop::collection::vec(any::<u8>(), 0..8)
        )
            .prop_map(|(class, number, bytes)| Node::Tagged {
                class,
                number,
                bytes
            }),
    ]
}

fn tree() -> impl Strategy<Value = Node> {
    leaf().prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Node::Seq),
            prop::collection::vec(any::<i64>(), 0..5).prop_map(|v| Node::Set(
                v.into_iter()
                    .map(|i| Node::Int(i.to_be_bytes().to_vec()))
                    .collect()
            )),
            (0u64..200, inner).prop_map(|(number, inner)| Node::Explicit {
                number,
                inner: Box::new(inner)
            }),
        ]
    })
}

fn wrapped(n: Node) -> Node {
    // Put the tree inside OCTET STRING / BIT STRING sometimes, to exercise
    // encapsulation detection.
    match &n {
        Node::Seq(_) => Node::Seq(vec![
            Node::Octets(build(&n, false)),
            n.clone(),
            Node::Bits(0, build(&n, false)),
        ]),
        _ => n,
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    // X.690 11.3.1: base 2, F = 0, odd mantissa, both in the fewest octets
    // is DER; doubling the mantissa (and lowering the exponent) is BER only.
    #[test]
    fn real_binary_der(negative: bool, m in 0u64..u64::MAX / 2, e: i32) {
        let m = m | 1;
        let real = |m: u64, e: i64| {
            let mut exp = e.to_be_bytes().to_vec();
            while exp.len() > 1 && ((exp[0] == 0 && exp[1] & 0x80 == 0) || (exp[0] == 0xff && exp[1] & 0x80 != 0)) {
                exp.remove(0);
            }
            let mant: Vec<u8> = m.to_be_bytes().into_iter().skip_while(|&b| b == 0).collect();
            let sign = if negative { 0x40 } else { 0 };
            let mut c = if exp.len() <= 3 {
                vec![0x80 | sign | (exp.len() as u8 - 1)]
            } else {
                vec![0x83 | sign, exp.len() as u8]
            };
            c.extend(exp);
            c.extend(mant);
            let mut v = vec![0x09];
            encode_length(c.len(), &mut v);
            v.extend(c);
            v
        };
        prop_assert!(parse(common::lk(&real(m, i64::from(e))), &Options::der()).is_ok());
        let doubled = real(m << 1, i64::from(e) - 1);
        prop_assert!(parse(common::lk(&doubled), &Options::der()).is_err());
        prop_assert!(parse(common::lk(&doubled), &Options::ber()).is_ok());
    }

    #[test]
    fn der_round_trip(t in tree()) {
        let t = wrapped(t);
        let bytes = build(&t, false);
        for opts in [Options::der(), Options::der().detect_encapsulated(true)] {
            let e = parse(&bytes, &opts).unwrap();
            prop_assert_eq!(e.encoded_len(), bytes.len());
            let again = e.to_vec();
            prop_assert_eq!(&again, &bytes);
            prop_assert_eq!(parse(common::lk(&again), &opts).unwrap(), e.clone());
            let _ = dump(&e, &DumpOptions::default());
        }
    }

    #[test]
    fn ber_indefinite_round_trip(t in tree()) {
        let bytes = build(&t, true);
        let e = parse(&bytes, &Options::ber()).unwrap();
        prop_assert_eq!(e.to_vec(), bytes.clone());
        prop_assert_eq!(e.encoded_len(), bytes.len());
        // The DER form of the same tree also parses in BER mode.
        let der = build(&t, false);
        prop_assert!(parse(common::lk(&der), &Options::ber()).is_ok());
    }

    #[test]
    fn oid_round_trip(first in 0u64..3, second in 0u64..40, rest in prop::collection::vec(any::<u64>(), 0..8)) {
        let mut arcs = vec![first, if first == 2 { second * 7919 } else { second }];
        arcs.extend(rest);
        let dotted: Vec<String> = arcs.iter().map(u64::to_string).collect();
        let dotted = dotted.join(".");
        let contents = encode_oid(&dotted).unwrap();
        let mut der = vec![0x06];
        encode_length(contents.len(), &mut der);
        der.extend(&contents);
        let e = parse(common::lk(&der), &Options::der()).unwrap();
        match e.value() {
            Some(Value::ObjectIdentifier(oid)) => prop_assert_eq!(oid.to_dotted(), dotted),
            other => prop_assert!(false, "{:?}", other),
        }
    }

    #[test]
    fn integer_decimal_matches_i128(v in any::<i128>()) {
        let der = build(&Node::Int(v.to_be_bytes().to_vec()), false);
        let e = parse(common::lk(&der), &Options::der()).unwrap();
        match e.value() {
            Some(Value::Integer(i)) => {
                prop_assert_eq!(i.to_i128(), Some(v));
                prop_assert_eq!(i.to_decimal(), v.to_string());
            }
            other => prop_assert!(false, "{:?}", other),
        }
    }

    #[test]
    fn never_panics_on_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        for opts in [Options::der(), Options::ber(), Options::ber().detect_encapsulated(true).max_depth(8)] {
            if let Ok(e) = parse(&bytes, &opts) {
                let _ = dump(&e, &DumpOptions::default());
                prop_assert_eq!(e.encoded_len(), bytes.len());
            }
            let _ = parse_all(&bytes, &opts);
            let _ = parse_prefix(&bytes, &opts);
        }
    }

    #[test]
    fn never_panics_on_mutated_der(t in tree(), flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4)) {
        let mut bytes = build(&t, false);
        for (i, b) in flips {
            let at = i.index(bytes.len());
            bytes[at] = b;
        }
        for opts in [Options::der().detect_encapsulated(true), Options::ber().detect_encapsulated(true)] {
            if let Ok(e) = parse(&bytes, &opts) {
                let _ = dump(&e, &DumpOptions::default());
            }
        }
    }

    #[test]
    fn never_panics_on_text(s in "[0-9a-fA-F \\n\\t:xz]{0,200}") {
        let _ = common::decode_hex(&s);
    }
}

mod more {
    use super::*;
    use utilify_asn1::{
        EncodeOptions, Encoder, Event, Integer, Oid, Reader, Real, Rules, StreamReader,
    };

    fn slice_events(data: &[u8], opts: &Options) -> Result<Vec<(u8, u64, Vec<u8>)>, ()> {
        let mut r = Reader::new(data, opts);
        let mut v = Vec::new();
        loop {
            match r.next() {
                Ok(None) => return Ok(v),
                Ok(Some(Event::Start(h))) => v.push((0, h.offset, vec![])),
                Ok(Some(Event::End(h))) => v.push((1, h.offset, vec![])),
                Ok(Some(Event::Primitive(h, c))) => v.push((2, h.offset, c.to_vec())),
                Ok(Some(_)) => unreachable!(),
                Err(_) => return Err(()),
            }
        }
    }

    fn stream_events(data: &[u8], opts: &Options) -> Result<Vec<(u8, u64, Vec<u8>)>, ()> {
        let mut r = StreamReader::new(data, opts);
        let mut v = Vec::new();
        loop {
            match r.next() {
                Ok(None) => return Ok(v),
                Ok(Some(Event::Start(h))) => v.push((0, h.offset, vec![])),
                Ok(Some(Event::End(h))) => v.push((1, h.offset, vec![])),
                Ok(Some(Event::Primitive(h, c))) => v.push((2, h.offset, c.to_vec())),
                Ok(Some(Event::PrimitiveStart(h))) => v.push((2, h.offset, vec![])),
                Ok(Some(Event::Chunk(c))) => {
                    if let Some(last) = v.last_mut() {
                        last.2.extend_from_slice(c);
                    }
                }
                Ok(Some(_)) => {}
                Err(_) => return Err(()),
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 1000, ..ProptestConfig::default() })]

        #[test]
        fn stream_equals_slice(t in tree(), flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..3)) {
            for ber in [false, true] {
                let mut bytes = build(&t, ber);
                for (i, b) in &flips {
                    let at = i.index(bytes.len());
                    bytes[at] = *b;
                }
                for opts in [Options::der(), Options::ber(), Options::cer()] {
                    prop_assert_eq!(stream_events(&bytes, &opts), slice_events(&bytes, &opts));
                }
            }
        }

        #[test]
        fn f64_real_round_trip(bits: u64) {
            let v = f64::from_bits(bits);
            let r = Real::from_f64(v);
            let back = r.to_f64();
            prop_assert!(back.to_bits() == v.to_bits() || (v.is_nan() && back.is_nan()));
            let mut e = Encoder::new(EncodeOptions::der());
            e.real(v).unwrap();
            let der = e.finish().unwrap();
            prop_assert!(parse(&der, &Options::der()).is_ok());
        }

        #[test]
        fn integer_bytes_round_trip(v: i128, bytes in prop::collection::vec(any::<u8>(), 0..40)) {
            let i = Integer::from(v);
            prop_assert_eq!(i.to_i128(), Some(v));
            prop_assert_eq!(i.to_string(), v.to_string());
            let u = Integer::from_unsigned_bytes(&bytes);
            prop_assert!(Integer::new(u.as_bytes().to_vec()).is_ok());
            prop_assert!(!u.is_negative());
            let s = Integer::from_signed_bytes(&bytes);
            prop_assert!(Integer::new(s.as_bytes().to_vec()).is_ok());
        }

        #[test]
        fn encoder_output_decodes(ops in prop::collection::vec((0u8..10, any::<u8>(), any::<u16>()), 0..40), rules in 0u8..3, indef: bool) {
            let rules = [Rules::Ber, Rules::Cer, Rules::Der][usize::from(rules)];
            let mut e = Encoder::new(EncodeOptions::with_rules(rules).indefinite_length(indef));
            for (op, a, b) in ops {
                let payload = vec![a; usize::from(b % 2100)];
                let _ = match op {
                    0 => e.begin(utilify_asn1::Tag::SEQUENCE),
                    1 => e.begin_set_of(),
                    2 => e.end(),
                    3 => e.integer(i32::from(b) - i32::from(a)),
                    4 => e.octet_string(&payload),
                    5 => e.utf8_string(&String::from_utf8_lossy(&payload)),
                    6 => e.oid(&Oid::from_arcs(&[2, u128::from(b), u128::from(a)]).unwrap()),
                    7 => e.begin_set(),
                    8 => e.real(f64::from(b) / f64::from(a)),
                    _ => e.boolean(a > 100),
                };
            }
            while e.depth() > 0 {
                if e.end().is_err() {
                    return Ok(());
                }
            }
            let out = e.finish().unwrap();
            if !out.is_empty() {
                let dec = Options::with_rules(rules);
                prop_assert!(parse_all(&out, &dec).is_ok(), "{:02x?}", out);
            }
        }
    }
}
