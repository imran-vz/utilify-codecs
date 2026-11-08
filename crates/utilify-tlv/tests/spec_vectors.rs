//! Spec vectors: ITU-T X.690 §8.1, ISO/IEC 7816-4 §5.2, EMV Book 3 Annex B,
//! and EMV example records built from EMV Book 3 / Book 1 data elements.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::hex;
use common::{ko, parse_ber, parse_fixed};
use utilify_tlv::ber::{
    self, BerOptions, BerWriter, Class, Length, Padding, Tag, encode_length_into,
};
use utilify_tlv::fixed::{self, Endian, FixedOptions};
use utilify_tlv::{ErrorKind, Field};

fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

// ---- X.690 §8.1.3 length octets -------------------------------------------

#[test]
fn x690_8_1_3_4_short_form_example() {
    // "L = 38 can be encoded as 00100110"
    let mut v = Vec::new();
    encode_length_into(38, &mut v);
    assert_eq!(v, [0x26]);
}

#[test]
fn x690_8_1_3_5_long_form_example() {
    // "L = 201 can be encoded as: 10000001 11001001"
    let mut v = Vec::new();
    encode_length_into(201, &mut v);
    assert_eq!(v, [0x81, 0xC9]);
    let mut data = vec![0x04, 0x81, 0xC9];
    data.extend(std::iter::repeat_n(0xAB, 201));
    let tree = parse_ber(&data, &BerOptions::default()).unwrap();
    let n = tree.roots().next().unwrap();
    assert_eq!(n.length(), 201);
    assert_eq!(n.value_offset(), 3);
}

#[test]
fn x690_8_1_3_lengths_up_to_four_bytes() {
    for (len, enc) in [
        (0usize, &[0x00][..]),
        (127, &[0x7F]),
        (128, &[0x81, 0x80]),
        (255, &[0x81, 0xFF]),
        (256, &[0x82, 0x01, 0x00]),
        (65535, &[0x82, 0xFF, 0xFF]),
        (65536, &[0x83, 0x01, 0x00, 0x00]),
        (0x0100_0000, &[0x84, 0x01, 0x00, 0x00, 0x00]),
    ] {
        let mut v = Vec::new();
        encode_length_into(len, &mut v);
        assert_eq!(v, enc, "len {len}");
    }
}

#[test]
fn x690_8_1_3_6_indefinite_length_rejected() {
    // ISO/IEC 7816-4 and EMV only use definite lengths.
    let err = parse_ber(&hex("30 80 00 00"), &BerOptions::default())
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(err, (ErrorKind::IndefiniteLength, Some(1)));
}

#[test]
fn length_of_length_beyond_maximum_rejected() {
    // ISO/IEC 7816-4 §5.2.2.2: first byte '81' to '84'; X.690 §8.1.3.5 c: 'FF' reserved.
    for b in [0x85u8, 0x88, 0xFF] {
        let err = parse_ber(&[0x04, b, 0, 0, 0, 0, 0, 0, 0, 0], &BerOptions::default())
            .map(|_| ())
            .map_err(ko)
            .unwrap_err();
        assert_eq!(err, (ErrorKind::InvalidLength { byte: b }, Some(1)));
    }
    // Configurable up to 8 bytes.
    let opts = BerOptions::default().max_length_bytes(8);
    let tree_bytes = hex("04 88 00 00 00 00 00 00 00 01 AA");
    let tree = parse_ber(&tree_bytes, &opts).unwrap();
    assert_eq!(tree.roots().next().unwrap().value(), [0xAA]);
}

/// `tag`, a long-form length of `k` subsequent bytes (zero-padded) for a
/// one-byte value, then the value `AA`.
fn padded_long_form(tag: &[u8], k: usize) -> Vec<u8> {
    let mut v = tag.to_vec();
    v.push(0x80 | k as u8);
    v.extend(std::iter::repeat_n(0, k - 1));
    v.extend([0x01, 0xAA]);
    v
}

#[test]
fn x690_8_1_3_5_long_form_up_to_126_subsequent_bytes() {
    // X.690 §8.1.3.5: the first byte (`81` to `FE`) gives the number of
    // subsequent bytes, 1 to 126; leading zero bytes are BER (NOTE 2).
    let opts = BerOptions::default().max_length_bytes(ber::MAX_LENGTH_BYTES);
    for k in [1, 8, 9, 32, 33, 100, 125, 126] {
        let data = padded_long_form(&[0x04], k);
        let tree = parse_ber(&data, &opts).unwrap();
        let n = tree.roots().next().unwrap();
        assert_eq!((n.value(), n.value_offset()), (&[0xAA][..], 2 + k), "k {k}");
        assert_eq!(
            ber::decode_length(&data[1..], &opts).unwrap(),
            (Length::Definite(1), 1 + k)
        );
        // Over the configured maximum: `InvalidLength` at the length field.
        let fewer = BerOptions::default().max_length_bytes(k - 1);
        if k > 1 {
            assert_eq!(
                parse_ber(&data, &fewer).map(|_| ()).map_err(ko),
                Err((
                    ErrorKind::InvalidLength {
                        byte: 0x80 | k as u8
                    },
                    Some(1)
                ))
            );
        }
        // Minimal lengths refuse the padding (DER, X.690 §10.1).
        if k > 1 {
            assert_eq!(
                parse_ber(&data, &opts.require_minimal_length(true))
                    .map(|_| ())
                    .map_err(ko),
                Err((ErrorKind::NonMinimalLength, Some(1)))
            );
        }
    }
    // The largest header: a 4-byte tag and `FE` + 126 bytes (131 bytes),
    // through every entry point (`parse_ber` also reads it byte by byte).
    let wide = opts.max_tag_len(4);
    let data = padded_long_form(&[0xDF, 0x81, 0x81, 0x01], ber::MAX_LENGTH_BYTES);
    let tree = parse_ber(&data, &wide).unwrap();
    assert_eq!(tree.roots().next().unwrap().value_offset(), 131);
    // Lengths must fit in `u64`: a non-zero byte before the last eight.
    let mut over = padded_long_form(&[0x04], 9);
    over[2] = 0x01;
    assert_eq!(
        parse_ber(&over, &opts).map(|_| ()).map_err(ko),
        Err((ErrorKind::LengthOverflow, Some(1)))
    );
    let mut over = padded_long_form(&[0x04], 126);
    over[2] = 0x01;
    assert_eq!(
        ber::decode_length(&over[1..], &opts).map_err(ko),
        Err((ErrorKind::LengthOverflow, Some(0)))
    );
    // `FF` stays reserved (§8.1.3.5 c), and the input may end in the field.
    assert_eq!(
        ber::decode_length(&[0xFF; 128], &opts).map_err(ko),
        Err((ErrorKind::InvalidLength { byte: 0xFF }, Some(0)))
    );
    assert_eq!(
        ber::decode_length(&[0xFE, 0, 0], &opts).map_err(ko),
        Err((
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(3)
        ))
    );
    // Encoders still write the minimal form.
    assert_eq!(&*ber::encode_length(1), [0x01]);
    assert!(
        BerOptions::default()
            .max_length_bytes(126)
            .validate()
            .is_ok()
    );
}

