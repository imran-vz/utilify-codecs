//! Parse errors and their positions.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_hexdump::hex::{self, Delimiter};
mod support;

use support::{Flat, Flatten};
use utilify_hexdump::{Layout, ParseOptions, detect, parse_auto};

const DUMP: &str = "\
00000000  46 72 65 65 42 53 44 3a  20 54 68 65 20 70 6f 77  |FreeBSD: The pow|
00000010  65 72 20 74 6f 20 73 65  72 76 65 0a              |er to serve.|
0000001c
";

fn hd(text: &str) -> Result<Vec<u8>, utilify_hexdump::Error> {
    Layout::hexdump_canonical().parse(text)
}

#[test]
fn bad_hex_digit() {
    let t = DUMP.replacen("42 53", "42 5g", 1);
    assert_eq!(
        hd(&t).flat(),
        Err(Flat::InvalidHexDigit {
            line: 1,
            column: 27,
            found: Some('g')
        })
    );
}

#[test]
fn ascii_column_mismatch() {
    let t = DUMP.replacen("|FreeBSD", "|FreeBSd", 1);
    let e = hd(&t).unwrap_err();
    assert_eq!(
        e.flat(),
        Flat::UnexpectedChar {
            line: 1,
            column: 68,
            expected: Some('D'),
            found: Some('d')
        }
    );
    assert_eq!(e.to_string(), "line 1, column 68: expected 'D', found 'd'");
    // Ignored on request.
    let p = Layout::hexdump_canonical()
        .parse_with(&t, &ParseOptions::new().verify_chars(false))
        .unwrap();
    assert_eq!(p.data, b"FreeBSD: The power to serve\n");
}

#[test]
fn offsets() {
    let t = DUMP.replacen("00000010", "00000011", 1);
    assert_eq!(
        hd(&t).flat(),
        Err(Flat::OffsetMismatch {
            line: 2,
            column: 1,
            expected: 16,
            found: 17
        })
    );
    let t = DUMP.replacen("0000001c", "0000001d", 1);
    assert_eq!(
        hd(&t).flat(),
        Err(Flat::FinalOffsetMismatch {
            line: 3,
            column: 1,
            expected: 28,
            found: 29
        })
    );
    let t = DUMP.replacen("00000010", "zz", 1);
    assert_eq!(
        hd(&t).flat(),
        Err(Flat::InvalidOffset { line: 2, column: 1 })
    );
    // Offset with too few digits: the rendering differs at column 5.
    let t = DUMP.replacen("00000010", "000010", 1);
    assert!(
        matches!(
            hd(&t).flat(),
            Err(Flat::UnexpectedChar {
                line: 2,
                column: 5,
                ..
            })
        ),
        "{:?}",
        hd(&t)
    );
    let huge = "ffffffffffffffffff  00 |.|\n";
    assert_eq!(
        hd(huge).flat(),
        Err(Flat::InvalidOffset { line: 1, column: 1 })
    );
}

#[test]
fn spacing() {
    // Missing the extra space after the eighth byte.
    let t = DUMP.replacen("3a  20", "3a 20 ", 1);
    assert_eq!(
        hd(&t).flat(),
        Err(Flat::UnexpectedChar {
            line: 1,
            column: 35,
            expected: Some(' '),
            found: Some('2')
        })
    );
    // A tab instead of the two spaces after the offset.
    let t = DUMP.replacen("00000000  ", "00000000\t", 1);
    assert!(matches!(
        hd(&t).flat(),
        Err(Flat::UnexpectedChar {
            line: 1,
            column: 9,
            ..
        })
    ));
}

