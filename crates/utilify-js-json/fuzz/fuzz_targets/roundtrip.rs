//! parse → stringify → parse gives the same value, and the strict and
//! JSON.parse modes agree on what they accept.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_js_json::{Error, Indent, ParseOptions, Value, parse, stringify, stringify_pretty};

fuzz_target!(|data: &[u8]| {
    let Some((&indent, text)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };
    let strict = parse(text);
    let compat = ParseOptions::JSON_PARSE.parse(text);
    match (&strict, &compat) {
        (Ok(a), Ok(b)) => assert!(a.to_string() == b.to_string()),
        (Err(Error::NumberOutOfRange { .. }), _) => {}
        (Err(a), Err(b)) => assert_eq!(a.position(), b.position()),
        _ => panic!("modes disagree: {strict:?} vs {compat:?}"),
    }
    let Ok(v) = strict else {
        return;
    };
    let once = stringify(&v);
    let back: Value = parse(&once).expect("stringify output parses");
    assert_eq!(stringify(&back), once);
    assert!(back == v);
    let indent = match indent % 3 {
        0 => Indent::spaces(f64::from(indent % 12)),
        1 => Indent::v8_spaces(f64::from(indent) / 255.0),
        _ => Indent::from("\t\t"),
    };
    let pretty = stringify_pretty(&v, &indent);
    let back2 = parse(&pretty).expect("pretty output parses");
    assert_eq!(stringify(&back2), once);
    let c = v.clone();
    assert_eq!(stringify(&c), once);
    let _ = v.to_js_string();
    let _ = format!("{v:?}");
});
