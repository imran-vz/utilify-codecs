//! The serde, reader and codec entry points on a 512 KiB stack with
//! hostile nesting at and beyond their limits.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_msgpack::{DEFAULT_MAX_DEPTH, DecodeErrorKind, DecodeOptions, ValueReader};
#[cfg(feature = "serde")]
use utilify_msgpack::{DEFAULT_MAX_RECURSION, Value};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("thread did not overflow or panic");
}

fn nested(depth: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for i in 0..depth {
        if i % 2 == 0 {
            b.push(0x91);
        } else {
            b.extend_from_slice(b"\x81\xa1k");
        }
    }
    b.push(0xc0);
    b
}

#[test]
fn readers_at_the_depth_limit() {
    on_small_stack(|| {
        let ok = nested(DEFAULT_MAX_DEPTH);
        let mut stream = ok.clone();
        stream.extend(nested(DEFAULT_MAX_DEPTH + 1));
        let mut r = ValueReader::new(&stream[..]);
        assert!(r.read_value().unwrap().is_some());
        let e = r.read_value().unwrap_err();
        assert_eq!(
            e.kind(),
            DecodeErrorKind::DepthLimitExceeded {
                limit: DEFAULT_MAX_DEPTH
            }
        );
        let raised = DecodeOptions::new().max_depth(200_000);
        let v = raised
            .decode_from_reader(&mut &nested(200_000)[..])
            .unwrap();
        drop(v);
    });
}

#[cfg(feature = "serde")]
#[test]
fn serde_at_the_limits() {
    on_small_stack(|| {
        use utilify_msgpack::{from_slice, from_slice_with, to_vec};
        // Value through serde is iterative: up to max_depth.
        let bytes = nested(DEFAULT_MAX_DEPTH);
        let v: Value = from_slice(&bytes).unwrap();
        assert_eq!(utilify_msgpack::encode(&v).unwrap(), bytes);
        assert!(from_slice::<Value>(&nested(DEFAULT_MAX_DEPTH + 1)).is_err());
        let deep = DecodeOptions::new().max_depth(100_000);
        let v: Value = from_slice_with(&nested(100_000), &deep).unwrap();
        drop(v);
        // So is ignored content.
        let _: serde::de::IgnoredAny = from_slice_with(&nested(100_000), &deep).unwrap();
        // Recursive visitors stop at max_recursion, however deep the input.
        for target in 0..3 {
            for depth in [DEFAULT_MAX_RECURSION, DEFAULT_MAX_RECURSION + 1, 100_000] {
                let bytes = nested(depth);
                let r = match target {
                    0 => from_slice_with::<serde_json::Value>(&bytes, &deep).map(drop),
                    1 => from_slice_with::<Tree>(&tree(depth), &deep).map(drop),
                    _ => from_slice_with::<Vec<serde::de::IgnoredAny>>(&bytes, &deep).map(drop),
                };
                if depth > DEFAULT_MAX_RECURSION && target != 2 {
                    assert_eq!(
                        r.unwrap_err().kind(),
                        DecodeErrorKind::DepthLimitExceeded {
                            limit: DEFAULT_MAX_RECURSION
                        }
                    );
                } else {
                    r.unwrap();
                }
            }
        }
        // Serializing a Value deeper than the guard is an error, not an overflow.
        let mut v = Value::Nil;
        for _ in 0..100_000 {
            v = Value::from(vec![v]);
        }
        assert!(to_vec(&v).is_err());
        let mut shallow = Value::Nil;
        for _ in 0..DEFAULT_MAX_RECURSION {
            shallow = Value::from(vec![shallow]);
        }
        assert!(to_vec(&shallow).is_ok());
    });
}

#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[allow(dead_code)]
enum Tree {
    Leaf,
    Node(Vec<Tree>),
}

/// `levels` nested containers of `Tree::Node([...])` (two per node).
#[cfg(feature = "serde")]
fn tree(levels: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..levels.div_ceil(2) {
        b.extend_from_slice(b"\x81\xa4Node\x91");
    }
    b.extend_from_slice(b"\xa4Leaf");
    b
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_at_the_depth_limit() {
    on_small_stack(|| {
        use tokio_util::codec::Decoder;
        let mut codec = utilify_msgpack::codec::ValueCodec::new();
        let mut buf = bytes::BytesMut::from(&nested(DEFAULT_MAX_DEPTH)[..]);
        buf.extend_from_slice(&nested(DEFAULT_MAX_DEPTH + 1));
        assert!(codec.decode(&mut buf).unwrap().is_some());
        assert!(codec.decode(&mut buf).is_err());
    });
}