#[test]
fn structure() {
    // A short line that is not last.
    let t = "00000000  41                                                |A|\n00000001  42                                                |B|\n";
    assert_eq!(hd(t).flat(), Err(Flat::DataAfterShortLine { line: 2 }));
    // Text after the final offset.
    assert_eq!(
        hd(&format!("{DUMP}x\n")).flat(),
        Err(Flat::TrailingData { line: 4 })
    );
    // '*' first.
    assert_eq!(hd("*\n").flat(), Err(Flat::MisplacedSqueeze { line: 1 }));
    // '*' at the end with no offset after it.
    let z = Layout::hexdump_canonical().format(&[0; 48]).unwrap();
    let cut: String = z.lines().take(2).map(|l| format!("{l}\n")).collect();
    assert_eq!(hd(&cut).flat(), Err(Flat::UnterminatedSqueeze { line: 2 }));
    // '*' then an offset that is not a whole number of lines on.
    let bad = z.replace("00000030", "00000038");
    assert_eq!(
        hd(&bad).flat(),
        Err(Flat::SqueezeMisaligned {
            line: 3,
            column: 1,
            from: 16,
            found: 56
        })
    );
    // '*' asking for too much.
    let big = z.replace("00000030", "ffffffff0");
    assert_eq!(hd(&big).flat(), Err(Flat::TooLarge { line: 3 }));
    let small = Layout::hexdump_canonical().parse_with(&z, &ParseOptions::new().max_len(32));
    assert_eq!(small.flat(), Err(Flat::TooLarge { line: 3 }));
    // Final offset required.
    let no_final: String = DUMP.lines().take(2).map(|l| format!("{l}\n")).collect();
    assert!(hd(&no_final).is_ok());
    let strict = ParseOptions::new().require_final_offset(true);
    assert_eq!(
        Layout::hexdump_canonical()
            .parse_with(&no_final, &strict)
            .flat(),
        Err(Flat::MissingFinalOffset { line: 3 })
    );
}

#[test]
fn case_and_whitespace_options() {
    let upper = DUMP.replace("6f 77", "6F 77");
    assert!(hd(&upper).is_ok());
    let strict = ParseOptions::new().ignore_case(false);
    assert!(
        matches!(
            Layout::hexdump_canonical()
                .parse_with(&upper, &strict)
                .flat(),
            Err(Flat::UnexpectedChar {
                line: 1,
                column: 55,
                expected: Some('f'),
                found: Some('F')
            })
        ),
        "{:?}",
        Layout::hexdump_canonical().parse_with(&upper, &strict)
    );
    let crlf = DUMP.replace('\n', "\r\n");
    assert!(hd(&crlf).is_ok());
    let strict = ParseOptions::new().ignore_trailing_whitespace(false);
    assert!(
        Layout::hexdump_canonical()
            .parse_with(&crlf, &strict)
            .is_err()
    );
    assert!(hd(DUMP.trim_end()).is_ok());
}

#[test]
fn detection() {
    assert_eq!(detect(DUMP).unwrap(), Layout::hexdump_canonical());
    assert_eq!(detect("hello").flat(), Err(Flat::UnrecognizedFormat));
    assert_eq!(detect("").flat(), Err(Flat::UnrecognizedFormat));
    // Octal or hex offsets after '*': both readings are valid.
    let od =
        "0000000    00  00  00  00  00  00  00  00  00  00  00  00  00  00  00  00\n*\n0000040\n";
    assert_eq!(parse_auto(od).flat(), Err(Flat::AmbiguousFormat));
    assert_eq!(
        utilify_hexdump::decode_any(od).flat(),
        Err(Flat::AmbiguousFormat)
    );
}

#[test]
fn plain_hex() {
    assert_eq!(
        hex::decode("48 65 6x", None).flat(),
        Err(Flat::InvalidHexDigit {
            line: 1,
            column: 8,
            found: Some('x')
        })
    );
    assert_eq!(
        hex::decode("48 65\n6", None).flat(),
        Err(Flat::IncompleteByte { line: 2, column: 1 })
    );
    assert_eq!(
        hex::decode("486", Some(Delimiter::Bare)).flat(),
        Err(Flat::IncompleteByte { line: 1, column: 3 })
    );
    assert_eq!(
        hex::decode("48,65;6c", None).flat(),
        Err(Flat::ExpectedDelimiter {
            line: 1,
            column: 6,
            expected: "\",\""
        })
    );
    assert_eq!(
        hex::decode("48 65 ", None).flat(),
        Err(Flat::InvalidHexDigit {
            line: 1,
            column: 7,
            found: None
        })
    );
    assert_eq!(
        hex::decode("0x48,48", None).flat(),
        Err(Flat::ExpectedDelimiter {
            line: 1,
            column: 6,
            expected: "\"0x\""
        })
    );
    assert_eq!(
        hex::decode("zz", None).flat(),
        Err(Flat::InvalidHexDigit {
            line: 1,
            column: 1,
            found: Some('z')
        })
    );
    assert_eq!(hex::decode("", None), Ok(vec![]));
    assert_eq!(hex::decode("48\n", None), Ok(vec![0x48]));
    assert_eq!(hex::decode("48 65\r\n", None), Ok(vec![0x48, 0x65]));
    assert_eq!(hex::decode("0X48,0x65", None), Ok(vec![0x48, 0x65]));
    assert_eq!(hex::decode("\\X48\\x65", None), Ok(vec![0x48, 0x65]));
}

