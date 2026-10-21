//! Differential test against @msgpack/msgpack 3.1.3 (fixtures generated
//! black-box by `tools/reference/msgpack/generate.mjs`).
//!
//! Every reference encoding must decode to the described value. Our
//! encoding must equal the reference's except where the spec leaves the
//! choice open and the reference does not pick the smallest form (the spec
//! says serializers SHOULD use it):
//! - floats that float 32 holds exactly (the reference always writes
//!   float 64 for non-integral numbers);
//! - 64-bit integers given as BigInt (always int 64 / uint 64 there).
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde_json::Value as Json;
use utilify_msgpack::{Extension, Integer, Map, Timestamp, Value, decode, encode};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The described value, and whether our encoding may differ.
fn value(d: &Json, may_differ: &mut bool) -> Value {
    let s = |k: &str| d[k].as_str().unwrap();
    match s("t") {
        "nil" => Value::Nil,
        "bool" => Value::Bool(d["v"].as_bool().unwrap()),
        "int" => {
            let n: i128 = s("v").parse().unwrap();
            if n.unsigned_abs() > (1 << 53) {
                *may_differ = true;
            }
            Value::Integer(Integer::try_from(n).unwrap())
        }
        "float" => {
            let f = f64::from_bits(u64::from_str_radix(s("bits"), 16).unwrap());
            if f64::from(f as f32).to_bits() == f.to_bits() {
                *may_differ = true;
            }
            Value::Float(f)
        }
        "str" => Value::from(s("v")),
        "bin" => Value::Binary(hex(s("v"))),
        "ext" => Value::Extension(Extension::new(
            i8::try_from(d["type"].as_i64().unwrap()).unwrap(),
            hex(s("v")),
        )),
        "ts" => Value::Timestamp(
            Timestamp::new(
                s("s").parse().unwrap(),
                u32::try_from(d["ns"].as_u64().unwrap()).unwrap(),
            )
            .unwrap(),
        ),
        "array" => Value::from(
            d["v"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| value(x, may_differ))
                .collect::<Vec<_>>(),
        ),
        "map" => Value::Map(
            d["v"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (value(&p[0], may_differ), value(&p[1], may_differ)))
                .collect::<Map>(),
        ),
        t => panic!("unknown tag {t}"),
    }
}

#[test]
fn msgpack_js_encodings() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reference/msgpack-js.json"
    );
    let doc: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    assert!(cases.len() >= 400);
    let (mut same, mut differ) = (0, 0);
    for (i, case) in cases.iter().enumerate() {
        let mut may_differ = false;
        let expected = value(&case["value"], &mut may_differ);
        let bytes = hex(case["msgpack"].as_str().unwrap());
        let got = decode(&bytes).unwrap();
        if got != expected {
            panic!(
                "case {i}: decode differs: {}",
                first_difference(&got, &expected)
            );
        }
        let ours = encode(&expected).unwrap();
        if ours == bytes {
            same += 1;
        } else {
            assert!(may_differ, "case {i}: unexplained encoding difference");
            assert!(ours.len() < bytes.len(), "case {i}: ours must be smaller");
            differ += 1;
        }
    }
    assert!(same > 200, "{same} identical, {differ} smaller");
}

/// The first leaf where two values differ (for failure messages).
fn first_difference(a: &Value, b: &Value) -> String {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y.iter())
            .find(|(p, q)| p != q)
            .map_or_else(String::new, |(p, q)| first_difference(p, q)),
        (Value::Map(x), Value::Map(y)) if x.len() == y.len() => x
            .iter()
            .zip(y.iter())
            .find(|(p, q)| p != q)
            .map_or_else(String::new, |(p, q)| {
                if p.0 != q.0 {
                    first_difference(&p.0, &q.0)
                } else {
                    first_difference(&p.1, &q.1)
                }
            }),
        _ => format!("{a:?} vs {b:?}"),
    }
}
