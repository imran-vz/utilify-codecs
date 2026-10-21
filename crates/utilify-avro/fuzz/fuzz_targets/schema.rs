//! Schema parsing: never panics; the Parsing Canonical Form is deterministic
//! valid JSON and round-trips (except where a named type in the null
//! namespace sits inside a namespaced one: its canonical fullname has no dot,
//! so re-parsing would place it in the enclosing namespace).
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{Schema, SchemaOptions, Type};

fn mixes_null_namespace(s: &Schema) -> bool {
    let mut null_ns = false;
    let mut other = false;
    for (_, t) in s.iter() {
        if let Some(n) = t.name() {
            if n.namespace().is_empty() {
                null_ns = true
            } else {
                other = true
            }
        }
    }
    null_ns && other
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(s) = Schema::parse_with(text, &SchemaOptions::SPEC) else {
        return;
    };
    let Ok(c) = s.canonical_form() else {
        assert!(s.fingerprint64().is_err());
        return;
    };
    assert_eq!(c, s.canonical_form().expect("same limit"));
    assert_eq!(
        s.fingerprint64().expect("same limit"),
        utilify_avro::fingerprint64(c.as_bytes())
    );
    // Valid JSON (within serde_json's nesting limit).
    if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(&c) {
        assert!(e.to_string().contains("recursion limit"), "{e}");
    }
    if !mixes_null_namespace(&s) {
        let again = Schema::parse(&c).expect("canonical form parses");
        assert_eq!(again.canonical_form().expect("same text"), c);
        assert_eq!(again.fingerprint64().ok(), s.fingerprint64().ok());
    }
    let _ = matches!(s.get(s.root()), Type::Record(_));
});
