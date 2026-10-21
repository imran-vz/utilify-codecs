//! Emitted YAML loads back to the same value with an independent YAML 1.2
//! parser (`saphyr`, core schema), for every preset and many option
//! combinations, over the value corpus.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod common;

use common::saphyr_load::{load, same, well_formed};
use common::{fixture_cases, js_value, str_field};
use utilify_js_json::Value;
use utilify_yaml_emit::{
    ErrorKind, KeyOrder, LoneSurrogates, Options, QuoteStyle, Schema, to_yaml_with,
};

/// The value corpus (`tools/reference/yaml-emit/gen.mjs`) without values
/// holding lone surrogates, which saphyr's Rust strings cannot represent.
fn corpus() -> Vec<Value> {
    fixture_cases("corpus.json")
        .iter()
        .map(|c| js_value(&str_field(c, "json")))
        .filter(well_formed)
        .collect()
}

fn option_matrix() -> Vec<(String, Options)> {
    let mut v = vec![
        ("YAML_1_2".to_string(), Options::YAML_1_2),
        ("YAML_1_1_SAFE".to_string(), Options::YAML_1_1_SAFE),
        (
            "ECMAScript key order".to_string(),
            Options::YAML_1_2.key_order(KeyOrder::EcmaScript),
        ),
    ];
    for indent in [1, 3, 4, 9] {
        v.push((format!("indent {indent}"), Options::YAML_1_2.indent(indent)));
    }
    for w in [None, Some(1), Some(20), Some(200)] {
        v.push((format!("width {w:?}"), Options::YAML_1_2.line_width(w)));
    }
    for f in [0, 1, 2] {
        v.push((format!("flow {f}"), Options::YAML_1_2.flow_level(Some(f))));
    }
    v.push((
        "double quotes".into(),
        Options::YAML_1_2.quote_style(QuoteStyle::Double),
    ));
    v.push((
        "no block scalars".into(),
        Options::YAML_1_2.block_scalars(false),
    ));
    v.push((
        "1.1 + flow + indent 3".into(),
        Options::YAML_1_2
            .schema(Schema::Yaml11Safe)
            .flow_level(Some(1))
            .indent(3),
    ));
    v
}

#[test]
fn saphyr_reads_back_the_corpus() {
    let corpus = corpus();
    assert!(corpus.len() > 10_000);
    let mut failures = Vec::new();
    for (name, opts) in option_matrix() {
        let ordered = opts.get_key_order() == KeyOrder::Insertion;
        for v in &corpus {
            let yaml = to_yaml_with(v, &opts).expect("emits");
            match load(&yaml) {
                Ok(back) if same(v, &back, ordered) => {}
                Ok(back) => failures.push(format!("[{name}] {v}\n{yaml:?}\n-> {back}")),
                Err(e) => failures.push(format!("[{name}] {v}\n{yaml:?}\n-> {e}")),
            }
        }
    }
    if !failures.is_empty() {
        let n = failures.len();
        failures.truncate(10);
        panic!("{n} failures:\n{}", failures.join("\n\n"));
    }
}

/// With `LoneSurrogates::Reject` every output is valid Unicode: values
/// holding a lone surrogate fail, the rest are written as by default.
#[test]
fn reject_lone_surrogates() {
    let strict = Options::YAML_1_2.lone_surrogates(LoneSurrogates::Reject);
    let mut rejected = 0;
    for c in fixture_cases("corpus.json") {
        let v = js_value(&str_field(&c, "json"));
        match to_yaml_with(&v, &strict) {
            Err(e) if matches!(e.kind(), ErrorKind::LoneSurrogate { .. }) => {
                let ErrorKind::LoneSurrogate { unit } = *e.kind() else {
                    unreachable!()
                };
                assert!(!well_formed(&v), "{v}");
                assert!((0xD800..=0xDFFF).contains(&unit));
                rejected += 1;
            }
            Ok(yaml) => {
                assert!(well_formed(&v), "{v}");
                assert_eq!(Ok(yaml), to_yaml_with(&v, &Options::YAML_1_2));
            }
            Err(e) => panic!("{v}: {e}"),
        }
    }
    assert!(rejected > 100);
}