#[test]
fn non_minimal_length_accepted_by_default_rejected_on_request() {
    // BER (X.690 §8.1.3.5 NOTE 2) and ISO/IEC 7816-4 allow '81 05'.
    let data = hex("04 81 05 01 02 03 04 05");
    assert_eq!(parse_ber(&data, &BerOptions::default()).unwrap().len(), 1);
    let strict = BerOptions::default().require_minimal_length(true);
    assert_eq!(
        parse_ber(&data, &strict)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::NonMinimalLength, Some(1))
    );
    let data = hex("04 82 00 81");
    let mut data = data;
    data.extend([0; 0x81]);
    assert_eq!(
        parse_ber(&data, &strict)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::NonMinimalLength, Some(1))
    );
}

// ---- X.690 §8.1.2 / EMV Annex B1 tags ---------------------------------------

#[test]
fn emv_b1_tag_fields() {
    // 9F02 Amount, Authorised: context-specific, primitive, number 2.
    let t = tag(0x9F02);
    assert_eq!(
        (t.class(), t.is_constructed(), t.number(), t.byte_len()),
        (Class::ContextSpecific, false, 2, 2)
    );
    // 5F24 Application Expiration Date: application, primitive, number 0x24.
    let t = tag(0x5F24);
    assert_eq!(
        (t.class(), t.is_constructed(), t.number()),
        (Class::Application, false, 0x24)
    );
    // BF0C FCI Issuer Discretionary Data: context-specific, constructed, 12.
    let t = tag(0xBF0C);
    assert_eq!(
        (t.class(), t.is_constructed(), t.number()),
        (Class::ContextSpecific, true, 12)
    );
    // 70 READ RECORD Response Message Template: application, constructed.
    let t = tag(0x70);
    assert_eq!(
        (t.class(), t.is_constructed(), t.number()),
        (Class::Application, true, 16)
    );
    // DF8101: private, primitive, three bytes, number 0x81 = 129.
    let t = tag(0xDF8101);
    assert_eq!(
        (t.class(), t.number(), t.byte_len()),
        (Class::Private, 129, 3)
    );
    assert_eq!(t.to_string(), "DF8101");
    assert_eq!(Tag::from_bytes(&[0x9F, 0x02]), Some(tag(0x9F02)));
    // Malformed encodings.
    assert_eq!(Tag::from_raw(0x1F), None); // more bytes announced
    assert_eq!(Tag::from_raw(0x9F82), None); // last byte has b8 set
    assert_eq!(Tag::from_raw(0x5A01), None); // first byte does not announce more
    assert_eq!(Tag::from_bytes(&[0x00, 0x5A]), None);
}

#[test]
fn x690_8_1_2_4_shortest_form_tags() {
    // §8.1.2.4.2 c: first subsequent octet bits 7-1 not all zero.
    let err = parse_ber(&hex("9F 80 05 00"), &BerOptions::STRICT)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(err, (ErrorKind::NonMinimalTag, Some(0)));
    // §8.1.2.3 / ISO/IEC 7816-4 §5.2.2.1: numbers below 31 use one byte.
    let err = parse_ber(&hex("00 00 9F 02 01 00"), &BerOptions::ISO_7816)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(err, (ErrorKind::NonMinimalTag, Some(2)));
    // EMV accepts it.
    let tree_bytes = hex("9F 02 01 00");
    let tree = parse_ber(&tree_bytes, &BerOptions::EMV).unwrap();
    assert_eq!(tree.roots().next().unwrap().tag(), tag(0x9F02));
    let tree_bytes = hex("BF 0C 03 9F 02 00");
    let tree = parse_ber(&tree_bytes, &BerOptions::EMV).unwrap();
    assert_eq!(tree.roots().next().unwrap().tag(), tag(0xBF0C));
    // ... but not a first subsequent byte with bits 7-1 all zero
    // (X.690 §8.1.2.4.2 c, EMV Book 3 Annex B1), under any preset.
    for data in ["9F 80 1F 00", "DF 80 20 00", "9F 00 00", "5F 80 81 01 00"] {
        let data = hex(data);
        for opts in [BerOptions::STRICT, BerOptions::ISO_7816, BerOptions::EMV] {
            let opts = opts.max_tag_len(4);
            assert_eq!(
                parse_ber(&data, &opts).map(|_| ()).map_err(ko).unwrap_err(),
                (ErrorKind::NonMinimalTag, Some(0)),
                "{data:02X?}"
            );
        }
    }
    assert_eq!(Tag::from_raw(0x9F801F), None);
    assert_eq!(Tag::from_raw(0xDF8020), None);
    assert_eq!(Tag::from_bytes(&[0x9F, 0x00]), None);
    // 9F1F (number 31) is minimal.
    assert!(parse_ber(&hex("9F 1F 00"), &BerOptions::STRICT).is_ok());
}

