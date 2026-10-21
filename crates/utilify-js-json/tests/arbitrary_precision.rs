//! `serde_json` with `arbitrary_precision`: numbers keep their text, which
//! must be read as `JSON.parse` reads it. Run with
//! `cargo test -p utilify-js-json --features serde,serde_json,serde_json/arbitrary_precision`;
//! without that feature these tests return early.
#![cfg(all(feature = "serde", feature = "serde_json"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{Value, json_parse, stringify};

/// Whether `serde_json` was built with `arbitrary_precision` (only then does
/// it accept a number outside the `f64` range).
fn arbitrary_precision() -> bool {
    serde_json::from_str::<serde_json::Value>("1e400").is_ok()
}

const TEXT: &str =
    "[1e400,-1e400,1e-400,-1e-400,0.1,1.5,9007199254740993,123456789012345678901234567890,-0,1E2]";

#[test]
fn conversion_reads_number_text_like_json_parse() {
    if !arbitrary_precision() {
        return;
    }
    let j: serde_json::Value = serde_json::from_str(TEXT).unwrap();
    let v = Value::from(&j);
    assert_eq!(stringify(&v), stringify(&json_parse(TEXT).unwrap()));
    let a = v.as_array().unwrap();
    assert_eq!(a[0], Value::Number(f64::INFINITY));
    assert_eq!(a[1], Value::Number(f64::NEG_INFINITY));
    assert!(matches!(a[3], Value::Number(z) if z == 0.0 && z.is_sign_negative()));
    assert_eq!(Value::from(j), v); // owned path too
}

/// The generic `Deserialize` does not interpret serde_json's private
/// number representation: such values stay objects. The documented route is
/// the explicit conversion.
#[test]
fn generic_deserialize_keeps_maps_as_objects() {
    if !arbitrary_precision() {
        return;
    }
    let v: Value = serde_json::from_str("1e-400").unwrap();
    assert!(v.as_object().is_some(), "{v:?}");
    let j: serde_json::Value = serde_json::from_str("1e-400").unwrap();
    assert_eq!(Value::from(&j), Value::Number(0.0));
}

#[test]
fn minus_zero_keeps_its_sign() {
    if !arbitrary_precision() {
        return;
    }
    for text in ["-0", "-0.0", "-0e5"] {
        let j: serde_json::Value = serde_json::from_str(text).unwrap();
        let v = Value::from(&j);
        assert!(
            matches!(v, Value::Number(z) if z == 0.0 && z.is_sign_negative()),
            "{text}"
        );
        let owned = Value::from(j);
        assert_eq!(stringify(&owned), "0");
        assert!(
            matches!(owned, Value::Number(z) if z.is_sign_negative()),
            "{text}"
        );
    }
}

/// Number tokens of any length use the exact conversion (no cutoff):
/// `1` followed by 2^26 zeros and `e-(2^26 + 1)` is exactly 0.1.
#[test]
fn huge_tokens_convert_exactly() {
    if !arbitrary_precision() {
        return;
    }
    let n = 1 << 26;
    let text = format!("1{}e-{}", "0".repeat(n), n + 1);
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(Value::from(&j), Value::Number(0.1));
    assert_eq!(Value::from(j), Value::Number(0.1));
}
