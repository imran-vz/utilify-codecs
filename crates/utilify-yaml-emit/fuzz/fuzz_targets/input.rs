// Shared by the fuzz targets: turns fuzz bytes into options and a value.

use utilify_js_json::{Array, JsString, Object, ParseOptions, Value};
use utilify_yaml_emit::{KeyOrder, LoneSurrogates, Options, QuoteStyle, Schema};

pub fn options(b: &[u8]) -> Options {
    let g = |i: usize| b.get(i).copied().unwrap_or(0);
    let (a, c) = (g(0), g(1));
    Options::YAML_1_2
        .indent(1 + usize::from(a & 7))
        .line_width(match c % 5 {
            0 => None,
            1 => Some(80),
            2 => Some(usize::from(c >> 3)),
            3 => Some(20),
            _ => Some(1),
        })
        .flow_level(if a & 0x08 != 0 {
            Some(usize::from(a >> 6))
        } else {
            None
        })
        .schema(if a & 0x10 != 0 {
            Schema::Yaml11Safe
        } else {
            Schema::Core
        })
        .lone_surrogates(if a & 0x20 != 0 {
            LoneSurrogates::Reject
        } else {
            LoneSurrogates::Escape
        })
        .quote_style(if c & 0x40 != 0 {
            QuoteStyle::Double
        } else {
            QuoteStyle::Single
        })
        .block_scalars(c & 0x80 == 0)
        .key_order(if c & 0x20 != 0 {
            KeyOrder::EcmaScript
        } else {
            KeyOrder::Insertion
        })
}

/// JSON text if it parses, otherwise the bytes as UTF-16 code units
/// (arbitrary strings, including lone surrogates) in a small document.
pub fn value(b: &[u8]) -> Value {
    if let Ok(v) = ParseOptions::JSON_PARSE
        .max_depth(200)
        .parse(&String::from_utf8_lossy(b))
    {
        return v;
    }
    let units: Vec<u16> = b
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)]))
        .collect();
    let s = JsString::from_code_units(&units);
    let mut o = Object::new();
    o.insert(s.clone(), Value::String(s.clone()));
    o.insert(
        "k",
        Value::Array(Array::from(vec![Value::String(s.clone()), Value::Null])),
    );
    match b.first().map(|x| x % 3) {
        Some(0) => Value::String(s),
        Some(1) => Value::Array(Array::from(vec![Value::String(s)])),
        _ => Value::Object(o),
    }
}