#[test]
fn tag_length_limit() {
    // ISO/IEC 7816-4 §5.2.2.1: tag fields of one, two or three bytes.
    let err = parse_ber(&hex("DF 81 82 01 00"), &BerOptions::default())
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(err, (ErrorKind::TagTooLong { max: 3 }, Some(0)));
    let tree_bytes = hex("DF 81 82 01 00");
    let tree = parse_ber(&tree_bytes, &BerOptions::default().max_tag_len(4)).unwrap();
    assert_eq!(tree.roots().next().unwrap().tag(), tag(0xDF818201));
}

// ---- ISO/IEC 7816-4 §5.2.2 / EMV Annex B padding ----------------------------

#[test]
fn padding_before_between_after() {
    let data = hex("00 FF 5A 01 11 00 00 FF 9F 1F 00 FF 00");
    let iso = parse_ber(&data, &BerOptions::ISO_7816).unwrap();
    let tags: Vec<_> = iso.roots().map(|n| (n.offset(), n.tag())).collect();
    assert_eq!(tags, [(2, tag(0x5A)), (8, tag(0x9F1F))]);
    // EMV skips only 00: FF 5A is read as a constructed tag of length 1
    // whose child (tag 11) has no room for its length byte.
    let err = parse_ber(&data, &BerOptions::EMV)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(
        err,
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(5)
        )
    );
    // No padding: 00 is the reserved universal tag 0.
    let err = parse_ber(&data, &BerOptions::STRICT)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(err, (ErrorKind::ReservedTag, Some(0)));
    // EMV Book 3 Annex B: 00 padding inside a template.
    let tree_bytes = hex("70 05 00 5A 01 11 00");
    let tree = parse_ber(&tree_bytes, &BerOptions::EMV).unwrap();
    let t = tree.roots().next().unwrap();
    assert_eq!(t.children().count(), 1);
    assert_eq!(Padding::Zero, BerOptions::EMV.padding);
}

#[test]
fn iso_7816_no_padding_inside_templates() {
    // ISO/IEC 7816-4 §5.2.2: padding may occur between top-level objects,
    // but a template's value is a plain concatenation of objects.
    let data = hex("6F 03 00 5A 00");
    assert_eq!(
        parse_ber(&data, &BerOptions::ISO_7816)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::ReservedTag, Some(2))
    );
    // FF inside a template is neither padding nor a valid first tag byte
    // (ISO/IEC 7816-4 §5.2.2.1).
    let data = hex("6F 03 5A 00 FF");
    assert_eq!(
        parse_ber(&data, &BerOptions::ISO_7816)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::InvalidTagByte { byte: 0xFF }, Some(4))
    );
    let data = hex("70 03 FF 1F 00");
    assert_eq!(
        parse_ber(&data, &BerOptions::ISO_7816)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::InvalidTagByte { byte: 0xFF }, Some(2))
    );
    // Generic BER (and EMV) accept private constructed tags starting FF.
    assert_eq!(
        parse_ber(&data, &BerOptions::ISO_7816.allow_ff_tags(true))
            .unwrap()
            .len(),
        2
    );
    let data = hex("6F 03 5A 00 FF");
    assert_eq!(
        parse_ber(&data, &BerOptions::ISO_7816.allow_ff_tags(true))
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::UnexpectedEnd { field: Field::Tag }, Some(5))
    );
    // Padding around the template is still skipped.
    let data = hex("00 FF 6F 02 5A 00 FF 00");
    let tree = parse_ber(&data, &BerOptions::ISO_7816).unwrap();
    assert_eq!(tree.len(), 2);
    assert_eq!(tree.reencode(), hex("6F 02 5A 00"));
    // Opt-in for inside padding.
    let data = hex("6F 03 00 5A 00");
    let opts = BerOptions::ISO_7816.padding_in_constructed(true);
    let tree = parse_ber(&data, &opts).unwrap();
    assert_eq!(tree.reencode(), hex("6F 02 5A 00"));
    const { assert!(!BerOptions::ISO_7816.padding_in_constructed) };
    const { assert!(BerOptions::EMV.padding_in_constructed) };
}

// ---- X.690 §8.1.5 end-of-contents / X.680 §8.6 reserved tag ------------------

#[test]
fn end_of_contents_rejected() {
    // Definite lengths only: 00 00 is not an object.
    for opts in [BerOptions::STRICT, BerOptions::EMV.padding(Padding::None)] {
        assert_eq!(
            parse_ber(&hex("00 00"), &opts)
                .map(|_| ())
                .map_err(ko)
                .unwrap_err(),
            (ErrorKind::ReservedTag, Some(0))
        );
        // Inside a constructed value too.
        assert_eq!(
            parse_ber(&hex("70 04 5A 00 00 00"), &opts)
                .map(|_| ())
                .map_err(ko)
                .unwrap_err(),
            (ErrorKind::ReservedTag, Some(4))
        );
        // Constructed universal 0 is reserved as well.
        assert_eq!(
            parse_ber(&hex("20 00"), &opts)
                .map(|_| ())
                .map_err(ko)
                .unwrap_err(),
            (ErrorKind::ReservedTag, Some(0))
        );
    }
    // Consumed as padding where padding is allowed.
    assert!(
        parse_ber(&hex("00 00"), &BerOptions::EMV)
            .unwrap()
            .is_empty()
    );
    assert_eq!(Tag::from_raw(0x00), None);
    assert_eq!(Tag::from_raw(0x20), None);
    assert_eq!(Tag::from_bytes(&[0x00]), None);
}

// ---- EMV example records -----------------------------------------------------

