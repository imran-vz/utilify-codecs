//! Examples and rules from ITU-T X.690 (02/2021), cited by clause.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::borrow::Cow;

use common::{encode_oid, is_err, leak};
use utilify_asn1::{
    Arc, Class, Content, DecodeOptions as Options, DumpOptions, Element, Error, ErrorKind, Length,
    StringType, Tag, TimeKind, Value, dump, parse, parse_all, universal,
};

fn h(s: &str) -> Vec<u8> {
    common::decode_hex(s).unwrap()
}

fn der(s: &str) -> Result<Element<'static>, Error> {
    parse(leak(h(s)), &Options::der())
}

fn ber(s: &str) -> Result<Element<'static>, Error> {
    parse(leak(h(s)), &Options::ber())
}

/// BER with invalid string contents accepted (opt-in leniency).
fn ber_lenient(s: &str) -> Result<Element<'static>, Error> {
    parse(leak(h(s)), &Options::ber().allow_invalid_strings(true))
}

fn plain(e: &Element<'_>) -> String {
    dump(e, &DumpOptions::default().offsets(false))
}

// 8.1.2.2 Table 1 and 8.1.2.5: class and form bits.
#[test]
fn identifier_classes_and_forms() {
    for (octet, class) in [
        (0x02, Class::Universal),
        (0x42, Class::Application),
        (0x82, Class::ContextSpecific),
        (0xc2, Class::Private),
    ] {
        let e = parse(common::lk(&[octet, 0x01, 0x00]), &Options::der()).unwrap();
        assert_eq!(
            e.tag,
            Tag {
                class,
                constructed: false,
                number: 2
            }
        );
    }
    let e = der("a2 03 02 01 05").unwrap();
    assert_eq!(e.tag, Tag::context(2, true));
    assert_eq!(e.children().len(), 1);
}

// 8.1.2.4: high tag numbers (>= 31) in subsequent octets, base 128.
#[test]
fn high_tag_numbers() {
    let e = der("1f 1f 00").unwrap();
    assert_eq!(e.tag, Tag::universal(31, false));
    let e = der("5f 81 00 00").unwrap();
    assert_eq!(
        e.tag,
        Tag {
            class: Class::Application,
            constructed: false,
            number: 128
        }
    );
    let e = der("bf 87 ff ff ff 7f 03 02 01 00").unwrap();
    assert_eq!(
        e.tag,
        Tag {
            class: Class::ContextSpecific,
            constructed: true,
            number: 0x7fff_ffff
        }
    );
    assert_eq!(e.tag.to_string(), "[2147483647]");
    // 8.1.2.4.2 c): bits 7-1 of the first subsequent octet shall not all be zero.
    assert!(is_err(&der("1f 80 1f 00"), ErrorKind::InvalidTag, Some(0)));
    // 8.1.2.2: numbers 0-30 use the single-octet form.
    assert!(is_err(&der("1f 1e 00"), ErrorKind::InvalidTag, Some(0)));
    // Round trip of the identifier octets.
    let mut out = Vec::new();
    Tag {
        class: Class::Private,
        constructed: true,
        number: 201,
    }
    .encode_into(&mut out);
    assert_eq!(out, h("ff 81 49"));
}

// 8.1.3.4 example: L = 38 is 00100110; 8.1.3.5 example: L = 201 is 10000001 11001001.
#[test]
fn length_examples() {
    let mut v = vec![0x04, 38];
    v.extend(std::iter::repeat_n(0xaa, 38));
    let e = parse(common::lk(&v), &Options::der()).unwrap();
    assert_eq!(e.length, Length::Definite(38));
    assert_eq!(e.header_len, 2);

    let mut v = vec![0x04, 0x81, 0xc9];
    v.extend(std::iter::repeat_n(0xbb, 201));
    let e = parse(common::lk(&v), &Options::der()).unwrap();
    assert_eq!(e.length, Length::Definite(201));
    assert_eq!(e.header_len, 3);
    assert_eq!(e.to_vec(), v);

    let mut out = Vec::new();
    utilify_asn1::encode_length(201, &mut out);
    assert_eq!(out, [0x81, 0xc9]);
}

