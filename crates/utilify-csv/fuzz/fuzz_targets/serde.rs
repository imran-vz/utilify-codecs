//! Arbitrary CSV deserialized into typed rows (by name and by position,
//! borrowed and owned): no panic; what deserializes serializes back to CSV
//! that deserializes to the same rows.
#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_csv::{Deserializer, ReadOptions, Reader};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    A,
    B,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Row {
    n: Option<i32>,
    s: String,
    f: Option<f64>,
    k: Option<Kind>,
    b: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Borrowed<'a> {
    #[allow(dead_code)]
    s: &'a str,
    #[allow(dead_code)]
    raw: &'a [u8],
}

fuzz_target!(|data: &[u8]| {
    let _ = utilify_csv::from_slice::<Vec<BTreeMap<String, String>>>(data);
    let _ = utilify_csv::from_slice::<Vec<Borrowed>>(data);
    let _ = utilify_csv::from_slice::<Vec<(u8, char, Option<String>)>>(data);
    let lenient = ReadOptions::LENIENT;
    if let Ok(mut de) = Deserializer::from_slice(data, &lenient) {
        let _ = Vec::<Vec<String>>::deserialize(&mut de);
    }
    // Streaming deserialization agrees with slice deserialization.
    let slice: Result<Vec<Row>, _> = utilify_csv::from_slice(data);
    let mut r = Reader::from_reader(data);
    let streamed: Result<Vec<Row>, _> = r.deserialize().collect();
    match (&slice, &streamed) {
        (Ok(a), Ok(b)) => assert_eq!(a, b),
        (Err(_), Err(_)) => {}
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
    if let Ok(rows) = slice {
        if rows.iter().any(|r| r.f.is_some_and(f64::is_nan)) {
            return;
        }
        let text = utilify_csv::to_string(&rows).expect("rows serialize");
        let back: Vec<Row> = utilify_csv::from_str(&text).expect("serialized rows read back");
        if !rows.is_empty() {
            assert_eq!(back, rows);
        }
    }
});
