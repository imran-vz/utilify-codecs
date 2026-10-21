//! Binary values of assorted schemas: never panic; rendering never panics.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{
    DecodeOptions, EncodeOptions, JsonOptions, Schema, decode_datum, decode_datum_exact,
    encode_datum, to_json, write_json,
};

const SCHEMAS: &[&str] = &[
    r#"{"type":"record","name":"LongList","fields":[{"name":"value","type":"long"},{"name":"next","type":["null","LongList"]}]}"#,
    r#"{"type":"record","name":"N","fields":[{"name":"c","type":{"type":"array","items":"N"}},{"name":"m","type":{"type":"map","values":"N"}}]}"#,
    r#"["null","boolean","int","long","float","double","bytes","string",{"type":"array","items":"int"},{"type":"map","values":"string"},{"type":"enum","name":"E","symbols":["A","B"]},{"type":"fixed","name":"F","size":3}]"#,
    r#"{"type":"array","items":"null"}"#,
    r#"{"type":"map","values":{"type":"record","name":"R","fields":[{"name":"a","type":"float"},{"name":"b","type":["int","long"]}]}}"#,
    r#"{"type":"record","name":"Self","fields":[{"name":"s","type":"Self"}]}"#,
    // Zero-size records shared through names (each level doubles).
    r#"{"type":"array","items":{"type":"record","name":"W","fields":[{"name":"r0","type":{"type":"record","name":"R0","fields":[]}},{"name":"r1","type":{"type":"record","name":"R1","fields":[{"name":"a","type":"R0"},{"name":"b","type":"R0"}]}},{"name":"r2","type":{"type":"record","name":"R2","fields":[{"name":"a","type":"R1"},{"name":"b","type":"R1"}]}},{"name":"m","type":{"type":"map","values":"R2"}}]}}"#,
];

fuzz_target!(|data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else {
        return;
    };
    let schema = Schema::parse(SCHEMAS[pick as usize % SCHEMAS.len()]).expect("valid schema");
    let lenient = DecodeOptions::SPEC
        .lossy_utf8(true)
        .check_block_sizes(false);
    for opts in [DecodeOptions::SPEC, lenient] {
        let opts = opts.max_zero_size_items(1 << 12);
        if let Ok((d, used)) = decode_datum(&schema, bytes, &opts) {
            assert!(used <= bytes.len());
            let small = JsonOptions::COMPACT.max_output_len(1 << 20);
            let mut text = String::new();
            if write_json(&mut text, &schema, schema.root(), &d, &small).is_ok() {
                // Valid JSON (within serde_json's nesting limit).
                if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(&text) {
                    assert!(e.to_string().contains("recursion limit"), "{e}");
                }
                assert!(text.len() <= 1 << 20);
            } else {
                assert!(text.is_empty());
            }
            let mut pretty = String::new();
            let _ = write_json(&mut pretty, &schema, schema.root(), &d, &small.indent(2));
            assert!(pretty.len() <= 1 << 20);
            // Re-encoding gives a value that decodes to the same datum.
            let again =
                encode_datum(&schema, &d, &EncodeOptions::SPEC).expect("decoded values encode");
            let back = decode_datum_exact(&schema, &again, &opts).expect("encoded values decode");
            assert!(back == d);
            let _ = to_json(&schema, &d);
            assert!(d.clone() == d);
        }
    }
});
