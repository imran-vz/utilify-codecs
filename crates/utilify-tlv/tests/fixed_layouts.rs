//! Fixed-size TLV layouts beyond 1-8 byte fields: length-value records (no
//! tag), a fixed-size tag with a BER length (ITU-T X.690 §8.1.3, ISO/IEC
//! 7816-4 §5.2.2.2), and fields wider than 8 bytes. `parse_fixed`
//! cross-checks every case against the stream reader fed one byte at a time.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::{hex, ko, parse_fixed};
use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding, MAX_FIELD_SIZE};
use utilify_tlv::{ErrorKind, Field};

fn err(input: &str, opts: &FixedOptions) -> (ErrorKind, Option<u64>) {
    ko(parse_fixed(&hex(input), opts).map(|_| ()).unwrap_err())
}

fn summary(input: &[u8], opts: &FixedOptions) -> Vec<(u64, usize, usize, Vec<u8>)> {
    parse_fixed(input, opts)
        .unwrap()
        .iter()
        .map(|r| (r.tag(), r.offset(), r.header_len(), r.value().to_vec()))
        .collect()
}

// ---- Length-value records (tag size 0) -------------------------------------

#[test]
fn length_value_records() {
    let lv = FixedOptions::new(0, 2);
    assert_eq!(lv.header_len(), 2);
    let data = hex("00 02 AA BB 00 00 00 01 CC");
    assert_eq!(
        summary(&data, &lv),
        [
            (0, 0, 2, vec![0xAA, 0xBB]),
            (0, 4, 2, vec![]),
            (0, 6, 2, vec![0xCC])
        ]
    );
    let recs = parse_fixed(&data, &lv).unwrap();
    assert!(recs[0].tag_bytes().is_empty());
    assert_eq!(
        fixed::encode(recs.iter().map(|r| (r.tag(), r.value())), &lv).unwrap(),
        data
    );
    assert!(parse_fixed(&[], &lv).unwrap().is_empty());
    assert_eq!(
        err("00", &lv),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(1)
        )
    );
    assert_eq!(
        err("03 AA", &FixedOptions::new(0, 1)),
        (
            ErrorKind::TruncatedValue {
                length: 3,
                available: 1
            },
            Some(0)
        )
    );
    // There is no tag field, so only tag 0 can be encoded.
    assert_eq!(
        fixed::encode([(1, &b"x"[..])], &lv).map_err(ko),
        Err((ErrorKind::TagOutOfRange { tag: 1 }, None))
    );
    // Length counting the (length-only) header.
    let incl = FixedOptions::new(0, 1).length_includes_header(true);
    assert_eq!(summary(&hex("03 AA BB 01"), &incl).len(), 2);
    assert_eq!(
        err("00", &incl),
        (
            ErrorKind::LengthTooSmall {
                length: 0,
                header: 1
            },
            Some(0)
        )
    );
}

// ---- Fixed-size tag, BER length -------------------------------------------

#[test]
fn ber_length_after_fixed_tag() {
    let opts = FixedOptions::new(2, 4).length_encoding(LengthEncoding::Ber);
    assert_eq!(opts.header_len(), 2 + 1 + 4);
    // ISO/IEC 7816-4 §5.2.2.2 length forms: `00`-`7F`, `81 xx`, `82 xx xx`.
    let mut data = hex("01 02 03 AA BB CC  01 03 81 80");
    data.extend_from_slice(&[0x11; 0x80]);
    data.extend_from_slice(&hex("01 04 82 01 00"));
    data.extend_from_slice(&[0x22; 0x100]);
    let recs = summary(&data, &opts);
    let shape: Vec<_> = recs
        .iter()
        .map(|(t, o, h, v)| (*t, *o, *h, v.len()))
        .collect();
    assert_eq!(
        shape,
        [
            (0x0102, 0, 3, 3),
            (0x0103, 6, 4, 0x80),
            (0x0104, 6 + 4 + 0x80, 5, 0x100)
        ]
    );
    let again = fixed::encode(recs.iter().map(|r| (r.0, &r.3[..])), &opts).unwrap();
    assert_eq!(again, data);
    assert_eq!(
        &*fixed::encode_header(0x0A0B, 0x1_0000, &opts).unwrap(),
        hex("0A 0B 83 01 00 00")
    );
    // The byte order applies to the tag only.
    let le = opts.endian(Endian::Little);
    assert_eq!(summary(&hex("02 01 01 AA"), &le)[0].0, 0x0102);
    assert_eq!(
        &*fixed::encode_header(0x0102, 0x80, &le).unwrap(),
        hex("02 01 81 80")
    );
}

