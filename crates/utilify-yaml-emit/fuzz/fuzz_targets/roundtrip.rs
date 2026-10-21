//! Output loads back to the same value with saphyr.
#![no_main]

use libfuzzer_sys::fuzz_target;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use utilify_js_json::{JsString, Value};
use utilify_yaml_emit::KeyOrder;

#[path = "input.rs"]
mod input;

fn strings_ok(v: &Value) -> bool {
    // Lone surrogates have no Rust string form.
    let ok = |s: &JsString| s.is_well_formed();
    match v {
        Value::String(s) => ok(s),
        Value::Array(a) => a.iter().all(strings_ok),
        Value::Object(o) => o.iter().all(|(k, v)| ok(k) && strings_ok(v)),
        _ => true,
    }
}

fn same(v: &Value, y: &Yaml<'_>, ordered: bool) -> bool {
    match (v, y) {
        (Value::Null, Yaml::Value(Scalar::Null)) => true,
        (Value::Bool(a), Yaml::Value(Scalar::Boolean(b))) => a == b,
        (Value::Number(a), Yaml::Value(Scalar::Integer(b))) => {
            *a == *b as f64 && !(*a == 0.0 && a.is_sign_negative())
        }
        (Value::Number(a), Yaml::Value(Scalar::FloatingPoint(b))) => {
            let b = b.into_inner();
            (a.is_nan() && b.is_nan()) || (*a == b && a.is_sign_negative() == b.is_sign_negative())
        }
        (Value::String(a), Yaml::Value(Scalar::String(b))) => a.eq_str(b),
        (Value::Array(a), Yaml::Sequence(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y, ordered))
        }
        (Value::Object(a), Yaml::Mapping(b)) => {
            a.len() == b.len()
                && if ordered {
                    a.iter_insertion_order()
                        .zip(b.iter())
                        .all(|((k1, v1), (k2, v2))| {
                            matches!(k2, Yaml::Value(Scalar::String(k)) if k1.eq_str(k))
                                && same(v1, v2, ordered)
                        })
                } else {
                    a.iter().all(|(k, v1)| {
                        b.iter().any(|(k2, v2)| {
                            matches!(k2, Yaml::Value(Scalar::String(s)) if k.eq_str(s))
                                && same(v1, v2, ordered)
                        })
                    })
                }
        }
        _ => false,
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let opts = input::options(&data[..2]);
    let v = input::value(&data[2..]);
    if !strings_ok(&v) {
        return;
    }
    let yaml = utilify_yaml_emit::to_yaml_with(&v, &opts).expect("emits");
    let docs =
        Yaml::load_from_str(&yaml).unwrap_or_else(|e| panic!("saphyr rejected {yaml:?}: {e}"));
    assert_eq!(docs.len(), 1, "{yaml:?}");
    assert!(
        same(&v, &docs[0], opts.get_key_order() == KeyOrder::Insertion),
        "{v}\n{yaml:?}\n{:?}",
        docs[0]
    );
});
