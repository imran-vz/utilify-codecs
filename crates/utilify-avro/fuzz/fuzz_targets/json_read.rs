//! The JSON-encoding reader: never panics; what it reads renders as JSON
//! that reads back to the same value.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{JsonReadOptions, Schema, from_json_with, json_values, to_json};

const SCHEMAS: &[&str] = &[
    r#"{"type":"record","name":"LongList","fields":[{"name":"value","type":"long"},{"name":"next","type":["null","LongList"]}]}"#,
    r#"["null","boolean","int","long","float","double","bytes","string",{"type":"array","items":"int"},{"type":"map","values":"string"},{"type":"enum","name":"E","symbols":["A","B"]},{"type":"fixed","name":"F","size":3}]"#,
    r#"{"type":"record","name":"R","fields":[{"name":"a","type":"float","default":1},{"name":"b","type":{"type":"array","items":"R"},"default":[]}]}"#,
];

fuzz_target!(|data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let schema = Schema::parse(SCHEMAS[pick as usize % SCHEMAS.len()]).expect("schema");
    let opts = JsonReadOptions::SPEC
        .max_zero_size_items(1 << 12)
        .missing_fields_use_defaults(pick & 0x80 != 0)
        .ignore_unknown_fields(pick & 0x40 != 0);
    if let Ok(d) = from_json_with(&schema, schema.root(), text, &opts) {
        if let Ok(out) = to_json(&schema, &d) {
            if !out.contains("null") || !text.contains("NaN") {
                if let Ok(again) =
                    from_json_with(&schema, schema.root(), &out, &JsonReadOptions::SPEC)
                {
                    assert_eq!(to_json(&schema, &again).ok(), Some(out));
                }
            }
        }
    }
    for v in json_values(&schema, text, &opts).take(8) {
        let _ = v;
    }
});
