//! serde: tags as ISO/EMV hex (human-readable) or bytes (compact); records
//! as `{ tag, value, offset }`.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used)]

use serde_test::{Configure, Token, assert_de_tokens, assert_de_tokens_error, assert_tokens};
use utilify_tlv::ber::{self, Tag};
use utilify_tlv::fixed;

fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

#[test]
fn tag_tokens() {
    assert_tokens(&tag(0x9F02).readable(), &[Token::Str("9F02")]);
    assert_tokens(&tag(0x5A).compact(), &[Token::Bytes(&[0x5A])]);
    assert_tokens(
        &tag(0xDF8101).compact(),
        &[Token::Bytes(&[0xDF, 0x81, 0x01])],
    );
    // Other accepted forms.
    assert_de_tokens(&tag(0x9F02).readable(), &[Token::Str("9f02")]);
    assert_de_tokens(&tag(0x9F02).readable(), &[Token::U32(0x9F02)]);
    assert_de_tokens(&tag(0x9F02).readable(), &[Token::Bytes(&[0x9F, 0x02])]);
    assert_de_tokens(
        &tag(0x9F02).compact(),
        &[
            Token::Seq { len: Some(2) },
            Token::U8(0x9F),
            Token::U8(0x02),
            Token::SeqEnd,
        ],
    );
    // Malformed tags are rejected.
    assert_de_tokens_error::<serde_test::Readable<Tag>>(
        &[Token::Str("9F")],
        "invalid value: string \"9F\", expected a BER-TLV tag as hex (\"9F02\"), bytes or an integer",
    );
    assert_de_tokens_error::<serde_test::Compact<Tag>>(
        &[Token::Bytes(&[0x00])],
        "invalid value: byte array, expected a BER-TLV tag as hex (\"9F02\"), bytes or an integer",
    );
    assert_de_tokens_error::<serde_test::Readable<Tag>>(
        &[Token::I64(-1)],
        "invalid value: integer `-1`, expected a BER-TLV tag as hex (\"9F02\"), bytes or an integer",
    );
}

#[test]
fn record_tokens() {
    let rec = ber::Record::new(tag(0x5A), vec![1, 2]).with_offset(7);
    assert_tokens(
        &rec.clone().readable(),
        &[
            Token::Struct {
                name: "Record",
                len: 3,
            },
            Token::Str("tag"),
            Token::Str("5A"),
            Token::Str("value"),
            Token::Bytes(&[1, 2]),
            Token::Str("offset"),
            Token::U64(7),
            Token::StructEnd,
        ],
    );
    // Sequence form, offset optional; unknown fields ignored.
    assert_de_tokens(
        &ber::Record::new(tag(0x5A), vec![1, 2]).compact(),
        &[
            Token::Seq { len: Some(2) },
            Token::Bytes(&[0x5A]),
            Token::Bytes(&[1, 2]),
            Token::SeqEnd,
        ],
    );
    assert_de_tokens(
        &ber::Record::new(tag(0x5A), vec![]).readable(),
        &[
            Token::Map { len: None },
            Token::Str("note"),
            Token::Str("ignored"),
            Token::Str("value"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::Str("tag"),
            Token::Str("5A"),
            Token::MapEnd,
        ],
    );
    assert_de_tokens_error::<serde_test::Readable<ber::Record>>(
        &[
            Token::Map { len: None },
            Token::Str("tag"),
            Token::Str("5A"),
            Token::MapEnd,
        ],
        "missing field `value`",
    );
    assert_de_tokens_error::<serde_test::Readable<ber::Record>>(
        &[
            Token::Map { len: None },
            Token::Str("tag"),
            Token::Str("5A"),
            Token::Str("tag"),
        ],
        "duplicate field `tag`",
    );
    let rec = fixed::Record::new(258, vec![9]);
    assert_tokens(
        &rec.compact(),
        &[
            Token::Struct {
                name: "Record",
                len: 3,
            },
            Token::Str("tag"),
            Token::U64(258),
            Token::Str("value"),
            Token::Bytes(&[9]),
            Token::Str("offset"),
            Token::U64(0),
            Token::StructEnd,
        ],
    );
}

#[test]
fn json_round_trips() {
    let data = [0x70, 0x03, 0x5A, 0x01, 0x11, 0x9F, 0x36, 0x00];
    let recs: Vec<ber::Record> = ber::iter(&data, &ber::BerOptions::EMV)
        .map(|r| r.unwrap().into())
        .collect();
    let json = serde_json::to_string(&recs).unwrap();
    assert_eq!(
        json,
        r#"[{"tag":"70","value":[90,1,17],"offset":0},{"tag":"9F36","value":[],"offset":5}]"#
    );
    let back: Vec<ber::Record> = serde_json::from_str(&json).unwrap();
    assert_eq!(back, recs);
    let back: Vec<ber::Record<bytes::Bytes>> = serde_json::from_str(&json).unwrap();
    assert_eq!(&back[0].value[..], [0x5A, 0x01, 0x11]);
    assert!(serde_json::from_str::<Tag>(r#""1F""#).is_err());
    assert!(serde_json::from_str::<Tag>("4294967296").is_err());
    assert_eq!(serde_json::from_str::<Tag>("90").unwrap(), tag(90));
    let f: fixed::Record = serde_json::from_str(r#"{"tag":1,"value":[1,2,3]}"#).unwrap();
    assert_eq!(f, fixed::Record::new(1, vec![1, 2, 3]));
}

#[test]
fn ff_tag_record_fuzz_seed() {
    // fuzz/seeds/serde/ff-tag-oracle: FF tags are valid BER and EMV, and
    // rejected only by the ISO default.
    let rec: ber::Record = serde_json::from_str(r#"{"tag":"FF1F","value":[]}"#).unwrap();
    let bytes = rec.to_vec();
    assert!(ber::parse(&bytes, &ber::BerOptions::EMV).is_ok());
    assert!(
        ber::parse(
            &bytes,
            &ber::BerOptions::ISO_7816
                .allow_ff_tags(true)
                .padding(ber::Padding::Zero)
        )
        .is_ok()
    );
    assert!(
        ber::parse(&bytes, &ber::BerOptions::ISO_7816)
            .unwrap_err()
            .offset()
            .is_some()
    );
}
