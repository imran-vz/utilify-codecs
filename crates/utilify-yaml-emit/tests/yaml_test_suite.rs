//! The JSON form of every YAML test suite case (yaml-test-suite data
//! release 2022-01-17, MIT licence, fetched by
//! `tools/yaml-emit/fetch_yaml_test_suite.mjs`; it includes the YAML 1.2
//! specification examples) is written as YAML and read back by saphyr.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

mod common;

use common::fixture_cases;
use common::saphyr_load::{load, same};
use common::{js_value, str_field};
use utilify_yaml_emit::{KeyOrder, Options, QuoteStyle, to_yaml_with};

#[test]
fn yaml_test_suite_values_round_trip() {
    let cases = fixture_cases("yaml_test_suite.json");
    assert!(cases.len() > 250);
    let presets = [
        Options::YAML_1_2,
        Options::YAML_1_1_SAFE,
        Options::YAML_1_2.key_order(KeyOrder::EcmaScript),
        Options::YAML_1_2.flow_level(Some(0)),
        Options::YAML_1_2.flow_level(Some(1)).indent(4),
        Options::YAML_1_2.line_width(Some(20)),
        Options::YAML_1_2
            .quote_style(QuoteStyle::Double)
            .block_scalars(false),
    ];
    let mut failures = Vec::new();
    for c in &cases {
        let id = str_field(c, "id");
        let value = js_value(&str_field(c, "json"));
        for opts in &presets {
            let yaml = to_yaml_with(&value, opts).expect("emits");
            let ordered = opts.get_key_order() == KeyOrder::Insertion;
            match load(&yaml) {
                Ok(back) if same(&value, &back, ordered) => {}
                other => failures.push(format!("{id}: {value}\n{yaml:?}\n{other:?}")),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
