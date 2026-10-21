//! `serde_json` conversions (run with `--features serde_json`): the lossy
//! cases documented in the crate docs, exactness elsewhere, and agreement
//! with `serde_json` (a black-box oracle) on the JSONTestSuite `y_` files.
#![cfg(feature = "alloc")]
#![cfg(feature = "serde_json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::path::PathBuf;

use serde_json::json;
use utilify_js_json::{JsString, Object, Value, json_parse, parse_bytes, stringify};

#[test]
fn to_serde_json_documents_its_losses() {
    let v =
        json_parse(r#"{"b": 1, "2": [1e400, -1e400, -0, 0.5, 9007199254740993], "a": "\ud800x"}"#)
            .unwrap();
    let mut o = Object::new();
    o.insert("n", Value::Number(f64::NAN));
    let nan = Value::from(o);
    let j = serde_json::Value::from(&v);
    // Infinity -> null; -0 kept as -0.0; 2^53 + 1 rounded by JSON.parse.
    assert_eq!(j["2"][0], json!(null));
    assert_eq!(j["2"][1], json!(null));
    assert!(j["2"][2].as_f64().unwrap().is_sign_negative());
    assert!(j["2"][2].is_f64());
    assert_eq!(j["2"][3], json!(0.5));
    assert_eq!(j["2"][4], json!(9_007_199_254_740_992_i64));
    // Lone surrogate -> U+FFFD.
    assert_eq!(j["a"], json!("\u{FFFD}x"));
    assert_eq!(j["b"], json!(1));
    assert!(j["b"].is_i64());
    assert_eq!(serde_json::Value::from(nan), json!({"n": null}));
}

#[test]
fn from_serde_json_is_exact_within_doubles() {
    let j = json!({"z": [1, -2, 0.1, u64::MAX, i64::MIN, "😀", null, true], "1": {}});
    let v = Value::from(&j);
    assert_eq!(
        stringify(&v),
        r#"{"1":{},"z":[1,-2,0.1,18446744073709552000,-9223372036854776000,"😀",null,true]}"#
    );
    assert_eq!(Value::from(j.clone()), v);
    // Round trip back is exact for these values except the rounded integers.
    let back = serde_json::Value::from(&v);
    assert_eq!(back["z"][2], json!(0.1));
    assert_eq!(back["z"][5], json!("😀"));
}

#[test]
fn object_order_is_handed_over_in_ecmascript_order() {
    let v = json_parse(r#"{"b":0,"10":1,"a":2,"2":3}"#).unwrap();
    let keys: Vec<String> = v
        .as_object()
        .unwrap()
        .keys()
        .map(JsString::to_string_lossy)
        .collect();
    assert_eq!(keys, ["2", "10", "b", "a"]);
    // serde_json's default map sorts keys (without `preserve_order`).
    let j = serde_json::Value::from(&v);
    assert_eq!(j.as_object().unwrap().len(), 4);
    assert_eq!(j["10"], json!(1));
}

#[test]
fn deep_values_convert_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let d = utilify_js_json::DEFAULT_MAX_DEPTH;
            let text = "[".repeat(d) + &"]".repeat(d);
            let v = utilify_js_json::parse(&text).unwrap();
            let j = serde_json::Value::from(&v);
            let back = Value::from(&j);
            assert_eq!(back, v);
            // serde_json's own drop recurses; release it level by level.
            let mut cur = j;
            while let serde_json::Value::Array(mut a) = cur {
                cur = a.pop().unwrap_or(serde_json::Value::Null);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Every `y_` file: our parse converted to `serde_json` equals
/// `serde_json`'s own parse, except where the documented differences
/// apply (lone surrogates, which serde_json rejects; integers beyond 2^53
/// and doubles, which we read as JS numbers).
#[test]
fn y_files_agree_with_serde_json() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/JSONTestSuite/test_parsing");
    let mut compared = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.starts_with("y_") {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        let ours = parse_bytes(&bytes).unwrap();
        let Ok(theirs) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let converted = serde_json::Value::from(&ours);
        // Compare as JS numbers (serde_json's numbers mapped through f64),
        // ignoring member order (serde_json's default map sorts keys).
        let theirs_js = serde_json::Value::from(&Value::from(&theirs));
        assert_eq!(theirs_js, converted, "{name}");
        // Back and forth again is stable (member order aside, which the
        // sorted map changed).
        assert_eq!(
            serde_json::Value::from(&Value::from(&converted)),
            converted,
            "{name}"
        );
        compared += 1;
    }
    assert!(compared >= 90, "{compared}");
}

/// Keys differing only in lone surrogates collide once they become UTF-8:
/// the member later in ECMAScript order wins.
#[test]
fn lossy_key_collisions_keep_the_later_member() {
    let v = json_parse(r#"{"\ud800":1,"\ud801":2,"�":3}"#).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 3);
    assert_eq!(serde_json::Value::from(&v), json!({"\u{FFFD}": 3}));
    let v = json_parse(r#"{"\udfff":[1],"a":0,"\ud800":{"x":[]}}"#).unwrap();
    assert_eq!(
        serde_json::Value::from(&v),
        json!({"\u{FFFD}": {"x": []}, "a": 0})
    );
    // Not a collision: a repeated key in the text is already merged by
    // `JSON.parse` (last value, first position) before conversion.
    let v = json_parse(r#"{"b":1,"1":2,"b":3}"#).unwrap();
    assert_eq!(serde_json::Value::from(&v), json!({"1": 2, "b": 3}));
}

/// Through serde, the serializer receives both keys: `to_value` keeps the
/// later one, text output writes both.
#[cfg(feature = "serde")]
#[test]
fn lossy_key_collisions_through_serde() {
    let v = json_parse(r#"{"\ud800":1,"\ud801":2}"#).unwrap();
    assert_eq!(serde_json::to_value(&v).unwrap(), json!({"\u{FFFD}": 2}));
    assert_eq!(
        serde_json::to_string(&v).unwrap(),
        "{\"\u{FFFD}\":1,\"\u{FFFD}\":2}"
    );
}

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// A `serde_json` array nested `d` deep, built and dismantled without
/// recursion.
fn deep_json(d: usize) -> serde_json::Value {
    let mut v = serde_json::Value::Null;
    for _ in 0..d {
        v = serde_json::Value::Array(vec![v]);
    }
    v
}

fn drop_deep_json(mut v: serde_json::Value) {
    while let serde_json::Value::Array(mut a) = v {
        v = a.pop().unwrap_or(serde_json::Value::Null);
    }
}

#[test]
fn owned_conversion_consumes_deep_input_on_a_small_stack() {
    let j = deep_json(utilify_js_json::DEFAULT_MAX_DEPTH);
    on_small_stack(move || {
        let v = Value::from(j); // consumes and drops the input
        assert_eq!(
            stringify(&v).len(),
            2 * utilify_js_json::DEFAULT_MAX_DEPTH + 4
        );
    });
    let v = utilify_js_json::parse(&("[".repeat(1024) + &"]".repeat(1024))).unwrap();
    on_small_stack(move || {
        let j = serde_json::Value::from(v); // our input drops iteratively
        drop_deep_json(j);
    });
}

#[test]
fn replaced_members_are_dismantled_on_a_small_stack() {
    let d = utilify_js_json::DEFAULT_MAX_DEPTH - 1;
    let text = format!(
        r#"{{"\ud800":{}{},"\ud801":1}}"#,
        "[".repeat(d),
        "]".repeat(d)
    );
    let v = json_parse(&text).unwrap();
    on_small_stack(move || {
        let j = serde_json::Value::from(&v);
        assert_eq!(j, json!({"\u{FFFD}": 1}));
    });
}
