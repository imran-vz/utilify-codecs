//! Regressions for library review round 7: the tokio-util codecs limit
//! frames in both directions (and a frame-only codec); `expect_end`
//! accounts for buffered bytes and unfinished work.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_cbor::{ErrorKind, Value};

/// A cancelled `read_value` leaves its item buffered: `expect_end` rejects
/// it as trailing data and the next `read_value` still returns it.
#[cfg(feature = "tokio")]
#[test]
fn expect_end_sees_cancelled_reads() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    let v = Value::from(vec![Value::from(1); 100_000]);
    let input = utilify_cbor::encode(&v);
    let mut cx = Context::from_waker(Waker::noop());

    macro_rules! check {
        ($m:ident) => {{
            let mut r = utilify_cbor::$m::SequenceReader::new(&input[..]);
            {
                let mut f = Box::pin(r.read_value());
                for _ in 0..8 {
                    assert!(f.as_mut().poll(&mut cx).is_pending());
                }
            }
            let mut f = Box::pin(r.expect_end());
            let e = loop {
                if let Poll::Ready(e) = f.as_mut().poll(&mut cx) {
                    break e.unwrap_err();
                }
            };
            drop(f);
            assert_eq!(e.kind(), &ErrorKind::TrailingData);
            assert_eq!(e.offset(), Some(0));
            let mut f = Box::pin(r.read_value());
            let got = loop {
                if let Poll::Ready(g) = f.as_mut().poll(&mut cx) {
                    break g.unwrap();
                }
            };
            assert_eq!(got, Some(v.clone()));
        }};
    }
    check!(tokio);
    #[cfg(feature = "futures-io")]
    check!(futures);
}

/// The trailing byte read by `expect_end` is kept for the next read.
#[cfg(feature = "std")]
#[test]
fn expect_end_keeps_trailing_bytes() {
    let input = [0x01, 0x02];
    let mut r = utilify_cbor::io::SequenceReader::new(&input[..]);
    assert_eq!(r.read_value().unwrap(), Some(Value::from(1)));
    assert_eq!(r.expect_end().unwrap_err().kind(), &ErrorKind::TrailingData);
    assert_eq!(r.read_value().unwrap(), Some(Value::from(2)));
    r.expect_end().unwrap();
    #[cfg(feature = "tokio")]
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut r = utilify_cbor::tokio::SequenceReader::new(&input[..]);
            assert_eq!(r.read_value().await.unwrap(), Some(Value::from(1)));
            let e = r.expect_end().await.unwrap_err();
            assert_eq!(e.kind(), &ErrorKind::TrailingData);
            assert_eq!(r.read_value().await.unwrap(), Some(Value::from(2)));
            r.expect_end().await.unwrap();
        });
    }
}

