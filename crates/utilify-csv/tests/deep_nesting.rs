//! Deeply nested JSON on a 512 KiB stack: flattening and converting to CSV
//! (and dropping the value) never recurse on the call stack.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_csv::js::{flatten, json_to_csv};
use utilify_csv::{ErrorKind, FlattenOptions, JsonToCsvOptions};
use utilify_js_json::{DEFAULT_MAX_DEPTH, ParseOptions};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

fn nested(depth: usize) -> String {
    // depth containers: {"a":{"a":...[1]...}}
    let mut s = String::new();
    for _ in 0..depth - 1 {
        s.push_str("{\"a\":");
    }
    s.push_str("[1]");
    for _ in 0..depth - 1 {
        s.push('}');
    }
    s
}

#[test]
fn flatten_at_the_depth_limit() {
    on_small_stack(|| {
        let v = ParseOptions::STRICT
            .parse(&nested(DEFAULT_MAX_DEPTH))
            .unwrap();
        let flat = flatten(&v, &FlattenOptions::DEFAULT).unwrap();
        assert_eq!(flat.len(), 1);
        let csv = json_to_csv(&v, &JsonToCsvOptions::RFC4180).unwrap();
        assert!(csv.ends_with("\r\n1\r\n"));
        drop(v);

        let deeper = ParseOptions::STRICT
            .max_depth(usize::MAX)
            .parse(&nested(DEFAULT_MAX_DEPTH + 1))
            .unwrap();
        assert_eq!(
            flatten(&deeper, &FlattenOptions::DEFAULT)
                .unwrap_err()
                .into_kind(),
            ErrorKind::DepthLimit {
                limit: DEFAULT_MAX_DEPTH
            }
        );
        drop(deeper);
    });
}

#[test]
fn very_deep_values() {
    on_small_stack(|| {
        let depth = 100_000;
        let v = ParseOptions::STRICT
            .max_depth(usize::MAX)
            .parse(&nested(depth))
            .unwrap();
        let unlimited = FlattenOptions::DEFAULT.depth_limit(usize::MAX);
        assert_eq!(flatten(&v, &unlimited).unwrap().len(), 1);
        let opts = JsonToCsvOptions::RFC4180.flatten(unlimited);
        let csv = json_to_csv(&v, &opts).unwrap();
        assert!(csv.ends_with("\r\n1\r\n"));
        // Arrays of arrays write nested cells as JSON text.
        let arrays = ParseOptions::STRICT
            .max_depth(usize::MAX)
            .parse(&format!("[[{}]]", nested(depth)))
            .unwrap();
        assert!(json_to_csv(&arrays, &JsonToCsvOptions::RFC4180).is_ok());
        drop(v);
        drop(arrays);
    });
}
