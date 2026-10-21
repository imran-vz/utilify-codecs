//! Every slice decoder on arbitrary bytes: no panics, and all entry points
//! agree (strict == first error of the report, Cow/into/to/report_to).
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_html_entities::{
    Context, DecodeOptions, Error, decode_bytes, decode_into, decode_report, decode_report_to,
    decode_to, decode_with,
};

fuzz_target!(|data: &[u8]| {
    for o in [DecodeOptions::STRICT, DecodeOptions::RECOVER] {
        let _ = decode_bytes(data, &o);
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    for ctx in [Context::Text, Context::Attribute] {
        let (out, errors) = decode_report(s, ctx);
        let strict = decode_with(s, &DecodeOptions::STRICT.context(ctx));
        match errors.first() {
            None => assert_eq!(strict.as_deref(), Ok(&*out)),
            Some(e) => assert_eq!(strict, Err(Error::from(*e))),
        }
        let recover = DecodeOptions::RECOVER.context(ctx);
        assert_eq!(decode_with(s, &recover).as_deref(), Ok(&*out));
        let mut into = String::new();
        decode_into(s, &mut into, &recover).unwrap();
        assert_eq!(into, out);
        let mut to = String::new();
        decode_to(s, &mut to, &recover).unwrap();
        assert_eq!(to, out);
        let mut to = String::new();
        let mut errs = Vec::new();
        decode_report_to(s, ctx, &mut to, |e| errs.push(e)).unwrap();
        assert_eq!((to.as_str(), &errs), (&*out, &errors));
        let mut last = 0;
        for e in &errors {
            assert_eq!(s.as_bytes()[e.offset() as usize], b'&');
            assert!(e.offset() >= last);
            last = e.offset();
        }
    }
});
