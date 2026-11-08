//! `std::io` readers and writers, and the `tokio-util` codecs, against the
//! slice parsers.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::{OneByte, hex, ko};
use std::io::{self, Cursor, Read};
use utilify_tlv::ber::{self, BerOptions, Tag};
use utilify_tlv::fixed::{self, FixedOptions};
use utilify_tlv::io::{BerReader, FixedReader, write_ber, write_fixed};
use utilify_tlv::{ErrorKind, Field};

fn tag(raw: u32) -> Tag {
    Tag::from_raw(raw).unwrap()
}

#[test]
fn reader_leaves_inner_reader_after_the_record() {
    let data = hex("5A 01 11 9F 36 02 00 01 FF FF");
    let mut reader = BerReader::new(Cursor::new(&data), &BerOptions::EMV);
    let rec = reader.read_record().unwrap().unwrap();
    assert_eq!(
        (rec.tag, rec.value.as_slice(), rec.offset),
        (tag(0x5A), &[0x11][..], 0)
    );
    assert_eq!(reader.position(), 3);
    assert_eq!(reader.get_ref().position(), 3);
    let rec = reader.read_record().unwrap().unwrap();
    assert_eq!((rec.tag, rec.offset), (tag(0x9F36), 3));
    // Hand the rest of the stream to something else.
    let mut inner = reader.into_inner();
    let mut rest = Vec::new();
    inner.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, [0xFF, 0xFF]);
}

#[test]
fn padding_between_and_after_records() {
    let data = hex("00 FF 5A 00 00 00 FF 9F 1F 00 FF");
    let recs: Vec<_> = BerReader::new(&data[..], &BerOptions::ISO_7816)
        .map(|r| r.unwrap())
        .collect();
    let tags: Vec<_> = recs.iter().map(|r| (r.tag, r.offset)).collect();
    assert_eq!(tags, [(tag(0x5A), 2), (tag(0x9F1F), 7)]);
    // Padding inside templates follows padding_in_constructed.
    let data = hex("70 04 00 5A 00 00");
    assert!(
        BerReader::new(&data[..], &BerOptions::EMV)
            .read_record()
            .is_ok()
    );
    let err = BerReader::new(&data[..], &BerOptions::ISO_7816)
        .read_record()
        .unwrap_err();
    assert_eq!(ko(err), (ErrorKind::ReservedTag, Some(2)));
}

#[test]
fn errors_are_positioned_and_final() {
    // A good record, then one whose child is truncated.
    let data = hex("5A 01 11 70 03 5A 02 11");
    let mut reader = BerReader::new(&data[..], &BerOptions::EMV);
    assert!(reader.read_record().unwrap().is_some());
    let err = reader.read_record().unwrap_err();
    let want = (
        ErrorKind::TruncatedValue {
            length: 2,
            available: 1,
        },
        Some(5),
    );
    assert_eq!(ko(err.clone()), want);
    assert_eq!(
        err.to_string(),
        "object has length 2 but only 1 bytes are available at offset 5"
    );
    // Final: the same error again, and the iterator ends.
    assert_eq!(ko(reader.read_record().unwrap_err()), want);
    assert!(reader.next().is_none());
    // End of stream inside a header and inside a value.
    for (data, want) in [
        (
            "9F",
            (ErrorKind::UnexpectedEnd { field: Field::Tag }, Some(1)),
        ),
        (
            "5A 81",
            (
                ErrorKind::UnexpectedEnd {
                    field: Field::Length,
                },
                Some(2),
            ),
        ),
        (
            "5A 05 01",
            (
                ErrorKind::TruncatedValue {
                    length: 5,
                    available: 1,
                },
                Some(0),
            ),
        ),
    ] {
        let data = hex(data);
        let mut it = BerReader::new(&data[..], &BerOptions::EMV);
        assert_eq!(ko(it.next().unwrap().unwrap_err()), want);
        assert!(it.next().is_none());
    }
    // Invalid options are reported once by the iterator.
    let mut it = BerReader::new(&[][..], &BerOptions::STRICT.max_tag_len(0));
    assert!(matches!(
        it.next().map(|r| r.map_err(ko)),
        Some(Err((ErrorKind::InvalidOptions(_), None)))
    ));
    assert!(it.next().is_none());
}

