//! Regression tests for library review round 10: CER fragmentation of
//! BIT STRING (and every string type) through the generic paths.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use utilify_asn1::{
    BitString, DecodeOptions, EncodeOptions, Encoder, StringType, Tag, Value, parse,
};

fn cer() -> EncodeOptions {
    EncodeOptions::cer().allow_unvalidated_strings(true)
}

fn dec() -> DecodeOptions {
    DecodeOptions::cer().allow_unvalidated_strings(true)
}

// X.690 8.6.4.1 / 9.2: BIT STRING fragments are BIT STRINGs, each with an
// unused-bits octet; only the last may be non-zero.
#[test]
fn generic_bit_string_matches_typed() {
    for data_len in [998usize, 999, 1000, 2000, 2001] {
        for unused in [0u8, 3] {
            let mut data: Vec<u8> = (0..data_len).map(|i| i as u8).collect();
            if let Some(last) = data.last_mut() {
                *last &= !((1u8 << unused) - 1);
            }
            let bits = BitString::new(data.clone(), unused).unwrap();
            let mut typed = Encoder::new(cer());
            typed.bit_string(&bits).unwrap();
            let typed = typed.finish().unwrap();
            let mut contents = vec![unused];
            contents.extend(&data);
            let mut generic = Encoder::new(cer());
            generic.primitive(Tag::BIT_STRING, &contents).unwrap();
            let generic = generic.finish().unwrap();
            assert_eq!(generic, typed, "{data_len} {unused}");
            let el = parse(&generic, &dec()).unwrap();
            match el.value() {
                Some(Value::BitString(b)) => assert_eq!(b, bits, "{data_len} {unused}"),
                other => panic!("{other:?}"),
            }
            // Implicitly tagged: fragments keep their universal tag.
            let mut imp = Encoder::new(cer());
            imp.implicit(Tag::context(2, false))
                .primitive(Tag::BIT_STRING, &contents)
                .unwrap();
            let imp = imp.finish().unwrap();
            assert_eq!(&imp[1..], &typed[1..], "{data_len} {unused}");
            assert_eq!(imp[0], if contents.len() > 1000 { 0xa2 } else { 0x82 });
        }
    }
}

// Every other string type fragments into OCTET STRINGs (8.7.3, 8.23.3),
// through every generic path, and decodes back.
#[test]
fn every_string_type_fragments_correctly() {
    for len in [999usize, 1000, 1001, 2001] {
        let mut kinds = vec![
            (StringType::Utf8, "a".repeat(len)),
            (StringType::Printable, "A".repeat(len)),
            (StringType::Ia5, "a".repeat(len)),
            (StringType::Numeric, "1".repeat(len)),
            (StringType::Visible, "v".repeat(len)),
            (StringType::Teletex, "t".repeat(len)),
            (StringType::General, "g".repeat(len)),
            (StringType::Graphic, "g".repeat(len)),
            (StringType::Videotex, "v".repeat(len)),
            (StringType::ObjectDescriptor, "o".repeat(len)),
        ];
        kinds.push((StringType::Bmp, "b".repeat(len / 2 + 1)));
        kinds.push((StringType::Universal, "u".repeat(len / 4 + 1)));
        for (kind, text) in kinds {
            let contents = if kind.checks_contents() {
                kind.encode(&text).unwrap().into_owned()
            } else {
                text.as_bytes().to_vec()
            };
            let n = kind.tag_number();
            let paths: Vec<Vec<u8>> = vec![
                {
                    let mut e = Encoder::new(cer());
                    e.string_bytes(kind, &contents).unwrap();
                    e.finish().unwrap()
                },
                {
                    let mut e = Encoder::new(cer());
                    e.primitive(Tag::universal(n, false), &contents).unwrap();
                    e.finish().unwrap()
                },
                {
                    let mut e = Encoder::new(cer());
                    e.char_string(&utilify_asn1::CharString::new(kind, text.as_str()).unwrap())
                        .unwrap();
                    e.finish().unwrap()
                },
            ];
            for p in &paths {
                assert_eq!(p, &paths[0], "{kind:?} {len}");
                let el = parse(p, &dec()).unwrap_or_else(|e| panic!("{kind:?} {len}: {e}"));
                if contents.len() > 1000 {
                    assert!(el.children().iter().all(|c| c.tag == Tag::OCTET_STRING));
                }
            }
            // Implicit tag over an OCTET STRING-based type.
            let mut e = Encoder::new(cer());
            e.implicit(Tag::context(1, false))
                .string_bytes(kind, &contents)
                .unwrap();
            let imp = e.finish().unwrap();
            assert_eq!(&imp[1..], &paths[0][1..], "{kind:?} {len}");
        }
    }
    // OCTET STRING itself, plain and implicit.
    for len in [999usize, 1000, 1001, 2001] {
        let data = vec![9u8; len];
        let mut a = Encoder::new(cer());
        a.octet_string(&data).unwrap();
        let a = a.finish().unwrap();
        let mut b = Encoder::new(cer());
        b.implicit(Tag::context(4, false))
            .primitive(Tag::OCTET_STRING, &data)
            .unwrap();
        let b = b.finish().unwrap();
        assert_eq!(&a[1..], &b[1..]);
        let el = parse(&a, &dec()).unwrap();
        assert_eq!(el.value(), Some(Value::OctetString(data.clone().into())));
    }
}
