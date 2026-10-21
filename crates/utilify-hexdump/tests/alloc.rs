//! Allocation bounds of the streaming parsers, measured with a counting
//! global allocator.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, BufReader};

use utilify_alloc_counter::{Counting, measure};
use utilify_hexdump::{DumpParser, DumpReader, ErrorKind, Layout, ParseOptions};

#[global_allocator]
static A: Counting = Counting;

const BIG: usize = 8 << 20;
const CAP: usize = 64 << 10;

#[test]
fn parser_rejects_a_long_line_without_buffering_it() {
    let line = "z".repeat(BIG);
    let opts = ParseOptions::new().max_line_len(64).max_len(0);
    let (e, stats) = measure(|| {
        let mut p = DumpParser::new(Layout::xxd(), opts).unwrap();
        p.parse_line(&line).unwrap_err()
    });
    assert_eq!(e.kind(), ErrorKind::LineTooLong);
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn reader_rejects_a_long_line_without_buffering_it() {
    let text = format!("{}\r\n", "z".repeat(BIG));
    let opts = ParseOptions::new().max_line_len(64);
    let (e, stats) = measure(|| {
        let r = DumpReader::new(
            BufReader::with_capacity(4096, text.as_bytes()),
            Layout::xxd(),
            opts,
        )
        .unwrap();
        utilify_hexdump::Error::from(io::copy(&mut { r }, &mut io::sink()).unwrap_err())
    });
    assert_eq!(e.kind(), ErrorKind::LineTooLong);
    assert!(stats.peak <= CAP, "{stats:?}");
}

/// Text that is invalid at its first character but long: nothing may be
/// allocated for the bytes it would decode to.
fn bad_text() -> String {
    format!("z\n{}", "a".repeat(BIG))
}

#[test]
fn hex_decode_allocates_from_validated_output() {
    let bad = bad_text();
    let (e, stats) = measure(|| utilify_hexdump::hex::decode(&bad, None).unwrap_err());
    assert!(matches!(e.kind(), ErrorKind::InvalidHexDigit { .. }));
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn parse_allocates_from_validated_lines() {
    let bad = bad_text();
    let opts = ParseOptions::new().max_len(0);
    let (e, stats) = measure(|| Layout::xxd().parse_with(&bad, &opts).unwrap_err());
    assert_eq!(e.kind(), ErrorKind::InvalidOffset);
    assert!(stats.peak <= CAP, "{stats:?}");
}

#[test]
fn format_reserves_from_written_lines() {
    // 1 MiB of zeros squeezes to three lines.
    let zeros = vec![0u8; 1 << 20];
    let (text, stats) = measure(|| Layout::hexdump_canonical().format(&zeros).unwrap());
    assert_eq!(text.lines().count(), 3);
    assert!(stats.peak <= 2 * CAP, "{stats:?}");

    // A caller's buffer with room is not grown speculatively.
    let mut out = String::with_capacity(BIG);
    out.extend(std::iter::repeat_n('x', BIG - 1024));
    let cap = out.capacity();
    let ((), stats) = measure(|| {
        Layout::hexdump_canonical()
            .format_into(&zeros, 0, &mut out)
            .unwrap();
    });
    assert_eq!(out.capacity(), cap);
    assert_eq!(&out[BIG - 1024..], text);
    assert!(stats.total <= CAP, "{stats:?}");
}
