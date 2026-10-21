//! Shared helpers for the integration tests.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)] // test code

use std::path::PathBuf;

use utilify_js_json::{ParseOptions, Value};

/// Loads `tests/fixtures/<name>` and returns its `cases` array.
pub fn fixture_cases(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let doc = utilify_js_json::parse(&text).expect("fixture is JSON");
    match doc.get("cases") {
        Some(Value::Array(a)) => a.to_vec(),
        _ => panic!("{name}: no cases"),
    }
}

/// A string member of a fixture case.
pub fn str_field(case: &Value, key: &str) -> String {
    case.get(key)
        .and_then(Value::as_js_string)
        .unwrap_or_else(|| panic!("missing {key}"))
        .to_rust_string()
        .expect("well-formed")
}

/// Parses JSON text the way `JSON.parse` does (lone surrogates, `1e999`).
pub fn js_value(json: &str) -> Value {
    ParseOptions::JSON_PARSE
        .max_depth(usize::MAX)
        .parse(json)
        .expect("valid JSON")
}

/// Compares `actual` with `expected` for every case, panicking with a
/// summary of the first few differences.
pub fn check_all(name: &str, results: impl Iterator<Item = (String, String, String)>) {
    let mut total = 0;
    let mut bad = Vec::new();
    for (label, actual, expected) in results {
        total += 1;
        if actual != expected {
            bad.push((label, actual, expected));
        }
    }
    if !bad.is_empty() {
        let mut msg = format!("{name}: {} of {total} cases differ\n", bad.len());
        for (label, actual, expected) in bad.iter().take(12) {
            msg.push_str(&format!(
                "--- {label}\n  expected {expected:?}\n  actual   {actual:?}\n"
            ));
        }
        panic!("{msg}");
    }
    assert!(total > 0, "{name}: no cases");
}

pub mod saphyr_load;