// ------------------------------------------------ review regressions (round 1)

const ZERO_LINE: &str =
    "00000000  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  |................|\n";

/// A malformed line after `*` is reported before anything is expanded:
/// with no length limit, a 16 TiB repeat followed by garbage fails on the
/// garbage (it would otherwise have to allocate first).
#[test]
fn squeeze_validated_before_expansion() {
    let unlimited = ParseOptions::new().max_len(usize::MAX);
    let l = Layout::hexdump_canonical();
    let text = format!("{ZERO_LINE}*\n04000000 garbage\n");
    assert!(matches!(
        l.parse_with(&text, &unlimited).flat(),
        Err(Flat::UnexpectedChar { line: 3, .. })
    ));
    let text = format!("{ZERO_LINE}*\n100000000000 garbage\n");
    assert!(matches!(
        l.parse_with(&text, &unlimited).flat(),
        Err(Flat::UnexpectedChar { line: 3, .. })
    ));
    // A bad line further on, too.
    let text = format!("{ZERO_LINE}*\n100000000000\nzz\n");
    assert_eq!(
        l.parse_with(&text, &unlimited).flat(),
        Err(Flat::TrailingData { line: 4 })
    );
    // The default budget is 16 MiB: 64 MiB of repeats is refused.
    assert_eq!(ParseOptions::DEFAULT_MAX_LEN, 16 << 20);
    let text = format!("{ZERO_LINE}*\n04000000\n");
    assert_eq!(l.parse(&text).flat(), Err(Flat::TooLarge { line: 3 }));
    let text = format!("{ZERO_LINE}*\n01000000\n");
    assert_eq!(l.parse(&text).unwrap().len(), 16 << 20);
}

/// The limit also covers bytes written out on data lines.
#[test]
fn max_len_counts_literal_bytes() {
    let l = Layout::hexdump_canonical().with_squeeze(utilify_hexdump::Squeeze::Off);
    let text = l.format(&[1; 64]).unwrap();
    let opts = ParseOptions::new().max_len(48);
    assert_eq!(
        l.parse_with(&text, &opts).flat(),
        Err(Flat::TooLarge { line: 4 })
    );
    let opts = ParseOptions::new().max_len(64);
    assert_eq!(l.parse_with(&text, &opts).unwrap().data, [1; 64]);
}

/// Automatic decoding takes options, so the budget applies there too (to
/// the chosen reading; see `limit_does_not_resolve_ambiguity`).
#[test]
fn bounded_automatic_decoding() {
    use utilify_hexdump::{decode_any_with, detect_with, parse_auto_with};
    let text = format!("{ZERO_LINE}*\n00001000\n");
    let small = ParseOptions::new().max_len(1024);
    assert_eq!(parse_auto(&text).unwrap().len(), 4096);
    assert_eq!(
        parse_auto_with(&text, &small).flat(),
        Err(Flat::TooLarge { line: 3 })
    );
    assert_eq!(
        detect_with(&text, &small).unwrap(),
        Layout::hexdump_canonical()
    );
    assert!(decode_any_with(&text, &small).is_err());
    assert_eq!(
        decode_any_with(&text, &ParseOptions::new()).unwrap().len(),
        4096
    );
    // Default automatic decoding is bounded by the 16 MiB default.
    let text = format!("{ZERO_LINE}*\n7ffffffffffffff0\n");
    assert_eq!(parse_auto(&text).flat(), Err(Flat::TooLarge { line: 3 }));
}

/// A lone offset is not taken for an empty dump: plain-hex bytes survive.
#[test]
fn offset_only_input_is_plain_hex() {
    use utilify_hexdump::decode_any;
    assert_eq!(detect("00000000").flat(), Err(Flat::UnrecognizedFormat));
    assert_eq!(detect("0000000\n").flat(), Err(Flat::UnrecognizedFormat));
    assert_eq!(decode_any("00000000"), Ok(vec![0; 4]));
    assert_eq!(decode_any("00000000"), hex::decode("00000000", None));
    assert_eq!(decode_any("000000"), Ok(vec![0; 3]));
    assert_eq!(decode_any("0000000000000000\n"), Ok(vec![0; 8]));
    // A real dump still wins, and dumps are not plain hex.
    assert_eq!(decode_any(DUMP).unwrap(), b"FreeBSD: The power to serve\n");
}

