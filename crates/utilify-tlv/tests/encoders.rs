//! Encoders validate options and limits before touching the destination,
//! and never produce output their own decoder rejects.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::ko;
use utilify_tlv::ErrorKind;
use utilify_tlv::ber::BerOptions;
#[cfg(feature = "std")]
use utilify_tlv::ber::Tag;
use utilify_tlv::fixed::{self, FixedOptions};
#[cfg(feature = "std")]
use utilify_tlv::io::{write_ber, write_fixed};

#[cfg(feature = "std")]
fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

#[cfg(feature = "std")]
#[test]
fn ber_writer_checks_before_writing() {
    let cases: [(Tag, &[u8], BerOptions, ErrorKind); 6] = [
        (
            tag(0x5A),
            b"hi",
            BerOptions::STRICT.max_value_len(1),
            ErrorKind::ValueLimit {
                length: 2,
                limit: 1,
            },
        ),
        (
            tag(0x5A),
            b"",
            BerOptions::STRICT.max_tag_len(0),
            ErrorKind::InvalidOptions("max_tag_len must be 1 to 4"),
        ),
        (
            tag(0x9F02),
            b"",
            BerOptions::STRICT,
            ErrorKind::NonMinimalTag,
        ),
        (
            tag(0xDF8101),
            b"",
            BerOptions::STRICT.max_tag_len(2),
            ErrorKind::TagTooLong { max: 2 },
        ),
        (
            tag(0xFF8101),
            b"",
            BerOptions::STRICT
                .allow_ff_tags(true)
                .padding(utilify_tlv::ber::Padding::ZeroAndFf),
            ErrorKind::InvalidTagByte { byte: 0xFF },
        ),
        (
            tag(0xFF8101),
            b"",
            BerOptions::STRICT,
            ErrorKind::InvalidTagByte { byte: 0xFF },
        ),
    ];
    for (t, v, opts, kind) in cases {
        let mut out = vec![0xEE];
        let err = write_ber(&mut out, t, v, &opts).unwrap_err();
        assert_eq!(err.kind(), kind, "{t}");
        assert_eq!(out, [0xEE]);
    }
    // Depth and nested objects of constructed values.
    let mut out = Vec::new();
    let err = write_ber(
        &mut out,
        tag(0x70),
        &[0x5A, 0x00],
        &BerOptions::STRICT.max_depth(1),
    )
    .unwrap_err();
    assert_eq!(ko(err), (ErrorKind::DepthLimit { limit: 1 }, Some(0)));
    let err = write_ber(&mut out, tag(0x70), &[0x5A, 0x05], &BerOptions::STRICT).unwrap_err();
    assert!(matches!(err.kind(), ErrorKind::TruncatedValue { .. }));
    let err = write_ber(&mut out, tag(0x70), &[], &BerOptions::STRICT.max_depth(0)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::DepthLimit { limit: 0 });
    assert!(out.is_empty());
    // EMV length limits: 256-byte values only for 71, 72, 86.
    let err = write_ber(&mut out, tag(0x5A), &[0; 256], &BerOptions::EMV).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidLength { byte: 0x82 });
    write_ber(&mut out, tag(0x86), &[0; 256], &BerOptions::EMV).unwrap();
    // Unchecked when parse_constructed is off.
    write_ber(
        &mut out,
        tag(0x70),
        &[0x5A, 0x05],
        &BerOptions::STRICT.parse_constructed(false),
    )
    .unwrap();
}

#[test]
fn fixed_encoders_check_value_limit() {
    let opts = FixedOptions::new(1, 1).max_value_len(1);
    let err = fixed::encode([(1, &b"hi"[..])], &opts).unwrap_err();
    assert_eq!(
        ko(err),
        (
            ErrorKind::ValueLimit {
                length: 2,
                limit: 1
            },
            None
        )
    );
    assert!(fixed::encode_header(1, 2, &opts).is_err());
    let mut out = vec![1];
    #[cfg(feature = "std")]
    assert!(write_fixed(&mut out, 1, b"hi", &opts).is_err());
    assert!(fixed::encode_into([(1, &b"h"[..]), (2, &b"hi"[..])], &opts, &mut out).is_err());
    assert_eq!(out, [1]);
    #[cfg(feature = "std")]
    assert!(write_fixed(&mut out, 1, b"", &FixedOptions::new(1, 0)).is_err());
    // Invalid options are reported even with no records.
    assert!(matches!(
        fixed::encode([], &FixedOptions::new(1, 0)).map_err(ko),
        Err((ErrorKind::InvalidOptions(_), None))
    ));
    assert_eq!(out, [1]);
}