#[test]
fn value_limit_is_checked_before_reading() {
    // 84 7F FF FF FF announces 2 GiB; only the header is read.
    let data = hex("04 84 7F FF FF FF 00 00 00");
    let mut reader = BerReader::new(Cursor::new(&data), &BerOptions::STRICT);
    let err = reader.read_record().unwrap_err();
    assert!(matches!(
        err.kind(),
        ErrorKind::ValueLimit {
            length: 0x7FFF_FFFF,
            ..
        }
    ));
    assert_eq!(reader.get_ref().position(), 6);
    // Within the limit but truncated: memory follows what was received.
    let opts = BerOptions::STRICT.max_value_len(usize::MAX);
    let err = BerReader::new(&data[..], &opts).read_record().unwrap_err();
    assert_eq!(
        ko(err),
        (
            ErrorKind::TruncatedValue {
                length: 0x7FFF_FFFF,
                available: 3
            },
            Some(0)
        )
    );
    let data = hex("01 05 AA");
    let err = FixedReader::new(&data[..], &FixedOptions::new(1, 1).max_value_len(4))
        .read_record()
        .unwrap_err();
    assert!(matches!(
        err.kind(),
        ErrorKind::ValueLimit {
            length: 5,
            limit: 4
        }
    ));
}

/// A reader that fails with `Interrupted` and `WouldBlock` before every
/// successful read.
struct Flaky<'a> {
    data: &'a [u8],
    step: u8,
}

impl Read for Flaky<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.step = (self.step + 1) % 3;
        match self.step {
            1 => Err(io::ErrorKind::Interrupted.into()),
            2 => Err(io::ErrorKind::WouldBlock.into()),
            _ => {
                let n = buf.len().min(self.data.len()).min(2);
                buf[..n].copy_from_slice(&self.data[..n]);
                self.data = &self.data[n..];
                Ok(n)
            }
        }
    }
}

#[test]
fn reader_resumes_after_io_errors() {
    let mut data = Vec::new();
    write_ber(
        &mut data,
        tag(0x70),
        &hex("5A 03 01 02 03"),
        &BerOptions::EMV,
    )
    .unwrap();
    write_ber(&mut data, tag(0x9F02), &[0; 6], &BerOptions::EMV).unwrap();
    let mut reader = BerReader::new(
        Flaky {
            data: &data,
            step: 0,
        },
        &BerOptions::EMV,
    );
    let mut recs = Vec::new();
    let mut would_block = 0;
    loop {
        match reader.read_record() {
            Ok(Some(rec)) => recs.push(rec),
            Ok(None) => break,
            Err(e) => {
                assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::WouldBlock));
                assert!(e.io_error().is_some());
                assert!(std::error::Error::source(&e).is_some());
                would_block += 1;
            }
        }
    }
    assert!(would_block > 5);
    let mut again = Vec::new();
    for r in &recs {
        r.encode_into(&mut again);
    }
    assert_eq!(again, data);
}

#[test]
fn fixed_reader_and_writer() {
    let opts = FixedOptions::new(2, 2).length_includes_header(true);
    let mut data = Vec::new();
    write_fixed(&mut data, 0x0102, b"abc", &opts).unwrap();
    write_fixed(&mut data, 7, b"", &opts).unwrap();
    assert_eq!(data, hex("01 02 00 07 61 62 63 00 07 00 04"));
    let recs: Vec<_> = FixedReader::new(OneByte(&data), &opts)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        recs,
        [
            fixed::Record::new(0x0102, b"abc".to_vec()),
            fixed::Record::new(7, vec![]).with_offset(7)
        ]
    );
    assert_eq!(recs[0].to_vec(&opts).unwrap(), data[..7]);
    let err = write_fixed(Vec::new(), 0x1_0000, b"", &opts).unwrap_err();
    assert_eq!(ko(err), (ErrorKind::TagOutOfRange { tag: 0x1_0000 }, None));
    // Truncated header and value at end of stream.
    let err = FixedReader::new(&data[..9], &opts)
        .nth(1)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        ko(err),
        (
            ErrorKind::UnexpectedEnd {
                field: Field::Length
            },
            Some(9)
        )
    );
    let err = FixedReader::new(&data[..5], &opts)
        .next()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        ko(err),
        (
            ErrorKind::TruncatedValue {
                length: 7,
                available: 1
            },
            Some(0)
        )
    );
}

