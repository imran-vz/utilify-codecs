//! RFC 8949 §6 with `serde_json::Value` (feature `serde_json`).
#![cfg(feature = "serde_json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde_json::{Value as Json, json};
use utilify_cbor::json::{
    DuplicateNames, FromJsonOptions, IntegerRange, KeyConversion, ToJsonOptions, from_serde_json,
    to_serde_json,
};
use utilify_cbor::{
    DecodeOptions, EncodeOptions, Error, ErrorKind, TaggedValue, Value, decode, diag, encode,
};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// §6.1 examples (as for ECMAScript JSON, except that integers stay exact
/// and object members are sorted by `serde_json`'s map).
#[test]
fn cbor_to_json() {
    let cases = [
        (
            "83 01 20 3bffffffffffffffff",
            "[1,-1,-1.8446744073709552e+19]",
        ),
        (
            "83 1bffffffffffffffff 3b7fffffffffffffff 3b8000000000000000",
            "[18446744073709551615,-9223372036854775808,-9.223372036854776e+18]",
        ),
        ("43 010203", "\"AQID\""),
        ("d5 43 fbff00", "\"-_8A\""),
        ("d6 43 fbff00", "\"+/8A\""),
        ("d7 43 fbff00", "\"FBFF00\""),
        ("d6 82 41fb d5 41fb", "[\"+w==\",\"-w\"]"),
        ("c2 49 010000000000000000", "\"AQAAAAAAAAAA\""),
        ("c3 49 010000000000000000", "\"~AQAAAAAAAAAA\""),
        ("c0 6161", "\"a\""),
        ("f7", "null"),
        ("f0", "null"),
        ("f97e00", "null"),
        ("f9fc00", "null"),
        ("fb3ff199999999999a", "1.1"),
        ("9f 01 7f6161 6162ff ff", "[1,\"ab\"]"),
        ("a2 01 02 41ff 03", "{\"1\":2,\"h'ff'\":3}"),
    ];
    for (h, want) in cases {
        let v = DecodeOptions::LENIENT.decode(&hex(h)).unwrap();
        let j = to_serde_json(&v, &ToJsonOptions::RFC8949).unwrap();
        assert_eq!(j.to_string(), want, "{h}");
    }
    let v = decode(&hex("a2 01 02 6131 03")).unwrap();
    let e = to_serde_json(&v, &ToJsonOptions::RFC8949).unwrap_err();
    assert_eq!(
        (e.kind(), e.message()),
        (&ErrorKind::DuplicateJsonKey, Some("1"))
    );
    let lw = ToJsonOptions::RFC8949.duplicate_names(DuplicateNames::LastWins);
    assert_eq!(to_serde_json(&v, &lw).unwrap(), json!({"1": 3}));
    let v = decode(&hex("a1 01 02")).unwrap();
    assert_eq!(
        to_serde_json(&v, &ToJsonOptions::RFC8949.keys(KeyConversion::Reject)),
        Err(Error::without_offset(ErrorKind::UnsupportedKey))
    );
    let v = decode(&hex("3b8000000000000000")).unwrap();
    assert_eq!(
        to_serde_json(&v, &ToJsonOptions::RFC8949.exact_integers(true)),
        Err(Error::without_offset(ErrorKind::InexactInteger))
    );
    assert_eq!(
        Json::try_from(&decode(&hex("1bffffffffffffffff")).unwrap()).unwrap(),
        json!(u64::MAX)
    );
}

#[test]
fn json_to_cbor() {
    let rfc = FromJsonOptions::RFC8949;
    let cases = [
        (json!(0), "00"),
        (json!(-1), "20"),
        (json!(9007199254740991u64), "1b001fffffffffffff"),
        (json!(9007199254740992u64), "fa5a000000"),
        (json!(1.5), "f93e00"),
        (json!(-0.0), "f98000"),
        (json!(1e9), "1a3b9aca00"),
        (json!([true, false, null, "a"]), "84f5f4f66161"),
        (json!({"b": 1, "a": 2}), "a2616102616201"),
    ];
    // Member order follows serde_json's `Map` (sorted, or insertion order
    // with its `preserve_order` feature): compare deterministic encodings.
    for (j, h) in cases {
        let v = from_serde_json(&j, &rfc).unwrap();
        assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), hex(h), "{j}");
    }
    // Exact with a wider range.
    let u64r = rfc.clone().integers(IntegerRange::U64);
    assert_eq!(
        encode(&from_serde_json(&json!(u64::MAX), &u64r).unwrap()),
        hex("1bffffffffffffffff")
    );
    assert_eq!(
        encode(&from_serde_json(&json!(i64::MIN), &u64r).unwrap()),
        hex("3b7fffffffffffffff")
    );
    let i32r = rfc.clone().integers(IntegerRange::I32);
    assert_eq!(
        encode(&from_serde_json(&json!(2147483648u64), &i32r).unwrap()),
        hex("fa4f000000")
    );
    assert_eq!(
        Value::try_from(&json!([1])).unwrap(),
        Value::from(vec![Value::from(1)])
    );
}

#[test]
fn tag_converter() {
    fn epoch(t: &TaggedValue) -> Option<Value> {
        (t.number == 1).then(|| diag::parse(&format!("{{\"$epoch\": {}}}", t.content)).unwrap())
    }
    let v = diag::parse("{1(5): 1(1(7))}").unwrap();
    let j = to_serde_json(&v, &ToJsonOptions::RFC8949.tag_converter(epoch)).unwrap();
    // The converter is not applied to its own output, so 1(7) inside stays
    // as its content.
    assert_eq!(j.to_string(), r#"{"{\"$epoch\":5}":{"$epoch":7}}"#);
}

#[test]
fn deep_values_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let depth = 100_000;
            let bytes = [vec![0x81; depth], vec![0x00]].concat();
            let v = DecodeOptions::STRICT
                .max_depth(usize::MAX)
                .decode(&bytes)
                .unwrap();
            let j = to_serde_json(&v, &ToJsonOptions::RFC8949).unwrap();
            let back = from_serde_json(&j, &FromJsonOptions::RFC8949).unwrap();
            assert_eq!(back, v);
            // serde_json::Value drops recursively; leak it rather than
            // overflow (not this crate's code).
            std::mem::forget(j);
        })
        .unwrap()
        .join()
        .unwrap();
}