#[cfg(feature = "tokio-util")]
mod codecs {
    use bytes::{Bytes, BytesMut};
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_cbor::codec::{CborCodec, DEFAULT_MAX_FRAME_SIZE, RawCodec};
    use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, Map, Value};

    fn too_large(e: &utilify_cbor::Error) -> bool {
        matches!(e.kind(), ErrorKind::ItemTooLarge { .. })
    }

    #[test]
    fn value_encoder_limits_frames_before_touching_dst() {
        let big = Value::Bytes(vec![0; 2 * 1024 * 1024]);
        let mut c = CborCodec::with_options(
            DecodeOptions::STRICT.max_item_size(1024),
            EncodeOptions::PREFERRED,
        );
        let mut dst = BytesMut::from(&b"keep"[..]);
        assert!(too_large(&c.encode(&big, &mut dst).unwrap_err()));
        assert_eq!(&dst[..], b"keep");
        // The default limit applies without a smaller item limit.
        let mut c = CborCodec::new();
        let edge = Value::Bytes(vec![0; DEFAULT_MAX_FRAME_SIZE - 4]);
        c.encode(&edge, &mut dst).unwrap();
        let over = Value::Bytes(vec![0; DEFAULT_MAX_FRAME_SIZE]);
        let before = dst.len();
        assert!(too_large(&c.encode(&over, &mut dst).unwrap_err()));
        assert_eq!(dst.len(), before);
        // Many small items count, and deterministic key sorting is bounded.
        let mut m = Map::new();
        for i in 0..100_000u64 {
            m.push(i, Value::Null);
        }
        let m = Value::Map(m);
        let mut c = CborCodec::with_options(DecodeOptions::STRICT, EncodeOptions::DETERMINISTIC)
            .max_frame_size(4096);
        assert!(too_large(&c.encode(&m, &mut dst).unwrap_err()));
        assert_eq!(dst.len(), before);
        // What the encoder accepts, the decoder accepts.
        let mut c = CborCodec::new().max_frame_size(100);
        let mut buf = BytesMut::new();
        c.encode(&Value::Bytes(vec![7; 98]), &mut buf).unwrap();
        assert!(c.encode(&Value::Bytes(vec![7; 99]), &mut buf).is_err());
        assert_eq!(c.decode(&mut buf).unwrap(), Some(Value::Bytes(vec![7; 98])));
        let mut big = BytesMut::from(&utilify_cbor::encode(&Value::Bytes(vec![7; 99]))[..3]);
        assert!(too_large(&c.decode(&mut big).unwrap_err()));
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_encoder_limits_frames_before_touching_dst() {
        use utilify_cbor::codec::SerdeCodec;
        let mut c: SerdeCodec<Vec<u64>> = SerdeCodec::with_options(
            DecodeOptions::STRICT.max_item_size(1024),
            EncodeOptions::PREFERRED,
        );
        let mut dst = BytesMut::from(&b"keep"[..]);
        let e = c.encode(vec![1u64; 2_000], &mut dst).unwrap_err();
        assert!(too_large(&e));
        assert_eq!(&dst[..], b"keep");
        let mut c: SerdeCodec<Vec<u64>> = SerdeCodec::new();
        assert!(too_large(
            &c.encode(vec![1u64; DEFAULT_MAX_FRAME_SIZE], &mut dst)
                .unwrap_err()
        ));
        assert_eq!(&dst[..], b"keep");
        c.encode(vec![1u64; 10], &mut dst).unwrap();
    }

    #[test]
    fn raw_codec_frames_and_validates() {
        let mut c = RawCodec::new();
        let mut buf = BytesMut::new();
        c.encode(&[0x82, 0x01, 0x61, b'a'][..], &mut buf).unwrap();
        c.encode(Bytes::from_static(&[0xf6]), &mut buf).unwrap();
        let rejected: [&[u8]; 6] = [
            &[],                 // nothing
            &[0x82, 0x01],       // truncated
            &[0x01, 0x02],       // two items
            &[0x1c],             // reserved additional information
            &[0x61, 0xff],       // invalid UTF-8
            &[0x5f, 0x01, 0xff], // bad chunk
        ];
        for r in rejected {
            assert!(c.encode(r, &mut buf).is_err(), "{r:02x?}");
        }
        let mut raw = RawCodec::new().max_frame_size(8);
        assert!(too_large(
            &raw.encode(&[0x48; 9][..], &mut buf).unwrap_err()
        ));
        assert!(raw.encode(&[0x47; 8][..], &mut buf).is_ok());
        let mut nested = vec![0x81; utilify_cbor::DEFAULT_MAX_DEPTH + 1];
        nested.push(0x00);
        assert!(c.encode(&nested[..], &mut buf).is_err()); // depth limit
        assert_eq!(
            &c.decode(&mut buf).unwrap().unwrap()[..],
            [0x82, 0x01, 0x61, b'a']
        );
        assert_eq!(&c.decode(&mut buf).unwrap().unwrap()[..], [0xf6]);
        assert_eq!(&c.decode(&mut buf).unwrap().unwrap()[..], [0x47; 8]);
        assert_eq!(c.decode_eof(&mut buf).unwrap(), None);
        // The decoder applies the same checks.
        let mut bad = BytesMut::from(&[0x61, 0xff][..]);
        assert!(RawCodec::new().decode(&mut bad).is_err());
        let mut big = BytesMut::from(&[0x5a, 0x00, 0x01, 0x00, 0x01][..]);
        assert!(too_large(&RawCodec::new().decode(&mut big).unwrap_err()));
        // Invalid but well-formed items pass (they are not decoded).
        let mut c2 = RawCodec::new();
        c2.encode(&[0xa2, 0x01, 0x01, 0x01, 0x01][..], &mut buf)
            .unwrap();
    }
}

