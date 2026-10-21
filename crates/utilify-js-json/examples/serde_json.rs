//! Converting between this crate's ECMAScript value model and
//! `serde_json::Value` (feature `serde_json`).
//!
//! Run with `cargo run --example serde_json --features serde_json`.

use utilify_js_json::{Value, json_parse, stringify};

fn main() -> Result<(), utilify_js_json::Error> {
    // JSON.parse semantics: integer-like keys first, 1e400 is Infinity.
    let js = json_parse(r#"{"b": 1, "2": [1e400, -0], "a": "\ud800"}"#)?;
    assert_eq!(stringify(&js), r#"{"2":[null,0],"b":1,"a":"\ud800"}"#);

    // To serde_json: Infinity becomes null, -0 stays -0.0, the lone
    // surrogate becomes U+FFFD.
    let sj = serde_json::Value::from(&js);
    println!("serde_json: {sj}");

    // And back: exact for everything serde_json holds.
    let back = Value::from(&sj);
    println!("utilify-js-json: {}", stringify(&back));
    Ok(())
}