#[test]
fn fixed_options_edge_cases() {
    // Field widths are checked; header_len never overflows.
    let o = FixedOptions::new(usize::MAX, usize::MAX);
    assert_eq!(o.header_len(), usize::MAX);
    assert!(o.validate().is_err());
    let mut it = fixed::iter(&[], &FixedOptions::new(1, 0));
    assert!(matches!(
        it.next().map(|r| r.map_err(ko)),
        Some(Err((ErrorKind::InvalidOptions(_), None)))
    ));
    assert!(it.next().is_none());
    assert!(
        utilify_tlv::ber::iter(&[], &BerOptions::STRICT.max_tag_len(9))
            .next()
            .unwrap()
            .is_err()
    );
}

#[cfg(feature = "tokio-util")]
mod codec {
    use super::*;
    use bytes::BytesMut;
    use proptest::prelude::*;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_tlv::ber::Padding;
    use utilify_tlv::codec::{BerCodec, FixedCodec};

    #[test]
    fn codecs_check_before_writing() {
        let mut dst = BytesMut::from(&[0xEE][..]);
        let mut c = BerCodec::new(&BerOptions::STRICT.max_value_len(0));
        assert!(c.encode((tag(0x5A), b"hi"), &mut dst).is_err());
        let mut c = BerCodec::new(&BerOptions::STRICT.max_tag_len(0));
        assert!(c.encode((tag(0x5A), b""), &mut dst).is_err());
        let mut c = BerCodec::new(&BerOptions::STRICT);
        assert!(c.encode((tag(0x9F02), b""), &mut dst).is_err());
        let mut c = FixedCodec::new(&FixedOptions::new(1, 1).max_value_len(0));
        assert!(c.encode((1u64, b"hi"), &mut dst).is_err());
        assert_eq!(&dst[..], [0xEE]);
    }

    fn opts() -> impl Strategy<Value = BerOptions> {
        (
            0usize..4,
            1usize..=4,
            1usize..=3,
            any::<bool>(),
            prop_oneof![
                Just(Padding::None),
                Just(Padding::Zero),
                Just(Padding::ZeroAndFf)
            ],
            any::<bool>(),
            any::<bool>(),
            0usize..300,
        )
            .prop_map(|(d, t, l, mt, p, ff, emv, mv)| {
                BerOptions::STRICT
                    .max_depth(d)
                    .max_tag_len(t)
                    .max_length_bytes(l)
                    .require_minimal_tag(mt)
                    .padding(p)
                    .allow_ff_tags(ff)
                    .emv_length_limits(emv)
                    .max_value_len(mv)
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2048))]

        /// Whatever the encoder accepts, the decoder with the same options
        /// decodes back to the same record.
        #[test]
        fn ber_encoder_output_decodes(
            raw in prop_oneof![any::<u8>().prop_map(u32::from), any::<u16>().prop_map(u32::from), 0u32..0x100_0000],
            value in prop::collection::vec(any::<u8>(), 0..300),
            opts in opts(),
            frame in prop_oneof![Just(usize::MAX), 0usize..320],
        ) {
            let Some(t) = Tag::from_raw(raw) else { return Ok(()) };
            let mut c = BerCodec::new(&opts).max_frame_len(frame);
            let mut dst = BytesMut::new();
            match c.encode((t, &value[..]), &mut dst) {
                Ok(()) => {
                    let rec = c.decode_eof(&mut dst).unwrap().unwrap();
                    prop_assert_eq!((rec.tag, &rec.value[..]), (t, &value[..]));
                    prop_assert!(dst.is_empty());
                }
                Err(_) => prop_assert!(dst.is_empty()),
            }
        }

        #[test]
        fn fixed_encoder_output_decodes(
            tag in any::<u64>(),
            value in prop::collection::vec(any::<u8>(), 0..300),
            ts in 0usize..=3,
            ls in 1usize..=2,
            incl in any::<bool>(),
            ber_length in any::<bool>(),
            mv in 0usize..300,
        ) {
            let encoding = if ber_length {
                fixed::LengthEncoding::Ber
            } else {
                fixed::LengthEncoding::Fixed
            };
            let opts = FixedOptions::new(ts, ls)
                .length_includes_header(incl && !ber_length)
                .length_encoding(encoding)
                .require_minimal_length(true)
                .max_value_len(mv);
            let mut c = FixedCodec::new(&opts);
            let mut dst = BytesMut::new();
            if c.encode((tag, &value[..]), &mut dst).is_ok() {
                let rec = c.decode_eof(&mut dst).unwrap().unwrap();
                prop_assert_eq!((rec.tag, &rec.value[..]), (tag, &value[..]));
            } else {
                prop_assert!(dst.is_empty());
            }
        }
    }
}
