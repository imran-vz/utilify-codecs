//! Conversion between `Value` and `serde_json::Value`: the same options,
//! errors, paths and key-text budget as the utilify-js-json conversion.
#![cfg(feature = "serde_json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde_json::json;
use utilify_msgpack::{
    BinaryRepr, ConvertErrorKind, DuplicateKeys, Extension, ExtensionRepr, FromJsonOptions,
    KeyOrder, Map, MapKeyRepr, NonFiniteRepr, Str, Timestamp, TimestampRepr, ToJsonOptions, Value,
    decode, from_serde_json, to_serde_json, to_serde_json_with,
};

fn strict_err(v: &Value) -> (ConvertErrorKind, String) {
    let e = to_serde_json(v, &ToJsonOptions::STRICT).unwrap_err();
    (e.kind().clone(), e.path().to_string())
}

#[test]
fn exact_values_convert() {
    let v = decode(b"\x84\xa1a\xcf\xff\xff\xff\xff\xff\xff\xff\xff\xa1b\xd3\x80\0\0\0\0\0\0\0\xa1c\x93\xc3\xc0\xcb\x3f\xb9\x99\x99\x99\x99\x99\x9a\xa1d\x80").unwrap();
    let j = to_serde_json(&v, &ToJsonOptions::STRICT).unwrap();
    assert_eq!(
        j,
        json!({"a": u64::MAX, "b": i64::MIN, "c": [true, null, 0.1], "d": {}})
    );
    assert_eq!(serde_json::Value::try_from(&v).unwrap(), j);
    assert_eq!(
        Value::from(&j),
        from_serde_json(&j, &FromJsonOptions::new()).unwrap()
    );
    // Integers stay integers both ways.
    let back = Value::from(j);
    assert_eq!(
        back.as_map().unwrap().get_str("a"),
        Some(&Value::from(u64::MAX))
    );
}

#[test]
fn strict_errors_and_options() {
    let mut m = Map::new();
    m.push(
        Value::from("x/y"),
        Value::from(vec![Value::Binary(vec![1])]),
    );
    let v = Value::Map(m);
    assert_eq!(strict_err(&v), (ConvertErrorKind::Binary, "/x~1y/0".into()));
    let o = ToJsonOptions::STRICT.binary(BinaryRepr::ByteArray);
    assert_eq!(to_serde_json(&v, &o).unwrap(), json!({"x/y": [[1]]}));

    assert_eq!(
        strict_err(&Value::Float(f64::NAN)).0,
        ConvertErrorKind::NonFiniteFloat
    );
    let o = ToJsonOptions::STRICT.non_finite(NonFiniteRepr::Null);
    assert_eq!(
        to_serde_json(&Value::Float(f64::INFINITY), &o).unwrap(),
        json!(null)
    );

    let t = Value::Timestamp(Timestamp::new(1, 5).unwrap());
    assert_eq!(strict_err(&t).0, ConvertErrorKind::Timestamp);
    let o = ToJsonOptions::STRICT.timestamp(TimestampRepr::Object);
    assert_eq!(
        to_serde_json(&t, &o).unwrap(),
        json!({"seconds": 1, "nanoseconds": 5})
    );
    let o = ToJsonOptions::STRICT.timestamp(TimestampRepr::Rfc3339);
    assert_eq!(
        to_serde_json(&t, &o).unwrap(),
        json!("1970-01-01T00:00:01.000000005Z")
    );

    let e = Value::Extension(Extension::new(4, vec![0xff]));
    assert_eq!(strict_err(&e).0, ConvertErrorKind::Extension(4));
    let o = ToJsonOptions::STRICT.extension(ExtensionRepr::Object);
    assert_eq!(
        to_serde_json(&e, &o).unwrap(),
        json!({"type": 4, "data": "/w=="})
    );
    let mut hook = |x: &Extension| Some(json!(x.type_id));
    assert_eq!(
        to_serde_json_with(&e, &ToJsonOptions::STRICT, &mut hook).unwrap(),
        json!(4)
    );

    let bad = Value::String(Str::from_bytes(vec![0x61, 0xff]));
    assert_eq!(strict_err(&bad).0, ConvertErrorKind::InvalidUtf8);
    let o = ToJsonOptions::STRICT.replace_invalid_utf8(true);
    assert_eq!(to_serde_json(&bad, &o).unwrap(), json!("a\u{fffd}"));

    let dup = decode(b"\x82\xa1k\x01\xa1k\x02").unwrap();
    assert_eq!(
        strict_err(&dup),
        (ConvertErrorKind::DuplicateKey("k".into()), "/k".into())
    );
    let o = ToJsonOptions::STRICT.duplicate_keys(DuplicateKeys::LastWins);
    assert_eq!(to_serde_json(&dup, &o).unwrap(), json!({"k": 2}));
}

