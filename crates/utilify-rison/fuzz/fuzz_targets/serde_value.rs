//! The serde deserializer on arbitrary text: no panics; for `Value` it
//! accepts exactly what `decode` accepts (within the recursion limit) with
//! the same result; `serde_json::Value` and `IgnoredAny` agree on
//! acceptance; serialising back matches `encode`.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_rison::{DecodeOptions, EncodeOptions, ErrorKind, Form, Value};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for form in [Form::Rison, Form::ORison, Form::ARison] {
        let opts = DecodeOptions::SPEC.form(form);
        let via_serde = utilify_rison::from_str_with::<Value>(text, &opts);
        let direct = opts
            .max_depth(utilify_rison::DEFAULT_RECURSION_LIMIT)
            .decode(text);
        match (&via_serde, &direct) {
            (Ok(a), Ok(b)) => assert!(a == b),
            (Err(a), Err(b)) => {
                assert_eq!(a.offset(), b.offset(), "{a:?} {b:?}");
            }
            _ => panic!("disagree on {text:?}: {via_serde:?} vs {direct:?}"),
        }
        let j = utilify_rison::from_str_with::<serde_json::Value>(text, &opts);
        let ignored = utilify_rison::from_str_with::<serde::de::IgnoredAny>(text, &opts);
        // serde_json::Value cannot hold integers beyond 64 bits, which are
        // visited as i128 / u128.
        let json_range = |e: &utilify_rison::Error| matches!(e.kind(), ErrorKind::Message(m) if m.contains("number out of range"));
        match (&j, &direct) {
            (Ok(_), Ok(_)) | (Err(_), Err(_)) => {}
            (Err(e), Ok(_)) => assert!(json_range(e), "{e:?}"),
            (Ok(_), Err(e)) => panic!("{e:?}"),
        }
        assert_eq!(ignored.is_ok(), direct.is_ok());
        if let Ok(v) = &direct {
            let enc = EncodeOptions::SPEC.form(form);
            let want = enc.encode(v).expect("encode");
            assert_eq!(utilify_rison::to_string_with(v, &enc).expect("serde"), want);
            let streamed = utilify_rison::to_string_with(v, &enc.sort_keys(false)).expect("stream");
            // Streaming follows the Map's code point order, which differs
            // from the UTF-16 sort only for supplementary-plane keys; it
            // re-encodes to the sorted text. (Compared as text: an integral
            // float in [2^53, 1e21) decodes as the exact integer its digits
            // name.)
            let back = DecodeOptions::SPEC
                .form(form)
                .decode(&streamed)
                .expect("streamed decodes");
            assert_eq!(enc.encode(&back).expect("re-encode"), want);
            if let Ok(j) = j {
                let back = utilify_rison::to_string_with(&j, &enc);
                match back {
                    Ok(t) => assert_eq!(t, want),
                    Err(e) => panic!("{e:?}"),
                }
            }
            assert!(utilify_rison::from_value::<Value>(v).expect("from_value") == *v);
        }
        if let Err(e) = &via_serde {
            if !matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. }) {
                let _ = e.to_string();
            }
        }
    }
});
