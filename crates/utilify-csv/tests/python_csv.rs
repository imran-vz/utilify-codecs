//! Differential test: random valid RFC 4180 documents parsed by CPython's
//! `csv` module (`tools/reference/csv/python_csv.py`, stored in
//! `tests/fixtures/python-csv.json`) read the same with the strict reader,
//! every streaming reader and serde.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde::Deserialize;
use utilify_csv::{ReadOptions, Reader, SliceReader, read};

#[derive(Deserialize)]
struct Fixture {
    source: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    csv: String,
    records: Vec<Vec<String>>,
}

#[test]
fn agrees_with_python_csv() {
    let text = include_str!("fixtures/python-csv.json");
    // The fixture is JSON; read it with the serde_json dev-dependency.
    let fixture: Fixture = serde_json::from_str(text).unwrap();
    assert!(fixture.source.contains("CPython"));
    assert_eq!(fixture.cases.len(), 2000);
    let opts = ReadOptions::RFC4180.has_headers(false);
    for case in &fixture.cases {
        assert_eq!(read(&case.csv).unwrap(), case.records, "{:?}", case.csv);
        let streamed: Vec<Vec<String>> = Reader::new(case.csv.as_bytes(), &opts)
            .unwrap()
            .records()
            .map(|r| r.unwrap().iter().map(String::from).collect())
            .collect();
        assert_eq!(streamed, case.records);
        let mut s = SliceReader::from_str(&case.csv, &opts).unwrap();
        let rows: Vec<Vec<String>> = s.deserialize().collect::<Result<_, _>>().unwrap();
        assert_eq!(rows, case.records);
    }
}