#[test]
fn stringified_keys_and_budget() {
    let v = decode(b"\x83\x01\xc0\x92\x02\x03\xc0\xc4\x01\x00\xc0").unwrap();
    assert_eq!(strict_err(&v).0, ConvertErrorKind::NonStringKey("integer"));
    let o = ToJsonOptions::LENIENT;
    assert_eq!(
        to_serde_json(&v, &o).unwrap(),
        json!({"1": null, "[2,3]": null, "\"AA==\"": null})
    );
    // 1 + 5 + 6 bytes of key text.
    assert!(to_serde_json(&v, &o.max_key_text(12)).is_ok());
    let e = to_serde_json(&v, &o.max_key_text(11)).unwrap_err();
    assert_eq!(
        *e.kind(),
        ConvertErrorKind::KeyTextLimitExceeded { limit: 11 }
    );
    // Keys nested in keys double each level; the default budget stops it.
    let mut bytes = vec![0x81; 40];
    bytes.push(0x01);
    bytes.extend(std::iter::repeat_n(0xc0, 40));
    let deep = decode(&bytes).unwrap();
    let e = to_serde_json(&deep, &o).unwrap_err();
    assert_eq!(
        *e.kind(),
        ConvertErrorKind::KeyTextLimitExceeded {
            limit: utilify_msgpack::DEFAULT_MAX_KEY_TEXT
        }
    );
    let _ = MapKeyRepr::Stringify;
}

#[test]
fn from_json_numbers_and_order() {
    let j = json!({"b": 1, "2": 2.0, "1": -0.0, "a": 1.5, "big": u64::MAX, "neg": i64::MIN});
    let o = FromJsonOptions::new();
    let v = from_serde_json(&j, &o).unwrap();
    let m = v.as_map().unwrap();
    assert_eq!(m.get_str("2"), Some(&Value::from(2)));
    assert_eq!(m.get_str("1"), Some(&Value::Float(-0.0)));
    assert_eq!(m.get_str("big"), Some(&Value::from(u64::MAX)));
    assert_eq!(m.get_str("neg"), Some(&Value::from(i64::MIN)));
    let floats = from_serde_json(&j, &o.integers(false)).unwrap();
    assert_eq!(
        floats.as_map().unwrap().get_str("b"),
        Some(&Value::Float(1.0))
    );
    let keys = |v: &Value| -> Vec<String> {
        v.as_map()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str().unwrap().to_string())
            .collect()
    };
    // Insertion order is serde_json::Map's (sorted, or text order with its
    // `preserve_order` feature), so compare as a set.
    let mut sorted = keys(&v);
    sorted.sort();
    assert_eq!(sorted, ["1", "2", "a", "b", "big", "neg"]);
    assert_eq!(
        keys(&v),
        j.as_object().unwrap().keys().cloned().collect::<Vec<_>>()
    );
    let ecma = from_serde_json(
        &json!({"b": 0, "10": 0, "2": 0, "01": 0}),
        &o.key_order(KeyOrder::EcmaScript),
    )
    .unwrap();
    // Array indexes first, ascending; the other keys keep serde_json's map
    // order, whichever that is.
    let k = keys(&ecma);
    assert_eq!(k[..2], ["2", "10"]);
    let rest = ["01", "b"];
    let map_order: Vec<String> = json!({"b": 0, "10": 0, "2": 0, "01": 0})
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| rest.contains(&k.as_str()))
        .cloned()
        .collect();
    assert_eq!(k[2..], map_order[..]);
}

/// Fuzz finding (serde_json target, kept as a regression): an integral
/// double comes back as an integer, as documented for `integers(true)`.
#[test]
fn integral_doubles_become_integers() {
    let j: serde_json::Value = serde_json::from_slice(b"110.0").unwrap();
    let v = from_serde_json(&j, &FromJsonOptions::new()).unwrap();
    assert_eq!(v, Value::from(110));
    assert_eq!(
        to_serde_json(&v, &ToJsonOptions::STRICT).unwrap(),
        json!(110)
    );
    let f = from_serde_json(&j, &FromJsonOptions::new().integers(false)).unwrap();
    assert_eq!(
        to_serde_json(&f, &ToJsonOptions::STRICT).unwrap(),
        json!(110.0)
    );
}

