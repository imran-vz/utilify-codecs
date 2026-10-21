//! Output for the YAML 1.2.2 specification's examples and rules
//! (<https://yaml.org/spec/1.2.2/>), cited by section.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{JsString, Value, parse};
use utilify_yaml_emit::{
    Error, ErrorKind, KeyOrder, LoneSurrogates, MAX_INDENT, Options, Schema, to_yaml, to_yaml_with,
};

fn y(json: &str) -> String {
    to_yaml(&parse(json).expect("json")).expect("emits")
}

fn yo(json: &str, o: Options) -> String {
    to_yaml_with(&parse(json).expect("json"), &o).expect("emits")
}

#[test]
fn example_2_1_sequence_of_scalars() {
    assert_eq!(
        y(r#"["Mark McGwire","Sammy Sosa","Ken Griffey"]"#),
        "- Mark McGwire\n- Sammy Sosa\n- Ken Griffey\n"
    );
}

#[test]
fn example_2_2_mapping_scalars_to_scalars() {
    assert_eq!(
        y(r#"{"hr":65,"avg":0.278,"rbi":147}"#),
        "hr: 65\navg: 0.278\nrbi: 147\n"
    );
}

#[test]
fn example_2_3_mapping_scalars_to_sequences() {
    assert_eq!(
        y(r#"{"american":["Boston Red Sox","Detroit Tigers"],"national":["New York Mets"]}"#),
        "american:\n  - Boston Red Sox\n  - Detroit Tigers\nnational:\n  - New York Mets\n"
    );
}

#[test]
fn example_2_4_sequence_of_mappings() {
    // §8.2.1: a compact nested mapping starts on the entry's line.
    assert_eq!(
        y(r#"[{"name":"Mark McGwire","hr":65},{"name":"Sammy Sosa","hr":63}]"#),
        "- name: Mark McGwire\n  hr: 65\n- name: Sammy Sosa\n  hr: 63\n"
    );
}

#[test]
fn example_2_5_and_2_6_flow_collections() {
    let flow = Options::YAML_1_2.flow_level(Some(1));
    assert_eq!(
        yo(r#"[["name","hr","avg"],["Mark McGwire",65,0.278]]"#, flow),
        "- [name, hr, avg]\n- [Mark McGwire, 65, 0.278]\n"
    );
    assert_eq!(
        yo(
            r#"{"Mark McGwire":{"hr":65,"avg":0.278},"Sammy Sosa":{"hr":63,"avg":0.288}}"#,
            flow
        ),
        "Mark McGwire: {hr: 65, avg: 0.278}\nSammy Sosa: {hr: 63, avg: 0.288}\n"
    );
    assert_eq!(
        yo(
            r#"{"a":[1,{"b":"c, d"}]}"#,
            Options::YAML_1_2.flow_level(Some(0))
        ),
        "{a: [1, {b: 'c, d'}]}\n"
    );
}

#[test]
fn example_2_13_literal_and_2_15_folded() {
    // Example 2.13: line breaks are preserved (§8.1.2).
    assert_eq!(
        y(r#""\\//||\\/||\n// ||  ||__""#),
        "|-\n  \\//||\\/||\n  // ||  ||__\n"
    );
    // A long line is folded (§8.1.3); text lines are separated by an empty line.
    let s =
        "Sammy Sosa completed another fine season with great stats. ".repeat(2) + "\nWhat a year!";
    let json = Value::String(JsString::from(s.as_str())).to_string();
    assert_eq!(
        y(&json),
        ">-\n  Sammy Sosa completed another fine season with great stats. Sammy Sosa\n  completed another fine season with great stats. \n\n  What a year!\n"
    );
}

#[test]
fn section_5_7_escapes() {
    // Example 5.13 escapes, plus lone surrogates kept as \u escapes.
    assert_eq!(
        y(
            r#""Fun with \\ \" \u0007 \b \u001b \f \n \r \t \u000b \u0000 \u0020 \u00a0 \u0085 \u2028 \u2029 A A A""#
        ),
        "\"Fun with \\\\ \\\" \\a \\b \\e \\f \\n \\r \\t \\v \\0   \\_ \\N \\L \\P A A A\"\n"
    );
    assert_eq!(y(r#""\ud800x\udfff""#), "\"\\uD800x\\uDFFF\"\n");
    assert_eq!(
        y(r#""\u0001\u007f\ufeff\uffff""#),
        "\"\\x01\\x7F\\uFEFF\\uFFFF\"\n"
    );
}

#[test]
fn section_7_3_flow_scalars() {
    // Example 7.7 single-quoted: `'` doubles (§7.3.2).
    assert_eq!(
        y(r#""'here's to \"quotes\"'""#),
        "'''here''s to \"quotes\"'''\n"
    );
    // A plain scalar may contain `'` and `"` when it does not start with one.
    assert_eq!(y(r#""here's to \"quotes\"""#), "here's to \"quotes\"\n");
    // §7.3.3 plain scalars may not start with indicators, contain ": " or
    // " #", or end with ":".
    assert_eq!(
        y(
            r#"["::vector", ": - ()", "Up, up, and away!", "-123", "a #b", "a:", "a:b", "?a", "- a", "&a"]"#
        ),
        "- ::vector\n- ': - ()'\n- Up, up, and away!\n- '-123'\n- 'a #b'\n- 'a:'\n- a:b\n- ?a\n- '- a'\n- '&a'\n"
    );
    // Leading or trailing white space needs quotes; white space only uses
    // double quotes.
    assert_eq!(
        y(r#"[" a", "a ", " ", "\t"]"#),
        "- ' a'\n- 'a '\n- \" \"\n- \"\\t\"\n"
    );
}

#[test]
fn section_8_1_block_scalar_headers() {
    // §8.1.1.2 chomping: strip, clip, keep.
    assert_eq!(
        y(r#"{"strip":"text","clip":"a\ntext\n","keep":"a\ntext\n\n"}"#),
        "strip: text\nclip: |\n  a\n  text\nkeep: |+\n  a\n  text\n\n...\n"
    );
    // §8.1.1.1 indentation indicator when the first line starts with a space.
    assert_eq!(y(r#"{"k":" a\nb"}"#), "k: |2-\n   a\n  b\n");
    assert_eq!(y(r#"{"k":"\n\n  a\nb"}"#), "k: |2-\n\n\n    a\n  b\n");
    // At the root, where parsers disagree on what the indicator means,
    // such a string is double-quoted instead (see the docs).
    assert_eq!(y(r#"" a\nb""#), "\" a\\nb\"\n");
    // The indicator is one digit, so with an indent above 9 it is quoted.
    assert_eq!(
        yo(r#"{"k":" a\nb"}"#, Options::YAML_1_2.indent(10)),
        "k: \" a\\nb\"\n"
    );
}

#[test]
fn section_8_2_block_collections() {
    assert_eq!(y("[[1,[2]],{}]"), "- - 1\n  - - 2\n- {}\n");
    assert_eq!(
        y(r#"{"a":{"b":[]},"c":[{"d":null}]}"#),
        "a:\n  b: []\nc:\n  - d: null\n"
    );
    // Explicit keys (§8.2.2) for keys with line breaks and keys over 1024
    // characters (§7.4.2 [154]).
    assert_eq!(y(r#"{"a\nb":[1]}"#), "? \"a\\nb\"\n: - 1\n");
    let long = "k".repeat(1025);
    let json = format!(r#"{{"{long}":1,"{}":2}}"#, &long[1..]);
    assert_eq!(y(&json), format!("? {long}\n: 1\n{}: 2\n", &long[1..]));
    // Indentation width.
    assert_eq!(
        yo(r#"{"a":[{"b":1}]}"#, Options::YAML_1_2.indent(4)),
        "a:\n    -   b: 1\n"
    );
}

#[test]
fn section_9_1_document_markers() {
    // c-forbidden: `---` and `...` cannot start a line of content.
    assert_eq!(y(r#"["---", "--- a"]"#), "- ---\n- --- a\n");
    assert_eq!(y(r#""---""#), "'---'\n");
    assert_eq!(y(r#"{"--- a":1,"---a":2}"#), "'--- a': 1\n---a: 2\n");
    assert_eq!(y(r#"{"... a":1}"#), "'... a': 1\n");
}

#[test]
fn section_10_3_core_schema() {
    // Example 10.9 Core Tag Resolution: these plain scalars are not strings,
    // so as strings they are quoted.
    for s in [
        "null", "Null", "NULL", "~", "", "true", "False", "TRUE", "0", "0o7", "0x3A", "-19", "0.",
        "-0.0", ".5", "+12e03", "-2E+05", ".inf", "-.Inf", "+.INF", ".NAN",
    ] {
        let json = Value::String(JsString::from(s)).to_string();
        assert_eq!(y(&json), format!("'{s}'\n"), "{s:?}");
    }
    // Not core-schema types: plain by default, quoted for YAML 1.1.
    for s in [
        "yes",
        "No",
        "on",
        "y",
        "0b101",
        "0x_1F",
        "1_000",
        "1:20",
        "2001-12-14",
        "<<",
        "=",
    ] {
        let json = Value::String(JsString::from(s)).to_string();
        assert_eq!(y(&json), format!("{s}\n"), "{s:?}");
        assert_eq!(
            yo(&json, Options::YAML_1_2.schema(Schema::Yaml11Safe)),
            format!("'{s}'\n"),
            "{s:?}"
        );
    }
    // Numbers, booleans and null.
    assert_eq!(
        y("[1, -0, 1e21, 1e-7, 0.1, true, null]"),
        "- 1\n- -0.0\n- 1e+21\n- 1e-7\n- 0.1\n- true\n- null\n"
    );
    assert_eq!(
        yo("[1e21, 1e-7, 2.5e30]", Options::YAML_1_1_SAFE),
        "- 1.0e+21\n- 1.0e-7\n- 2.5e+30\n"
    );
    let special = Value::Array(
        vec![
            Value::Number(f64::NAN),
            Value::Number(f64::INFINITY),
            Value::Number(f64::NEG_INFINITY),
        ]
        .into(),
    );
    assert_eq!(
        to_yaml(&special).expect("emits"),
        "- .nan\n- .inf\n- -.inf\n"
    );
}

#[test]
fn key_order() {
    let v = parse(r#"{"b":1,"2":2,"a":3,"1":4}"#).expect("json");
    assert_eq!(to_yaml(&v).expect("emits"), "b: 1\n'2': 2\na: 3\n'1': 4\n");
    assert_eq!(
        to_yaml_with(&v, &Options::YAML_1_2.key_order(KeyOrder::EcmaScript)).expect("emits"),
        "'1': 4\n'2': 2\nb: 1\na: 3\n"
    );
}

#[test]
fn stray_signs_are_quoted() {
    // `++3`, `+-96` and `0x-3` are strings under every schema (one sign at
    // most, before a radix prefix), but some parsers read them as numbers,
    // so they are quoted (regression: they were plain).
    assert_eq!(
        y(r#"["++3", "+-96", "-+1.5", "0x-3", "0o+7", "++", "+-a", "0x-g"]"#),
        "- '++3'\n- '+-96'\n- '-+1.5'\n- '0x-3'\n- '0o+7'\n- ++\n- +-a\n- 0x-g\n"
    );
}

#[test]
fn lone_surrogates() {
    let v = parse(r#"{"k":"a\ud800"}"#).expect("json");
    assert_eq!(to_yaml(&v).expect("emits"), "k: \"a\\uD800\"\n");
    let strict = Options::YAML_1_2.lone_surrogates(LoneSurrogates::Reject);
    assert_eq!(
        to_yaml_with(&v, &strict),
        Err(Error::from(ErrorKind::LoneSurrogate { unit: 0xD800 }))
    );
    let key = parse(r#"{"\udc00":1}"#).expect("json");
    assert_eq!(
        to_yaml_with(&key, &strict),
        Err(Error::from(ErrorKind::LoneSurrogate { unit: 0xDC00 }))
    );
    // Paired surrogates are one character.
    let ok = parse(r#""\ud83d\ude00""#).expect("json");
    assert_eq!(to_yaml_with(&ok, &strict).expect("emits"), "\u{1F600}\n");
}

#[test]
fn indentation_range() {
    // Regression: `indent(usize::MAX)` overflowed while computing columns.
    let v = Value::from("x");
    for bad in [0, MAX_INDENT + 1, usize::MAX] {
        let o = Options::YAML_1_2.indent(bad);
        assert_eq!(
            to_yaml_with(&v, &o),
            Err(Error::from(ErrorKind::InvalidIndent { indent: bad }))
        );
        let mut out = String::from("keep");
        assert!(utilify_yaml_emit::to_yaml_into(&mut out, &v, &o).is_err());
        assert_eq!(out, "keep");
    }
    let nested = parse(r#"{"a":[{"b":"c\nd"}]}"#).expect("json");
    let wide = to_yaml_with(&nested, &Options::YAML_1_2.indent(MAX_INDENT)).expect("emits");
    assert!(wide.starts_with(&format!("a:\n{}- ", " ".repeat(MAX_INDENT))));
    assert_eq!(
        yo(r#"{"a":[1]}"#, Options::YAML_1_2.indent(1)),
        "a:\n - 1\n"
    );
}

#[test]
fn flow_scalars_led_by_question_or_colon_are_quoted() {
    // §7.3.3 allows `?a` and `:a` plain in flow context, but PyYAML and
    // ruamel.yaml read `[?a]` as `[{a: null}]`, `{?a: 1}` as `{a: 1}` and
    // reject `[:a]`; PyYAML also ends a flow plain scalar at any `?`
    // (regression: all of these were plain).
    let flow = Options::YAML_1_1_SAFE.flow_level(Some(0));
    assert_eq!(yo(r#"["?a"]"#, flow), "['?a']\n");
    assert_eq!(yo(r#"{"?a":1}"#, flow), "{'?a': 1}\n");
    assert_eq!(yo(r#"[":a"]"#, flow), "[':a']\n");
    assert_eq!(yo(r#"{":a":":a"}"#, flow), "{':a': ':a'}\n");
    assert_eq!(
        yo(
            r#"["a?b", "a?", "-?", "a ? b"]"#,
            Options::YAML_1_2.flow_level(Some(0))
        ),
        "['a?b', 'a?', '-?', 'a ? b']\n"
    );
    // Still plain where those loaders agree with the grammar.
    assert_eq!(
        yo(r#"["-a", "a:b", "a#b", "a-b"]"#, flow),
        "[-a, a:b, a#b, a-b]\n"
    );
    // Block context is unaffected.
    assert_eq!(y(r#"["?a", ":a", "a?b"]"#), "- ?a\n- :a\n- a?b\n");
}

#[test]
fn yaml11_number_like_strings_are_quoted() {
    // ruamel.yaml 0.19 (YAML 1.1 and 1.2 modes) reads `1_e3` as 1000.0 and
    // `1_0.5e1` as 105.0, and fails on `._` and `+_` (regression: plain).
    let v = r#"["1_e3", "1_0.5e1", "._", "+_", "-_1", "24._E3", "0o0_7"]"#;
    assert_eq!(
        yo(v, Options::YAML_1_1_SAFE),
        "- '1_e3'\n- '1_0.5e1'\n- '._'\n- '+_'\n- '-_1'\n- '24._E3'\n- '0o0_7'\n"
    );
    // Underscore-only radix suffixes (regression: `0o_` forms were plain;
    // ruamel.yaml 0.19 raised ValueError, `int('', 8)`).
    let flow = Options::YAML_1_1_SAFE.flow_level(Some(0));
    for s in ["0o_", "0o__", "+0o_", "-0o_", "0x_", "-0b__", "0_"] {
        let q = format!("'{s}'");
        assert_eq!(
            yo(&format!(r#""{s}""#), Options::YAML_1_1_SAFE),
            format!("{q}\n")
        );
        assert_eq!(
            yo(&format!(r#"{{"{s}":["{s}"]}}"#), Options::YAML_1_1_SAFE),
            format!("{q}:\n  - {q}\n")
        );
        assert_eq!(
            yo(&format!(r#"{{"{s}":"{s}"}}"#), flow),
            format!("{{{q}: {q}}}\n")
        );
    }
    // The core schema has none of these.
    assert_eq!(
        y(v),
        "- 1_e3\n- 1_0.5e1\n- ._\n- +_\n- -_1\n- 24._E3\n- 0o0_7\n"
    );
}

#[test]
fn long_flow_keys_are_explicit() {
    // Implicit keys are at most 1024 characters (§7.4.2 [154]); longer flow
    // mapping keys use `? ` (§7.4.1). Regression: `{kkk…: 1}` with a
    // 1025-character key, rejected by PyYAML and ruamel.yaml.
    let flow = Options::YAML_1_1_SAFE.flow_level(Some(0));
    for n in [1023, 1024, 1025] {
        let key = "k".repeat(n);
        let got = yo(&format!(r#"{{"{key}":1}}"#), flow);
        let want = if n > 1024 {
            format!("{{? {key}: 1}}\n")
        } else {
            format!("{{{key}: 1}}\n")
        };
        assert_eq!(got, want, "{n}");
    }
    // The rendered length counts, quotes and escapes included: `'` and 1020
    // letters render as 1024 characters (`'''aa...a'`), with 1021 letters
    // as 1025; 255 `\x01` escapes and the quotes are 1022, 256 are 1026.
    for (n, explicit) in [(1020, false), (1021, true)] {
        let key = format!("'{}", "a".repeat(n));
        let rendered = format!("'''{}'", "a".repeat(n));
        let want = if explicit {
            format!("{{? {rendered}: 1}}\n")
        } else {
            format!("{{{rendered}: 1}}\n")
        };
        assert_eq!(yo(&format!(r#"{{"{key}":1}}"#), flow), want, "{n}");
    }
    let escaped = "\\u0001".repeat(256);
    let got = yo(&format!(r#"{{"{escaped}":[1]}}"#), flow);
    assert_eq!(got, format!("{{? \"{}\": [1]}}\n", "\\x01".repeat(256)));
    let escaped = "\\u0001".repeat(255);
    let got = yo(&format!(r#"{{"{escaped}":[1]}}"#), flow);
    assert_eq!(got, format!("{{\"{}\": [1]}}\n", "\\x01".repeat(255)));
}
