//! Object container files: never panic, strict or lenient, in all layouts.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{DecodeOptions, Layout, Options, avro_to_json, read_container, to_json};

fuzz_target!(|data: &[u8]| {
    let strict = DecodeOptions::SPEC
        .max_zero_size_items(1 << 12)
        .max_block_size(1 << 20);
    let lenient = strict
        .lossy_utf8(true)
        .check_block_sizes(false)
        .allow_truncated(true);
    for opts in [strict, lenient] {
        if let Ok(c) = read_container(data, &opts) {
            for r in &c.records {
                let _ = to_json(&c.schema, r);
            }
            let _ = c.schema.canonical_form();
        }
        let _ = avro_to_json(data, &Options::SPEC.decode(opts).layout(Layout::Lines));
    }
    let _ = avro_to_json(data, &Options::SPEC.decode(strict));
});