/// Huge offsets after `*` with no limit: a crate error, not a capacity
/// overflow panic.
#[test]
fn huge_squeeze_without_limit_does_not_panic() {
    let unlimited = ParseOptions::new().max_len(usize::MAX);
    let l = Layout::hexdump_canonical();
    for end in ["fffffffffffffff0", "8000000000000000", "7ffffffffffffff0"] {
        let text = format!("{ZERO_LINE}*\n{end}\n");
        assert!(
            matches!(
                l.parse_with(&text, &unlimited).flat(),
                Err(Flat::TooLarge { line: 3 })
            ),
            "{end}"
        );
    }
    // Backwards after `*`: misaligned, whatever the limit.
    let text = format!(
        "{ZERO_LINE}00000010  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  |................|\n*\n00000010\n"
    );
    for opts in [ParseOptions::new(), unlimited] {
        let r = Layout::hexdump_canonical()
            .with_squeeze(utilify_hexdump::Squeeze::Off)
            .parse_with(&text, &opts);
        assert!(r.is_err());
    }
    let text = format!(
        "{}*\n00000010\n",
        ZERO_LINE.replacen("00000000", "00000020", 1)
    );
    let r = l.parse_with(&text, &ParseOptions::new().any_start_offset(true));
    assert!(
        matches!(r.flat(), Err(Flat::SqueezeMisaligned { line: 3, .. })),
        "{r:?}"
    );
}

/// Squeezed dumps whose offsets wrap past `u64::MAX` parse back.
#[test]
fn squeeze_across_offset_wraparound() {
    let any = ParseOptions::new().any_start_offset(true);
    for l in [
        Layout::hexdump_canonical(),
        Layout::od(Some(utilify_hexdump::Radix::Hex)),
        Layout::xxd().with_squeeze(utilify_hexdump::Squeeze::XxdNul),
    ] {
        for (len, back) in [(48usize, 31u64), (48, 16), (100, 40), (64, 0), (160, 7)] {
            let start = u64::MAX - back;
            let data: Vec<u8> = vec![0; len];
            let text = l.format_at(&data, start).unwrap();
            let p = l
                .parse_with(&text, &any)
                .unwrap_or_else(|e| panic!("{e}\n{text}"));
            assert_eq!((p.data, p.start), (data, start), "{text}");
        }
    }
}

/// Inputs made of newlines, spaces, `*` lines or offsets stay linear in
/// every reader (1 MiB each in release builds, all of them in about 0.3 s;
/// 256 KiB in debug builds; the time bound is loose).
#[test]
fn degenerate_inputs_are_linear() {
    use utilify_hexdump::decode_any;
    let n = if cfg!(debug_assertions) {
        1 << 18
    } else {
        1 << 20
    };
    let inputs = [
        "\n".repeat(n),
        " ".repeat(n),
        " \n".repeat(n / 2),
        "\t \r\n".repeat(n / 4),
        "*\n".repeat(n / 2),
        "0\n".repeat(n / 2),
        "00000000\n".repeat(n / 9),
        "00000000  ".repeat(n / 10),
        format!("00000000: {}", "00 ".repeat(n / 3)),
        format!("{}\n", "0".repeat(n)),
        format!("00000000  |{}|\n", " ".repeat(n)),
    ];
    for text in &inputs {
        let t0 = std::time::Instant::now();
        let _ = detect(text);
        let _ = parse_auto(text);
        let _ = decode_any(text);
        let _ = hex::decode(text, None);
        let _ = Layout::hexdump_canonical().parse(text);
        let _ = Layout::xxd().parse(text);
        let dt = t0.elapsed();
        assert!(
            dt.as_secs() < 10,
            "{:?}: {dt:?}",
            &text[..text.len().min(20)]
        );
    }
}

