//! Deeply nested values on a 512 KiB stack (the size Utilify runs codecs
//! with): the emitter keeps nesting on the heap.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::thread;

use utilify_js_json::{Array, Object, Value};
use utilify_yaml_emit::{DEFAULT_MAX_DEPTH, Error, ErrorKind, Options, to_yaml_with};

const STACK: usize = 512 * 1024;

fn nested(depth: usize) -> Value {
    let mut v = Value::from("leaf");
    for i in 0..depth {
        v = if i % 2 == 0 {
            Value::Array(Array::from(vec![v]))
        } else {
            let mut o = Object::new();
            o.insert("k", v);
            Value::Object(o)
        };
    }
    v
}

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    thread::Builder::new()
        .stack_size(STACK)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("no stack overflow")
}

#[test]
fn block_style_at_the_depth_limit() {
    on_small_stack(|| {
        let v = nested(DEFAULT_MAX_DEPTH);
        let yaml = to_yaml_with(&v, &Options::YAML_1_2).expect("at the limit");
        assert!(yaml.ends_with("leaf\n"));
        assert_eq!(yaml.lines().count(), DEFAULT_MAX_DEPTH / 2 + 1);
        let deeper = nested(DEFAULT_MAX_DEPTH + 1);
        assert_eq!(
            to_yaml_with(&deeper, &Options::YAML_1_2),
            Err(Error::from(ErrorKind::DepthLimitExceeded {
                limit: DEFAULT_MAX_DEPTH
            }))
        );
    });
}

#[test]
fn flow_style_a_million_levels_deep() {
    on_small_stack(|| {
        let depth = 1_000_000;
        let v = nested(depth);
        let opts = Options::YAML_1_2.flow_level(Some(0)).max_depth(usize::MAX);
        let yaml = to_yaml_with(&v, &opts).expect("no limit");
        assert!(yaml.starts_with("{k: [{k: ["));
        assert_eq!(yaml.matches('[').count(), depth / 2);
        drop(v);
    });
}

#[test]
fn block_style_beyond_the_default_limit() {
    on_small_stack(|| {
        let v = nested(5000);
        let yaml =
            to_yaml_with(&v, &Options::YAML_1_2.max_depth(5000).indent(1)).expect("raised limit");
        assert!(yaml.ends_with("leaf\n"));
    });
}

/// Empty collections count towards the depth limit like any other
/// collection (regression: `[[]]` used to pass `max_depth(1)`).
#[test]
fn empty_collections_count_towards_the_limit() {
    let limit = Error::from(ErrorKind::DepthLimitExceeded { limit: 1 });
    let one = Options::YAML_1_2.max_depth(1);
    for json in ["[[]]", "[{}]", "{\"k\":[]}", "[[null]]"] {
        let v = utilify_js_json::parse(json).expect("json");
        assert_eq!(to_yaml_with(&v, &one), Err(limit.clone()), "{json}");
        assert_eq!(
            to_yaml_with(&v, &one.flow_level(Some(0))),
            Err(limit.clone()),
            "{json}"
        );
        assert!(to_yaml_with(&v, &Options::YAML_1_2.max_depth(2)).is_ok());
    }
    assert!(to_yaml_with(&utilify_js_json::parse("[]").expect("json"), &one).is_ok());
    assert_eq!(
        to_yaml_with(&Value::Array(Array::new()), &Options::YAML_1_2.max_depth(0)),
        Err(Error::from(ErrorKind::DepthLimitExceeded { limit: 0 }))
    );
    // An empty innermost array one level past the default limit.
    let mut v = Value::Array(Array::new());
    for _ in 0..DEFAULT_MAX_DEPTH {
        v = Value::Array(Array::from(vec![v]));
    }
    assert_eq!(
        to_yaml_with(&v, &Options::YAML_1_2),
        Err(Error::from(ErrorKind::DepthLimitExceeded {
            limit: DEFAULT_MAX_DEPTH
        }))
    );
}