#[test]
fn emv_ppse_select_response() {
    // SELECT '2PAY.SYS.DDF01' response: FCI template (EMV Book 1 §11.3.4,
    // Contactless Book B): 6F { 84 DF name, A5 { BF0C { 61 { 4F AID, 87 priority } } } }
    let data = hex("6F 23 84 0E 32 50 41 59 2E 53 59 53 2E 44 44 46 30 31
         A5 11 BF 0C 0E 61 0C 4F 07 A0 00 00 00 03 10 10 87 01 01");
    let tree = parse_ber(&data, &BerOptions::EMV).unwrap();
    let fci = tree.roots().next().unwrap();
    assert_eq!(fci.tag(), tag(0x6F));
    assert_eq!(fci.find(tag(0x84)).unwrap().value(), b"2PAY.SYS.DDF01");
    let entry = fci
        .find(tag(0xA5))
        .unwrap()
        .find(tag(0xBF0C))
        .unwrap()
        .find(tag(0x61))
        .unwrap();
    assert_eq!(entry.depth(), 3);
    assert_eq!(
        entry.find(tag(0x4F)).unwrap().value(),
        hex("A0 00 00 00 03 10 10")
    );
    assert_eq!(entry.find(tag(0x87)).unwrap().value(), [1]);
    assert_eq!(tree.find(tag(0x4F)).unwrap().offset(), 25);
    let order: Vec<u32> = tree.iter().map(|n| n.tag().raw()).collect();
    assert_eq!(order, [0x6F, 0x84, 0xA5, 0xBF0C, 0x61, 0x4F, 0x87]);
    assert_eq!(tree.reencode(), data);
    // Under STRICT, BF0C (number 12 in two bytes) is rejected.
    assert_eq!(
        parse_ber(&data, &BerOptions::STRICT)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::NonMinimalTag, Some(20))
    );
}

#[test]
fn emv_gpo_response_formats() {
    // EMV Book 3 §6.5.8.4: format 1 (tag 80, AIP || AFL) and format 2 (template 77).
    let f1_bytes = hex("80 06 19 80 08 01 01 00");
    let f1 = parse_ber(&f1_bytes, &BerOptions::EMV).unwrap();
    let n = f1.roots().next().unwrap();
    assert!(!n.is_constructed());
    assert_eq!(n.value(), hex("19 80 08 01 01 00"));
    let f2_bytes = hex("77 0A 82 02 19 80 94 04 08 01 01 00");
    let f2 = parse_ber(&f2_bytes, &BerOptions::EMV).unwrap();
    let t = f2.roots().next().unwrap();
    assert_eq!(t.find(tag(0x82)).unwrap().value(), [0x19, 0x80]);
    assert_eq!(t.find(tag(0x94)).unwrap().value(), [0x08, 0x01, 0x01, 0x00]);
}

#[test]
fn emv_generate_ac_format_2() {
    // EMV Book 3 §6.5.5.4: 77 { 9F27 CID, 9F36 ATC, 9F26 AC, 9F10 IAD }.
    let data = hex(
        "77 29 9F 27 01 80 9F 36 02 00 01 9F 26 08 11 22 33 44 55 66 77 88
         9F 10 12 01 10 A0 00 03 22 00 00 00 00 00 00 00 00 00 00 00 FF",
    );
    let tree = parse_ber(&data, &BerOptions::EMV).unwrap();
    let t = tree.roots().next().unwrap();
    let tags: Vec<String> = t.children().map(|c| c.tag().to_string()).collect();
    assert_eq!(tags, ["9F27", "9F36", "9F26", "9F10"]);
    assert_eq!(t.find(tag(0x9F10)).unwrap().length(), 18);
}

#[test]
fn emv_read_record_long_form_and_padding() {
    // Template 70 with a 128-byte Issuer Public Key Certificate (90) uses
    // the '81' long form (EMV Annex B2), followed by 00 padding.
    let mut w = BerWriter::new();
    w.begin(tag(0x70));
    w.primitive(tag(0x90), &[0x6A; 128]);
    w.primitive(tag(0x8F), &[0x05]);
    w.end().unwrap();
    let mut data = w.finish().unwrap();
    assert_eq!(&data[..6], hex("70 81 86 90 81 80"));
    data.extend([0, 0, 0]);
    let tree = parse_ber(&data, &BerOptions::EMV).unwrap();
    let t = tree.roots().next().unwrap();
    assert_eq!(t.length(), 0x86);
    assert_eq!(t.find(tag(0x90)).unwrap().length(), 128);
    assert_eq!(t.find(tag(0x8F)).unwrap().offset(), 3 + 3 + 128);
    assert_eq!(tree.reencode(), data[..data.len() - 3]);
}

// ---- Structure and errors -----------------------------------------------------

#[test]
fn constructed_children_must_fit() {
    // Child 5A announces 3 bytes, parent has only 2 left.
    let err = parse_ber(&hex("70 04 5A 03 11 22 33"), &BerOptions::EMV)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(
        err,
        (
            ErrorKind::TruncatedValue {
                length: 3,
                available: 2
            },
            Some(2)
        )
    );
    // Child header cut by the parent boundary.
    let err = parse_ber(&hex("70 01 5A 00"), &BerOptions::EMV)
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(
        err,
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(3)
        )
    );
    // Top level truncation.
    assert_eq!(
        parse_ber(&hex("5A 05 01"), &BerOptions::EMV)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::TruncatedValue {
                length: 5,
                available: 1
            },
            Some(0)
        )
    );
    assert_eq!(
        parse_ber(&hex("5A 82 01"), &BerOptions::ISO_7816)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(3)
        )
    );
    assert_eq!(
        parse_ber(&hex("9F"), &BerOptions::EMV)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::UnexpectedEnd { field: Field::Tag }, Some(1))
    );
}

#[test]
fn primitive_mode_does_not_descend() {
    let data = hex("70 03 5A 01 11");
    let tree = parse_ber(&data, &BerOptions::EMV.parse_constructed(false)).unwrap();
    assert_eq!(tree.len(), 1);
    let n = tree.roots().next().unwrap();
    assert!(n.is_constructed() && !n.has_parsed_children());
    assert_eq!(n.children().count(), 0);
    assert_eq!(n.raw(), data);
}

#[test]
fn empty_input_and_empty_constructed() {
    assert!(parse_ber(&[], &BerOptions::default()).unwrap().is_empty());
    let tree_bytes = hex("70 00 5A 00");
    let tree = parse_ber(&tree_bytes, &BerOptions::default()).unwrap();
    let roots: Vec<_> = tree
        .roots()
        .map(|n| (n.tag().raw(), n.children().count()))
        .collect();
    assert_eq!(roots, [(0x70, 0), (0x5A, 0)]);
}

