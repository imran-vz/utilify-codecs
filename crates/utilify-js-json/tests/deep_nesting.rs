//! Deeply nested values on a 512 KiB stack (the size Utilify runs decoders
//! on): parsing, dropping, cloning, comparing, printing and ToString must not
//! recurse on the call stack.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_js_json::{
    DEFAULT_MAX_DEPTH, Error, Object, ParseOptions, Value, parse, stringify, stringify_pretty,
};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("thread did not overflow or panic");
}

#[test]
fn parse_and_drop_at_the_default_limit() {
    on_small_stack(|| {
        let d = DEFAULT_MAX_DEPTH;
        let arrays = "[".repeat(d) + &"]".repeat(d);
        let v = parse(&arrays).unwrap();
        assert_eq!(stringify(&v), arrays);
        let w = v.clone();
        assert_eq!(v, w);
        let _ = format!("{v:?}");
        let _ = stringify_pretty(&v, 1);
        let _ = v.to_js_string();
        drop(v);
        drop(w);

        let objects = "{\"k\":".repeat(d) + "[1,{\"a\":null}]" + &"}".repeat(d);
        assert!(matches!(
            parse(&objects),
            Err(Error::DepthLimitExceeded { .. })
        ));
        let objects = "{\"k\":".repeat(d - 1) + "[1]" + &"}".repeat(d - 1);
        let v = parse(&objects).unwrap();
        assert_eq!(stringify(&v), objects);
        assert_eq!(v.clone(), v);
        drop(v);

        let mixed: String = (0..d)
            .map(|i| if i % 2 == 0 { "[" } else { "{\"\":" })
            .collect::<String>()
            + "null"
            + &(0..d)
                .rev()
                .map(|i| if i % 2 == 0 { "]" } else { "}" })
                .collect::<String>();
        let v = parse(&mixed).unwrap();
        assert_eq!(stringify(&v), mixed);
    });
}

#[test]
fn unlimited_depth_is_stack_safe() {
    on_small_stack(|| {
        let d = 200_000;
        let text = "[".repeat(d) + &"]".repeat(d);
        let v = ParseOptions::STRICT
            .max_depth(usize::MAX)
            .parse(&text)
            .unwrap();
        assert_eq!(stringify(&v).len(), text.len());
        assert_eq!(v.clone(), v);
        let _ = format!("{v:?}");
        drop(v);
        // Failing halfway through a deep document drops the partial value.
        let broken = "[{\"a\":".repeat(d / 2) + "x";
        assert!(
            ParseOptions::JSON_PARSE
                .max_depth(usize::MAX)
                .parse(&broken)
                .is_err()
        );
    });
}

#[test]
fn programmatic_deep_values_drop_iteratively() {
    on_small_stack(|| {
        let mut v = Value::Null;
        for i in 0..1_000_000 {
            v = if i % 2 == 0 {
                Value::from(vec![v, Value::from(i)])
            } else {
                let mut o = Object::new();
                o.insert("x", v);
                Value::Object(o)
            };
        }
        drop(v);
    });
}
