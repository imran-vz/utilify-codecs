//! Deeply nested values on a 512 KiB stack:
//! decoding, dropping, cloning, comparing, printing, encoding and JSON
//! conversion must not recurse on the call stack.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_msgpack::{
    DEFAULT_MAX_DEPTH, DecodeErrorKind, DecodeOptions, FromJsonOptions, Map, ToJsonOptions, Value,
    decode, encode, from_json, to_json,
};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("thread did not overflow or panic");
}

/// `depth` nested containers: arrays, maps (nesting through values) and
/// maps nesting through keys, alternating.
fn nested_bytes(depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..depth {
        match i % 3 {
            0 => out.push(0x91),
            1 => out.extend_from_slice(&[0x81, 0xa1, b'k']),
            _ => out.push(0x81), // the next container is a key
        }
    }
    out.push(0xc0);
    for i in (0..depth).rev() {
        if i % 3 == 2 {
            out.push(0xc3); // the value after the key
        }
    }
    out
}

#[test]
fn decode_and_drop_at_the_limit() {
    on_small_stack(|| {
        let bytes = nested_bytes(DEFAULT_MAX_DEPTH);
        let v = decode(&bytes).unwrap();
        assert_eq!(encode(&v).unwrap(), bytes);
        let w = v.clone();
        assert_eq!(v, w);
        assert!(!format!("{v:?}").is_empty());
        // Maps used as keys are not JSON (and stringifying keys nested 300
        // deep escapes quotes exponentially, so LENIENT is not tried here).
        assert!(to_json(&v, &ToJsonOptions::STRICT).is_err());
        drop(v);
        // Arrays and maps nested through values convert.
        let mut values = Vec::new();
        for i in 0..DEFAULT_MAX_DEPTH {
            if i % 2 == 0 {
                values.push(0x91)
            } else {
                values.extend_from_slice(&[0x81, 0xa1, b'k'])
            }
        }
        values.push(0xc0);
        let v = decode(&values).unwrap();
        let j = to_json(&v, &ToJsonOptions::LENIENT).unwrap();
        assert_eq!(utilify_js_json::stringify(&j).len(), 512 * 2 + 512 * 6 + 4);
        let text = utilify_msgpack::msgpack_to_json(&values).unwrap();
        assert_eq!(utilify_msgpack::json_to_msgpack(&text).unwrap(), values);
        drop((j, v));
        drop(w);

        let too_deep = nested_bytes(DEFAULT_MAX_DEPTH + 1);
        assert_eq!(
            decode(&too_deep).unwrap_err().kind(),
            DecodeErrorKind::DepthLimitExceeded {
                limit: DEFAULT_MAX_DEPTH
            }
        );
    });
}

#[test]
fn raised_limit_one_hundred_thousand_deep() {
    on_small_stack(|| {
        let depth = 100_000;
        let mut bytes = vec![0x91; depth];
        bytes.push(0x01);
        assert!(matches!(
            decode(&bytes).unwrap_err().kind(),
            DecodeErrorKind::DepthLimitExceeded { .. }
        ));
        let opts = DecodeOptions::new().max_depth(depth);
        let v = opts.decode(&bytes).unwrap();
        assert_eq!(encode(&v).unwrap(), bytes);
        assert_eq!(v.clone(), v);
        let j = to_json(&v, &ToJsonOptions::STRICT).unwrap();
        let back = from_json(&j, &FromJsonOptions::new()).unwrap();
        assert_eq!(back, v);
        drop((j, back, v));

        // Maps nesting through keys, two containers per level.
        let mut maps = Vec::new();
        for _ in 0..depth {
            maps.extend_from_slice(&[0x81, 0x91]);
        }
        maps.push(0xc0);
        maps.extend(std::iter::repeat_n(0xc0, depth));
        let deep = DecodeOptions::new()
            .max_depth(2 * depth)
            .decode(&maps)
            .unwrap();
        assert_eq!(encode(&deep).unwrap(), maps);
        drop(deep);
    });
}

#[test]
fn built_values_deeper_than_any_limit() {
    on_small_stack(|| {
        let mut v = Value::Nil;
        for i in 0..1_000_000 {
            v = if i % 2 == 0 {
                Value::from(vec![v])
            } else {
                let mut m = Map::new();
                m.push(v, Value::Nil);
                Value::Map(m)
            };
        }
        let bytes = encode(&v).unwrap();
        assert_eq!(bytes.len(), 1 + 500_000 * 2 + 500_000);
        let w = v.clone();
        assert!(v == w);
        drop(v);
        drop(w);
    });
}

#[test]
fn deep_json_text() {
    on_small_stack(|| {
        let d = DEFAULT_MAX_DEPTH;
        let text = "[".repeat(d) + &"]".repeat(d);
        let bytes = utilify_msgpack::json_to_msgpack(&text).unwrap();
        assert_eq!(bytes.len(), d);
        assert_eq!(utilify_msgpack::msgpack_to_json(&bytes).unwrap(), text);
    });
}