/// An output limit does not resolve an ambiguous dump: a reading over the
/// limit is still a reading, so the dump stays ambiguous.
#[test]
fn limit_does_not_resolve_ambiguity() {
    use utilify_hexdump::{Radix, decode_any_with, detect_with, parse_auto_with};
    let text = Layout::od(Some(Radix::Hex)).format(&[0; 64]).unwrap();
    assert_eq!(parse_auto(&text).flat(), Err(Flat::AmbiguousFormat));
    let small = ParseOptions::new().max_len(32);
    assert_eq!(
        parse_auto_with(&text, &small).flat(),
        Err(Flat::AmbiguousFormat)
    );
    assert_eq!(
        decode_any_with(&text, &small).flat(),
        Err(Flat::AmbiguousFormat)
    );
    assert_eq!(
        detect_with(&text, &small).flat(),
        Err(Flat::AmbiguousFormat)
    );
    // Default limit: the octal reading (262,176 bytes) fits, the hex one
    // (16,777,280 bytes) does not; both are readings.
    let line = "0000000    00  00  00  00  00  00  00  00  00  00  00  00  00  00  00  00\n";
    let text = format!("{line}*\n1000040\n");
    assert_eq!(parse_auto(&text).flat(), Err(Flat::AmbiguousFormat));
    let big = ParseOptions::new().max_len(1 << 30);
    assert_eq!(
        parse_auto_with(&text, &big).flat(),
        Err(Flat::AmbiguousFormat)
    );
    // An unambiguous dump over the limit is too large, not unrecognised.
    let text = format!("{ZERO_LINE}*\n00001000\n");
    let small = ParseOptions::new().max_len(1024);
    assert_eq!(
        parse_auto_with(&text, &small).flat(),
        Err(Flat::TooLarge { line: 3 })
    );
    assert_eq!(
        decode_any_with(&text, &small).flat(),
        Err(Flat::TooLarge { line: 3 })
    );
    assert_eq!(
        detect_with(&text, &small).unwrap(),
        Layout::hexdump_canonical()
    );
}

/// Readings with the same bytes but different start offsets are different
/// readings.
#[test]
fn start_offset_is_part_of_the_reading() {
    use utilify_hexdump::{Radix, parse_auto_with};
    let any = ParseOptions::new().any_start_offset(true);
    let text = Layout::od(Some(Radix::Decimal))
        .format_at(b"hi", 42)
        .unwrap();
    assert_eq!(
        parse_auto_with(&text, &any).flat(),
        Err(Flat::AmbiguousFormat)
    );
    // A single xxd line: `xxd -o 0x42` or `xxd -d -o 42`.
    let text = Layout::xxd().format_at(b"hi", 0x42).unwrap();
    assert_eq!(
        parse_auto_with(&text, &any).flat(),
        Err(Flat::AmbiguousFormat)
    );
    // Hex letters or a second line settle it.
    let text = Layout::xxd().format_at(b"hi", 0x4a).unwrap();
    let p = parse_auto_with(&text, &any).unwrap();
    assert_eq!((p.data, p.start), (b"hi".to_vec(), 0x4a));
    let data: Vec<u8> = (0..20).collect();
    let text = Layout::xxd().format_at(&data, 0x42).unwrap();
    let p = parse_auto_with(&text, &any).unwrap();
    assert_eq!((p.data, p.start), (data, 0x42));
    // Without `any_start_offset` a zero start is not ambiguous.
    assert_eq!(
        parse_auto(&Layout::xxd().format(b"hi").unwrap()).unwrap(),
        b"hi"
    );
}

/// Short xxd lines with offsets wider than eight digits are detected.
#[test]
fn detects_short_xxd_lines_with_wide_offsets() {
    use utilify_hexdump::parse_auto_with;
    let any = ParseOptions::new().any_start_offset(true);
    for (data, start) in [
        (&b"hi"[..], 0x1_0000_000a_u64),
        (&b"hello"[..], 0xab_cdef_0123_4567),
        (&[7u8; 16][..], 0x1_0000_000a),
    ] {
        let text = Layout::xxd().format_at(data, start).unwrap();
        let p = parse_auto_with(&text, &any).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!((&p.data[..], p.start), (data, start), "{text}");
    }
}

