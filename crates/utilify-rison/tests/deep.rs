//! Deep nesting on a 512 KiB thread: decoding, encoding, cloning,
//! comparing, printing and dropping a `Value` never recurse per nesting
//! level; the serde paths stop at their recursion limit instead of
//! overflowing the stack.

#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_rison::{DEFAULT_MAX_DEPTH, DecodeOptions, EncodeOptions, ErrorKind, Form};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("no stack overflow");
}

fn arrays(depth: usize) -> String {
    format!("{}{}", "!(".repeat(depth), ")".repeat(depth))
}

fn objects(depth: usize) -> String {
    format!("{}!n{}", "(a:".repeat(depth), ")".repeat(depth))
}

fn depth_error(r: Result<impl std::fmt::Debug, utilify_rison::Error>) -> usize {
    match r.unwrap_err().kind() {
        ErrorKind::DepthLimitExceeded { limit } => *limit,
        other => panic!("{other:?}"),
    }
}

#[test]
fn default_limit_decodes_and_drops() {
    on_small_stack(|| {
        let opts = DecodeOptions::SPEC;
        let v = opts
            .decode(&arrays(DEFAULT_MAX_DEPTH))
            .expect("at the limit");
        assert_eq!(
            utilify_rison::encode(&v).unwrap(),
            arrays(DEFAULT_MAX_DEPTH)
        );
        drop(v);
        // One level more: encoding fails before writing, like decoding.
        let deeper = opts
            .max_depth(DEFAULT_MAX_DEPTH + 1)
            .decode(&arrays(DEFAULT_MAX_DEPTH + 1))
            .unwrap();
        let mut out = String::from("keep");
        let e = utilify_rison::encode_into(&deeper, &mut out).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::DepthLimitExceeded {
                limit: DEFAULT_MAX_DEPTH
            }
        );
        assert_eq!(out, "keep");
        let o = EncodeOptions::SPEC
            .form(Form::ARison)
            .max_depth(DEFAULT_MAX_DEPTH + 1);
        assert_eq!(o.encode(&deeper).unwrap(), arrays(DEFAULT_MAX_DEPTH));
        let v = opts
            .decode(&objects(DEFAULT_MAX_DEPTH))
            .expect("at the limit");
        drop(v);
        let e = opts.decode(&arrays(DEFAULT_MAX_DEPTH + 1)).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::DepthLimitExceeded {
                limit: DEFAULT_MAX_DEPTH
            }
        );
        assert_eq!(e.offset(), Some(2 * DEFAULT_MAX_DEPTH));
        assert_eq!(
            depth_error(opts.decode(&objects(DEFAULT_MAX_DEPTH + 1))),
            DEFAULT_MAX_DEPTH
        );
    });
}

#[test]
fn implied_container_counts_as_a_level() {
    let a = DecodeOptions::SPEC.form(Form::ARison);
    assert!(a.decode(&arrays(DEFAULT_MAX_DEPTH - 1)).is_ok());
    assert_eq!(
        depth_error(a.decode(&arrays(DEFAULT_MAX_DEPTH))),
        DEFAULT_MAX_DEPTH
    );
    let e = DecodeOptions::SPEC
        .form(Form::ORison)
        .max_depth(0)
        .decode("")
        .unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::DepthLimitExceeded { limit: 0 });
    assert_eq!(e.offset(), Some(0));
    assert!(DecodeOptions::SPEC.max_depth(0).decode("1").is_ok());
}

#[test]
fn a_million_levels_with_the_limit_lifted() {
    on_small_stack(|| {
        let depth = 1_000_000;
        let opts = DecodeOptions::SPEC.max_depth(usize::MAX);
        for text in [arrays(depth), objects(depth)] {
            let v = opts.decode(&text).expect("deep");
            // The default encoder refuses what the default decoder would.
            assert_eq!(depth_error(utilify_rison::encode(&v)), DEFAULT_MAX_DEPTH);
            let lifted = EncodeOptions::SPEC.max_depth(usize::MAX);
            assert_eq!(lifted.encode(&v).unwrap(), text);
            assert_eq!(v.to_string().len(), text.len());
            assert_eq!(format!("{v:?}").len(), text.len());
            let uri = lifted.uri(true).encode(&v).unwrap();
            assert_eq!(uri.len(), text.len());
            let cloned = v.clone();
            assert!(cloned == v);
            drop(cloned);
            drop(v);
        }
    });
}

