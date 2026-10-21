//! Deeply nested values on a 512 KiB stack (the size Utilify runs decoders
//! on): decoding, rendering, cloning, comparing and dropping must not recurse
//! on the call stack, and neither do schema parsing, default validation and
//! the canonical form.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{container, zz};
#[cfg_attr(not(feature = "utilify-js-json"), allow(unused_imports))]
use utilify_avro::{
    DEFAULT_MAX_DEPTH, DEFAULT_SCHEMA_MAX_DEPTH, Datum, DecodeOptions, Error, JsonOptions, Options,
    Schema, SchemaError, SchemaOptions, avro_to_json, decode_datum_exact, to_json,
};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("thread did not overflow or panic");
}

const LONG_LIST: &str = r#"{"type":"record","name":"LongList","fields":[{"name":"value","type":"long"},{"name":"next","type":["null","LongList"]}]}"#;

/// `levels` linked records: each is a record frame plus a union frame.
fn long_list(levels: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for i in 0..levels {
        b.extend(zz(i as i64));
        b.extend(zz(if i + 1 < levels { 1 } else { 0 }));
    }
    b
}

const TREE: &str =
    r#"{"type":"record","name":"N","fields":[{"name":"c","type":{"type":"array","items":"N"}}]}"#;

/// Each level: a record with an array holding one child.
fn tree(levels: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..levels - 1 {
        b.extend(zz(1));
    }
    b.extend(std::iter::repeat_n(0, levels));
    b
}

#[test]
fn decode_render_and_drop_at_the_default_limit() {
    on_small_stack(|| {
        let s = Schema::parse(LONG_LIST).unwrap();
        // depth = 2 * levels - 1 frames.
        let levels = DEFAULT_MAX_DEPTH / 2;
        let bytes = long_list(levels);
        let d = decode_datum_exact(&s, &bytes, &DecodeOptions::SPEC).unwrap();
        let text = to_json(&s, &d).unwrap();
        assert!(text.starts_with(r#"{"value":0,"next":{"LongList":{"value":1,"#));
        #[cfg(feature = "utilify-js-json")]
        {
            let v = utilify_avro::to_value(&s, s.root(), &d, &JsonOptions::COMPACT).unwrap();
            let _ = utilify_js_json::stringify_pretty(&v, 4);
        }
        let c = d.clone();
        assert_eq!(c, d);
        let _ = format!("{d:?}");
        drop(c);
        drop(d);

        // One level more is over the limit.
        let bytes = long_list(levels + 1);
        assert!(matches!(
            decode_datum_exact(&s, &bytes, &DecodeOptions::SPEC),
            Err(Error::DepthLimitExceeded { .. })
        ));

        let s = Schema::parse(TREE).unwrap();
        let bytes = tree(DEFAULT_MAX_DEPTH / 2);
        let d = decode_datum_exact(&s, &bytes, &DecodeOptions::SPEC).unwrap();
        let _ = to_json(&s, &d).unwrap();
        let file = container(TREE, None, &[(1, &bytes)]);
        let out = avro_to_json(&file, &Options::SPEC).unwrap();
        assert!(out.starts_with("[\n  {\n    \"c\": [\n"));
        drop(d);
    });
}

#[test]
fn much_deeper_values_with_a_raised_limit() {
    on_small_stack(|| {
        let s = Schema::parse(LONG_LIST).unwrap();
        let levels = 100_000;
        let opts = DecodeOptions::SPEC.max_depth(usize::MAX);
        let d = decode_datum_exact(&s, &long_list(levels), &opts).unwrap();
        let text = to_json(&s, &d).unwrap();
        assert!(text.ends_with(&"}}".repeat(levels - 1)));
        #[cfg(feature = "utilify-js-json")]
        {
            let v = utilify_avro::to_value(&s, s.root(), &d, &JsonOptions::COMPACT).unwrap();
            let _ = v.to_string();
        }
        let c = d.clone();
        assert!(c == d);
        drop(c);
        drop(d);
        // A hand-built deep datum drops iteratively too.
        let mut x = Datum::Null;
        for _ in 0..1_000_000 {
            x = Datum::Array(vec![Datum::Union(0, Box::new(x))]);
        }
        drop(x);
    });
}

#[test]
fn schema_depth_limit_on_a_small_stack() {
    on_small_stack(|| {
        // Nested arrays: one JSON level each.
        let nest = |n: usize| {
            let mut s = String::new();
            for _ in 0..n {
                s.push_str(r#"{"type":"array","items":"#);
            }
            s.push_str("\"int\"");
            for _ in 0..n {
                s.push('}');
            }
            s
        };
        let ok = nest(DEFAULT_SCHEMA_MAX_DEPTH - 1);
        let s = Schema::parse(&ok).unwrap();
        let _ = s.canonical_form().unwrap();
        let _ = s.fingerprint64().unwrap();
        let too_deep = nest(DEFAULT_SCHEMA_MAX_DEPTH + 1);
        assert!(matches!(
            Schema::parse(&too_deep),
            Err(SchemaError::DepthLimitExceeded { .. } | SchemaError::Json { .. })
        ));
        // Records nest three JSON levels per type level.
        let mut rec = String::new();
        let levels = DEFAULT_SCHEMA_MAX_DEPTH / 3 - 1;
        for i in 0..levels {
            rec.push_str(&format!(
                r#"{{"type":"record","name":"R{i}","fields":[{{"name":"f","default":{{}},"type":"#
            ));
        }
        rec.push_str(r#"{"type":"record","name":"Leaf","fields":[]}"#);
        for _ in 0..levels {
            rec.push_str("}]}");
        }
        let s = Schema::parse(&rec).unwrap();
        let _ = s.canonical_form().unwrap();
        // A deep default value is validated within the limit.
        let deep_default = format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"f","type":{},"default":{}}}]}}"#,
            nest(DEFAULT_SCHEMA_MAX_DEPTH - 8),
            "[".repeat(DEFAULT_SCHEMA_MAX_DEPTH - 8) + &"]".repeat(DEFAULT_SCHEMA_MAX_DEPTH - 8)
        );
        Schema::parse(&deep_default).unwrap();
    });
}

