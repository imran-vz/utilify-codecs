//! The tokio-util codec decodes the same records and errors as the reader,
//! whatever the framing, and encodes as the writer does.
#![cfg(feature = "tokio-util")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use bytes::BytesMut;
use proptest::prelude::*;
use tokio_util::codec::{Decoder, Encoder};
use utilify_csv::codec::CsvCodec;
use utilify_csv::{Error, ErrorKind, ReadOptions, StringRecord, WriteOptions, Writer};

/// Feeds `data` to the decoder in chunks, as `FramedRead` would.
fn decode_all(
    data: &[u8],
    sizes: &[usize],
    opts: &ReadOptions,
) -> Result<Vec<StringRecord>, Error> {
    let mut codec = CsvCodec::new(opts, &WriteOptions::RFC4180)?;
    let mut buf = BytesMut::new();
    let mut out = Vec::new();
    let mut rest = data;
    let mut i = 0;
    while !rest.is_empty() {
        let n = sizes[i % sizes.len()].max(1).min(rest.len());
        i += 1;
        buf.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        while let Some(r) = codec.decode(&mut buf)? {
            out.push(r);
        }
    }
    while let Some(r) = codec.decode_eof(&mut buf)? {
        out.push(r);
    }
    Ok(out)
}

fn reader_all(data: &[u8], opts: &ReadOptions) -> Result<Vec<StringRecord>, Error> {
    let mut r = utilify_csv::Reader::new(data, &opts.clone().has_headers(false))?;
    r.records().collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn codec_matches_reader(
        data in prop::collection::vec(prop_oneof![Just(b','), Just(b'"'), Just(b'\r'), Just(b'\n'), Just(b'a'), Just(0xC3), Just(0xA9), any::<u8>()], 0..50),
        sizes in prop::collection::vec(1usize..6, 1..3),
        lenient in any::<bool>(),
    ) {
        let opts = if lenient { ReadOptions::LENIENT } else { ReadOptions::RFC4180 };
        prop_assert_eq!(decode_all(&data, &sizes, &opts), reader_all(&data, &opts));
    }

    #[test]
    fn encoder_matches_writer(recs in prop::collection::vec(prop::collection::vec("[a,\"\r\n]{0,4}", 3), 0..4)) {
        let mut codec = CsvCodec::default();
        let mut buf = BytesMut::new();
        for r in &recs {
            codec.encode(r, &mut buf).unwrap();
        }
        let mut w = Writer::from_writer(Vec::new());
        for r in &recs {
            w.write_record(r).unwrap();
        }
        prop_assert_eq!(&buf[..], &w.into_inner().unwrap()[..]);
    }
}

#[test]
fn errors_end_decoding_except_field_counts() {
    let opts = ReadOptions::RFC4180;
    let mut codec = CsvCodec::new(&opts, &WriteOptions::RFC4180).unwrap();
    let mut buf = BytesMut::from(&b"a,b\r\nc\r\nd,e\r\n"[..]);
    assert_eq!(codec.decode(&mut buf).unwrap().unwrap(), ["a", "b"]);
    let e = codec.decode(&mut buf).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    );
    assert_eq!(codec.decode(&mut buf).unwrap().unwrap(), ["d", "e"]);
    let mut buf = BytesMut::from(&b"x\"\r\ny\r\n"[..]);
    let e = codec.decode(&mut buf).unwrap_err();
    // Data errors are sticky.
    assert_eq!(codec.decode(&mut buf).unwrap_err(), e);
    assert_eq!(codec.decode_eof(&mut buf).unwrap_err(), e);
    // The encoder appends nothing for a record it refuses.
    let mut out = BytesMut::from(&b"keep"[..]);
    assert!(
        CsvCodec::default()
            .encode(["ok", "a\0b"], &mut out)
            .is_err()
    );
    assert_eq!(&out[..], b"keep");
    // The partial record is bounded by the limits.
    let mut codec = CsvCodec::new(&opts.clone().max_record_len(8), &WriteOptions::RFC4180).unwrap();
    let mut buf = BytesMut::from(&b"aaaaaaaaaaaaaaaa"[..]);
    assert!(matches!(
        codec.decode(&mut buf).unwrap_err().kind(),
        ErrorKind::LimitExceeded { .. }
    ));
}