#[cfg(feature = "serde_json")]
#[test]
fn serde_json_conversions_are_bounded() {
    use utilify_rison::{SERDE_JSON_MAX_DEPTH, Value};
    on_small_stack(|| {
        // Review regression: 1024 nested objects (the default decode limit)
        // must not become a serde_json tree that overflows when dropped.
        for text in [objects(DEFAULT_MAX_DEPTH), arrays(SERDE_JSON_MAX_DEPTH + 1)] {
            let v = utilify_rison::decode(&text).unwrap();
            let e = serde_json::Value::try_from(v).unwrap_err();
            assert_eq!(
                e.kind(),
                &ErrorKind::DepthLimitExceeded {
                    limit: SERDE_JSON_MAX_DEPTH
                }
            );
        }
        // At the limit: converts, and the serde_json tree drops and prints.
        for text in [objects(SERDE_JSON_MAX_DEPTH), arrays(SERDE_JSON_MAX_DEPTH)] {
            let v = utilify_rison::decode(&text).unwrap();
            let j = serde_json::Value::try_from(v).unwrap();
            assert!(!j.to_string().is_empty());
            drop(j);
        }
        // serde_json -> Value consumes the tree iteratively at any depth.
        let mut j = serde_json::Value::Null;
        for _ in 0..200_000 {
            j = serde_json::Value::Array(vec![j]);
        }
        let v = Value::from(j);
        assert_eq!(
            EncodeOptions::SPEC
                .max_depth(usize::MAX)
                .encode(&v)
                .unwrap()
                .len(),
            200_000 * 3 + 2
        );
    });
}

#[cfg(feature = "serde")]
mod serde_paths {
    use super::*;
    use utilify_rison::Value;

    #[test]
    fn deserializing_stops_at_the_recursion_limit() {
        on_small_stack(|| {
            let limit = utilify_rison::DEFAULT_RECURSION_LIMIT;
            for text in [arrays(limit), objects(limit)] {
                let v: Value = utilify_rison::from_str(&text).expect("at the limit");
                let j: serde_json::Value = utilify_rison::from_str(&text).expect("at the limit");
                drop((v, j));
            }
            for text in [arrays(limit + 1), objects(limit + 1), arrays(100_000)] {
                assert_eq!(depth_error(utilify_rison::from_str::<Value>(&text)), limit);
                assert_eq!(
                    depth_error(utilify_rison::from_str::<serde_json::Value>(&text)),
                    limit
                );
                assert_eq!(
                    depth_error(utilify_rison::from_str::<serde::de::IgnoredAny>(&text)),
                    limit
                );
            }
            // max_depth below the recursion limit wins.
            let opts = DecodeOptions::SPEC.max_depth(3);
            assert_eq!(
                depth_error(utilify_rison::from_str_with::<Value>(&arrays(4), &opts)),
                3
            );
        });
    }

    #[test]
    fn serializing_stops_at_the_recursion_limit() {
        on_small_stack(|| {
            let limit = utilify_rison::DEFAULT_RECURSION_LIMIT;
            let deep = DecodeOptions::SPEC
                .max_depth(usize::MAX)
                .decode(&arrays(100_000))
                .unwrap();
            assert_eq!(depth_error(utilify_rison::to_string(&deep)), limit);
            let unsorted = EncodeOptions::SPEC.sort_keys(false);
            assert_eq!(
                depth_error(utilify_rison::to_string_with(&deep, &unsorted)),
                limit
            );
            assert_eq!(depth_error(utilify_rison::to_value(&deep)), limit);
            assert_eq!(
                depth_error(utilify_rison::from_value::<Value>(&deep)),
                limit
            );
            let ok = utilify_rison::decode(&arrays(limit)).unwrap();
            assert_eq!(utilify_rison::to_string(&ok).unwrap(), arrays(limit));
            assert_eq!(
                utilify_rison::to_string_with(&ok, &unsorted).unwrap(),
                arrays(limit)
            );
            assert!(utilify_rison::from_value::<Value>(&ok).unwrap() == ok);
        });
    }
}