/// A CRLF layout parses its own output strictly, and detection accepts
/// CRLF dumps under strict options too.
#[test]
fn strict_crlf() {
    use utilify_hexdump::{LineEnding, parse_auto_with};
    let strict = ParseOptions::new().ignore_trailing_whitespace(false);
    let data = b"FreeBSD: The power to serve\n";
    for l in [Layout::xxd(), Layout::hexdump_canonical(), Layout::od(None)] {
        let crlf = l.clone().with_line_ending(LineEnding::CrLf);
        let text = crlf.format(data).unwrap();
        assert_eq!(crlf.parse_with(&text, &strict).unwrap().data, data);
        // Strict CRLF requires `\r\n` on every terminated line.
        let mixed = text.replacen("\r\n", "\n", 1);
        assert!(matches!(
            crlf.parse_with(&mixed, &strict).flat(),
            Err(Flat::UnexpectedChar {
                line: 1,
                expected: Some('\r'),
                found: None,
                ..
            })
        ));
        assert_eq!(crlf.parse(&mixed).unwrap(), data);
        // Strict LF still refuses `\r`.
        assert!(l.parse_with(&text, &strict).is_err());
    }
    for l in [Layout::xxd(), Layout::hexdump_canonical()] {
        let text = l
            .clone()
            .with_line_ending(LineEnding::CrLf)
            .format(data)
            .unwrap();
        assert_eq!(parse_auto_with(&text, &strict).unwrap().data, data);
        assert_eq!(detect(&text).unwrap(), l.with_line_ending(LineEnding::CrLf));
    }
}

// ------------------------------------------------ review regressions (round 3)

/// `text` with spaces and tabs removed from the end of every line.
fn trim_lines(text: &str) -> String {
    text.lines()
        .map(|l| format!("{}\n", l.trim_end_matches([' ', '\t'])))
        .collect()
}

/// A short xxd line whose character column ends in spaces is still
/// detected once trailing whitespace is removed (which parsing tolerates):
/// the width is inferred from the shortened line.
#[test]
fn detects_trimmed_short_lines() {
    use utilify_hexdump::parse_auto_with;
    let t = Layout::xxd().format(b"Hi ").unwrap();
    let t = t.trim_end();
    assert_eq!(Layout::xxd().parse(t).unwrap(), b"Hi ");
    assert_eq!(parse_auto(t).unwrap(), b"Hi ");
    assert_eq!(detect(t).unwrap(), Layout::xxd());

    let datas: [&[u8]; 6] = [b"Hi ", b"a  ", b"   ", b" ", b"x\t ", b"ab cd  "];
    for (cols, group, upper) in [
        (16, 2, false),
        (16, 1, true),
        (12, 4, false),
        (30, 0, false),
    ] {
        let l = Layout::xxd_with(cols, group, upper);
        for data in datas {
            for text in [
                l.format(data).unwrap(),
                trim_lines(&l.format(data).unwrap()),
            ] {
                for t in [&text[..], text.trim_end()] {
                    assert_eq!(l.parse(t).unwrap(), data, "{t:?}");
                    assert_eq!(parse_auto(t).unwrap(), data, "{t:?}");
                }
            }
        }
        // Wide offsets at a non-zero start.
        let any = ParseOptions::new().any_start_offset(true);
        let text = trim_lines(&l.format_at(b"Hi ", 0x1_0000_000a).unwrap());
        let p = parse_auto_with(&text, &any).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!((&p.data[..], p.start), (&b"Hi "[..], 0x1_0000_000a));
    }
    // Multi-line dumps whose last line is short and trimmed.
    let mut data: Vec<u8> = (0x41..0x55).collect();
    data.extend_from_slice(b"  ");
    for l in [
        Layout::xxd(),
        Layout::xxd_with(8, 1, false),
        Layout::hexdump_canonical(),
    ] {
        let text = trim_lines(&l.format(&data).unwrap());
        assert_eq!(parse_auto(&text).unwrap(), data, "{text}");
        assert_eq!(detect(&text).unwrap(), l, "{text}");
    }
    // `hexdump -C` closes its column with `|`; a short line still works.
    let text = trim_lines(&Layout::hexdump_canonical().format(b"Hi ").unwrap());
    assert_eq!(parse_auto(&text).unwrap(), b"Hi ");
}

/// The letter case of an xxd dump is taken from the hex area only (never
/// the character column), from the first line that has a hex letter.
#[test]
fn case_inferred_from_hex_area() {
    use utilify_hexdump::{detect_with, parse_auto_with};
    let exact = ParseOptions::new().ignore_case(false);
    for (text, data, upper) in [
        (
            "00000000: 41  A\n00000001: ab  .\n",
            vec![0x41, 0xab],
            false,
        ),
        ("00000000: 01  .\n00000001: AB  .\n", vec![0x01, 0xab], true),
        ("00000000: 4142  AB\n", vec![0x41, 0x42], false),
        (
            "00000000: 4142  AB\n00000002: 0A    .\n",
            vec![0x41, 0x42, 0x0a],
            true,
        ),
    ] {
        assert_eq!(parse_auto_with(text, &exact).unwrap().data, data, "{text}");
        assert_eq!(
            detect_with(text, &exact).unwrap().uppercase(),
            upper,
            "{text}"
        );
        assert_eq!(detect(text).unwrap().uppercase(), upper, "{text}");
    }
    // Mixed case is refused when case is exact.
    let text = "00000000: 0a  .\n00000001: AB  .\n";
    assert_eq!(parse_auto(text).unwrap(), [0x0a, 0xab]);
    assert_eq!(
        parse_auto_with(text, &exact).flat(),
        Err(Flat::UnrecognizedFormat)
    );
}

