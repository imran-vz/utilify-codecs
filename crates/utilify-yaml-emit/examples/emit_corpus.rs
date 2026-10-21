//! Writes every value of a fixture corpus as YAML with several presets, so
//! `tools/reference/yaml-emit/verify.mjs` (js-yaml) and
//! `tools/yaml-emit/verify_python.py` (PyYAML, ruamel.yaml) can check that
//! other loaders read the output back to the same value. A few targeted
//! regression values (indicator-led flow scalars, YAML 1.1 number look-alikes,
//! keys around the 1024-character implicit-key limit) are always added.
//!
//!     cargo run -p utilify-yaml-emit --example emit_corpus -- IN.json... > OUT.json
//!
//! Each input is a fixture file (`{"cases": [{"json": "..."}, ...]}`). The
//! output is `[{"json": "...", "preset": "...", "yaml": "..."}, ...]`.
//!
//! Each value is written through `to_yaml_with` (`utilify_js_json::Value`) and,
//! for the `*_SERDE` presets, through the serde `Serializer` as a
//! `serde_json::Value` (whose JSON text is then recorded, since serde_json
//! reads some numbers differently: `-0` is `0`, large integers stay exact).
//! Values serde_json cannot hold (lone surrogates) are skipped there.

use utilify_js_json::{JsString, Object, ParseOptions, Value, stringify};
use utilify_yaml_emit::{Options, to_yaml_with};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let presets = [
        ("YAML_1_2", Options::YAML_1_2),
        ("YAML_1_1_SAFE", Options::YAML_1_1_SAFE),
        ("YAML_1_2_FLOW", Options::YAML_1_2.flow_level(Some(1))),
        ("YAML_1_2_FLOW0", Options::YAML_1_2.flow_level(Some(0))),
        (
            "YAML_1_1_SAFE_FLOW0",
            Options::YAML_1_1_SAFE.flow_level(Some(0)),
        ),
        (
            "YAML_1_1_SAFE_NARROW",
            Options::YAML_1_1_SAFE.line_width(Some(30)).indent(3),
        ),
    ];
    let serde_presets = [
        ("YAML_1_2_SERDE", Options::YAML_1_2),
        ("YAML_1_1_SAFE_SERDE", Options::YAML_1_1_SAFE),
        (
            "YAML_1_1_SAFE_SERDE_FLOW0",
            Options::YAML_1_1_SAFE.flow_level(Some(0)),
        ),
    ];
    let mut out = utilify_js_json::Array::new();
    let mut emit = |json: &JsString| -> Result<(), Box<dyn std::error::Error>> {
        let value = ParseOptions::JSON_PARSE
            .max_depth(usize::MAX)
            .parse_js_string(json)?;
        for (name, opts) in &presets {
            let mut rec = Object::new();
            rec.insert("json", json.clone());
            rec.insert("preset", *name);
            rec.insert("yaml", JsString::from(to_yaml_with(&value, opts)?.as_str()));
            out.push(Value::Object(rec));
        }
        let Ok(text) = json.to_rust_string() else {
            return Ok(());
        };
        let Ok(sj) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Ok(());
        };
        let normalized = serde_json::to_string(&sj)?;
        for (name, opts) in &serde_presets {
            let mut rec = Object::new();
            rec.insert("json", normalized.as_str());
            rec.insert("preset", *name);
            let yaml = utilify_yaml_emit::to_string_with(&sj, opts)?;
            rec.insert("yaml", yaml.as_str());
            out.push(Value::Object(rec));
        }
        Ok(())
    };
    for json in extra_cases() {
        emit(&JsString::from(json.as_str()))?;
    }
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path)?;
        let doc = utilify_js_json::parse(&text)?;
        let Some(Value::Array(cases)) = doc.get("cases") else {
            return Err(format!("{path}: no cases").into());
        };
        for case in cases.iter() {
            let Some(json) = case.get("json").and_then(Value::as_js_string) else {
                continue;
            };
            emit(json)?;
        }
    }
    println!("{}", stringify(&Value::Array(out)));
    Ok(())
}

/// Targeted regression values, as JSON texts.
fn extra_cases() -> Vec<String> {
    let q = |s: &str| stringify(&Value::from(s));
    let mut strings: Vec<String> = Vec::new();
    // Every indicator and a few other ASCII characters, leading, alone and
    // followed by a letter, a space or another indicator.
    for c in "-?:,[]{}#&*!|>'\"%@`~=<.+ ".chars() {
        for rest in ["", "a", " a", "-", ":", "?", "1"] {
            strings.push(format!("{c}{rest}"));
        }
    }
    // YAML 1.1 number look-alikes.
    for s in [
        "1_e3", "1_0.5e1", "._", "_", "1_", "_1", "1e3", "1E3", "1e+3", "1.e3", ".1e3", "1_000e1",
        "1__0", "0_7", "0b_", "0x_", "+_", "-_1", "1.2.3", "1..", "..1", "1e3_", "1:2", "1:2:3.5",
        "-1:20", "0:0", "1_:1", "1e", "e1", "1-2", "1+2", "+.", "-.", ".", "..", "+1e", "0e0",
        "0o_", "0o__", "+0o_", "-0o_", "0o_7_", "+0x_", "-0b__", "0_", "+0_", "1:_", "1:0_",
        "1:2_3", "1:_2", "1_:2", "+0b+1", "-0x+1", "0O_", "0X_", "0B_",
    ] {
        strings.push(s.into());
    }
    let mut v: Vec<String> = Vec::new();
    for s in &strings {
        v.push(format!("[{}]", q(s)));
        v.push(format!("{{{}: 1}}", q(s)));
        v.push(format!("{{\"a\": {{{}: [{}]}}}}", q(s), q(s)));
    }
    // Keys around the implicit-key limit: plain, quoted, escape-expanded.
    for n in 1020..=1026 {
        for unit in ["k", "#k", "\u{1}", "é", "'"] {
            let key: String = unit.repeat(n / unit.chars().count().max(1));
            let key: String = key.chars().take(n).collect();
            v.push(format!("{{{}: 1}}", q(&key)));
            v.push(format!("[{{{}: [1]}}]", q(&key)));
        }
    }
    v
}
