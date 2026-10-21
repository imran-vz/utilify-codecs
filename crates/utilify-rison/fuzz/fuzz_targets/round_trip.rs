//! Anything a decoder accepts re-encodes (same form) to text that decodes
//! again, and re-encoding that is stable; clone and equality agree.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_rison::{DecodeOptions, EncodeOptions, Form, uri_decode};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for form in [Form::Rison, Form::ORison, Form::ARison] {
        let dec = DecodeOptions::SPEC.form(form);
        let Ok(v) = dec.decode(text) else { continue };
        assert!(v.clone() == v);
        let enc = EncodeOptions::SPEC.form(form);
        let once = enc.encode(&v).expect("decoded values encode");
        let back = dec.decode(&once).expect("encoder output decodes");
        // (Value equality is not asserted: an integral float in
        // [2^53, 1e21) is written as integer digits, which decode as that
        // exact integer. The text is stable.)
        let twice = enc.encode(&back).expect("encode again");
        assert_eq!(once, twice);
        let uri = enc.uri(true).encode(&v).expect("URI");
        assert!(uri.bytes().all(|b| b.is_ascii_graphic()));
        assert_eq!(uri_decode(&uri).expect("URI decodes"), once);
    }
});