/// A dump describing 2^64 bytes is a reading that is too large, the same
/// for a known layout, detection, automatic parsing and `decode_any`.
#[test]
fn length_past_u64_is_too_large() {
    use utilify_hexdump::{decode_any, decode_any_with, detect_with, parse_auto_with};
    let last = ZERO_LINE.replacen("00000000", "fffffffffffffff0", 1);
    let text = format!("{ZERO_LINE}*\n{last}00000000\n");
    let unlimited = ParseOptions::new().max_len(usize::MAX);
    for opts in [ParseOptions::new(), unlimited] {
        let l = Layout::hexdump_canonical();
        assert_eq!(
            l.parse_with(&text, &opts).flat(),
            Err(Flat::TooLarge { line: 3 })
        );
        assert_eq!(detect_with(&text, &opts).unwrap(), l);
        assert_eq!(
            parse_auto_with(&text, &opts).flat(),
            Err(Flat::TooLarge { line: 3 })
        );
        assert_eq!(
            decode_any_with(&text, &opts).flat(),
            Err(Flat::TooLarge { line: 3 })
        );
    }
    assert_eq!(decode_any(&text).flat(), Err(Flat::TooLarge { line: 3 }));
    // The final offset is still checked (modulo 2^64).
    let text = format!("{ZERO_LINE}*\n{last}00000010\n");
    assert!(matches!(
        Layout::hexdump_canonical().parse(&text).flat(),
        Err(Flat::FinalOffsetMismatch { line: 4, .. })
    ));
}

// ------------------------------------------------ review regressions (round 4)

/// With whitespace kept exact, short lines whose character column is all
/// spaces are detected from their untrimmed length (LF and CRLF, one or
/// several lines); default-mode detection is unchanged.
#[test]
fn strict_detects_all_space_short_lines() {
    use utilify_hexdump::{LineEnding, detect_with, parse_auto_with};
    let strict = ParseOptions::new().ignore_trailing_whitespace(false);
    let mut long = vec![b'x'; 16];
    long.extend_from_slice(b"   ");
    let datas: [&[u8]; 4] = [b" ", b"   ", &[b' '; 15], &long];
    for (cols, group, upper) in [
        (16, 2, false),
        (16, 1, true),
        (12, 4, false),
        (30, 0, false),
    ] {
        for crlf in [false, true] {
            let mut l = Layout::xxd_with(cols, group, upper);
            if crlf {
                l = l.with_line_ending(LineEnding::CrLf);
            }
            for data in datas {
                let text = l.format(data).unwrap();
                assert_eq!(l.parse_with(&text, &strict).unwrap().data, data);
                assert_eq!(
                    parse_auto_with(&text, &strict).unwrap().data,
                    data,
                    "{text:?}"
                );
                if data.len() < cols {
                    // The detected layout reproduces the text (the case and,
                    // for one byte, the grouping cannot be told apart).
                    let found = detect_with(&text, &strict).unwrap();
                    assert_eq!(found.format(data).unwrap(), text, "{text:?}");
                }
                // Default options: the bytes, as before.
                assert_eq!(parse_auto(&text).unwrap(), data, "{text:?}");
            }
        }
    }
    // Default mode still picks the narrowest layout for a trimmed all-space
    // line (its width cannot be told), and a strict trimmed line is refused.
    let text = trim_lines(&Layout::xxd().format(b"   ").unwrap());
    assert_eq!(detect(&text).unwrap(), Layout::xxd_with(3, 2, false));
    assert_eq!(
        parse_auto_with(&text, &strict).flat(),
        Err(Flat::UnrecognizedFormat)
    );
}

// ------------------------------------------------ review regressions (round 5)

