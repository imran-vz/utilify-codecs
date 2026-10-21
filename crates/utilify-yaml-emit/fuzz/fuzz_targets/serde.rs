//! The serde path: JSON (via serde_json) written with `to_string_with`
//! reads back through saphyr-parser as the same value, and the serializer
//! never panics.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "input.rs"]
#[allow(dead_code)]
mod input;
#[path = "../../tests/model/mod.rs"]
#[allow(dead_code)]
mod model;

fn canon(v: &serde_json::Value) -> model::Canon {
    use model::{Canon, Sv};
    match v {
        serde_json::Value::Null => Canon::Scalar(Sv::Null, None, None),
        serde_json::Value::Bool(b) => Canon::Scalar(Sv::Bool(*b), None, None),
        serde_json::Value::Number(n) => Canon::Scalar(
            if let Some(i) = n.as_i64() {
                Sv::Int(i.into())
            } else if let Some(u) = n.as_u64() {
                Sv::Int(u.into())
            } else {
                Sv::Float(n.as_f64().unwrap_or(f64::NAN))
            },
            None,
            None,
        ),
        serde_json::Value::String(s) => Canon::Scalar(Sv::Str(s.clone()), None, None),
        serde_json::Value::Array(a) => Canon::Seq(a.iter().map(canon).collect(), None, None),
        serde_json::Value::Object(o) => Canon::Map(
            o.iter()
                .map(|(k, v)| (Canon::Scalar(Sv::Str(k.clone()), None, None), canon(v)))
                .collect(),
            None,
            None,
        ),
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let opts = input::options(&data[..2]);
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&data[2..]) else {
        // Not JSON: still serialize the text, as a string and as bytes.
        let s = String::from_utf8_lossy(&data[2..]);
        let _ = utilify_yaml_emit::to_string_with(&s, &opts);
        return;
    };
    let yaml = match utilify_yaml_emit::to_string_with(&v, &opts) {
        Ok(y) => y,
        Err(e) => {
            assert!(
                matches!(
                    e.kind(),
                    utilify_yaml_emit::ErrorKind::DepthLimitExceeded { .. }
                ),
                "{e}"
            );
            return;
        }
    };
    let (docs, _) = model::parse(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
    assert_eq!(docs.len(), 1, "{yaml}");
    assert!(
        model::same(&canon(&v), &docs[0]),
        "{v}\n{yaml}\n{:?}",
        docs[0]
    );
});
