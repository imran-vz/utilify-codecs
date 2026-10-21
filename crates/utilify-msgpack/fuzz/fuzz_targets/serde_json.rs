//! Conversion to and from `serde_json::Value` never panics; strict
//! conversions round trip; JSON text converts both ways.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_msgpack::{
    DecodeOptions, FromJsonOptions, ToJsonOptions, from_serde_json, to_serde_json,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = DecodeOptions::new().allow_invalid_utf8(true).decode(data) {
        let _ = to_serde_json(&v, &ToJsonOptions::STRICT);
        if let Ok(j) = to_serde_json(&v, &ToJsonOptions::LENIENT.max_key_text(1 << 16)) {
            let back = from_serde_json(&j, &FromJsonOptions::new()).unwrap();
            let again = to_serde_json(&back, &ToJsonOptions::LENIENT).unwrap();
            assert!(same(&again, &j), "{again} vs {j}");
        }
    }
    if let Ok(j) = serde_json::from_slice::<serde_json::Value>(data) {
        let v = from_serde_json(&j, &FromJsonOptions::new()).unwrap();
        let again = to_serde_json(&v, &ToJsonOptions::STRICT).unwrap();
        assert!(same(&again, &j), "{again} vs {j}");
    }
});

/// Equal, with numbers compared by value (integral doubles become
/// MessagePack Integers, so `1.0` comes back as `1`). serde_json's parser
/// limits nesting to 128, so recursion is fine here.
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value as J;
    match (a, b) {
        (J::Number(x), J::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (J::Array(x), J::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (J::Object(x), J::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}