#[test]
fn depth_limit_is_enforced() {
    let nested = |levels: usize| {
        let mut w = BerWriter::new();
        for _ in 0..levels {
            w.begin(tag(0xA0));
        }
        for _ in 0..levels {
            w.end().unwrap();
        }
        w.finish().unwrap()
    };
    let opts = BerOptions::default().max_depth(4);
    assert_eq!(parse_ber(&nested(4), &opts).unwrap().len(), 4);
    assert_eq!(
        parse_ber(&nested(5), &opts)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::DepthLimit { limit: 4 }, Some(8))
    );
    assert!(parse_ber(&nested(64), &BerOptions::default()).is_ok());
    assert!(matches!(
        parse_ber(&nested(65), &BerOptions::default()).map_err(ko),
        Err((ErrorKind::DepthLimit { .. }, _))
    ));
}

#[test]
fn writer_errors() {
    let mut w = BerWriter::new();
    assert_eq!(w.end().map_err(ko), Err((ErrorKind::Unbalanced, None)));
    w.begin(tag(0x70));
    assert_eq!(w.depth(), 1);
    assert_eq!(w.finish().map_err(ko), Err((ErrorKind::Unbalanced, None)));
}

#[test]
fn writer_nested_long_form_lengths() {
    // Lengths of nested objects crossing the 1-, 2- and 3-byte length forms
    // (X.690 §8.1.3.5), so outer lengths include inner long-form headers.
    let mut w = BerWriter::new();
    w.begin(tag(0x70));
    w.begin(tag(0xA1));
    w.primitive(tag(0x04), &[0xAB; 0x7D]); // 04 7D ..: 0x7F bytes
    w.end().unwrap(); // A1 7F
    w.begin(tag(0xA2));
    w.primitive(tag(0x04), &[0xCD; 0xFE]); // 04 81 FE ..: 0x101 bytes
    w.end().unwrap(); // A2 82 01 01
    w.raw(&[0x00]);
    w.end().unwrap();
    let out = w.finish().unwrap();
    let inner = 2 + 0x7F + 4 + 0x101 + 1;
    let mut want = vec![0x70, 0x82, (inner >> 8) as u8, inner as u8];
    want.extend_from_slice(&[0xA1, 0x7F, 0x04, 0x7D]);
    want.extend_from_slice(&[0xAB; 0x7D]);
    want.extend_from_slice(&[0xA2, 0x82, 0x01, 0x01, 0x04, 0x81, 0xFE]);
    want.extend_from_slice(&[0xCD; 0xFE]);
    want.push(0x00);
    assert_eq!(out, want);
    // Empty constructed objects and a writer with no constructed objects.
    let mut w = BerWriter::new();
    w.begin(tag(0x70));
    w.begin(tag(0x71));
    w.end().unwrap();
    w.end().unwrap();
    w.primitive(tag(0x5A), &[]);
    assert_eq!(w.finish().unwrap(), hex("70 02 71 00 5A 00"));
    assert_eq!(BerWriter::new().finish().unwrap(), Vec::<u8>::new());
}

#[test]
fn invalid_ber_options() {
    for o in [
        BerOptions::default().max_tag_len(0),
        BerOptions::default().max_tag_len(5),
        BerOptions::default().max_length_bytes(0),
        BerOptions::default().max_length_bytes(ber::MAX_LENGTH_BYTES + 1),
    ] {
        assert!(matches!(
            parse_ber(&[], &o).map_err(ko),
            Err((ErrorKind::InvalidOptions(_), None))
        ));
    }
}

#[test]
fn errors_display() {
    let e = parse_ber(&hex("70 04 5A 03 11 22 33"), &BerOptions::EMV).unwrap_err();
    assert_eq!(
        e.to_string(),
        "object has length 3 but only 2 bytes are available at offset 2"
    );
    let e = parse_ber(&hex("70 04 5A 00 00 00"), &BerOptions::STRICT).unwrap_err();
    assert_eq!(
        e.to_string(),
        "reserved tag (universal 0, end-of-contents) at offset 4"
    );
    let e = BerWriter::new().end().unwrap_err();
    assert_eq!(e.to_string(), "unbalanced begin/end of constructed objects");
    assert_eq!(e.offset(), None);
    assert!(std::error::Error::source(&e).is_none());
}

// ---- X.690 §8.1.3 single length fields (`ber::decode_length`) ------------------

