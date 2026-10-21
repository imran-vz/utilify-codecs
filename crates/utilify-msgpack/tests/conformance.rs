//! kawanet/msgpack-test-suite (MIT, © 2017-2018 Yusuke Kawasaki; fetched by
//! `tools/msgpack/fetch-test-suite.sh`, licence in
//! `tests/fixtures/msgpack-test-suite/LICENSE`).
//!
//! Every listed encoding must decode to the case's value, and encoding the
//! value must give one of the listed encodings of the smallest size for
//! its type (the
//! suite lists `d3 7f ff …` first for 2^63-1, where uint 64 is as small).
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::Value as Json;
use utilify_msgpack::{Extension, Integer, Map, Timestamp, Value, decode, encode};

fn hex(s: &str) -> Vec<u8> {
    let s = s.replace('-', "");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn text(j: &Json) -> String {
    j.as_js_string().unwrap().to_rust_string().unwrap()
}

/// The expected value, and whether a decoded number may be a float of the
/// same value (the suite lists float encodings of integers too).
fn expected(case: &utilify_js_json::Object) -> Value {
    if let Some(b) = case.get("bignum") {
        return Value::Integer(Integer::try_from(text(b).parse::<i128>().unwrap()).unwrap());
    }
    let (kind, v) = case.iter().find(|(k, _)| *k != "msgpack").unwrap();
    let kind = kind.to_rust_string().unwrap();
    match kind.as_str() {
        "nil" => Value::Nil,
        "bool" => Value::Bool(v.as_bool().unwrap()),
        "binary" => Value::Binary(hex(&text(v))),
        "number" | "string" | "array" | "map" => json_value(v),
        "timestamp" => {
            let a = v.as_array().unwrap();
            Value::Timestamp(
                Timestamp::new(a[0].as_f64().unwrap() as i64, a[1].as_f64().unwrap() as u32)
                    .unwrap(),
            )
        }
        "ext" => {
            let a = v.as_array().unwrap();
            Value::Extension(Extension {
                type_id: a[0].as_f64().unwrap() as i8,
                data: hex(&text(&a[1])),
            })
        }
        other => panic!("unknown kind {other}"),
    }
}

fn json_value(v: &Json) -> Value {
    match v {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) if n.fract() == 0.0 && n.abs() < 1e19 => {
            if *n < 0.0 {
                Value::from(*n as i64)
            } else {
                Value::from(*n as u64)
            }
        }
        Json::Number(n) => Value::Float(*n),
        Json::String(s) => Value::from(s.to_rust_string().unwrap()),
        Json::Array(a) => Value::from(a.iter().map(json_value).collect::<Vec<_>>()),
        Json::Object(o) => {
            let mut m = Map::new();
            for (k, v) in o.iter_insertion_order() {
                m.push(Value::from(k.to_rust_string().unwrap()), json_value(v));
            }
            Value::Map(m)
        }
    }
}

/// Integers and floats of the same value are the same "number".
fn same_number(a: &Value, b: &Value) -> bool {
    let num = |v: &Value| match v {
        Value::Integer(n) => Some(n.as_f64()),
        Value::Float(f) => Some(*f),
        _ => None,
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

#[test]
fn msgpack_test_suite() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/msgpack-test-suite/msgpack-test-suite.json"
    );
    let doc = utilify_js_json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut cases = 0;
    let mut encodings = 0;
    for (file, list) in doc.as_object().unwrap().iter() {
        for case in list.as_array().unwrap().iter() {
            let case = case.as_object().unwrap();
            let want = expected(case);
            let forms = case.get("msgpack").unwrap().as_array().unwrap();
            let all: Vec<Vec<u8>> = forms.iter().map(|f| hex(&text(f))).collect();
            let ours = encode(&want).unwrap();
            // Forms of the same type (the suite also lists floats for integers).
            let smallest = all
                .iter()
                .filter(|b| decode(b).ok().as_ref() == Some(&want))
                .map(Vec::len)
                .min()
                .unwrap();
            assert!(
                all.contains(&ours) && ours.len() == smallest,
                "{file}: encode {want:?} gave {ours:02x?}"
            );
            for bytes in all {
                let got = decode(&bytes).unwrap_or_else(|e| panic!("{file}: {bytes:02x?}: {e}"));
                assert!(
                    same_number(&got, &want),
                    "{file}: {bytes:02x?} gave {got:?}, want {want:?}"
                );
                #[cfg(feature = "serde")]
                {
                    // The serde path decodes the same values.
                    let via_serde: Value = utilify_msgpack::from_slice(&bytes).unwrap();
                    assert_eq!(via_serde, got, "{file}: serde {bytes:02x?}");
                    assert_eq!(
                        utilify_msgpack::to_vec(&got).unwrap(),
                        encode(&got).unwrap()
                    );
                }
                encodings += 1;
            }
            cases += 1;
        }
    }
    assert!(
        cases == 85 && encodings == 233,
        "{cases} cases, {encodings} encodings"
    );
}
