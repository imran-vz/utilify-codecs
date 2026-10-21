//! Arbitrary bytes through the reader with options chosen by the first two
//! bytes: no panic; the lenient reader accepts all UTF-8; `ascii_only`
//! output is ASCII; whatever is read writes back and reads the same.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_csv::js::csv_to_json;
use utilify_csv::{CsvToJsonOptions, LineEnding, ReadOptions, Shape, Terminator, WriteOptions};

#[path = "../../tests/support/old_reader.rs"]
mod old_reader;

fuzz_target!(|data: &[u8]| {
    let Some((&[a, b], text)) = data.split_first_chunk::<2>() else {
        return;
    };
    let delimiter = [',', ';', '\t', '|', 'é'][usize::from(a % 5)];
    let (terminator, ending) = match (a / 5) % 3 {
        0 => (Terminator::CrLf, LineEnding::CrLf),
        1 => (Terminator::Any, LineEnding::Lf),
        _ => (Terminator::Char('#'), LineEnding::Char('#')),
    };
    let opts = ReadOptions::RFC4180
        .delimiter(delimiter)
        .quote(match (a & 0x80 != 0, b & 0x80 != 0) {
            (_, true) => Some('é'),
            (true, false) => Some('\''),
            (false, false) => Some('"'),
        })
        .terminator(terminator)
        .flexible(b & 1 != 0)
        .lenient_quotes(b & 2 != 0)
        .strip_bom(b & 4 != 0)
        .ascii_only(b & 8 != 0)
        .skip_empty_lines(b & 16 != 0)
        .allow_control_chars(b & 64 != 0);
    let result = opts.read_bytes(text);
    // The streaming state machine agrees with the previous reader.
    if let (Ok(s), Ok(())) = (std::str::from_utf8(text), opts.validate()) {
        let old = old_reader::Opts {
            delimiters: vec![delimiter],
            quote: opts.quote_char(),
            terminator: match terminator {
                Terminator::CrLf => old_reader::Terminator::CrLf,
                Terminator::Any => old_reader::Terminator::Any,
                _ => old_reader::Terminator::Char('#'),
            },
            flexible: b & 1 != 0,
            lenient_quotes: b & 2 != 0,
            strip_bom: b & 4 != 0,
            ascii_only: b & 8 != 0,
            skip_empty_lines: b & 16 != 0,
            allow_control_chars: b & 64 != 0,
        };
        match (&result, old_reader::read(&old, s)) {
            (Ok(a), Ok(b)) => assert_eq!(a, &b),
            (Err(e), Err(o)) => {
                let p = e.position().expect("reader errors have a position");
                assert_eq!(
                    (p.byte, p.line, p.column, p.record),
                    (
                        o.offset as u64,
                        o.line as u64,
                        o.column as u64,
                        o.record as u64
                    )
                );
            }
            (a, b) => panic!("{a:?} vs {b:?}"),
        }
    }
    let _ = ReadOptions::RFC4180.read_bytes(text);
    let _ = csv_to_json(
        &String::from_utf8_lossy(text),
        &CsvToJsonOptions::new(Shape::Objects)
            .read(opts.clone())
            .duplicate_headers(b & 32 != 0),
    );
    if let Ok(s) = std::str::from_utf8(text) {
        assert!(ReadOptions::LENIENT.read(s).is_ok());
    }
    if let (Ok(records), true) = (&result, b & 8 != 0) {
        assert!(records.iter().flatten().all(|f| f.is_ascii()));
    }
    if let (Ok(records), Some(quote)) = (result, opts.quote_char()) {
        let w = WriteOptions::RFC4180
            .delimiter(delimiter)
            .quote(quote)
            .line_ending(ending)
            .flexible(true)
            .allow_control_chars(true);
        let out = w.write(&records).expect("valid writer options");
        let back = opts
            .clone()
            .flexible(true)
            .strip_bom(true)
            .skip_empty_lines(false)
            .ascii_only(false)
            .allow_control_chars(true)
            .read(&out)
            .expect("written CSV reads back");
        assert_eq!(back, records);
    }
});
