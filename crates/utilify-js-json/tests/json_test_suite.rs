//! nst/JSONTestSuite (MIT, (c) 2016 Nicolas Seriot), `test_parsing/`:
//! `y_` files must be accepted, `n_` files rejected, `i_` files are
//! implementation-defined (our choices are pinned below).
//! Fetched by `tools/js-json/fetch-jsontestsuite.sh`.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::fs;
use std::path::PathBuf;

use utilify_js_json::{Error, ParseOptions, parse_bytes, stringify};

fn suite() -> Vec<(String, Vec<u8>)> {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/JSONTestSuite/test_parsing");
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(&dir)
        .expect("suite dir")
        .map(|e| {
            let p = e.expect("entry").path();
            (
                p.file_name().expect("name").to_string_lossy().into_owned(),
                fs::read(&p).expect("read"),
            )
        })
        .collect();
    files.sort();
    files
}

/// `i_` files this crate accepts in strict mode; all others are rejected.
const STRICT_ACCEPTS: &[&str] = &[
    // Lone surrogates via \u escapes: grammar-valid (RFC 8259 §7, §8.2);
    // JsString stores them exactly.
    "i_object_key_lone_2nd_surrogate.json",
    "i_string_1st_surrogate_but_2nd_missing.json",
    "i_string_1st_valid_surrogate_2nd_invalid.json",
    "i_string_incomplete_surrogate_and_escape_valid.json",
    "i_string_incomplete_surrogate_pair.json",
    "i_string_incomplete_surrogates_escape_valid.json",
    "i_string_invalid_lonely_surrogate.json",
    "i_string_invalid_surrogate.json",
    "i_string_inverted_surrogates_U+1D11E.json",
    "i_string_lone_second_surrogate.json",
    // Underflow rounds to zero (RFC 8259 §6 allows limited precision).
    "i_number_double_huge_neg_exp.json",
    "i_number_real_underflow.json",
    "i_number_too_big_neg_int.json",
    "i_number_too_big_pos_int.json",
    "i_number_very_big_negative_int.json",
    // Nesting below the default depth limit of 1024.
    "i_structure_500_nested_arrays.json",
];

#[test]
fn y_files_are_accepted_and_round_trip() {
    let mut n = 0;
    for (name, bytes) in suite().into_iter().filter(|(n, _)| n.starts_with("y_")) {
        n += 1;
        let v = parse_bytes(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        let again =
            parse_bytes(stringify(&v).as_bytes()).unwrap_or_else(|e| panic!("{name} reparse: {e}"));
        assert_eq!(stringify(&again), stringify(&v), "{name}");
        // JSON.parse mode accepts them too.
        ParseOptions::JSON_PARSE
            .parse_bytes(&bytes)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    assert_eq!(n, 95);
}

#[test]
fn n_files_are_rejected() {
    let mut n = 0;
    for (name, bytes) in suite().into_iter().filter(|(n, _)| n.starts_with("n_")) {
        n += 1;
        assert!(parse_bytes(&bytes).is_err(), "{name} accepted");
        assert!(
            ParseOptions::JSON_PARSE.parse_bytes(&bytes).is_err(),
            "{name} accepted by JSON_PARSE"
        );
    }
    assert_eq!(n, 188);
}

#[test]
fn i_files_follow_documented_choices() {
    let mut n = 0;
    for (name, bytes) in suite().into_iter().filter(|(n, _)| n.starts_with("i_")) {
        n += 1;
        let strict = parse_bytes(&bytes);
        assert_eq!(
            strict.is_ok(),
            STRICT_ACCEPTS.contains(&name.as_str()),
            "{name}: {strict:?}"
        );
        let compat = ParseOptions::JSON_PARSE.parse_bytes(&bytes);
        match (&strict, &compat) {
            (Ok(_), Ok(_)) => {}
            // JSON.parse turns huge numbers into Infinity.
            (Err(Error::NumberOutOfRange { .. }), Ok(_)) => {}
            // Not UTF-8 (or a UTF-16 / BOM file): rejected in both modes.
            (Err(_), Err(_)) => {}
            _ => panic!("{name}: strict {strict:?}, JSON_PARSE {compat:?}"),
        }
    }
    assert_eq!(n, 35);
}