/// Short xxd lines whose group size is larger than the bytes shown (no
/// separator visible) are detected for any group size, not just small
/// ones (`xxd -c 33 -g 17`, `-c 64 -g 32`, `-c 128 -g 32`).
#[test]
fn detects_short_lines_with_large_groups() {
    use utilify_hexdump::{decode_any_with, parse_auto_with};
    for (c, g, n) in [(33, 17, 16), (64, 32, 21), (128, 32, 18), (256, 200, 3)] {
        let l = Layout::xxd_with(c, g, false);
        let d = vec![0; n];
        let text = l.format(&d).unwrap();
        for text in [text.clone(), trim_lines(&text)] {
            for strict in [false, true] {
                let opts = ParseOptions::new().ignore_trailing_whitespace(!strict);
                if l.parse_with(&text, &opts).is_err() {
                    continue;
                }
                assert_eq!(parse_auto_with(&text, &opts).unwrap().data, d, "{text:?}");
                assert_eq!(decode_any_with(&text, &opts).unwrap(), d, "{text:?}");
            }
        }
    }
}

/// Layouts whose dumps their parser would reject are refused before
/// anything is written, by every formatting entry point.
#[cfg(feature = "std")]
#[test]
fn invalid_layouts_write_nothing() {
    use utilify_hexdump::{
        CharColumn, DumpWriter, Dumper, ErrorKind, Hexdump, OffsetFormat, Radix, Squeeze,
    };
    let bad = [
        Layout::xxd().with_byte_prefix("\n"),
        Layout::xxd().with_grouping(2, "\r"),
        Layout::hexdump_canonical().with_chars(Some(CharColumn::new(" ", "|\n", "|"))),
        Layout::xxd().with_chars(Some(CharColumn::xxd().with_replacement('\n'))),
        Layout::xxd().with_offset(Some(OffsetFormat::hex(8).with_suffix("\r"))),
        // Offset digits run into the bytes.
        Layout::xxd()
            .with_offset(Some(OffsetFormat::hex(8)))
            .with_offset_separator(""),
        Layout::xxd().with_offset(Some(OffsetFormat::hex(8).with_suffix("f:"))),
        Layout::od(Some(Radix::Octal)).with_offset_separator("7"),
        // Squeezing without offsets or without a final length line.
        Layout::od(None).with_squeeze(Squeeze::Repeated),
        Layout::hexdump_canonical().with_final_offset(None),
        Layout::xxd()
            .with_offset(None)
            .with_squeeze(Squeeze::XxdNul),
        // Unpadded short lines running into the character column.
        Layout::xxd().with_padding(false),
        Layout::xxd()
            .with_chars(None)
            .with_padding(false)
            .with_hex_trailer(" ab"),
        // An empty final line with no newline after it.
        Layout::od(None).with_trailing_newline(false),
    ];
    for l in bad {
        let e = l.validate().unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::InvalidLayout { .. }), "{l:?}");
        assert_eq!(e.position(), None);
        assert!(e.to_string().starts_with("invalid layout: "), "{e}");
        assert_eq!(l.format(b"a"), Err(e.clone()));
        assert_eq!(l.format_at(b"a", 5), Err(e.clone()));
        let mut out = String::from("kept");
        assert_eq!(l.format_into(b"a", 0, &mut out), Err(e.clone()));
        assert_eq!(out, "kept");
        assert!(l.display(b"a").is_err());
        assert!(Hexdump::new(b"a").with_layout(&l).is_err());
        assert!(Dumper::new(l.clone()).is_err());
        let io = std::io::Error::from(DumpWriter::new(Vec::new(), l.clone()).unwrap_err());
        assert_eq!(io.kind(), std::io::ErrorKind::InvalidInput);
    }
    for l in [
        Layout::hexdump_canonical(),
        Layout::xxd(),
        Layout::xxd_with(256, 0, true).with_squeeze(Squeeze::XxdNul),
        Layout::od(None),
        Layout::od(Some(Radix::Decimal)),
        Layout::xxd().with_chars(None).with_padding(false),
    ] {
        assert_eq!(l.validate(), Ok(()), "{l:?}");
    }
}

/// `od -A n` squeezed loses the repeat count, so the preset is `-A n -v`.
#[test]
fn od_without_offsets_does_not_squeeze() {
    let l = Layout::od(None);
    let d = [[0x41u8; 16]; 4].concat();
    let text = l.format(&d).unwrap();
    assert!(!text.contains('*'));
    assert_eq!(l.parse(&text).unwrap(), d);
}
