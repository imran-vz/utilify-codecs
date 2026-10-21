//! Resolution between two fuzzed schemas never panics; resolving binary
//! input never panics, and with identical schemas is the identity.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{
    DecodeOptions, Resolution, ResolveOptions, Schema, check_compatibility, decode_datum_exact,
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = text.splitn(3, '\u{1}');
    let (Some(w), Some(r)) = (parts.next(), parts.next()) else {
        return;
    };
    let input = parts.next().unwrap_or("").as_bytes();
    let (Ok(w), Ok(r)) = (Schema::parse(w), Schema::parse(r)) else {
        return;
    };
    let opts = DecodeOptions::SPEC.max_zero_size_items(1 << 12);
    let ro = ResolveOptions::SPEC.max_plan_nodes(1 << 12);
    let _ = check_compatibility(&w, &r, &ro);
    if let Ok(plan) = Resolution::new(&w, &r, &ro) {
        let _ = plan.decode(input, &opts);
    }
    // Resolving a schema against itself: the identity with the Java union
    // rule (exact matches first); with the specification's rule (first
    // match, promotions included) it resolves without error and keeps the
    // reader's schema.
    if let Ok(d) = decode_datum_exact(&w, input, &opts) {
        let java = ResolveOptions::JAVA_COMPAT.max_plan_nodes(1 << 12);
        if let Ok(plan) = Resolution::new(&w, &w, &java) {
            let back = plan.resolve(d.clone(), &opts).expect("identity");
            assert!(back == d);
        }
        // Under the specification's rule a union of same-named types from
        // different namespaces can fail to resolve against itself; whatever
        // resolves is a value of the reader's schema.
        if let Ok(plan) = Resolution::new(&w, &w, &ro) {
            match plan.resolve(d, &opts) {
                Ok(back) => {
                    utilify_avro::encode_datum(&w, &back, &utilify_avro::EncodeOptions::SPEC)
                        .expect("a value of the reader's schema");
                }
                Err(utilify_avro::Error::Mismatch { .. }) => {}
                Err(e) => panic!("{e}"),
            }
        }
    }
});