#[test]
fn ber_length_after_fixed_tag_errors() {
    let opts = FixedOptions::new(1, 2).length_encoding(LengthEncoding::Ber);
    // X.690 §8.1.3.6: the indefinite form is not a definite length.
    assert_eq!(
        err("01 80 00 00", &opts),
        (ErrorKind::IndefiniteLength, Some(1))
    );
    // X.690 §8.1.3.5 c: `FF` is reserved.
    assert_eq!(
        err("05 01 AA 01 FF", &opts),
        (ErrorKind::InvalidLength { byte: 0xFF }, Some(4))
    );
    // More subsequent bytes than `length_size`.
    assert_eq!(
        err("01 83 00 00 01 AA", &opts),
        (ErrorKind::InvalidLength { byte: 0x83 }, Some(1))
    );
    assert_eq!(
        err("01 82 01", &opts),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(3)
        )
    );
    assert_eq!(
        err("01", &opts),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(1)
        )
    );
    assert_eq!(
        err("01 82 00 05 AA", &opts),
        (
            ErrorKind::TruncatedValue {
                length: 5,
                available: 1
            },
            Some(0)
        )
    );
    // Non-minimal long forms are BER; DER-style minimality is opt-in.
    assert_eq!(summary(&hex("01 82 00 01 AA"), &opts)[0].3, [0xAA]);
    let minimal = opts.require_minimal_length(true);
    assert_eq!(
        err("01 82 00 01 AA", &minimal),
        (ErrorKind::NonMinimalLength, Some(1))
    );
    assert_eq!(
        err("01 81 05 AA AA AA AA AA", &minimal),
        (ErrorKind::NonMinimalLength, Some(1))
    );
    assert_eq!(
        err("01 81 05 AA", &opts.max_value_len(4)),
        (
            ErrorKind::ValueLimit {
                length: 5,
                limit: 4
            },
            Some(0)
        )
    );
    // Encoding: too long for `length_size` subsequent bytes.
    let one = FixedOptions::new(1, 1).length_encoding(LengthEncoding::Ber);
    assert!(fixed::encode([(1, &[0u8; 255][..])], &one).is_ok());
    assert_eq!(
        fixed::encode([(1, &[0u8; 256][..])], &one).map_err(ko),
        Err((ErrorKind::ValueTooLong { length: 256 }, None))
    );
    // A BER length cannot count its own header.
    let incl = opts.length_includes_header(true);
    assert!(matches!(
        incl.validate().map_err(ko),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
    assert!(matches!(
        fixed::encode_header(1, 1, &incl).map_err(ko),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
}

// ---- Fields wider than 8 bytes ---------------------------------------------

#[test]
fn wide_fields() {
    // A 16-byte tag and a 12-byte length, big endian: leading zero bytes.
    let opts = FixedOptions::new(16, 12);
    let mut data = vec![0u8; 15];
    data.push(0x07);
    data.extend_from_slice(&[0u8; 11]);
    data.extend_from_slice(&[0x02, 0xAA, 0xBB]);
    assert_eq!(summary(&data, &opts), [(7, 0, 28, vec![0xAA, 0xBB])]);
    assert_eq!(
        fixed::encode([(7, &[0xAA, 0xBB][..])], &opts).unwrap(),
        data
    );
    let h = fixed::encode_header(u64::MAX, 0, &opts).unwrap();
    assert_eq!(&h[..8], [0; 8]);
    assert_eq!(&h[8..16], [0xFF; 8]);

    // Little endian: the zero bytes come last.
    let le = opts.endian(Endian::Little);
    let mut data = vec![0x07];
    data.extend_from_slice(&[0u8; 15]);
    data.push(0x01);
    data.extend_from_slice(&[0u8; 11]);
    data.push(0xCC);
    assert_eq!(summary(&data, &le), [(7, 0, 28, vec![0xCC])]);
    assert_eq!(fixed::encode([(7, &[0xCC][..])], &le).unwrap(), data);

    // Values that do not fit in u64 are typed errors at the field.
    let mut tag9 = vec![0x01];
    tag9.extend_from_slice(&[0u8; 8]);
    tag9.push(0);
    let nine = FixedOptions::new(9, 1);
    assert_eq!(
        ko(parse_fixed(&tag9, &nine).unwrap_err()),
        (ErrorKind::TagOverflow, Some(0))
    );
    assert_eq!(summary(&tag9, &nine.endian(Endian::Little))[0].0, 1);
    let len9 = hex("05 01 00 00 00 00 00 00 00 00");
    assert_eq!(
        ko(parse_fixed(&len9, &FixedOptions::new(1, 9)).unwrap_err()),
        (ErrorKind::LengthOverflow, Some(1))
    );
    // u64::MAX fits in a wide field, then meets the value limit.
    let max = hex("05 00 FF FF FF FF FF FF FF FF");
    assert_eq!(
        ko(parse_fixed(&max, &FixedOptions::new(1, 9)).unwrap_err()),
        (
            ErrorKind::ValueLimit {
                length: u64::MAX,
                limit: utilify_tlv::ber::DEFAULT_MAX_VALUE_LEN
            },
            Some(0)
        )
    );

    // Long-form BER lengths with more than 8 subsequent bytes.
    let ber12 = FixedOptions::new(1, 12).length_encoding(LengthEncoding::Ber);
    let mut ok = hex("01 8C");
    ok.extend_from_slice(&[0u8; 11]);
    ok.extend_from_slice(&[0x01, 0xAA]);
    assert_eq!(summary(&ok, &ber12), [(1, 0, 14, vec![0xAA])]);
    let mut over = hex("01 8C 01");
    over.extend_from_slice(&[0u8; 11]);
    assert_eq!(
        ko(parse_fixed(&over, &ber12).unwrap_err()),
        (ErrorKind::LengthOverflow, Some(1))
    );

    // BER lengths with up to 126 subsequent bytes (X.690 §8.1.3.5), after
    // the widest tag: a 159-byte header, read byte by byte by `parse_fixed`.
    let ber126 = FixedOptions::new(MAX_FIELD_SIZE, utilify_tlv::ber::MAX_LENGTH_BYTES)
        .length_encoding(LengthEncoding::Ber);
    assert!(ber126.validate().is_ok());
    assert_eq!(ber126.header_len(), 159);
    let mut ok = vec![0u8; MAX_FIELD_SIZE - 1];
    ok.push(7);
    ok.push(0xFE);
    ok.extend_from_slice(&[0u8; 125]);
    ok.extend_from_slice(&[0x01, 0xAA]);
    assert_eq!(summary(&ok, &ber126), [(7, 0, 159, vec![0xAA])]);
    assert_eq!(
        ko(parse_fixed(&ok, &ber126.require_minimal_length(true)).unwrap_err()),
        (ErrorKind::NonMinimalLength, Some(32))
    );
    // Encoders write the minimal form, whatever the maximum.
    assert_eq!(
        fixed::encode_header(7, 1, &ber126).unwrap().len(),
        MAX_FIELD_SIZE + 1
    );
    for bad in [
        ber126.length_size(utilify_tlv::ber::MAX_LENGTH_BYTES + 1),
        ber126.length_size(0),
    ] {
        assert!(matches!(
            bad.validate().map_err(ko),
            Err((ErrorKind::InvalidOptions(_), None))
        ));
    }

    // Widths up to MAX_FIELD_SIZE (fixed-size length fields stay capped).
    let widest = FixedOptions::new(MAX_FIELD_SIZE, MAX_FIELD_SIZE);
    assert!(widest.validate().is_ok());
    assert_eq!(fixed::encode_header(1, 1, &widest).unwrap().len(), 64);
    for bad in [
        FixedOptions::new(MAX_FIELD_SIZE + 1, 1),
        FixedOptions::new(1, MAX_FIELD_SIZE + 1),
        FixedOptions::new(1, 0),
    ] {
        assert!(matches!(
            bad.validate().map_err(ko),
            Err((ErrorKind::InvalidOptions(_), None))
        ));
    }
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_with_new_layouts() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_tlv::codec::FixedCodec;

    for opts in [
        FixedOptions::new(0, 1),
        FixedOptions::new(2, 2).length_encoding(LengthEncoding::Ber),
        FixedOptions::new(10, 9).endian(Endian::Little),
    ] {
        let mut codec = FixedCodec::new(&opts);
        let mut buf = BytesMut::new();
        let tag = if opts.tag_size == 0 { 0 } else { 0x0102 };
        codec.encode((tag, vec![0x5A; 200]), &mut buf).unwrap();
        codec.encode((tag, Vec::new()), &mut buf).unwrap();
        let encoded = buf.to_vec();
        // Byte by byte: no record until the whole header and value arrived.
        let mut feed = BytesMut::new();
        let mut out = Vec::new();
        for &b in &encoded {
            feed.extend_from_slice(&[b]);
            while let Some(rec) = codec.decode(&mut feed).unwrap() {
                out.push((rec.tag, rec.value.len(), rec.offset));
            }
        }
        let hl = encoded.len()
            - 200
            - opts.tag_size
            - if opts.length_encoding == LengthEncoding::Ber {
                1
            } else {
                opts.length_size
            };
        assert_eq!(out, [(tag, 200, 0), (tag, 0, (hl + 200) as u64)]);
        assert!(codec.decode_eof(&mut feed).unwrap().is_none());
    }
    // Truncated BER length at end of stream.
    let mut codec = FixedCodec::new(&FixedOptions::new(1, 2).length_encoding(LengthEncoding::Ber));
    let mut buf = BytesMut::from(&[0x01, 0x82, 0x01][..]);
    assert_eq!(
        ko(codec.decode_eof(&mut buf).unwrap_err()),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(3)
        )
    );
}