#[test]
fn io_error_conversions() {
    let err = BerReader::new(&hex("5A 05")[..], &BerOptions::STRICT)
        .read_record()
        .unwrap_err();
    let io_err = io::Error::from(err.clone());
    assert_eq!(io_err.kind(), io::ErrorKind::UnexpectedEof);
    let inner = io_err
        .get_ref()
        .unwrap()
        .downcast_ref::<utilify_tlv::Error>()
        .unwrap();
    assert_eq!(inner, &err);
    let err = ber::parse(&hex("30 80"), &BerOptions::STRICT).unwrap_err();
    assert_eq!(io::Error::from(err).kind(), io::ErrorKind::InvalidData);
    let err = utilify_tlv::Error::from(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
    assert_eq!(err.kind(), ErrorKind::Io(io::ErrorKind::BrokenPipe));
    assert_eq!(err.offset(), None);
    assert_eq!(err.to_string(), "I/O error: gone");
    assert_eq!(io::Error::from(err).kind(), io::ErrorKind::BrokenPipe);
}

#[cfg(feature = "tokio-util")]
mod codec {
    use super::*;
    use bytes::BytesMut;
    use proptest::prelude::*;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_tlv::ber::{Padding, Record};
    use utilify_tlv::codec::{BerCodec, FixedCodec};

    /// Feeds `data` to a decoder in the given chunk sizes, as `FramedRead`
    /// would, collecting records up to the first error.
    fn run<D: Decoder>(
        codec: &mut D,
        data: &[u8],
        chunks: &[usize],
    ) -> Result<Vec<D::Item>, D::Error> {
        let mut buf = BytesMut::new();
        let mut out = Vec::new();
        let mut rest = data;
        let mut i = 0;
        loop {
            while let Some(r) = codec.decode(&mut buf)? {
                out.push(r);
            }
            if rest.is_empty() {
                break;
            }
            let n = chunks[i % chunks.len()].clamp(1, rest.len());
            i += 1;
            buf.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
        }
        while let Some(r) = codec.decode_eof(&mut buf)? {
            out.push(r);
        }
        Ok(out)
    }

    fn ber_codec(
        data: &[u8],
        chunks: &[usize],
        opts: &BerOptions,
    ) -> Result<Vec<Record>, utilify_tlv::Error> {
        // The codec's own frame limit is not part of `ber::parse`.
        run(
            &mut BerCodec::new(opts).max_frame_len(usize::MAX),
            data,
            chunks,
        )
        .map(|v| v.into_iter().map(|r| r.map_value(|b| b.to_vec())).collect())
    }

    fn fixed_codec(
        data: &[u8],
        chunks: &[usize],
        opts: &FixedOptions,
    ) -> Result<Vec<fixed::Record>, utilify_tlv::Error> {
        run(&mut FixedCodec::new(opts), data, chunks)
            .map(|v| v.into_iter().map(|r| r.map_value(|b| b.to_vec())).collect())
    }

    #[test]
    fn codec_matches_parser_on_vectors() {
        for (data, opts) in [
            (
                "00 FF 5A 01 11 00 00 FF 9F 1F 00 FF 00",
                BerOptions::ISO_7816,
            ),
            ("70 05 00 5A 01 11 00 00", BerOptions::EMV),
            ("70 04 5A 03 11 22 33", BerOptions::EMV),
            ("5A 82 01", BerOptions::EMV),
            ("9F", BerOptions::EMV),
            ("04 84 7F FF FF FF", BerOptions::STRICT),
            ("9F 02 01 00", BerOptions::STRICT),
        ] {
            let data = hex(data);
            let want = ber::parse(&data, &opts).map(|t| common::root_records(&t));
            for chunk in [1, 2, 3, 100] {
                assert_eq!(ber_codec(&data, &[chunk], &opts), want, "{data:02X?}");
            }
        }
        // The largest header (X.690 §8.1.3.5): a 4-byte tag and `FE` + 126
        // bytes, 131 bytes in all.
        let opts = BerOptions::STRICT
            .max_tag_len(4)
            .max_length_bytes(ber::MAX_LENGTH_BYTES);
        let mut data = hex("DF 81 81 01 FE");
        data.extend(std::iter::repeat_n(0, 125));
        data.extend([0x01, 0xAA]);
        let want = ber::parse(&data, &opts).map(|t| common::root_records(&t));
        assert_eq!(want.as_ref().map(Vec::len), Ok(1));
        for chunk in [1, 2, 3, 100] {
            assert_eq!(ber_codec(&data, &[chunk], &opts), want);
        }
    }

    #[test]
    fn codec_encodes() {
        let mut codec = BerCodec::default();
        let mut buf = BytesMut::new();
        codec.encode((tag(0x5A), [1u8, 2]), &mut buf).unwrap();
        codec
            .encode(Record::new(tag(0x70), vec![0x5A, 0x00]), &mut buf)
            .unwrap();
        assert_eq!(&buf[..], hex("5A 02 01 02 70 02 5A 00"));
        let rec = codec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(
            (rec.tag, &rec.value[..], codec.position()),
            (tag(0x5A), &[1, 2][..], 4)
        );
        assert_eq!(codec.options(), &BerOptions::STRICT);

        let opts = FixedOptions::new(1, 2);
        let mut codec = FixedCodec::new(&opts);
        let mut buf = BytesMut::new();
        codec.encode((9u64, b"hi"), &mut buf).unwrap();
        codec
            .encode(fixed::Record::new(1, &b""[..]), &mut buf)
            .unwrap();
        assert_eq!(&buf[..], [9, 0, 2, b'h', b'i', 1, 0, 0]);
        assert!(codec.encode((256u64, b""), &mut buf).is_err());
        assert_eq!(codec.options(), &opts);
        assert_eq!(FixedCodec::default().options(), &FixedOptions::default());
    }

    fn any_ber_options() -> impl Strategy<Value = BerOptions> {
        (
            0usize..6,
            1usize..=4,
            prop_oneof![1usize..=9, Just(utilify_tlv::ber::MAX_LENGTH_BYTES)],
            any::<bool>(),
            any::<bool>(),
            prop_oneof![
                Just(Padding::None),
                Just(Padding::Zero),
                Just(Padding::ZeroAndFf)
            ],
            any::<bool>(),
            any::<bool>(),
            prop_oneof![Just(usize::MAX), 0usize..64],
        )
            .prop_map(|(d, t, l, mt, ml, p, pc, pic, mv)| {
                BerOptions::default()
                    .max_depth(d)
                    .max_tag_len(t)
                    .max_length_bytes(l)
                    .require_minimal_tag(mt)
                    .require_minimal_length(ml)
                    .padding(p)
                    .parse_constructed(pc)
                    .padding_in_constructed(pic)
                    .max_value_len(mv)
            })
    }

    /// Mostly well-formed BER-TLV with random corruption.
    fn ber_bytes() -> impl Strategy<Value = Vec<u8>> {
        let obj = (
            prop::sample::select(vec![0x5Au8, 0x70, 0x9F, 0xBF, 0x00, 0xFF, 0x04, 0xA5]),
            prop::collection::vec(any::<u8>(), 0..20),
        )
            .prop_map(|(t, v)| {
                let mut out = vec![t];
                if t & 0x1F == 0x1F {
                    out.push(0x1F + (v.len() as u8));
                }
                out.push(v.len() as u8);
                out.extend(v);
                out
            });
        prop_oneof![
            prop::collection::vec(any::<u8>(), 0..64),
            prop::collection::vec(obj, 0..6).prop_map(|v| v.concat()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1024))]

        #[test]
        fn ber_codec_and_reader_agree_with_parse(
            data in ber_bytes(),
            chunks in prop::collection::vec(1usize..8, 1..8),
            opts in any_ber_options(),
        ) {
            let want = ber::parse(&data, &opts).map(|t| common::root_records(&t));
            prop_assert_eq!(&ber_codec(&data, &chunks, &opts), &want);
            prop_assert_eq!(&common::read_stream(&data, &opts), &want);
        }

        #[test]
        fn fixed_codec_and_reader_agree_with_parse(
            data in prop::collection::vec(any::<u8>(), 0..64),
            chunks in prop::collection::vec(1usize..8, 1..8),
            ts in 0usize..=3,
            ls in 1usize..=3,
            incl in any::<bool>(),
            ber_length in any::<bool>(),
            minimal in any::<bool>(),
            mv in prop_oneof![Just(usize::MAX), 0usize..64],
        ) {
            let encoding = if ber_length {
                fixed::LengthEncoding::Ber
            } else {
                fixed::LengthEncoding::Fixed
            };
            let opts = FixedOptions::new(ts, ls)
                .length_includes_header(incl && !ber_length)
                .length_encoding(encoding)
                .require_minimal_length(minimal)
                .max_value_len(mv);
            let want: Result<Vec<fixed::Record>, _> = fixed::parse(&data, &opts)
                .map(|v| v.iter().map(|t| t.to_record()).collect());
            prop_assert_eq!(&fixed_codec(&data, &chunks, &opts), &want);
            prop_assert_eq!(&common::read_fixed_stream(&data, &opts), &want);
        }
    }
}
