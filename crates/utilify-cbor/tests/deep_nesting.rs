//! Values nested to the depth limit (and far beyond, with the limit raised)
//! decode, convert, print, compare, clone and drop on a 512 KiB stack.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[cfg(feature = "utilify-js-json")]
use utilify_cbor::json::js_json::{json_parse, stringify};
#[cfg(feature = "utilify-js-json")]
use utilify_cbor::json::{
    DuplicateNames, FromJsonOptions, KeyConversion, ToJsonOptions, from_js_json as from_json,
    to_js_json as to_json,
};
use utilify_cbor::{DEFAULT_MAX_DEPTH, DecodeOptions, EncodeOptions, ErrorKind, decode, encode};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

fn nested(prefix: &[u8], depth: usize, leaf: &[u8]) -> Vec<u8> {
    let mut b = prefix.repeat(depth);
    b.extend_from_slice(leaf);
    b
}

#[test]
fn default_limit_on_small_stack() {
    on_small_stack(|| {
        for prefix in [
            &[0x81u8][..],
            &[0xa1, 0x00],
            &[0xc6],
            &[0x9f],
            &[0xbf, 0x00],
        ] {
            let mut bytes = nested(prefix, DEFAULT_MAX_DEPTH, &[0x00]);
            if prefix[0] == 0x9f || prefix[0] == 0xbf {
                bytes.extend(std::iter::repeat_n(0xff, DEFAULT_MAX_DEPTH));
            }
            let v = decode(&bytes).unwrap();
            assert_eq!(encode(&v), bytes);
            let _ = v.to_diagnostic();
            #[cfg(feature = "utilify-js-json")]
            {
                let _ = to_json(&v, &ToJsonOptions::RFC8949).unwrap();
                let _ = to_json(
                    &v,
                    &ToJsonOptions::RFC8949
                        .duplicate_names(DuplicateNames::LastWins)
                        .keys(KeyConversion::Reject)
                        .exact_integers(true),
                );
            }
            assert_eq!(v.clone(), v);
            drop(v);
            // One more level is rejected.
            let mut deeper = prefix.to_vec();
            deeper.extend_from_slice(&bytes);
            assert!(matches!(
                decode(&deeper),
                Err(ref e) if matches!(e.kind(), ErrorKind::DepthLimitExceeded { .. })
            ));
        }
    });
}

#[test]
fn a_million_levels_with_the_limit_raised() {
    on_small_stack(|| {
        let depth = 1_000_000;
        let opts = DecodeOptions::STRICT.max_depth(usize::MAX);
        for prefix in [&[0x81u8][..], &[0xc6], &[0xa1, 0x00]] {
            let bytes = nested(prefix, depth, &[0x00]);
            // Maps with array keys: the keys nest too.
            let v = match opts.decode(&bytes) {
                Ok(v) => v,
                Err(e) => panic!("{prefix:02x?}: {e}"),
            };
            assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), bytes);
            assert_eq!(v.clone(), v);
            assert_eq!(v.to_definite(), v);
            #[cfg(feature = "utilify-js-json")]
            {
                let j = to_json(&v, &ToJsonOptions::RFC8949).unwrap();
                let s = stringify(&j);
                assert!(prefix[0] == 0xc6 || s.len() >= depth);
                let back = from_json(&j, &FromJsonOptions::RFC8949).unwrap();
                drop(back);
                let _ = to_json(
                    &v,
                    &ToJsonOptions::RFC8949
                        .duplicate_names(DuplicateNames::LastWins)
                        .keys(KeyConversion::Reject)
                        .exact_integers(true),
                );
            }
            let _ = v.to_diagnostic();
            drop(v);
        }
        // Map keys that are maps with map keys…
        let bytes = nested(&[0xa1], depth, &[0x00, 0x00]);
        let bytes = [bytes, vec![0x00; depth - 1]].concat();
        let v = opts.decode(&bytes).unwrap();
        assert_eq!(EncodeOptions::DETERMINISTIC.encode(&v), bytes);
        drop(v);
    });
}

#[test]
fn errors_deep_inside_drop_safely() {
    on_small_stack(|| {
        let opts = DecodeOptions::STRICT.max_depth(usize::MAX);
        let mut bytes = nested(&[0x82, 0x00], 500_000, &[]);
        bytes.push(0xff);
        assert!(opts.decode(&bytes).is_err());
        let bytes = nested(&[0x81], 200_000, &[0x62, 0xc0, 0xae]);
        assert!(matches!(
            opts.decode(&bytes),
            Err(ref e) if matches!(e.kind(), ErrorKind::InvalidUtf8)
        ));
    });
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn deep_json_text_round_trips() {
    on_small_stack(|| {
        let json = format!(
            "{}1{}",
            "[".repeat(DEFAULT_MAX_DEPTH),
            "]".repeat(DEFAULT_MAX_DEPTH)
        );
        let value = from_json(&json_parse(&json).unwrap(), &FromJsonOptions::RFC8949).unwrap();
        let bytes = EncodeOptions::DETERMINISTIC.encode(&value);
        assert_eq!(bytes.len(), DEFAULT_MAX_DEPTH + 1);
        let back = to_json(&decode(&bytes).unwrap(), &ToJsonOptions::RFC8949).unwrap();
        assert_eq!(stringify(&back), json);
    });
}