// 8.1.3.5 NOTE 2: extra length octets are a sender's option in BER; 10.1 forbids them in DER.
#[test]
fn non_minimal_lengths() {
    assert_eq!(
        ber("04 81 01 aa").unwrap().primitive_bytes(),
        Some(&[0xaa][..])
    );
    assert_eq!(
        ber("04 82 00 01 aa").unwrap().primitive_bytes(),
        Some(&[0xaa][..])
    );
    assert!(is_err(
        &der("04 81 01 aa"),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    assert!(
        is_err(&der("04 82 00 81 00"), ErrorKind::NotCanonical, None)
            || der("04 82 00 81 00").is_err()
    );
    // 8.1.3.5 c): 0xFF is reserved.
    assert!(is_err(&ber("04 ff 00"), ErrorKind::InvalidLength, Some(1)));
}

// 8.1.3.6 / 8.1.5: indefinite form and end-of-contents octets.
#[test]
fn indefinite_length() {
    let e = ber("30 80 02 01 05 00 00").unwrap();
    assert_eq!(e.length, Length::Indefinite);
    assert_eq!(e.children().len(), 1);
    assert_eq!(e.encoded_len(), 7);
    assert_eq!(e.to_vec(), h("30 80 02 01 05 00 00"));
    // 10.1: DER uses the definite form only.
    assert!(is_err(
        &der("30 80 02 01 05 00 00"),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    // 8.1.3.2 a): primitive encodings use the definite form.
    assert!(is_err(
        &ber("04 80 00 00"),
        ErrorKind::InvalidLength,
        Some(1)
    ));
    // Missing end-of-contents.
    assert!(is_err(
        &ber("30 80 02 01 05"),
        ErrorKind::UnexpectedEnd,
        Some(5)
    ));
    // End-of-contents outside an indefinite-length encoding.
    assert!(is_err(
        &ber("30 02 00 00"),
        ErrorKind::InvalidValue,
        Some(2)
    ));
    assert!(is_err(&ber("00 00"), ErrorKind::InvalidValue, Some(0)));
    // Nested indefinite lengths.
    let e = ber("30 80 30 80 05 00 00 00 00 00").unwrap();
    assert_eq!(e.children()[0].children()[0].value(), Some(Value::Null));
}

// 8.2 example: TRUE as 01 01 FF; 8.2.2: any non-zero octet is TRUE in BER; 11.1: FF in DER.
#[test]
fn boolean() {
    assert_eq!(der("01 01 ff").unwrap().value(), Some(Value::Boolean(true)));
    assert_eq!(
        der("01 01 00").unwrap().value(),
        Some(Value::Boolean(false))
    );
    assert_eq!(ber("01 01 01").unwrap().value(), Some(Value::Boolean(true)));
    assert!(is_err(&der("01 01 01"), ErrorKind::NotCanonical, None));
    // 8.2.1: exactly one contents octet, primitive.
    assert!(is_err(&ber("01 00"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("01 02 00 00"), ErrorKind::InvalidValue, None));
    assert!(is_err(
        &ber("21 03 01 01 ff"),
        ErrorKind::InvalidValue,
        None
    ));
}

// 8.3: INTEGER, two's complement, minimal.
#[test]
fn integer() {
    let cases: &[(&str, i128)] = &[
        ("02 01 00", 0),
        ("02 01 7f", 127),
        ("02 02 00 80", 128),
        ("02 01 80", -128),
        ("02 02 ff 7f", -129),
        ("02 02 01 00", 256),
        ("02 08 7f ff ff ff ff ff ff ff", i128::from(i64::MAX)),
        ("02 08 80 00 00 00 00 00 00 00", i128::from(i64::MIN)),
    ];
    for &(hex, want) in cases {
        let e = der(hex).unwrap();
        let Some(Value::Integer(i)) = e.value() else {
            panic!("{hex}")
        };
        assert_eq!(i.to_i128(), Some(want), "{hex}");
        assert_eq!(i.to_decimal(), want.to_string());
    }
    // Arbitrary size: 2^128 and -(2^128) - 1.
    let e = der("02 11 01 00000000000000000000000000000000").unwrap();
    let Some(Value::Integer(i)) = e.value() else {
        panic!()
    };
    assert_eq!(i.to_i128(), None);
    assert_eq!(i.to_decimal(), "340282366920938463463374607431768211456");
    let e = der("02 11 fe ffffffffffffffffffffffffffffffff").unwrap();
    let Some(Value::Integer(i)) = e.value() else {
        panic!()
    };
    assert_eq!(i.to_decimal(), "-340282366920938463463374607431768211457");
    // 8.3.2: not all of the first nine bits equal.
    assert!(is_err(&ber("02 02 00 7f"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("02 02 ff 80"), ErrorKind::InvalidValue, None));
    // 8.3.1: at least one octet, primitive.
    assert!(is_err(&ber("02 00"), ErrorKind::InvalidValue, None));
    // 8.4: ENUMERATED is encoded as INTEGER.
    let e = der("0a 01 03").unwrap();
    assert!(matches!(e.value(), Some(Value::Enumerated(i)) if i.to_i64() == Some(3)));
}

// 8.6.4.2 example: '0A3B5F291CD'H primitive and constructed.
#[test]
fn bit_string_example() {
    let e = der("03 07 04 0a 3b 5f 29 1c d0").unwrap();
    let Some(Value::BitString(b)) = e.value() else {
        panic!()
    };
    assert_eq!(b.unused_bits(), 4);
    assert_eq!(b.bit_len(), 44);
    assert_eq!(b.as_bytes(), h("0a3b5f291cd0"));

    let constructed = "23 80 03 03 00 0a 3b 03 05 04 5f 29 1c d0 00 00";
    let e = ber(constructed).unwrap();
    assert!(e.tag.constructed);
    assert_eq!(e.children().len(), 2);
    assert_eq!(e.to_vec(), h(constructed));
    // 10.2: no constructed strings in DER.
    assert!(der(constructed).is_err());
    // 8.6.2.2 / 8.6.2.3.
    assert!(is_err(&ber("03 01 08"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("03 02 08 00"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("03 00"), ErrorKind::InvalidValue, None));
    assert!(der("03 01 00").is_ok());
    // 11.2.1: unused bits zero in DER.
    assert!(ber("03 02 04 0f").is_ok());
    assert!(is_err(&der("03 02 04 0f"), ErrorKind::NotCanonical, None));
    // 8.6.4: only the last segment may have unused bits; segments are BIT STRINGs.
    assert!(ber("23 08 03 02 04 f0 03 02 00 ff").is_err());
    assert!(ber("23 04 04 02 00 ff").is_err());
}

// 8.7: OCTET STRING primitive and constructed.
#[test]
fn octet_string() {
    assert_eq!(
        der("04 03 01 02 03").unwrap().value(),
        Some(Value::OctetString(Cow::Borrowed(&[1, 2, 3])))
    );
    let e = ber("24 80 04 02 01 02 24 03 04 01 03 00 00").unwrap();
    assert_eq!(e.children().len(), 2);
    assert!(der("24 03 04 01 03").is_err());
    // 8.7.3.2 NOTE 2: segments are OCTET STRINGs.
    assert!(ber("24 03 02 01 03").is_err());
}

// 8.8 example: NULL as 05 00; 8.8.2: no contents.
#[test]
fn null() {
    assert_eq!(der("05 00").unwrap().value(), Some(Value::Null));
    assert!(is_err(&ber("05 01 00"), ErrorKind::InvalidValue, None));
}

// 8.9.3 example: SEQUENCE {name IA5String "Smith", ok BOOLEAN TRUE}.
#[test]
fn sequence_example() {
    let e = der("30 0a 16 05 53 6d 69 74 68 01 01 ff").unwrap();
    assert_eq!(e.children().len(), 2);
    assert_eq!(
        e.children()[0].value(),
        Some(Value::String(StringType::Ia5, "Smith".into()))
    );
    assert_eq!(
        plain(&e),
        "SEQUENCE (2 elements)\n  IA5String 'Smith'\n  BOOLEAN TRUE\n"
    );
    // 8.9.1: SEQUENCE is constructed.
    assert!(is_err(&ber("10 00"), ErrorKind::InvalidValue, None));
}

// 8.14.4 example: "Jones" with Type1..Type5.
#[test]
fn tagged_examples() {
    let type1 = der("1a 05 4a 6f 6e 65 73").unwrap();
    assert_eq!(
        type1.value(),
        Some(Value::String(StringType::Visible, "Jones".into()))
    );
    let type2 = der("43 05 4a 6f 6e 65 73").unwrap();
    assert_eq!(
        type2.tag,
        Tag {
            class: Class::Application,
            constructed: false,
            number: 3
        }
    );
    assert_eq!(type2.primitive_bytes(), Some(&b"Jones"[..]));
    let type3 = der("a2 07 43 05 4a 6f 6e 65 73").unwrap();
    assert_eq!(type3.children()[0].tag, type2.tag);
    let type4 = der("67 07 43 05 4a 6f 6e 65 73").unwrap();
    assert_eq!(
        type4.tag,
        Tag {
            class: Class::Application,
            constructed: true,
            number: 7
        }
    );
    let type5 = der("82 05 4a 6f 6e 65 73").unwrap();
    assert_eq!(type5.tag, Tag::context(2, false));
    assert_eq!(plain(&type5), "[2] (5 bytes) 4a6f6e6573 \"Jones\"\n");
}

// 8.19.5 example: {2 999 3} encodes as 06 03 88 37 03.
#[test]
fn object_identifier_example() {
    let e = der("06 03 88 37 03").unwrap();
    let Some(Value::ObjectIdentifier(oid)) = e.value() else {
        panic!()
    };
    assert_eq!(oid.to_dotted(), "2.999.3");
    assert_eq!(encode_oid("2.999.3").unwrap(), h("88 37 03"));
    // 8.19.4: first two arcs.
    for (hex, dotted) in [
        ("06 01 00", "0.0"),
        ("06 01 27", "0.39"),
        ("06 01 28", "1.0"),
        ("06 01 4f", "1.39"),
        ("06 01 50", "2.0"),
    ] {
        let e = der(hex).unwrap();
        let Some(Value::ObjectIdentifier(oid)) = e.value() else {
            panic!()
        };
        assert_eq!(oid.to_dotted(), dotted);
        assert_eq!(encode_oid(dotted).unwrap(), e.primitive_bytes().unwrap());
    }
    // Arcs of any size.
    let big = "2.25.329800735698586629295641978511506172918";
    let bytes = encode_oid(big).unwrap();
    let mut v = vec![0x06, bytes.len() as u8];
    v.extend(&bytes);
    let e = parse(common::lk(&v), &Options::der()).unwrap();
    let Some(Value::ObjectIdentifier(oid)) = e.value() else {
        panic!()
    };
    assert_eq!(oid.to_dotted(), big);
    let huge = "06 18 2a ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff 7f";
    let e = der(huge).unwrap();
    let Some(Value::ObjectIdentifier(oid)) = e.value() else {
        panic!()
    };
    assert_eq!(
        oid.to_dotted(),
        "1.2.2923003274661805836407369665432566039311865085951"
    );
    // A first subidentifier beyond u128.
    let e = der(&format!("06 16 81 {} 50", "80 ".repeat(20))).unwrap();
    let Some(Value::ObjectIdentifier(oid)) = e.value() else {
        panic!()
    };
    assert_eq!(
        oid.to_dotted(),
        "2.178405961588244985132285746181186892047843328"
    );
    // 8.19.2: fewest octets, complete last subidentifier, non-empty.
    assert!(is_err(&ber("06 02 80 01"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("06 02 2a 81"), ErrorKind::InvalidValue, None));
    assert!(is_err(&ber("06 00"), ErrorKind::InvalidValue, None));
    // Names from the built-in table.
    let e = der("06 09 2a 86 48 86 f7 0d 01 01 0b").unwrap();
    assert_eq!(
        plain(&e),
        "OBJECT IDENTIFIER 1.2.840.113549.1.1.11 (sha256WithRSAEncryption)\n"
    );
}

// 8.20.5 example: RELATIVE-OID {8571 3 2} encodes as 0D 04 C2 7B 03 02.
#[test]
fn relative_oid_example() {
    let e = der("0d 04 c2 7b 03 02").unwrap();
    let Some(Value::RelativeOid(oid)) = e.value() else {
        panic!()
    };
    assert_eq!(oid.to_dotted(), "8571.3.2");
}

// 8.23.5 example: VisibleString "Jones" primitive, constructed definite, constructed indefinite.
#[test]
fn visible_string_forms() {
    assert_eq!(
        der("1a 05 4a 6f 6e 65 73").unwrap().value(),
        Some(Value::String(StringType::Visible, "Jones".into()))
    );
    let definite = ber("3a 09 04 03 4a 6f 6e 04 02 65 73").unwrap();
    assert_eq!(definite.children().len(), 2);
    let indefinite = ber("3a 80 04 03 4a 6f 6e 04 02 65 73 00 00").unwrap();
    assert_eq!(indefinite.length, Length::Indefinite);
    assert!(der("3a 09 04 03 4a 6f 6e 04 02 65 73").is_err());
}

// 8.23.7 / 8.23.8 / 8.23.10: UniversalString, BMPString, UTF8String.
#[test]
fn character_strings() {
    assert_eq!(
        der("0c 03 e2 82 ac").unwrap().value(),
        Some(Value::String(StringType::Utf8, "€".into()))
    );
    assert_eq!(
        der("1e 04 00 41 20 ac").unwrap().value(),
        Some(Value::String(StringType::Bmp, "A€".into()))
    );
    assert_eq!(
        der("1c 08 00 00 00 41 00 01 f6 00").unwrap().value(),
        Some(Value::String(StringType::Universal, "A😀".into()))
    );
    assert_eq!(
        der("12 03 31 20 32").unwrap().value(),
        Some(Value::String(StringType::Numeric, "1 2".into()))
    );
    assert_eq!(
        der("13 02 41 3f").unwrap().value(),
        Some(Value::String(StringType::Printable, "A?".into()))
    );
    // Contents outside the repertoire: rejected in DER, kept as invalid in BER.
    for bad in [
        "0c 01 ff",
        "13 01 40",
        "16 01 80",
        "12 01 41",
        "1e 01 00",
        "1e 02 d8 00",
        "1a 01 0a",
        "1c 02 00 00",
    ] {
        // X.680 41 repertoires are basic validity: rejected by every rule
        // set unless the BER leniency is asked for.
        assert!(is_err(&der(bad), ErrorKind::InvalidValue, None), "{bad}");
        assert!(is_err(&ber(bad), ErrorKind::InvalidValue, None), "{bad}");
        assert!(
            matches!(
                ber_lenient(bad).unwrap().value(),
                Some(Value::InvalidString(..))
            ),
            "{bad}"
        );
    }
}

// 11.7 GeneralizedTime examples, 11.8 UTCTime examples.
#[test]
fn time_examples() {
    let gt = |s: &str| {
        let mut v = vec![0x18, s.len() as u8];
        v.extend(s.as_bytes());
        v
    };
    let ut = |s: &str| {
        let mut v = vec![0x17, s.len() as u8];
        v.extend(s.as_bytes());
        v
    };
    for ok in ["19920521000000Z", "19920622123421Z", "19920722132100.3Z"] {
        assert!(parse(common::lk(&gt(ok)), &Options::der()).is_ok(), "{ok}");
    }
    for bad in ["19920520240000Z", "19920622123421.0Z", "19920722132100.30Z"] {
        assert!(
            parse(common::lk(&gt(bad)), &Options::der()).is_err(),
            "{bad}"
        );
    }
    for ok in ["920521000000Z", "920622123421Z", "920722132100Z"] {
        assert!(parse(common::lk(&ut(ok)), &Options::der()).is_ok(), "{ok}");
    }
    for bad in ["920520240000Z", "9207221321Z"] {
        assert!(
            parse(common::lk(&ut(bad)), &Options::der()).is_err(),
            "{bad}"
        );
    }
    // BER accepts local time, offsets and the comma.
    for ok in ["19920722132100,5", "1992072213-0500", "199207221321"] {
        let e = parse(common::lk(&gt(ok)), &Options::ber()).unwrap();
        let Some(Value::Time(t)) = e.value() else {
            panic!()
        };
        assert_eq!(t.kind, TimeKind::GeneralizedTime);
        assert!(t.parse().is_some(), "{ok}");
    }
    let e = parse(common::lk(&ut("9207221321+0130")), &Options::ber()).unwrap();
    let Some(Value::Time(t)) = e.value() else {
        panic!()
    };
    assert_eq!(t.parse().unwrap().offset_minutes, Some(90));
    assert_eq!(
        plain(&parse(common::lk(&ut("920622123421Z")), &Options::der()).unwrap()),
        "UTCTime 920622123421Z (1992-06-22 12:34:21 UTC)\n"
    );
}

// Annex A: the personnel record.
#[test]
fn annex_a_personnel_record() {
    let hex = "60818561101a044a6f686e1a01501a05536d697468a00a1a084469726563746f72420133a10a43083139373130393137a21261101a044d6172791a01541a05536d697468a342311f61111a0552616c70681a01541a05536d697468a00a43083139353731313131311f61111a05537573616e1a01421a054a6f6e6573a00a43083139353930373137";
    let e = ber(hex).unwrap();
    assert_eq!(
        e.tag,
        Tag {
            class: Class::Application,
            constructed: true,
            number: 0
        }
    );
    assert_eq!(e.length, Length::Definite(0x85));
    assert_eq!(e.children().len(), 6);
    assert_eq!(e.to_vec(), h(hex));
    let children = &e.children()[5];
    assert_eq!(children.tag, Tag::context(3, true));
    assert_eq!(children.children().len(), 2);
    assert!(
        children
            .children()
            .iter()
            .all(|c| c.tag == Tag::universal(universal::SET, true))
    );
    let text = plain(&e);
    assert!(text.contains("[APPLICATION 2] (1 byte) 33"));
    assert!(text.contains("VisibleString 'Director'"));
    // The outer SET is [APPLICATION 0] IMPLICIT, so without the schema its
    // component order cannot be checked; the inner SETs (Name before [0])
    // are in DER order, and every other element is DER too.
    assert_eq!(der(hex).unwrap(), e);
}

// 10.3 / 11.6: SET order in DER.
#[test]
fn set_order() {
    assert!(der("31 06 02 01 01 02 01 02").is_ok());
    assert!(is_err(
        &der("31 06 02 01 02 02 01 01"),
        ErrorKind::NotCanonical,
        Some(5)
    ));
    assert!(ber("31 06 02 01 02 02 01 01").is_ok());
    // Shorter encodings are padded with zero octets (11.6).
    assert!(der("31 07 04 00 04 03 00 00 00").is_ok());
    // Distinct tags: a SET (ordered by tag, 10.3; in DER an untagged
    // CHOICE sorts by the tag of the alternative encoded) or a SET OF CHOICE
    // (ordered by encoding, 11.6); only the schema can tell, so either order
    // is accepted. SET OF CHOICE { a [0] IMPLICIT SEQUENCE {}, b [1]
    // IMPLICIT OCTET STRING }: `81 00` sorts before `a0 00` as encodings,
    // and [0] before [1] as tags.
    assert!(der("31 04 81 00 a0 00").is_ok());
    assert!(der("31 04 a0 00 81 00").is_ok());
    // [1] then [0], `81` then `80`: descending in both orders.
    assert!(is_err(
        &der("31 06 81 01 00 80 01 00"),
        ErrorKind::NotCanonical,
        Some(5)
    ));
    assert!(ber("31 06 81 01 00 80 01 00").is_ok());
    // Tag order is by class first (X.680 8.6): APPLICATION 1 before
    // [0], though `61` (constructed) sorts after `41` encodings anyway.
    assert!(der("31 04 41 00 80 00").is_ok());
    assert!(der("31 04 80 00 41 00").is_err());
    // A universal tag (INTEGER) before a context tag, and three components
    // with one out of place.
    assert!(der("31 09 02 01 00 80 01 00 81 01 00").is_ok());
    assert!(der("31 09 81 01 00 02 01 00 80 01 00").is_err());
    // A repeated tag means SET OF (a SET's components have distinct tags),
    // so the whole value must be in encoding order.
    assert!(der("31 06 81 00 a0 00 81 00").is_err());
    assert!(der("31 06 81 00 81 00 a0 00").is_ok());
}

// Arcs wider than Arc::MAX_DECIMAL_BITS are rendered in hex, so dumping is
// linear in the OID's size.
#[test]
fn huge_oid_arcs_are_hex() {
    let oid = |contents: &[u8]| {
        let mut v = vec![0x06];
        utilify_asn1::encode_length(contents.len(), &mut v);
        v.extend(contents);
        parse(common::lk(&v), &Options::der()).unwrap()
    };
    // Exactly 1024 bits (2^1024 - 1): decimal. 1025 bits: hex.
    let mut c = vec![0x2a, 0x83];
    c.extend(std::iter::repeat_n(0xff, 145));
    c.push(0x7f);
    let e = oid(&c);
    let Some(Value::ObjectIdentifier(o)) = e.value() else {
        panic!()
    };
    let arcs = o.arcs();
    assert!(matches!(&arcs[2], Arc::Big(d) if d.len() == 309 && d.ends_with("137215")));
    c[1] = 0x87;
    let e = oid(&c);
    let Some(Value::ObjectIdentifier(o)) = e.value() else {
        panic!()
    };
    let hex = format!("1{}", "f".repeat(256));
    assert_eq!(o.arcs()[2], Arc::Hex(hex.clone()));
    assert_eq!(o.to_dotted(), format!("1.2.0x{hex}"));
    // A huge first subidentifier: 2^1100, so the second arc is 2^1100 - 80.
    let mut c = vec![0x82];
    c.extend(std::iter::repeat_n(0x80, 156));
    c.extend([0x00, 0x01]);
    let e = oid(&c);
    let Some(Value::ObjectIdentifier(o)) = e.value() else {
        panic!()
    };
    assert_eq!(o.to_dotted(), format!("2.0x{}b0.1", "f".repeat(273)));
    // A 128 KiB arc dumps quickly, cut to max_bytes of hex, with no name.
    let mut c = vec![0x2a];
    c.extend(std::iter::repeat_n(0xff, 131_070));
    c.push(0x7f);
    let e = oid(&c);
    let start = std::time::Instant::now();
    let text = plain(&e);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(text.starts_with(&format!("OBJECT IDENTIFIER 1.2.0x1{}..", "f".repeat(63))));
    assert!(text.ends_with(" hex digits)\n"));
    assert!(o_name_is_none(&e));
}

fn o_name_is_none(e: &utilify_asn1::Element) -> bool {
    matches!(e.value(), Some(Value::ObjectIdentifier(o)) if o.name().is_none())
}

// 8.5 / 11.3: REAL.
#[test]
fn real() {
    let real = |contents: &str| {
        let c = h(contents);
        let mut v = vec![0x09, c.len() as u8];
        v.extend(c);
        v
    };
    for ok in [
        "",                     // plus zero (8.5.2)
        "40",                   // PLUS-INFINITY (8.5.9)
        "41",                   // MINUS-INFINITY
        "42",                   // NOT-A-NUMBER
        "43",                   // minus zero (8.5.3)
        "80 00 01",             // 1 * 2^0
        "c0 fe 03",             // -3 * 2^-2
        "81 01 00 01",          // 1 * 2^256
        "03 31 2e 45 2b 30",    // "1.E+0"
        "03 2d 31 35 2e 45 32", // "-15.E2"
        "03 31 2e 45 2d 35",    // "1.E-5"
    ] {
        assert!(
            parse(common::lk(&real(ok)), &Options::der()).is_ok(),
            "{ok}"
        );
    }
    // Valid BER that is not DER.
    for not_der in [
        "80 00 02",          // even mantissa (11.3.1)
        "90 00 01",          // base 8
        "a0 00 01",          // base 16
        "84 00 01",          // scaling factor 1
        "80 00 00 01",       // mantissa with a leading zero octet
        "81 00 01 01",       // exponent not in the fewest octets
        "83 01 00 01",       // exponent length octet for a 1-octet exponent
        "01 2b 31 32",       // NR1 "+12"
        "02 31 32 2e 35",    // NR2 "12.5"
        "03 31 30 2e 45 31", // "10.E1": mantissa ends in 0
        "03 31 2e 45 2b 31", // "1.E+1": plus sign
        "03 31 2e 45 30 31", // "1.E01": leading zero
        "03 20 31 2e 45 31", // leading space
        "03 31 2e 35 45 31", // "1.5E1": digits after the full stop
    ] {
        let v = real(not_der);
        assert!(
            is_err(
                &parse(common::lk(&v), &Options::der()),
                ErrorKind::NotCanonical,
                None
            ),
            "{not_der}"
        );
        assert!(parse(common::lk(&v), &Options::ber()).is_ok(), "{not_der}");
    }
    // Malformed in any mode.
    for bad in [
        "44",             // reserved special value (8.5.9)
        "40 00",          // special value with two octets
        "b0 00 01",       // reserved base (8.5.7.2)
        "80",             // exponent missing
        "80 00",          // mantissa missing (8.5.7.5)
        "83 00 01",       // X = 0 (8.5.7.4 d)
        "83 02 00 01 01", // first nine exponent bits zero
        "04 31 32",       // reserved decimal form (8.5.8)
        "01 31 2e",       // "1." is not NR1
        "02 2e",          // NR2 without digits
        "03 31 2e 45",    // NR3 without exponent digits
        // Zero has its own encodings (8.5.2, 8.5.3), in BER too.
        "80 00 00",          // binary plus zero
        "c0 00 00",          // binary minus zero
        "83 01 05 00 00",    // binary zero, long exponent
        "01 30",             // NR1 "0"
        "01 2d 30",          // NR1 "-0"
        "02 30 2e 30 30",    // NR2 "0.00"
        "03 30 2e 45 2b 30", // NR3 "0.E+0"
        // ISO 6093 8.3: a zero exponent has a plus sign.
        "03 31 2e 45 30",    // "1.E0"
        "03 31 2e 45 2d 30", // "1.E-0"
        "03 31 2e 45 30 30", // "1.E00"
    ] {
        assert!(
            is_err(
                &parse(common::lk(&real(bad)), &Options::ber()),
                ErrorKind::InvalidValue,
                None
            ),
            "{bad}"
        );
    }
    // Constructed (8.5.1).
    assert!(is_err(&ber("29 00"), ErrorKind::InvalidValue, None));
}

// 8.6.4: constructed BIT STRING segments may nest; every segment but the
// last must be a multiple of eight bits, including nested ones.
#[test]
fn nested_constructed_bit_string() {
    assert!(is_err(
        &ber("23 0a 23 04 03 02 07 80 03 02 00 80"),
        ErrorKind::InvalidValue,
        Some(2)
    ));
    assert!(ber("23 0a 23 04 03 02 00 80 03 02 07 80").is_ok());
    // An empty constructed segment is zero bits.
    assert!(ber("23 06 23 00 03 02 07 80").is_ok());
    assert!(is_err(
        &ber("23 0b 23 06 23 00 03 02 01 fe 03 01 00"),
        ErrorKind::InvalidValue,
        Some(2)
    ));
}

// X.680 47.3 b): UTCTime seconds are 00-59; GeneralizedTime allows 60.
#[test]
fn utc_time_has_no_leap_second() {
    let mut v = vec![0x17, 13];
    v.extend(b"161231235960Z");
    assert!(is_err(
        &parse(common::lk(&v), &Options::der()),
        ErrorKind::InvalidValue,
        None
    ));
    assert!(is_err(
        &parse(common::lk(&v), &Options::ber()),
        ErrorKind::InvalidValue,
        None
    ));
    let e = parse(common::lk(&v), &Options::ber().allow_invalid_strings(true)).unwrap();
    let Some(Value::Time(t)) = e.value() else {
        panic!()
    };
    assert_eq!(t.parse(), None);
    let mut v = vec![0x18, 15];
    v.extend(b"20161231235960Z");
    assert!(parse(common::lk(&v), &Options::der()).is_ok());
}

// X.680 46.3: a fraction belongs to the last field present.
#[test]
fn fractional_hours_and_minutes() {
    let show = |s: &str| {
        let mut v = vec![0x18, s.len() as u8];
        v.extend(s.as_bytes());
        plain(&parse(common::lk(&v), &Options::ber()).unwrap())
    };
    assert_eq!(
        show("2024010112.5Z"),
        "GeneralizedTime 2024010112.5Z (2024-01-01 12:30:00 UTC)\n"
    );
    assert_eq!(
        show("2024010112.123Z"),
        "GeneralizedTime 2024010112.123Z (2024-01-01 12:07:22.8 UTC)\n"
    );
    assert_eq!(
        show("202401011230,25"),
        "GeneralizedTime 202401011230,25 (2024-01-01 12:30:15 local)\n"
    );
    assert_eq!(
        show("202401011230.0001Z"),
        "GeneralizedTime 202401011230.0001Z (2024-01-01 12:30:00.006 UTC)\n"
    );
    assert_eq!(
        show("20240101123015.250Z"),
        "GeneralizedTime 20240101123015.250Z (2024-01-01 12:30:15.250 UTC)\n"
    );
    assert_eq!(
        show("2024010112Z"),
        "GeneralizedTime 2024010112Z (2024-01-01 12:00 UTC)\n"
    );
}

// 8.23.5.3, 8.23.9, 8.23.10: escape sequences and ISO 2022 shifts in the
// validated string types.
#[test]
fn string_escape_restrictions() {
    for bad in [
        "0c 03 1b 28 42",                // UTF8String ESC ( B (8.23.10)
        "16 03 1b 28 42",                // IA5String ESC ( B (8.23.5.3, Table 3)
        "1e 02 00 0e",                   // BMPString SHIFT OUT (8.23.9 c)
        "1e 02 00 0f",                   // BMPString SHIFT IN
        "1e 02 00 1b",                   // BMPString ESC (8.23.9 a, b, f)
        "1e 02 00 8e",                   // BMPString SS2
        "1c 04 00 00 00 0f",             // UniversalString SHIFT IN
        "1c 04 00 00 00 8f",             // UniversalString SS3
        "1c 08 00 00 00 1b 00 00 00 41", // UniversalString ESC A
    ] {
        assert!(is_err(&der(bad), ErrorKind::InvalidValue, None), "{bad}");
        assert!(is_err(&ber(bad), ErrorKind::InvalidValue, None), "{bad}");
        let e = ber_lenient(bad).unwrap();
        assert!(matches!(e.value(), Some(Value::InvalidString(..))), "{bad}");
    }
    // Other control functions stay allowed (8.23.9 note 1).
    for ok in [
        "0c 02 0d 0a",       // UTF8String CR LF
        "16 02 09 41",       // IA5String TAB A
        "1e 04 00 0a 00 41", // BMPString LF A
        "1c 04 00 00 00 09", // UniversalString TAB
    ] {
        assert!(der(ok).is_ok(), "{ok}");
    }
}

// ISO/IEC 10646 clause 15 (X.680 41.7, 41.16): no ISO 2022 shifts in
// UTF8String either; X.690 8.23.9 e / 10646 16.3: no IUCS control sequence
// (CSI Ps... 02/00 06/13) in BMPString or UniversalString.
#[test]
fn ucs_code_extension_restrictions() {
    for bad in [
        "0c 02 0e 0f",                                           // UTF8String SO SI (LS1, LS0)
        "0c 01 0e",                                              // UTF8String SO
        "0c 01 0f",                                              // UTF8String SI
        "0c 03 41 c2 8e",                                        // UTF8String A SS2
        "0c 02 c2 8f",                                           // UTF8String SS3
        "0c 02 1b 6e",                                           // UTF8String ESC n (LS2)
        "0c 02 1b 4e",                                           // UTF8String ESC N (7-bit SS2)
        "1e 08 00 9b 00 31 00 20 00 6d",                         // BMPString CSI 1 SP m
        "1e 06 00 9b 00 20 00 6d", // BMPString CSI SP m (no parameters)
        "1e 0e 00 41 00 9b 00 33 00 3b 00 34 00 20 00 6d", // A CSI 3;4 SP m
        "1e 0a 00 1b 00 5b 00 31 00 20 00 6d", // BMPString ESC [ 1 SP m
        "1c 10 00 00 00 9b 00 00 00 31 00 00 00 20 00 00 00 6d", // UniversalString IUCS
    ] {
        assert!(is_err(&der(bad), ErrorKind::InvalidValue, None), "{bad}");
        assert!(is_err(&ber(bad), ErrorKind::InvalidValue, None), "{bad}");
        let e = ber_lenient(bad).unwrap();
        assert!(matches!(e.value(), Some(Value::InvalidString(..))), "{bad}");
    }
    for ok in [
        "1e 06 00 9b 00 31 00 6d",                   // BMPString CSI 1 m (SGR)
        "1e 06 00 9b 00 20 00 40",                   // BMPString CSI SP @ (SL)
        "1e 08 00 9b 00 31 00 20 00 41",             // CSI 1 SP A (SR), not IUCS
        "1e 04 00 9b 00 6d",                         // CSI m
        "1e 04 00 20 00 6d",                         // SP m without CSI
        "1e 02 00 9b",                               // lone CSI at the end
        "1c 0c 00 00 00 9b 00 00 00 31 00 00 00 6d", // UniversalString CSI 1 m
        "0c 04 c2 9b 20 6d", // UTF8String: 8.23.9 e is for BMP/Universal only
        "0c 03 c2 85 41",    // UTF8String NEL A (other C1)
    ] {
        assert!(der(ok).is_ok(), "{ok}");
    }
}

// Every assigned universal tag with a fixed form (X.680 Table 1, X.690).
#[test]
fn fixed_universal_forms() {
    for bad in [
        "08 00",    // primitive EXTERNAL (8.18.1, 8.9.1)
        "0b 00",    // primitive EMBEDDED PDV (8.17.1, 8.9.1)
        "1d 00",    // primitive CHARACTER STRING (8.24.1, 8.9.1)
        "2e 00",    // constructed TIME (8.26.1.1)
        "3f 1f 00", // constructed DATE (8.26.2.1)
        "3f 20 00", // constructed TIME-OF-DAY (8.26.3.1)
        "3f 21 00", // constructed DATE-TIME (8.26.4.1)
        "3f 22 00", // constructed DURATION (8.26.5.1)
        "3f 23 00", // constructed OID-IRI (8.21.1)
        "3f 24 00", // constructed RELATIVE-OID-IRI (8.22.1)
        "10 00",    // primitive SEQUENCE (8.9.1)
        "11 00",    // primitive SET (8.11.1)
        "21 00",    // constructed BOOLEAN (8.2.1)
        "25 00",    // constructed NULL (8.8.1)
        "26 00",    // constructed OBJECT IDENTIFIER (8.19.1)
        "2d 00",    // constructed RELATIVE-OID (8.20.1)
    ] {
        assert!(
            is_err(&der(bad), ErrorKind::InvalidValue, None),
            "der {bad}"
        );
        assert!(
            is_err(&ber(bad), ErrorKind::InvalidValue, None),
            "ber {bad}"
        );
    }
    for ok in [
        "28 00",    // EXTERNAL
        "2b 00",    // EMBEDDED PDV
        "3d 00",    // CHARACTER STRING
        "0e 00",    // TIME
        "1f 1f 00", // DATE
        "1f 23 00", // OID-IRI
        "1f 24 00", // RELATIVE-OID-IRI
        "0f 00",    // reserved 15: uninterpreted
        "2f 00", "1f 25 00", // reserved 37
        "3f 25 00",
    ] {
        assert!(der(ok).is_ok(), "der {ok}");
        assert!(ber(ok).is_ok(), "ber {ok}");
    }
}

// ISO 2022 string types are not validated (X.690 8.23.5, 11.4).
#[test]
fn iso2022_strings_not_validated() {
    for t in [
        StringType::Teletex,
        StringType::Videotex,
        StringType::Graphic,
        StringType::General,
        StringType::ObjectDescriptor,
    ] {
        assert!(!t.checks_contents());
    }
    for t in [StringType::Utf8, StringType::Printable, StringType::Bmp] {
        assert!(t.checks_contents());
    }
    // The crate does not interpret ISO 2022, so strict DER rejects these
    // types unless the caller opts in; BER accepts them.
    let opt_in = Options::der().allow_unvalidated_strings(true);
    for t in ["14", "15", "19", "1b", "07"] {
        let v = h(&format!("{t} 01 41"));
        assert!(
            is_err(
                &parse(common::lk(&v), &Options::der()),
                ErrorKind::NotCanonical,
                None
            ),
            "{t}"
        );
        assert!(parse(common::lk(&v), &opt_in).is_ok(), "{t}");
        assert!(parse(common::lk(&v), &Options::ber()).is_ok(), "{t}");
        // The empty string needs no interpretation.
        assert!(
            parse(common::lk(&h(&format!("{t} 00"))), &Options::der()).is_ok(),
            "{t}"
        );
    }
    // A redundant designation (ESC ( B designates ASCII into G0, which is
    // already the initial state) is accepted only with the opt-in.
    assert!(der("1b 03 1b 28 42").is_err());
    assert!(parse(common::lk(&h("1b 03 1b 28 42")), &opt_in).is_ok());
    // The opt-in does not relax the other string checks.
    assert!(parse(common::lk(&h("16 03 1b 28 42")), &opt_in).is_err());
}

// Errors carry offsets.
#[test]
fn error_offsets() {
    assert!(is_err(&der(""), ErrorKind::UnexpectedEnd, Some(0)));
    assert!(is_err(&der("30"), ErrorKind::UnexpectedEnd, Some(1)));
    assert!(is_err(
        &der("30 03 02 01"),
        ErrorKind::UnexpectedEnd,
        Some(4)
    ));
    assert!(is_err(
        &der("30 03 02 02 05"),
        ErrorKind::UnexpectedEnd,
        Some(5)
    ));
    assert!(is_err(
        &der("30 03 02 02 05 00"),
        ErrorKind::InvalidLength,
        Some(2)
    ));
    assert!(is_err(
        &der("05 00 05 00"),
        ErrorKind::TrailingData,
        Some(2)
    ));
    assert_eq!(
        parse_all(common::lk(&h("05 00 05 00")), &Options::der())
            .unwrap()
            .len(),
        2
    );
    assert!(is_err(
        &der("30 05 02 01 05 01 00"),
        ErrorKind::InvalidValue,
        Some(5)
    ));
    let err = der("30 05 02 02 00 05 00").unwrap_err();
    assert_eq!(err.offset(), Some(2));
    assert!(err.to_string().contains("offset 2"));
}

// Encapsulated contents (opt-in).
#[test]
fn encapsulated_detection() {
    let opts = Options::der().detect_encapsulated(true);
    let e = parse(common::lk(&h("04 05 30 03 02 01 05")), &opts).unwrap();
    let inner = e.encapsulated().unwrap();
    assert_eq!(inner.offset, 2);
    assert_eq!(
        inner.children()[0].value().unwrap(),
        Value::Integer(utilify_asn1::Integer::new(&[5][..]).unwrap())
    );
    assert_eq!(e.to_vec(), h("04 05 30 03 02 01 05"));
    let e = parse(common::lk(&h("03 06 00 30 03 02 01 05")), &opts).unwrap();
    assert!(e.encapsulated().is_some());
    assert_eq!(e.to_vec(), h("03 06 00 30 03 02 01 05"));
    assert_eq!(
        dump(&e, &DumpOptions::default()),
        "     0: BIT STRING (encapsulates)\n     3:   SEQUENCE (1 element)\n     5:     INTEGER 5\n"
    );
    // Not one complete element, or non-zero unused bits: stays primitive.
    for hex in [
        "04 04 02 01 05 00",
        "03 04 01 02 01 04",
        "04 02 05 01",
        "04 01 00",
    ] {
        let e = parse(common::lk(&h(hex)), &opts).unwrap();
        assert!(matches!(e.content, Content::Primitive(_)), "{hex}");
    }
    // Off by default.
    assert!(matches!(
        der("04 05 30 03 02 01 05").unwrap().content,
        Content::Primitive(_)
    ));
}
