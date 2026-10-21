//! JSON text through flattening and JSON → CSV with options chosen by the
//! first byte: no panic, the limits hold, the output always reads back, and
//! the header of an object is exactly the set of keys `flatten` produces.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_csv::js::{flatten, json_to_csv};
use utilify_csv::{ErrorKind, FlattenOptions, JsonToCsvOptions, ReadOptions, WriteOptions};
use utilify_js_json::ParseOptions;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return;
    };
    let Ok(v) = ParseOptions::JSON_PARSE.parse(text) else {
        return;
    };
    let delimiter = [".", "/", "", "\"", "ab"][usize::from(mode % 5)];
    let flat = FlattenOptions::DEFAULT
        .delimiter(delimiter)
        .keep_arrays(mode & 8 != 0)
        .max_levels(usize::from(mode >> 6));
    let flat_obj = flatten(&v, &flat);
    let controls = mode & 16 != 0;
    let max_output_len = if mode & 32 != 0 { 64 } else { 1 << 20 };
    let opts = JsonToCsvOptions::RFC4180
        .flatten(flat)
        .write(WriteOptions::RFC4180.allow_control_chars(controls))
        .max_cells(4096)
        .max_output_len(max_output_len)
        .max_header_len(if mode & 4 != 0 { 16 } else { 1 << 16 });
    match json_to_csv(&v, &opts) {
        Ok(csv) => {
            assert!(csv.len() <= max_output_len);
            let records = ReadOptions::RFC4180
                .flexible(true)
                .allow_control_chars(controls)
                .read(&csv)
                .expect("output reads back");
            assert!(records.iter().map(Vec::len).sum::<usize>() <= 4096 + records.len());
            // One object: its header is the flattened keys (in traversal
            // order, not necessarily `flatten`'s ECMAScript order).
            if let (utilify_js_json::Value::Object(_), Ok(flat_obj)) = (&v, &flat_obj) {
                let mut header: Vec<String> = records.first().cloned().unwrap_or_default();
                if flat_obj.is_empty() {
                    header.clear();
                }
                let mut keys: Vec<String> = flat_obj.keys().map(|k| k.to_string_lossy()).collect();
                header.sort();
                keys.sort();
                assert_eq!(header, keys);
            }
        }
        Err(e) if matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }) => {
            assert!(!controls)
        }
        Err(_) => {}
    }
});