#[test]
#[cfg(feature = "utilify-js-json")]
fn deep_defaults_and_schemas_from_values() {
    // Review finding: `Schema::from_value` validated a deep default value
    // recursively and overflowed the stack.
    let deep = |n: usize| {
        format!(
            r#"{{"type":"record","name":"N","fields":[{{"name":"child","type":["null","N"],"default":{}}}]}}"#,
            "{\"child\":".repeat(n) + "null" + &"}".repeat(n)
        )
    };
    let n = 20_000;
    let value = utilify_js_json::ParseOptions::STRICT
        .max_depth(n + 20)
        .parse(&deep(n))
        .unwrap();
    on_small_stack(move || {
        assert!(matches!(
            Schema::from_value(&value, &SchemaOptions::SPEC),
            Err(SchemaError::DepthLimitExceeded { .. })
        ));
        let raised = SchemaOptions::SPEC.max_depth(n + 20);
        Schema::from_value(&value, &raised).unwrap();
        drop(value);
        // From text too, with the limit raised.
        Schema::parse_with(&deep(n), &raised).unwrap();
        // A schema nested far beyond the default limit: parsing and the
        // canonical form use no call-stack recursion.
        let levels = 50_000;
        let text = r#"{"type":"array","items":"#.repeat(levels) + "\"int\"" + &"}".repeat(levels);
        let s = Schema::parse_with(&text, &SchemaOptions::SPEC.max_depth(levels + 1)).unwrap();
        let c = s.canonical_form().unwrap();
        assert_eq!(c, text);
        let _ = s.fingerprint64().unwrap();
    });
}
