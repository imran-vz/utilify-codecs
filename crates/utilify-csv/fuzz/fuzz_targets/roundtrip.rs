//! Records built from the input, written with a chosen dialect, read back
//! unchanged.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_csv::{LineEnding, QuoteStyle, ReadOptions, Terminator, WriteOptions};

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    // Byte 0x00 separates records, 0x01 fields.
    let records: Vec<Vec<String>> = text
        .split('\u{0}')
        .map(|r| r.split('\u{1}').map(str::to_owned).collect())
        .collect();
    let delimiter = [',', ';', '\t', '😀'][usize::from(mode % 4)];
    let quote = if mode & 4 != 0 { '\'' } else { '"' };
    let (ending, terminator) = match (mode >> 3) % 3 {
        0 => (LineEnding::CrLf, Terminator::CrLf),
        1 => (LineEnding::Lf, Terminator::Any),
        _ => (LineEnding::Char('§'), Terminator::Char('§')),
    };
    let w = WriteOptions::RFC4180
        .allow_control_chars(true)
        .flexible(true)
        .delimiter(delimiter)
        .quote(quote)
        .line_ending(ending)
        .quote_style(if mode & 0x20 != 0 {
            QuoteStyle::Always
        } else {
            QuoteStyle::Necessary
        })
        .final_line_ending(mode & 0x40 != 0);
    let out = w.write(&records).expect("valid options");
    let r = ReadOptions::RFC4180
        .allow_control_chars(true)
        .delimiter(delimiter)
        .quote(Some(quote))
        .terminator(terminator)
        .flexible(true);
    assert_eq!(r.read(&out).expect("reads back"), records);
    // The strict writer refuses exactly the records with control
    // characters; what it writes, the strict reader reads back.
    match w.allow_control_chars(false).write(&records) {
        Ok(strict) => {
            assert_eq!(strict, out);
            let back = r.clone().allow_control_chars(false).read(&strict);
            assert_eq!(back.expect("strict output reads back"), records);
        }
        Err(_) => assert!(records.iter().flatten().any(|f| {
            f.chars()
                .any(|c| (c < ' ' && c != '\r' && c != '\n') || c == '\x7f')
        })),
    }
});
