//! Memory bounds measured with a counting allocator: error messages and the
//! streaming writers allocate a bounded amount whatever the input size.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_alloc_counter::{Counting, measure};
use utilify_js_json::{
    Indent, JsString, ParseOptions, Value, json_parse, stringify_to_fmt, stringify_to_writer,
};

#[global_allocator]
static A: Counting = Counting;

const BIG: usize = 16 << 20;
const BOUND: usize = 64 << 10;

#[test]
fn v8_messages_do_not_copy_the_input() {
    let text = format!("!{}", " ".repeat(BIG));
    let (err, stats) = measure(|| json_parse(&text).unwrap_err());
    assert_eq!(err.position().offset, 0);
    assert!(
        err.js_message()
            .unwrap()
            .starts_with("Unexpected token '!', \"!")
    );
    assert!(stats.peak < BOUND, "{stats:?}");

    // An error far into the input: positions are counted, not copied.
    let text = format!("[{}\u{1F600}x]", " ".repeat(BIG));
    let (err, stats) = measure(|| json_parse(&text).unwrap_err());
    assert!(stats.peak < BOUND, "{stats:?}");
    let m = err.js_message().unwrap();
    assert!(m.ends_with("\u{1F600}x]\" is not valid JSON"), "{m}");

    let units: Vec<u16> = text.encode_utf16().collect();
    let (err16, stats) = measure(|| ParseOptions::JSON_PARSE.parse_utf16(&units).unwrap_err());
    assert!(stats.peak < BOUND, "{stats:?}");
    assert_eq!(err16.js_message(), Some(m));
}

#[test]
fn streaming_writers_convert_in_bounded_chunks() {
    let mut s = "a\u{e9}\u{1F600}".repeat(BIG / 7);
    s.push('"');
    let v = Value::from(s.as_str());
    let (r, stats) = measure(|| stringify_to_writer(&mut std::io::sink(), &v, &Indent::NONE));
    r.unwrap();
    assert!(stats.peak < BOUND, "{stats:?}");

    struct Count(usize);
    impl std::fmt::Write for Count {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0 += s.len();
            Ok(())
        }
    }
    let mut c = Count(0);
    let (r, stats) = measure(|| stringify_to_fmt(&mut c, &v, &Indent::from(2)));
    r.unwrap();
    assert!(stats.peak < BOUND, "{stats:?}");
    assert_eq!(c.0, s.len() + 3); // quotes and the escaped `"`
}

#[test]
fn chunk_boundaries_keep_surrogate_pairs() {
    // Pairs straddling every chunk boundary position.
    for pad in 0..4 {
        let s = "x".repeat(pad) + &"\u{1F600}".repeat(5000);
        let v = Value::from(JsString::from(s.as_str()));
        let mut out = Vec::new();
        stringify_to_writer(&mut out, &v, &Indent::NONE).unwrap();
        assert_eq!(out, format!("\"{s}\"").into_bytes());
    }
}

/// Iterating a wide object in ECMAScript order borrows the object's own
/// ordered index of array-index keys: no per-member scratch.
#[test]
fn wide_objects_stream_without_ordering_vectors() {
    use utilify_js_json::Object;
    let n = 100_000;
    let mut o = Object::new();
    o.insert("0", Value::Null);
    for i in 0..n {
        o.insert(format!("key{i}"), Value::Null);
        if i % 3 == 0 {
            o.insert(format!("{}", n - i), Value::from(i));
        }
    }
    let v = Value::Object(o);
    let (r, stats) = measure(|| stringify_to_writer(&mut std::io::sink(), &v, &Indent::NONE));
    r.unwrap();
    assert!(stats.peak < BOUND, "{stats:?}");
    let (count, stats) = measure(|| v.as_object().unwrap().iter().count());
    assert_eq!(count, v.as_object().unwrap().len());
    assert_eq!(stats.total, 0, "{stats:?}");
}