/// `serde_json::Value` drops and prints recursively, so conversions never
/// build trees deeper than `SERDE_JSON_MAX_DEPTH`: not as results, not as
/// stringified keys, not as partial results dropped on an error.
#[test]
fn deep_values_on_a_small_stack() {
    use utilify_msgpack::SERDE_JSON_MAX_DEPTH;
    fn nested(depth: usize, maps: bool) -> Value {
        let mut v = Value::Nil;
        for i in 0..depth {
            v = if maps && i % 2 == 1 {
                let mut m = Map::new();
                m.push(Value::from("k"), v);
                Value::Map(m)
            } else {
                Value::from(vec![v])
            };
        }
        v
    }
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let limit = ConvertErrorKind::DepthLimitExceeded {
                limit: SERDE_JSON_MAX_DEPTH,
            };
            for maps in [false, true] {
                // At the limit: converts, prints and drops on this stack.
                let v = nested(SERDE_JSON_MAX_DEPTH, maps);
                let j = to_serde_json(&v, &ToJsonOptions::STRICT).unwrap();
                assert!(serde_json::to_string(&j).unwrap().len() > SERDE_JSON_MAX_DEPTH);
                assert!(from_serde_json(&j, &FromJsonOptions::new()).unwrap() == v);
                drop(j);
                // Beyond it, however deep: an error, nothing deep built.
                for depth in [SERDE_JSON_MAX_DEPTH + 1, 1023, 100_000] {
                    let v = nested(depth, maps);
                    let e = to_serde_json(&v, &ToJsonOptions::LENIENT).unwrap_err();
                    assert_eq!(*e.kind(), limit);
                }
                // A complete deep subtree, then an error elsewhere: the
                // partial result is dropped safely.
                let v = Value::from(vec![
                    nested(SERDE_JSON_MAX_DEPTH - 1, maps),
                    Value::Binary(vec![1]),
                ]);
                let e = to_serde_json(&v, &ToJsonOptions::STRICT).unwrap_err();
                assert_eq!(
                    (e.kind().clone(), e.path()),
                    (ConvertErrorKind::Binary, "/1")
                );
                // A deep map key, stringified under LENIENT.
                let mut m = Map::new();
                m.push(nested(SERDE_JSON_MAX_DEPTH - 1, maps), Value::Nil);
                assert!(to_serde_json(&Value::Map(m), &ToJsonOptions::LENIENT).is_ok());
                let mut m = Map::new();
                m.push(nested(1023, maps), Value::Nil);
                let e = to_serde_json(&Value::Map(m), &ToJsonOptions::LENIENT).unwrap_err();
                assert_eq!(*e.kind(), limit);
            }
            // Hook results and synthesized containers count too.
            let leaf = Value::Extension(Extension::new(1, vec![]));
            let deep_hook = |n: usize| {
                move |_: &Extension| {
                    let mut j = serde_json::Value::Null;
                    for _ in 0..n {
                        j = serde_json::Value::Array(vec![j]);
                    }
                    Some(j)
                }
            };
            for n in [SERDE_JSON_MAX_DEPTH + 1, 1023, 100_000] {
                let e = to_serde_json_with(&leaf, &ToJsonOptions::STRICT, &mut deep_hook(n))
                    .unwrap_err();
                assert_eq!(*e.kind(), limit);
                let mut m = Map::new();
                m.push(leaf.clone(), Value::Nil);
                let e =
                    to_serde_json_with(&Value::Map(m), &ToJsonOptions::LENIENT, &mut deep_hook(n))
                        .unwrap_err();
                assert_eq!(*e.kind(), limit);
            }
            assert!(
                to_serde_json_with(
                    &leaf,
                    &ToJsonOptions::STRICT,
                    &mut deep_hook(SERDE_JSON_MAX_DEPTH)
                )
                .is_ok()
            );
            let mut wrapped = Value::Binary(vec![0]);
            for _ in 0..SERDE_JSON_MAX_DEPTH {
                wrapped = Value::from(vec![wrapped]);
            }
            let o = ToJsonOptions::STRICT.binary(BinaryRepr::ByteArray);
            assert_eq!(*to_serde_json(&wrapped, &o).unwrap_err().kind(), limit);
            // Owned deep input is dismantled iteratively.
            let mut j = serde_json::Value::Null;
            for _ in 0..100_000 {
                j = serde_json::Value::Array(vec![j]);
            }
            assert!(Value::from(j) == nested(100_000, false));
            // Reading a deep serde_json tree is iterative.
            let mut j = serde_json::Value::Null;
            for _ in 0..100_000 {
                j = serde_json::Value::Array(vec![j]);
            }
            let v = from_serde_json(&j, &FromJsonOptions::new()).unwrap();
            assert!(v == nested(100_000, false));
            // The owned conversion dismantles the deep input iteratively.
            drop(Value::from(j));
        })
        .unwrap()
        .join()
        .unwrap();
}
