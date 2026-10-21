//! JSON text through the `serde_json` backend (flatten, JSON → CSV with
//! small limits) and CSV text through CSV → JSON: no panic, the limits
//! hold, the output reads back.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_csv::json::{csv_to_json, flatten, json_to_csv};
use utilify_csv::{
    CsvToJsonOptions, ErrorKind, FlattenOptions, JsonToCsvOptions, ReadOptions, Shape, WriteOptions,
};

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    if let Ok(text) = std::str::from_utf8(rest) {
        let opts = CsvToJsonOptions::new(if mode & 1 != 0 {
            Shape::Objects
        } else {
            Shape::Arrays
        })
        .read(ReadOptions::LENIENT)
        .duplicate_headers(mode & 2 != 0)
        .max_text_len(1 << 12);
        let _ = csv_to_json(text, &opts);
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(rest) else {
        return;
    };
    let flat = FlattenOptions::DEFAULT
        .delimiter([".", "", "é"][usize::from(mode % 3)])
        .keep_arrays(mode & 8 != 0)
        .max_levels(usize::from(mode >> 6))
        .max_keys_len(1 << 12);
    let _ = flatten(&v, &flat);
    let controls = mode & 16 != 0;
    let max_output_len = if mode & 32 != 0 { 64 } else { 1 << 16 };
    let opts = JsonToCsvOptions::RFC4180
        .flatten(flat)
        .write(WriteOptions::RFC4180.allow_control_chars(controls))
        .max_cells(4096)
        .max_output_len(max_output_len)
        .max_header_len(if mode & 4 != 0 { 16 } else { 1 << 12 });
    match json_to_csv(&v, &opts) {
        Ok(csv) => {
            assert!(csv.len() <= max_output_len);
            ReadOptions::RFC4180
                .flexible(true)
                .allow_control_chars(controls)
                .read(&csv)
                .expect("output reads back");
        }
        Err(e) if matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }) => {
            assert!(!controls)
        }
        Err(_) => {}
    }
});