#[test]
fn x690_8_1_3_decode_length() {
    let o = BerOptions::STRICT;
    let d = |s: &str, o: &BerOptions| ber::decode_length(&hex(s), o).map_err(ko);
    // §8.1.3.4 / §8.1.3.5 examples (L = 38, L = 201); trailing bytes ignored.
    assert_eq!(d("26 FF", &o), Ok((Length::Definite(38), 1)));
    assert_eq!(d("81 C9 00", &o), Ok((Length::Definite(201), 2)));
    // §8.1.3.5 Note 2: non-minimal long forms are valid BER.
    assert_eq!(d("82 00 C9", &o), Ok((Length::Definite(201), 3)));
    assert_eq!(d("81 05", &o), Ok((Length::Definite(5), 2)));
    let der = o.require_minimal_length(true);
    assert_eq!(
        d("82 00 C9", &der),
        Err((ErrorKind::NonMinimalLength, Some(0)))
    );
    assert_eq!(
        d("81 05", &der),
        Err((ErrorKind::NonMinimalLength, Some(0)))
    );
    // ISO/IEC 7816-4 §5.2.2.2 forms up to `84`.
    assert_eq!(d("7F", &o), Ok((Length::Definite(0x7F), 1)));
    assert_eq!(
        d("84 FF FF FF FF", &o),
        Ok((Length::Definite(0xFFFF_FFFF), 5))
    );
    assert_eq!(
        d("88 FF FF FF FF FF FF FF FF", &o.max_length_bytes(8)),
        Ok((Length::Definite(u64::MAX), 9))
    );
    // §8.1.3.6: the indefinite form is reported, not rejected.
    assert_eq!(d("80 00", &o), Ok((Length::Indefinite, 1)));
    assert_eq!(d("80", &der), Ok((Length::Indefinite, 1)));
    // §8.1.3.5 c: `FF` is reserved; over-long forms exceed max_length_bytes.
    assert_eq!(
        d("FF", &o.max_length_bytes(8)),
        Err((ErrorKind::InvalidLength { byte: 0xFF }, Some(0)))
    );
    assert_eq!(
        d("85 00 00 00 00 01", &o),
        Err((ErrorKind::InvalidLength { byte: 0x85 }, Some(0)))
    );
    // Truncation points at the missing byte.
    assert_eq!(
        d("", &o),
        Err((
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(0)
        ))
    );
    assert_eq!(
        d("82 01", &o),
        Err((
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(2)
        ))
    );
    assert!(matches!(
        d("01", &o.max_length_bytes(0)),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
    // Encoding.
    assert_eq!(Length::Definite(201).definite(), Some(201));
    assert_eq!(Length::Indefinite.definite(), None);
    assert_eq!(&*Length::Definite(38).to_bytes(), [0x26]);
    assert_eq!(&*Length::Definite(201).to_bytes(), [0x81, 0xC9]);
    assert_eq!(
        &*Length::Definite(u64::MAX).to_bytes(),
        hex("88 FF FF FF FF FF FF FF FF")
    );
    assert_eq!(&*Length::Indefinite.to_bytes(), [0x80]);
}

// ---- Fixed-size TLV ------------------------------------------------------------

#[test]
fn fixed_big_and_little_endian() {
    let be_bytes = hex("00 01 00 02 AA BB 00 02 00 00");
    let be = parse_fixed(&be_bytes, &FixedOptions::new(2, 2)).unwrap();
    assert_eq!(be.len(), 2);
    assert_eq!(
        (be[0].tag(), be[0].value(), be[0].offset()),
        (1, &[0xAA, 0xBB][..], 0)
    );
    assert_eq!(
        (be[1].tag(), be[1].value().len(), be[1].offset()),
        (2, 0, 6)
    );
    let le_opts = FixedOptions::new(2, 2).endian(Endian::Little);
    let le_bytes = hex("01 00 02 00 AA BB");
    let le = parse_fixed(&le_bytes, &le_opts).unwrap();
    assert_eq!(
        (le[0].tag(), le[0].tag_bytes(), le[0].value()),
        (1, &[1, 0][..], &[0xAA, 0xBB][..])
    );
    assert_eq!(
        fixed::encode([(1, &[0xAA, 0xBB][..])], &le_opts).unwrap(),
        hex("01 00 02 00 AA BB")
    );
}

#[test]
fn fixed_errors() {
    let o = FixedOptions::new(1, 2);
    assert_eq!(
        parse_fixed(&hex("01 00"), &o)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(2)
        )
    );
    assert_eq!(
        parse_fixed(&hex("01 00 01 AA 02 00 05 01"), &o)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::TruncatedValue {
                length: 5,
                available: 1
            },
            Some(4)
        )
    );
    assert_eq!(
        parse_fixed(&hex("01"), &FixedOptions::new(2, 1))
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (ErrorKind::UnexpectedEnd { field: Field::Tag }, Some(1))
    );
    let huge = parse_fixed(&hex("01 FF FF FF FF FF FF FF FF"), &FixedOptions::new(1, 8))
        .map(|_| ())
        .map_err(ko)
        .unwrap_err();
    assert_eq!(
        huge,
        (
            ErrorKind::ValueLimit {
                length: u64::MAX,
                limit: ber::DEFAULT_MAX_VALUE_LEN
            },
            Some(0)
        )
    );
    let unlimited = FixedOptions::new(1, 8).max_value_len(usize::MAX);
    let huge = parse_fixed(&hex("01 FF FF FF FF FF FF FF FF"), &unlimited)
        .map(|_| ())
        .map_err(ko);
    assert!(matches!(
        huge,
        Err((
            ErrorKind::TruncatedValue {
                length: u64::MAX,
                available: 0
            },
            Some(0)
        )) | Err((ErrorKind::ValueLimit { .. }, Some(0)))
    ));
    assert!(matches!(
        parse_fixed(&[], &FixedOptions::new(1, 0)).map_err(ko),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
    assert!(matches!(
        parse_fixed(&[], &FixedOptions::new(1, 33)).map_err(ko),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
    assert_eq!(
        fixed::encode([(256, &[][..])], &o).map_err(ko),
        Err((ErrorKind::TagOutOfRange { tag: 256 }, None))
    );
    assert_eq!(
        fixed::encode([(1, &[0u8; 256][..])], &FixedOptions::new(1, 1)).map_err(ko),
        Err((ErrorKind::ValueTooLong { length: 256 }, None))
    );
}

#[test]
fn fixed_length_includes_header() {
    // RFC 2865 §7.1 Access-Request attributes: User-Name "nemo" (1, length 6
    // counting type and length), User-Password (2, 18), NAS-IP-Address (4, 6),
    // NAS-Port (5, 6).
    let radius = FixedOptions::new(1, 1).length_includes_header(true);
    let attrs = hex("01 06 6e 65 6d 6f
         02 12 0d be 70 8d 93 d4 13 ce 31 96 e4 3f 78 2a 0a ee
         04 06 c0 a8 01 10
         05 06 00 00 00 03");
    let recs = parse_fixed(&attrs, &radius).unwrap();
    let summary: Vec<(u64, usize, usize)> = recs
        .iter()
        .map(|r| (r.tag(), r.offset(), r.length()))
        .collect();
    assert_eq!(summary, [(1, 0, 4), (2, 6, 16), (4, 24, 4), (5, 30, 4)]);
    assert_eq!(recs[0].value(), b"nemo");
    let again = fixed::encode(recs.iter().map(|r| (r.tag(), r.value())), &radius).unwrap();
    assert_eq!(again, attrs);
    // RFC 1661 §6.1 Maximum-Receive-Unit (1, length 4, 1500) and §6.4
    // Magic-Number (5, length 6).
    let lcp = hex("01 04 05 DC 05 06 12 34 56 78");
    let recs = parse_fixed(&lcp, &radius).unwrap();
    assert_eq!(recs[0].value(), [0x05, 0xDC]);
    assert_eq!(recs[1].value(), [0x12, 0x34, 0x56, 0x78]);
    // A length below the header size is malformed.
    assert_eq!(
        parse_fixed(&hex("01 06 6e 65 6d 6f 01 01"), &radius)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::LengthTooSmall {
                length: 1,
                header: 2
            },
            Some(6)
        )
    );
    // Truncation reports the length field as written.
    assert_eq!(
        parse_fixed(&hex("01 06 6e 65"), &radius)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::TruncatedValue {
                length: 6,
                available: 2
            },
            Some(0)
        )
    );
    // Encoding checks the length field holds value + header.
    assert_eq!(
        fixed::encode([(1, &[0u8; 254][..])], &radius).map_err(ko),
        Err((ErrorKind::ValueTooLong { length: 254 }, None))
    );
    assert!(fixed::encode([(1, &[0u8; 253][..])], &radius).is_ok());
}

#[test]
fn fixed_header_and_into() {
    let opts = FixedOptions::new(2, 1);
    assert_eq!(
        &*fixed::encode_header(0xABCD, 7, &opts).unwrap(),
        [0xAB, 0xCD, 7]
    );
    let mut out = vec![0xEE];
    fixed::encode_into([(1, &[1u8][..])], &opts, &mut out).unwrap();
    assert_eq!(out, [0xEE, 0, 1, 1, 1]);
    // Atomic on error.
    let err = fixed::encode_into([(1, &[1u8][..]), (0x1_0000, &[][..])], &opts, &mut out);
    assert!(err.is_err());
    assert_eq!(out, [0xEE, 0, 1, 1, 1]);
    // Value limit.
    let small = FixedOptions::new(1, 1).max_value_len(2);
    assert_eq!(
        parse_fixed(&hex("01 03 AA BB CC"), &small)
            .map(|_| ())
            .map_err(ko)
            .unwrap_err(),
        (
            ErrorKind::ValueLimit {
                length: 3,
                limit: 2
            },
            Some(0)
        )
    );
    let mut it = fixed::iter(&[1, 1, 9, 2], &FixedOptions::default());
    assert_eq!(it.next().unwrap().unwrap().raw(), [1, 1, 9]);
    assert_eq!(it.remaining(), [2]);
    assert!(it.next().unwrap().is_err());
    assert!(it.next().is_none());
}

// ---- Tag API ---------------------------------------------------------------------

#[test]
fn tag_construction_and_notation() {
    // X.690 §8.1.2.4: numbers of 31 and above use base 128 after 1F.
    assert_eq!(Tag::new(Class::ContextSpecific, false, 2), Some(tag(0x82)));
    assert_eq!(
        Tag::new(Class::ContextSpecific, false, 31),
        Some(tag(0x9F1F))
    );
    assert_eq!(Tag::new(Class::Private, false, 129), Some(tag(0xDF8101)));
    assert_eq!(
        Tag::new(Class::Application, true, 0x3FFF),
        Some(tag(0x7FFF7F))
    );
    assert_eq!(Tag::new(Class::Universal, true, 16), Some(tag(0x30)));
    assert_eq!(
        Tag::new(Class::Private, true, (1 << 21) - 1),
        Some(tag(0xFFFFFF7F))
    );
    assert_eq!(Tag::new(Class::Private, true, 1 << 21), None);
    assert_eq!(Tag::new(Class::Universal, false, 0), None);
    assert!(Tag::new(Class::Application, false, 0).is_some());
    for n in [0u32, 1, 30, 31, 127, 128, 16383, 16384, (1 << 21) - 1] {
        for class in [Class::Application, Class::ContextSpecific, Class::Private] {
            let t = Tag::new(class, n % 2 == 0, n).unwrap();
            assert_eq!(
                (t.class(), t.is_constructed(), t.number()),
                (class, n % 2 == 0, n)
            );
            assert!(t.is_minimal());
            assert_eq!(Tag::from_bytes(&t.to_bytes()), Some(t));
            assert_eq!(t.to_string().parse::<Tag>(), Ok(t));
        }
    }
    assert!(!tag(0x9F02).is_minimal());
    assert_eq!(Class::from_bits(2).bits(), 2);
    assert_eq!(Class::ContextSpecific.to_string(), "context-specific");

    // Notation.
    assert_eq!("9f02".parse::<Tag>(), Ok(tag(0x9F02)));
    assert_eq!(format!("{:x}", tag(0xBF0C)), "bf0c");
    assert_eq!(format!("{:X}", tag(0x5A)), "5A");
    assert_eq!(format!("{:?}", tag(0x5A)), "Tag(5A)");
    for bad in [
        "",
        "5",
        "5A0",
        "9F",
        "1F",
        "005A",
        "9F0280",
        "0x5A",
        "ZZ",
        "DF818181FF",
    ] {
        assert!(bad.parse::<Tag>().is_err(), "{bad}");
    }
    assert_eq!(Tag::try_from(0x9F02u32), Ok(tag(0x9F02)));
    assert!(Tag::try_from(0x9F82u32).is_err());
    assert_eq!(Tag::try_from(&[0x9F, 0x02][..]), Ok(tag(0x9F02)));
    assert!(Tag::try_from(&[0x5A, 0x01][..]).is_err());
    assert_eq!(u32::from(tag(0x9F02)), 0x9F02);
    assert_eq!(Tag::from_bytes(&[]), None);
    assert_eq!(Tag::from_bytes(&[0xDF, 0x81, 0x81, 0x01, 0x00]), None);
    assert_eq!(
        ber::InvalidTag::to_string(&"x".parse::<Tag>().unwrap_err()),
        "invalid BER-TLV tag"
    );
    assert!(tag(0x5A) < tag(0x9F02));
}

// ---- Lazy API --------------------------------------------------------------------

#[test]
fn lazy_iteration_on_demand() {
    // 70 { 5A, A5 { 88 } } with a malformed child hidden inside A5.
    let data = hex("70 07 5A 01 11 A5 02 88 05");
    let opts = BerOptions::STRICT;
    // The top-level iterator does not look inside the template...
    let t = ber::iter(&data, &opts).next().unwrap().unwrap();
    assert_eq!((t.tag(), t.header_len(), t.length()), (tag(0x70), 2, 7));
    assert_eq!(t.raw(), data);
    // ... finding 5A works ...
    let pan = t.find(tag(0x5A)).unwrap().unwrap();
    assert_eq!((pan.offset(), pan.value_offset(), pan.depth()), (2, 4, 1));
    assert_eq!(pan.children().count(), 0);
    // ... and the error shows when descending into A5.
    let a5 = t.find(tag(0xA5)).unwrap().unwrap();
    let err = a5.children().next().unwrap().map(|_| ()).map_err(ko);
    assert_eq!(
        err,
        Err((
            ErrorKind::TruncatedValue {
                length: 5,
                available: 0
            },
            Some(7)
        ))
    );
    // Lookups through a malformed sibling report the error.
    let bad = hex("70 04 5A 05 11 22");
    let t = ber::iter(&bad, &opts).next().unwrap().unwrap();
    assert!(t.find(tag(0x9F1F)).is_err());
    // The whole-input parser reports it up front.
    assert_eq!(
        parse_ber(&data, &opts).map(|_| ()).map_err(ko),
        Err((
            ErrorKind::TruncatedValue {
                length: 5,
                available: 0
            },
            Some(7)
        ))
    );
    // Depth limit applies lazily.
    let shallow = BerOptions::STRICT.max_depth(1);
    let t = ber::iter(&data, &shallow).next().unwrap().unwrap();
    assert_eq!(
        t.children().next().unwrap().map(|_| ()).map_err(ko),
        Err((ErrorKind::DepthLimit { limit: 1 }, Some(2)))
    );
    // A tree node converts to the lazy view.
    let good = hex("70 05 5A 01 11 88 00");
    let tree = parse_ber(&good, &opts).unwrap();
    let root = tree.roots().next().unwrap();
    let kids: Vec<_> = root.tlv().children().map(|c| c.unwrap().tag()).collect();
    assert_eq!(kids, [tag(0x5A), tag(0x88)]);
    assert_eq!(tree.options(), &opts);
    assert_eq!(root.parent().map(|p| p.offset()), None);
    assert_eq!(tree.iter().next_back().unwrap().tag(), tag(0x88));
    assert_eq!((&tree).into_iter().len(), 3);
    let rec = ber::Record::from(root.tlv());
    assert_eq!(
        (rec.tag, rec.offset, rec.to_vec()),
        (tag(0x70), 0, good.clone())
    );
    let mut out = vec![0xEE];
    tree.reencode_into(&mut out);
    assert_eq!(out[1..], good);
}

#[test]
fn value_limit() {
    let opts = BerOptions::STRICT.max_value_len(4);
    assert!(parse_ber(&hex("04 04 01 02 03 04"), &opts).is_ok());
    assert_eq!(
        parse_ber(&hex("04 05 01 02 03 04 05"), &opts)
            .map(|_| ())
            .map_err(ko),
        Err((
            ErrorKind::ValueLimit {
                length: 5,
                limit: 4
            },
            Some(0)
        ))
    );
    // Checked before truncation, so a stream never waits for a huge value.
    assert_eq!(
        parse_ber(&hex("70 84 7F FF FF FF"), &BerOptions::STRICT)
            .map(|_| ())
            .map_err(ko),
        Err((
            ErrorKind::ValueLimit {
                length: 0x7FFF_FFFF,
                limit: ber::DEFAULT_MAX_VALUE_LEN
            },
            Some(0)
        ))
    );
}

#[test]
fn encode_single_objects() {
    assert_eq!(
        ber::encode(tag(0x9F02), &[0; 6]),
        hex("9F 02 06 00 00 00 00 00 00")
    );
    assert_eq!(ber::encoded_len(tag(0x90), 128), 1 + 2 + 128);
    let mut out = vec![1];
    ber::encode_into(tag(0x5A), &[], &mut out);
    assert_eq!(out, [1, 0x5A, 0]);
    assert_eq!(&*ber::encode_length(0x0100_0000), [0x84, 1, 0, 0, 0]);
    assert_eq!(
        ber::encode_length(usize::MAX)[0],
        0x80 | (usize::BITS / 8) as u8
    );
    let rec = ber::Record::new(tag(0x5A), vec![1, 2]).with_offset(9);
    assert_eq!((rec.encoded_len(), rec.offset), (4, 9));
    let rec = rec.map_value(|v| v.len());
    assert_eq!(rec.value, 2);
}

#[test]
fn emv_length_field_sizes() {
    // EMV Book 3 Annex B2: one- or two-byte length fields (`81 xx` at
    // most), three bytes (`82 xx xx`) only for tags 71, 72 and 86.
    let mut long = hex("5A 82 01 00");
    long.extend([0; 256]);
    assert_eq!(
        parse_ber(&long, &BerOptions::EMV).map(|_| ()).map_err(ko),
        Err((ErrorKind::InvalidLength { byte: 0x82 }, Some(1)))
    );
    assert_eq!(
        parse_ber(&hex("5A 83 00 00 01 00"), &BerOptions::EMV)
            .map(|_| ())
            .map_err(ko),
        Err((ErrorKind::InvalidLength { byte: 0x83 }, Some(1)))
    );
    for t in [0x71u8, 0x72] {
        let mut script = vec![t, 0x82, 0x01, 0x00, 0x86, 0x81, 0xFD];
        script.extend([0; 0xFD]);
        let tree = parse_ber(&script, &BerOptions::EMV).unwrap();
        assert_eq!(tree.len(), 2);
    }
    let mut cmd = hex("86 82 01 00");
    cmd.extend([0; 256]);
    assert!(parse_ber(&cmd, &BerOptions::EMV).is_ok());
    // ISO/IEC 7816-4 and generic BER allow up to four.
    assert!(parse_ber(&long, &BerOptions::ISO_7816).is_ok());
    assert!(
        parse_ber(
            &long,
            &BerOptions::EMV.emv_length_limits(false).max_length_bytes(4)
        )
        .is_ok()
    );
}
