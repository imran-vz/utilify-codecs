//! Values nested to the depth limit decode, convert and drop on a thread
//! with a 512 KiB stack (as Utilify runs decoders); values far deeper than
//! the limit are still safe to build, clone, compare, encode and drop.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

#[allow(unused_imports)]
use common::{err, kinds};
#[allow(unused_imports)]
use utilify_amf::ErrorKind;

#[cfg(feature = "utilify-js-json")]
use utilify_amf::json;
use utilify_amf::{DEFAULT_MAX_DEPTH, DecodeOptions, amf0, amf3};

const STACK: usize = 512 * 1024;

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// `depth` nested AMF 0 strict arrays around a null.
fn amf0_arrays(depth: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..depth {
        b.extend_from_slice(&[0x0A, 0, 0, 0, 1]);
    }
    b.push(0x05);
    b
}

/// `depth` nested AMF 0 objects `{"k": …}` around a null.
fn amf0_objects(depth: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..depth {
        b.extend_from_slice(&[0x03, 0, 1, b'k']);
    }
    b.push(0x05);
    for _ in 0..depth {
        b.extend_from_slice(&[0, 0, 9]);
    }
    b
}

/// `depth` AMF 3 containers (arrays, dynamic objects, vectors, dictionaries
/// in turn) around a null.
fn amf3_mixed(depth: usize) -> Vec<u8> {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    for i in 0..depth {
        match i % 4 {
            0 => head.extend_from_slice(&[0x09, 0x03, 0x01]),
            1 => {
                head.extend_from_slice(&[0x0A, 0x0B, 0x01, 0x03, b'k']);
                tail.push(0x01);
            }
            2 => head.extend_from_slice(&[0x10, 0x03, 0x00, 0x03, b'*']),
            _ => head.extend_from_slice(&[0x11, 0x03, 0x00, 0x01]),
        }
    }
    head.push(0x01);
    head.extend(tail.into_iter().rev());
    head
}

#[test]
fn amf0_at_the_limit() {
    on_small_stack(|| {
        for input in [
            amf0_arrays(DEFAULT_MAX_DEPTH),
            amf0_objects(DEFAULT_MAX_DEPTH),
        ] {
            let v = amf0::decode(&input).unwrap();
            assert_eq!(amf0::encode(&v).unwrap(), input);
            let copy = v.clone();
            assert_eq!(copy, v);
            #[cfg(feature = "utilify-js-json")]
            let j = json::amf0_to_json(&v).unwrap();
            #[cfg(feature = "utilify-js-json")]
            drop(json::amf0_from_json(&j).unwrap());
            #[cfg(feature = "utilify-js-json")]
            drop(j);
            drop(copy);
            drop(v);
        }
        let over = amf0_arrays(DEFAULT_MAX_DEPTH + 1);
        assert!(matches!(
            kinds(amf0::decode(&over)),
            Err(ErrorKind::DepthLimitExceeded { .. })
        ));
    });
}

#[test]
fn amf3_at_the_limit() {
    on_small_stack(|| {
        let input = amf3_mixed(DEFAULT_MAX_DEPTH);
        let v = amf3::decode(&input).unwrap();
        // The encoder sends the repeated names and traits by reference.
        let bytes = amf3::encode(&v).unwrap();
        assert!(bytes.len() < input.len());
        assert_eq!(amf3::decode(&bytes).unwrap(), v);
        let copy = v.clone();
        assert_eq!(copy, v);
        #[cfg(feature = "utilify-js-json")]
        drop(json::amf3_to_json(&v).unwrap());
        drop(copy);
        drop(v);
        let over = amf3_mixed(DEFAULT_MAX_DEPTH + 1);
        assert!(matches!(
            kinds(amf3::decode(&over)),
            Err(ErrorKind::DepthLimitExceeded { .. })
        ));
        // AVM+ values count the AMF 0 depth around them.
        let mut wrapped = amf0_arrays(DEFAULT_MAX_DEPTH - 1);
        wrapped.pop();
        wrapped.push(0x11);
        wrapped.extend_from_slice(&amf3_mixed(1));
        assert!(amf0::decode(&wrapped).is_ok());
        wrapped.truncate(wrapped.len() - 4);
        wrapped.extend_from_slice(&amf3_mixed(2));
        assert!(matches!(
            kinds(amf0::decode(&wrapped)),
            Err(ErrorKind::DepthLimitExceeded { .. })
        ));
    });
}

#[test]
fn far_beyond_the_limit() {
    on_small_stack(|| {
        const DEPTH: usize = 200_000;
        // Decoding with no limit is iterative too.
        let unlimited = DecodeOptions::STRICT
            .max_depth(usize::MAX)
            .max_value_nodes(usize::MAX)
            .max_value_bytes(usize::MAX);
        let v0 = amf0::decode_with(&amf0_objects(DEPTH), &unlimited).unwrap();
        let v3 = amf3::decode_with(&amf3_mixed(DEPTH), &unlimited).unwrap();
        assert_eq!(v0.clone(), v0);
        assert_eq!(v3.clone(), v3);
        assert_eq!(amf0::encode(&v0).unwrap(), amf0_objects(DEPTH));
        assert_eq!(
            amf3::decode_with(&amf3::encode(&v3).unwrap(), &unlimited).unwrap(),
            v3
        );
        #[cfg(feature = "utilify-js-json")]
        let j = json::amf0_to_json(&v0).unwrap();
        #[cfg(feature = "utilify-js-json")]
        drop(json::amf3_from_json(&j).unwrap());
        #[cfg(feature = "utilify-js-json")]
        drop(j);
        #[cfg(feature = "utilify-js-json")]
        drop(json::amf3_to_json(&v3).unwrap());
        drop(v0);
        drop(v3);
        // Built by hand: a long chain through AVM+ values and every AMF 3
        // container kind.
        let mut v = amf3::Value::Null;
        for i in 0..DEPTH {
            v = match i % 3 {
                0 => amf3::Value::Array(amf3::Array {
                    associative: vec![("k".into(), v)],
                    dense: vec![],
                }),
                1 => amf3::Value::Dictionary(amf3::Dictionary {
                    weak_keys: false,
                    entries: vec![(amf3::Value::Null, v)],
                }),
                _ => amf3::Value::Object(amf3::Object::anonymous(vec![("k".into(), v)])),
            };
        }
        let mut w = amf0::Value::AvmPlus(Box::new(v));
        for _ in 0..DEPTH {
            w = amf0::Value::StrictArray(vec![w].into());
        }
        let bytes = amf0::encode(&w).unwrap();
        assert_eq!(amf0::decode_with(&bytes, &unlimited).unwrap(), w);
        drop(w);
    });
}
