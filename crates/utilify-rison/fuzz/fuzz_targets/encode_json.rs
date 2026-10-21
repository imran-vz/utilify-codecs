//! Arbitrary JSON, parsed with JSON.parse semantics (`utilify-js-json`; strings
//! may hold lone surrogates) and with `serde_json`: conversion to `Value`
//! either fails cleanly or gives a value every encoder writes as text the
//! decoder reads back.
#![no_main]
#![allow(deprecated)]
use libfuzzer_sys::fuzz_target;
use utilify_rison::{DecodeOptions, EncodeOptions, ErrorKind, Form, Value};

fn check(v: &Value) {
    for form in [Form::Rison, Form::ORison, Form::ARison] {
        let enc = EncodeOptions::SPEC.form(form);
        match enc.encode(v) {
            Ok(out) => {
                let back = DecodeOptions::SPEC
                    .form(form)
                    .max_depth(usize::MAX)
                    .decode(&out)
                    .expect("spec output decodes");
                assert_eq!(enc.encode(&back).expect("again"), out);
            }
            Err(e) => assert!(
                matches!(
                    e.kind(),
                    ErrorKind::NotAnObject
                        | ErrorKind::NotAnArray
                        | ErrorKind::DepthLimitExceeded { .. }
                ),
                "{e:?}"
            ),
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(j) = utilify_js_json::json_parse(text) {
        match Value::try_from(&j) {
            Ok(v) => check(&v),
            Err(e) => assert!(
                matches!(
                    e.kind(),
                    ErrorKind::LoneSurrogate { .. } | ErrorKind::NonFiniteNumber
                ),
                "{e:?}"
            ),
        }
    }
    if let Ok(j) = serde_json::from_str::<serde_json::Value>(text) {
        let v = Value::from(j.clone());
        check(&v);
        // serde and From agree.
        let text = utilify_rison::to_string(&j);
        if let Ok(t) = &text {
            assert_eq!(t, &utilify_rison::encode(&v).expect("encode"));
        }
    }
});
