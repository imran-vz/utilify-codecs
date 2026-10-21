//! `serde_json` conversions on arbitrary parsed values: no panics, the
//! output is always valid for serde_json, and converting back and forth is
//! a fixed point after the first trip (member order aside).
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_js_json::{Value, json_parse};

/// `serde_json::from_str` refuses nesting beyond 128 levels (its recursion
/// limit), so the text re-parse check only runs below that.
const ORACLE_DEPTH: usize = 120;

/// Nesting depth, computed without recursion.
fn depth(v: &Value) -> usize {
    let mut max = 0;
    let mut stack = vec![(v, 0usize)];
    while let Some((v, d)) = stack.pop() {
        max = max.max(d);
        match v {
            Value::Array(a) => stack.extend(a.iter().map(|x| (x, d + 1))),
            Value::Object(o) => stack.extend(o.values().map(|x| (x, d + 1))),
            _ => {}
        }
    }
    max
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(v) = json_parse(text) else {
        return;
    };
    // Conversion in both directions at any depth the parser allows.
    let j = serde_json::Value::from(&v);
    let back = Value::from(&j);
    assert_eq!(serde_json::Value::from(&back), j);
    assert_eq!(serde_json::Value::from(Value::from(j.clone())), j);
    // serde_json's own text output parses back to the same value.
    if depth(&v) <= ORACLE_DEPTH {
        let printed = j.to_string();
        let reparsed: serde_json::Value =
            serde_json::from_str(&printed).expect("converted value prints as valid JSON");
        assert_eq!(serde_json::Value::from(&Value::from(&reparsed)), j);
    }
});
