//! The csv-spectrum conformance files (BSD-2-Clause, stored with their
//! licence under `tests/fixtures/csv-spectrum/`, fetched by
//! `tools/csv/fetch-csv-spectrum.sh`): each CSV file read with a header
//! must give the expected array of objects.
//!
//! One file, `location_coordinates`, is not RFC 4180 (quotes inside an
//! unquoted field, rule 5) and its expected JSON is a single object whose
//! phone number differs from the CSV's; it is checked separately: the strict
//! reader rejects it at the right place, the lenient one reads the fields.
#![cfg(feature = "utilify-js-json")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_csv::js::csv_to_json;
use utilify_csv::{CsvToJsonOptions, ErrorKind, ReadOptions, Shape, Terminator};
use utilify_js_json::{parse, stringify};

fn dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/csv-spectrum")
}

#[test]
fn csv_spectrum() {
    let mut n = 0;
    let mut entries: Vec<_> = std::fs::read_dir(dir().join("csvs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let csv = std::fs::read(&path).unwrap();
        let text = std::str::from_utf8(&csv).unwrap();
        let json = std::fs::read_to_string(dir().join(format!("json/{name}.json"))).unwrap();
        if name == "location_coordinates" {
            location_coordinates(text, &parse(&json).unwrap());
            n += 1;
            continue;
        }
        let expected = stringify(&parse(&json).unwrap());
        // Any line break: some files use LF.
        let opts = CsvToJsonOptions::new(Shape::Objects)
            .read(ReadOptions::RFC4180.terminator(Terminator::Any));
        let got = csv_to_json(text, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(stringify(&got), expected, "{name}");
        // Byte input gives the same.
        let rows = ReadOptions::RFC4180
            .terminator(Terminator::Any)
            .read_bytes(&csv)
            .unwrap();
        assert_eq!(
            rows,
            ReadOptions::RFC4180
                .terminator(Terminator::Any)
                .read(text)
                .unwrap()
        );
        // Strict CRLF reading accepts the files that use CRLF only.
        if !text.replace("\r\n", "").contains('\n') {
            let strict = csv_to_json(text, &CsvToJsonOptions::new(Shape::Objects)).unwrap();
            assert_eq!(stringify(&strict), expected, "{name} (strict)");
        } else {
            assert!(csv_to_json(text, &CsvToJsonOptions::new(Shape::Objects)).is_err());
        }
        n += 1;
    }
    assert_eq!(n, 12);
}

fn location_coordinates(text: &str, expected: &utilify_js_json::Value) {
    let strict = ReadOptions::RFC4180.terminator(Terminator::Any);
    let err = strict.read(text).unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::QuoteInUnquotedField, "{err}");
    assert_eq!(err.position().unwrap().line, 2);
    let opts = CsvToJsonOptions::new(Shape::Objects).read(ReadOptions::LENIENT);
    let got = csv_to_json(text, &opts).unwrap();
    let row = &got[0];
    for key in ["Location Coordinates", "Cities", "Counties"] {
        assert_eq!(row[key], expected[key], "{key}");
    }
    // Upstream's expected phone number does not match its CSV file.
    assert_eq!(row["Contact Phone Number"], "2095257564".into());
    assert_eq!(expected["Contact Phone Number"], "1234567890".into());
}
