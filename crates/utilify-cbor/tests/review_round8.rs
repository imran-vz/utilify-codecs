//! Regressions for library review round 8: bounded bignum scans and joins
//! for `Value` (codec and `serialize_with`); codecs check the encoded
//! frame's depth, generated tags included.
#![cfg(feature = "tokio-util")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use bytes::BytesMut;
use tokio_util::codec::Encoder;
use utilify_cbor::codec::CborCodec;
use utilify_cbor::{DecodeOptions, EncodeOptions, ErrorKind, TaggedValue, Value};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn too_large(e: &utilify_cbor::Error) -> bool {
    matches!(e.kind(), ErrorKind::ItemTooLarge { .. })
}

/// Encodes with `f`, returning the result and the bytes allocated.
fn measured<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let (r, stats) = utilify_alloc_counter::measure(f);
    (r, stats.total)
}

fn zero_bignum(len: usize) -> Value {
    Value::Tag(TaggedValue::new(2, Value::Bytes(vec![0; len])))
}

#[test]
fn codec_rejects_huge_bignums_and_chunks_up_front() {
    let mut c = CborCodec::new();
    for v in [
        zero_bignum(64 << 20),
        zero_bignum(256 << 20),
        Value::Tag(TaggedValue::new(
            3,
            Value::IndefiniteBytes(vec![Vec::new(); 1 << 24]),
        )),
        Value::IndefiniteBytes(vec![vec![0; 16 << 20]]),
    ] {
        let mut dst = BytesMut::new();
        let (r, bytes) = measured(|| c.encode(&v, &mut dst));
        assert!(too_large(&r.unwrap_err()));
        assert!(bytes < 4096, "{bytes} bytes allocated");
        assert!(dst.is_empty());
    }
    // A small zero bignum still encodes in preferred form.
    let mut dst = BytesMut::new();
    c.encode(&zero_bignum(100), &mut dst).unwrap();
    assert_eq!(&dst[..], [0x00]);
}

#[cfg(feature = "serde")]
#[test]
fn serialize_with_bounds_bignum_scans_and_joins() {
    let opts = EncodeOptions::PREFERRED.max_item_size(64 * 1024);
    let to_vec = |v: &Value| {
        measured(|| utilify_cbor::to_vec_with(&v.serialize_with(&opts), &EncodeOptions::PREFERRED))
    };
    for v in [
        zero_bignum(256 << 20),
        Value::Tag(TaggedValue::new(
            2,
            Value::IndefiniteBytes(vec![vec![0; 1 << 20]; 64]),
        )),
        Value::Tag(TaggedValue::new(
            2,
            Value::IndefiniteBytes(vec![Vec::new(); 1 << 24]),
        )),
        Value::IndefiniteBytes(vec![vec![0; 16 << 20]]),
        Value::IndefiniteBytes(vec![Vec::new(); 1 << 24]),
        Value::IndefiniteText(vec![String::new(); 1 << 24]),
        Value::from(vec![zero_bignum(1 << 20)]), // nested
    ] {
        let (r, bytes) = to_vec(&v);
        assert!(r.is_err(), "{:?}", v.type_name());
        assert!(bytes < 4096, "{bytes} bytes allocated");
    }
    assert_eq!(to_vec(&zero_bignum(100)).0.unwrap(), [0x00]);
}

#[test]
fn value_codec_checks_the_encoded_depth() {
    let mut v = Value::Null;
    for _ in 0..utilify_cbor::DEFAULT_MAX_DEPTH {
        v = Value::from(vec![v]);
    }
    let mut dst = BytesMut::from(&b"keep"[..]);
    // Within the limit as given ...
    CborCodec::new().encode(&v, &mut BytesMut::new()).unwrap();
    // ... but not with the self-described tag around it.
    let mut c = CborCodec::with_options(
        DecodeOptions::STRICT,
        EncodeOptions::PREFERRED.self_described(true),
    );
    let e = c.encode(&v, &mut dst).unwrap_err();
    assert!(
        matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }),
        "{e}"
    );
    assert_eq!(&dst[..], b"keep");
}

#[cfg(feature = "serde")]
#[test]
fn serde_codec_checks_the_encoded_depth() {
    use tokio_util::codec::Decoder;
    use utilify_cbor::codec::SerdeCodec;
    let mut c: SerdeCodec<Vec<Vec<u8>>> =
        SerdeCodec::with_options(DecodeOptions::STRICT.max_depth(1), EncodeOptions::PREFERRED);
    let mut dst = BytesMut::from(&b"keep"[..]);
    let e = c.encode(vec![vec![0u8]], &mut dst).unwrap_err();
    assert!(
        matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }),
        "{e}"
    );
    assert_eq!(&dst[..], b"keep");
    let mut c: SerdeCodec<Vec<u8>> =
        SerdeCodec::with_options(DecodeOptions::STRICT.max_depth(1), EncodeOptions::PREFERRED);
    let mut buf = BytesMut::new();
    c.encode(vec![1u8, 2], &mut buf).unwrap();
    assert_eq!(c.decode(&mut buf).unwrap(), Some(vec![1, 2]));
}