#[cfg(feature = "tokio-util")]
#[test]
fn limits_compose() {
    let c = utilify_cbor::codec::CborCodec::with_options(
        utilify_cbor::DecodeOptions::STRICT.max_item_size(10),
        utilify_cbor::EncodeOptions::PREFERRED,
    )
    .max_frame_size(1000);
    // The smaller of the item and frame limits applies.
    let mut c = c;
    let mut dst = bytes::BytesMut::new();
    let r = tokio_util::codec::Encoder::encode(&mut c, &Value::Bytes(vec![0; 20]), &mut dst);
    assert!(r.is_err());
}

/// The encoders' frame checks never reject a frame within the limit, even
/// a deterministic map of as many keys as fit (distinct integer keys of one
/// and three bytes, or eight-character text keys).
#[cfg(feature = "tokio-util")]
#[test]
fn frame_checks_admit_full_frames() {
    use tokio_util::codec::Encoder;
    use utilify_cbor::codec::{CborCodec, DEFAULT_MAX_FRAME_SIZE};
    let limit = DEFAULT_MAX_FRAME_SIZE as u64;
    for (keys, key) in [(24u64, 0u8), (limit / 4 - 8, 1), (limit / 10 - 1, 2)] {
        let mut m = utilify_cbor::Map::new();
        for i in (0..keys).rev() {
            let k = match key {
                0 | 1 => Value::from(i),
                _ => Value::from(format!("{i:08}")),
            };
            // Large values make the 24 one-byte keys fill the frame.
            let v = if key == 0 {
                Value::Bytes(vec![0; DEFAULT_MAX_FRAME_SIZE / 25])
            } else {
                Value::Null
            };
            m.push(k, v);
        }
        let v = Value::Map(m);
        let mut c = CborCodec::with_options(
            utilify_cbor::DecodeOptions::STRICT,
            utilify_cbor::EncodeOptions::DETERMINISTIC,
        );
        let n = utilify_cbor::EncodeOptions::DETERMINISTIC.encode(&v).len();
        assert!(
            n <= DEFAULT_MAX_FRAME_SIZE && n > DEFAULT_MAX_FRAME_SIZE * 9 / 10,
            "{n}"
        );
        let mut dst = bytes::BytesMut::new();
        c.encode(&v, &mut dst).unwrap();
        assert_eq!(dst.len(), n);
    }
}

/// The value encoder checks nesting and work before encoding: values the
/// decoder would reject, or with more nodes than the frame allows, fail
/// without touching `dst`.
#[cfg(feature = "tokio-util")]
#[test]
fn value_encoder_checks_depth_and_nodes() {
    use tokio_util::codec::Encoder;
    let mut v = Value::Null;
    for _ in 0..utilify_cbor::DEFAULT_MAX_DEPTH + 1 {
        v = Value::from(vec![v]);
    }
    let mut c = utilify_cbor::codec::CborCodec::new();
    let mut dst = bytes::BytesMut::from(&b"keep"[..]);
    let e = c.encode(&v, &mut dst).unwrap_err();
    assert!(
        matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }),
        "{e}"
    );
    let wide = Value::from(vec![Value::from(1); 10_000_000]);
    let e = c.encode(&wide, &mut dst).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::ItemTooLarge { .. }), "{e}");
    // Ten million empty chunks join into a one-byte string, but are more
    // work than one frame.
    let chunks = Value::IndefiniteBytes(vec![Vec::new(); 10_000_000]);
    let mut d = utilify_cbor::codec::CborCodec::with_options(
        utilify_cbor::DecodeOptions::STRICT,
        utilify_cbor::EncodeOptions::DETERMINISTIC,
    );
    let e = d.encode(&chunks, &mut dst).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::ItemTooLarge { .. }), "{e}");
    assert_eq!(&dst[..], b"keep");
}
