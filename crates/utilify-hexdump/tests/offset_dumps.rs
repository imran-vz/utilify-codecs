//! Offset-prefixed dumps with single-spaced bytes: Wireshark's "Copy
//! Bytes as Hex + ASCII Dump" / "…as Hex Dump" (Wireshark User's Guide,
//! section 6.2, "Pop-up Menus", tables 6.2 to 6.4: "full “hexdump”
//! format" and "“hexdump” format without the ASCII portion"; the packet
//! bytes pane: "Each line contains the data offset, sixteen hexadecimal
//! bytes, and sixteen ASCII bytes. Non-printable bytes are replaced with a
//! period"), `text2pcap(1)` input (DESCRIPTION), and 010 Editor's
//! address-prefixed hex text (manual, Hex Editor Options).
//!
//! The guide does not give the exact spacing, which differs between
//! Wireshark versions and features, and no Wireshark binary was available
//! as an oracle, so the Wireshark texts below cover the variants: two or
//! three spaces after a 4-digit offset, with and without an extra space
//! after the eighth byte, two or three spaces before the ASCII column.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use utilify_hexdump::{
    CharColumn, Charset, ErrorKind, Layout, LineEnding, OffsetFormat, ParseOptions, decode_any,
    detect, detect_with, parse_auto, parse_auto_with,
};

/// The 20 bytes of the start of an IPv4/TCP header used below.
const PACKET: [u8; 20] = [
    0x00, 0x50, 0x56, 0xc0, 0x00, 0x08, 0x00, 0x0c, 0x29, 0x1a, 0x2b, 0x3c, 0x08, 0x00, 0x45, 0x00,
    0x00, 0x34, 0x12, 0xab,
];

fn wireshark(sep: &'static str, gap: bool, chars: Option<&'static str>) -> Layout {
    let l = Layout::hexdump_canonical()
        .with_offset(Some(OffsetFormat::hex(4)))
        .with_offset_separator(sep)
        .with_gap(if gap { 8 } else { 0 }, if gap { " " } else { "" })
        .with_hex_trailer("")
        .with_squeeze(utilify_hexdump::Squeeze::Off)
        .with_final_offset(None);
    match chars {
        Some(s) => l.with_chars(Some(CharColumn::new(s, "", ""))),
        None => l.with_chars(None).with_padding(false),
    }
}

#[test]
fn wireshark_hex_ascii_three_spaces() {
    let text = "\
0000   00 50 56 c0 00 08 00 0c 29 1a 2b 3c 08 00 45 00   .PV.....).+<..E.
0010   00 34 12 ab                                       .4..
";
    assert_eq!(parse_auto(text).unwrap(), PACKET);
    let l = detect(text).unwrap();
    assert_eq!(l, wireshark("   ", false, Some("   ")));
    assert_eq!(l.format(&PACKET).unwrap(), text);
}

#[test]
fn wireshark_hex_ascii_two_spaces() {
    let text = "\
0000  00 50 56 c0 00 08 00 0c 29 1a 2b 3c 08 00 45 00   .PV.....).+<..E.
0010  00 34 12 ab                                       .4..
";
    assert_eq!(parse_auto(text).unwrap(), PACKET);
    assert_eq!(detect(text).unwrap(), wireshark("  ", false, Some("   ")));
}

#[test]
fn wireshark_hex_ascii_with_gap() {
    let text = "\
0000  00 50 56 c0 00 08 00 0c  29 1a 2b 3c 08 00 45 00   .PV.....).+<..E.
0010  00 34 12 ab                                        .4..
";
    assert_eq!(parse_auto(text).unwrap(), PACKET);
    let l = detect(text).unwrap();
    assert_eq!(l, wireshark("  ", true, Some("   ")));
    assert_eq!(l.format(&PACKET).unwrap(), text);
    // Upper case, trailing spaces removed, CRLF: still read.
    let crlf = text.to_uppercase().replace('\n', "\r\n");
    assert_eq!(parse_auto(&crlf).unwrap(), PACKET);
    assert_eq!(detect(&crlf).unwrap().line_ending(), LineEnding::CrLf);
}

#[test]
fn wireshark_hex_dump_without_ascii() {
    let text = "\
0000   00 50 56 c0 00 08 00 0c 29 1a 2b 3c 08 00 45 00
0010   00 34 12 ab
";
    assert_eq!(parse_auto(text).unwrap(), PACKET);
    let l = detect(text).unwrap();
    // Read as text2pcap reads it: text after the bytes would be ignored.
    assert_eq!(l, wireshark("   ", false, None).with_trailing_text(true));
    assert_eq!(l.format(&PACKET).unwrap(), text);
}

#[test]
fn wireshark_ascii_column_that_looks_like_hex() {
    // A short last line whose characters are hex digits: the padding and
    // the column separator tell them from bytes.
    let data = b"0123456789abcdef41 42";
    let l = wireshark("  ", false, Some("   "));
    let text = l.format(data).unwrap();
    assert!(text.ends_with("41 42\n"), "{text}");
    assert_eq!(parse_auto(&text).unwrap(), data);
    let one = l.format(b"ab").unwrap();
    assert_eq!(parse_auto(&one).unwrap(), b"ab");
}

#[test]
fn wrong_ascii_column_is_rejected() {
    let text = "0000  41 42                                              AC\n";
    assert_eq!(
        parse_auto(text).unwrap_err().kind(),
        ErrorKind::UnrecognizedFormat
    );
}

/// text2pcap(1), DESCRIPTION: the example, without its "I
/// 2019-05-14T19:04:57Z" preamble line (direction and timestamp), which
/// is not read.
const TEXT2PCAP_SAMPLE: &str = "\
000000 00 0e b6 00 00 02 00 0e b6 00 00 01 08 00 45 00
000010 00 28 00 00 00 00 ff 01 37 d1 c0 00 02 01 c0 00
000020 02 02 08 00 a6 2f 00 01 00 01 48 65 6c 6c 6f 20
000030 57 6f 72 6c 64 21
000036
";

#[test]
fn text2pcap_man_page_example() {
    let bytes = Layout::text2pcap().parse(TEXT2PCAP_SAMPLE).unwrap();
    assert_eq!(bytes.len(), 0x36);
    assert!(bytes.ends_with(b"Hello World!"));
    assert_eq!(
        Layout::text2pcap().format(&bytes).unwrap(),
        TEXT2PCAP_SAMPLE
    );
    assert_eq!(parse_auto(TEXT2PCAP_SAMPLE).unwrap(), bytes);
    assert_eq!(detect(TEXT2PCAP_SAMPLE).unwrap(), Layout::text2pcap());
    // The final length line is optional.
    let no_final = TEXT2PCAP_SAMPLE.trim_end_matches("000036\n");
    assert_eq!(parse_auto(no_final).unwrap(), bytes);
}

/// Wireshark User's Guide, D.10 (text2pcap): the example dump, eight bytes
/// a line with a character dump after one space ("Any text after the
/// bytes is ignored (e.g., the character dump)").
#[test]
fn text2pcap_guide_example_with_text() {
    let text = "\
000000 00 e0 1e a7 05 6f 00 10 ........
000008 5a a0 b9 12 08 00 46 00 ........
000010 03 68 00 00 00 00 0a 2e ........
000018 ee 33 0f 19 08 7f 0f 19 ........
000020 03 80 94 04 00 00 10 01 ........
000028 16 a2 0a 00 03 50 00 0c ........
000030 01 01 0f 19 03 80 11 01 ........
";
    let want: Vec<u8> = text
        .lines()
        .flat_map(|l| l.split(' ').skip(1).take(8))
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect();
    assert_eq!(want.len(), 56);
    assert_eq!(parse_auto(text).unwrap(), want);
    let l = detect(text).unwrap();
    assert!(l.trailing_text());
    assert_eq!(l.bytes_per_line(), 8);
    // In the text2pcap layout, set to eight bytes a line.
    let t = Layout::text2pcap().with_bytes_per_line(8);
    assert_eq!(t.parse(text).unwrap(), want);
}

#[test]
fn text2pcap_trailing_text_rules() {
    let t = Layout::text2pcap();
    // Text needs a space or tab before it.
    let e = t.parse("000000 41 42|AB|\n").unwrap_err();
    assert_eq!((e.line(), e.column()), (Some(1), Some(13)));
    assert!(matches!(e.kind(), ErrorKind::UnexpectedChar { .. }));
    assert_eq!(t.parse("000000 41 42\t AB\n").unwrap(), b"AB");
    // The offsets say where the bytes of a full line end, so text after
    // them is ignored even when it looks like a byte...
    let two = t.clone().with_bytes_per_line(2);
    assert_eq!(two.parse("000000 41 42 ab\n000002 43\n").unwrap(), b"ABC");
    // ...while on a short line one space continues the bytes, and the
    // offsets then disagree.
    assert_eq!(
        t.parse("000000 41 42 ab\n000002 43\n").unwrap_err().kind(),
        ErrorKind::DataAfterShortLine
    );
    // Not combinable with a character column.
    assert!(Layout::xxd().with_trailing_text(true).format(b"x").is_err());
    // Without trailing text, a stray word is an error.
    assert!(
        t.with_trailing_text(false)
            .parse("000000 41 42 hi\n")
            .is_err()
    );
}

#[test]
fn text2pcap_ambiguous_text_is_not_guessed() {
    // On the last line, text after the bytes that starts with two hex
    // digits could be more bytes: the text2pcap reading is not tried, and
    // two spaces before it do not make a character column ("ab" is not
    // the characters of 0x41 0x42).
    let text = "000000 41 42  ab\n";
    assert_eq!(
        parse_auto(text).unwrap_err().kind(),
        ErrorKind::UnrecognizedFormat
    );
    // With a final offset line, the parser in the text2pcap layout reads
    // it; detection still does not guess.
    assert_eq!(
        Layout::text2pcap()
            .parse("000000 41 42  ab\n000002\n")
            .unwrap(),
        b"AB"
    );
    // A single space continues the bytes.
    assert_eq!(parse_auto("000000 41 42 ab\n").unwrap(), [0x41, 0x42, 0xab]);
}

#[test]
fn editor_010_preset_and_variants() {
    let data = b"Hello, 010 Editor!";
    let text = Layout::editor_010().format(data).unwrap();
    assert_eq!(
        text,
        "0000h: 48 65 6C 6C 6F 2C 20 30 31 30 20 45 64 69 74 6F ; Hello, 010 Edito\n\
         0010h: 72 21                                           ; r!\n"
    );
    assert_eq!(detect(&text).unwrap(), Layout::editor_010());
    assert_eq!(parse_auto(&text).unwrap(), data);
    let strict = ParseOptions::strict();
    assert_eq!(parse_auto_with(&text, &strict).unwrap().data, data);

    // Lower case ("Use Lowercase Hex"): offsets and bytes.
    let lower_layout = Layout::editor_010()
        .with_uppercase(false)
        .with_offset(Some(OffsetFormat::hex(4).with_suffix("h:")));
    let lower = lower_layout.format(&[0xab; 40]).unwrap();
    assert!(lower.starts_with("0000h: ab ab"));
    assert_eq!(detect_with(&lower, &strict).unwrap(), lower_layout);

    // Without the character column, and without the colon.
    let bare = Layout::editor_010().with_chars(None).with_padding(false);
    let t = bare.format(data).unwrap();
    assert_eq!(parse_auto(&t).unwrap(), data);
    let no_colon = t.replace("h:", "h");
    assert_eq!(parse_auto(&no_colon).unwrap(), data);
    assert_eq!(detect(&no_colon).unwrap().offset().unwrap().suffix, "h");

    // Wider addresses (Minimum Address Digits up to 16).
    let wide = Layout::editor_010().with_offset(Some(
        OffsetFormat::hex(8).with_uppercase(true).with_suffix("h:"),
    ));
    let t = wide.format(data).unwrap();
    assert!(t.starts_with("00000000h: 48"));
    assert_eq!(detect(&t).unwrap(), wide);

    // All spaces: the column is blank, and read with trailing spaces gone.
    let spaces = Layout::editor_010().format(b"   ").unwrap();
    assert_eq!(parse_auto(&spaces).unwrap(), b"   ");
    assert_eq!(parse_auto(spaces.trim_end()).unwrap(), b"   ");
}

#[test]
fn editor_010_wrong_column_is_rejected() {
    assert_eq!(
        parse_auto("0000h: 48 69 ; Ho\n").unwrap_err().kind(),
        ErrorKind::UnrecognizedFormat
    );
}

#[test]
fn existing_formats_keep_their_layouts() {
    let data = b"FreeBSD: The power to serve\n";
    for l in [
        Layout::hexdump_canonical(),
        Layout::xxd(),
        Layout::od(Some(utilify_hexdump::Radix::Hex)),
    ] {
        let text = l.format(data).unwrap();
        assert_eq!(detect(&text).unwrap(), l);
    }
    // A one-line `od` dump is not read as one byte and ignored text.
    let od = "0000000    41  42\n";
    assert_eq!(parse_auto(od).unwrap(), b"AB");
    assert_eq!(decode_any(od).unwrap(), b"AB");
}

#[test]
fn trailing_whitespace_does_not_stop_detection() {
    // Lines ending in spaces or tabs: default parsing ignores them, and so
    // does detection, as it does for `hexdump -C` and `xxd`.
    for (text, sep) in [
        ("0000h: 41 42  AB \n", "  "),
        ("0000h: 41 42 ; AB\t \n", " ; "),
        ("0000  41 42  AB \n", "  "),
        ("0000   41 42   AB   \n", "   "),
    ] {
        let l = detect(text).unwrap();
        assert_eq!(l.parse(text).unwrap(), b"AB", "{text:?}");
        assert_eq!(l.chars().unwrap().separator, sep, "{text:?}");
        assert_eq!(parse_auto(text).unwrap(), b"AB");
        assert_eq!(decode_any(text).unwrap(), b"AB");
    }
    // Every line of a Wireshark copy, with CRLF ends.
    let l = wireshark("  ", true, Some("   "));
    let text: String = l
        .format(&PACKET)
        .unwrap()
        .lines()
        .map(|line| format!("{line}  \r\n"))
        .collect();
    assert_eq!(parse_auto(&text).unwrap(), PACKET);
    assert_eq!(detect(&text).unwrap().with_line_ending(LineEnding::Lf), l);
    // 010 Editor's preset output with a space after each line.
    let data = b"Hello, 010 Editor!";
    let e = Layout::editor_010()
        .format(data)
        .unwrap()
        .replace('\n', " \n");
    assert_eq!(detect(&e).unwrap(), Layout::editor_010());
    // The hexdump -C behaviour this matches.
    let h = Layout::hexdump_canonical()
        .format(b"AB")
        .unwrap()
        .replace("|\n", "|  \n");
    assert_eq!(detect(&h).unwrap(), Layout::hexdump_canonical());
    // Strict parsing still sees the whitespace.
    assert!(parse_auto_with("0000h: 41 42  AB \n", &ParseOptions::strict()).is_err());
}

fn wireshark_char_gap() -> Layout {
    let l = wireshark("  ", true, None);
    l.with_padding(true)
        .with_chars(Some(CharColumn::new("   ", "", "").with_gap(8, " ")))
}

#[test]
fn wireshark_ascii_column_with_gap() {
    let text = "\
0000  00 50 56 c0 00 08 00 0c  29 1a 2b 3c 08 00 45 00   .PV..... ).+<..E.
0010  00 34 12 ab                                        .4..
";
    let l = wireshark_char_gap();
    assert_eq!(l.format(&PACKET).unwrap(), text);
    assert_eq!(l.parse(text).unwrap(), PACKET);
    assert_eq!(detect(text).unwrap(), l);
    assert_eq!(parse_auto(text).unwrap(), PACKET);
    let strict = ParseOptions::strict();
    assert_eq!(parse_auto_with(text, &strict).unwrap().data, PACKET);
    // A short line with more than eight bytes has the gap too.
    let ten = l.format(b"0123456789").unwrap();
    assert_eq!(
        ten,
        "0000  30 31 32 33 34 35 36 37  38 39                     01234567 89\n"
    );
    assert_eq!(parse_auto(&ten).unwrap(), b"0123456789");
    // Without the hex gap, too.
    let plain = wireshark("   ", false, None)
        .with_padding(true)
        .with_chars(Some(CharColumn::new("   ", "", "").with_gap(8, " ")));
    let t = plain.format(&PACKET).unwrap();
    assert_eq!(detect(&t).unwrap(), plain);
    // The gap is checked: a column without it is not this layout.
    assert!(l.parse(&ten.replace("01234567 89", "0123456789")).is_err());
    // Gap texts are checked like the other texts.
    let bad = CharColumn::new(" ", "", "").with_gap(4, "\n");
    assert!(Layout::xxd().with_chars(Some(bad)).validate().is_err());
}

#[test]
fn windows_1252_and_latin1_charsets() {
    let w = |b: u8| {
        Layout::xxd()
            .with_chars(Some(CharColumn::xxd().with_charset(Charset::Windows1252)))
            .format(&[b])
            .unwrap()
            .trim_end()
            .chars()
            .last()
            .unwrap()
    };
    // CP1252.TXT: 0x80 EURO SIGN, 0x99 TRADE MARK SIGN, 0x9F Y WITH
    // DIAERESIS; UNDEFINED 0x81, 0x8D, 0x8F, 0x90, 0x9D; 0xA0..=0xFF as
    // ISO 8859-1.
    assert_eq!(w(0x80), '€');
    assert_eq!(w(0x99), '™');
    assert_eq!(w(0x9f), 'Ÿ');
    for b in [0x7f, 0x81, 0x8d, 0x8f, 0x90, 0x9d, 0xad, 0x00, 0x1f] {
        assert_eq!(w(b), '.', "{b:#x}");
    }
    assert_eq!(w(0xe9), 'é');
    assert_eq!(w(0xff), 'ÿ');
    // Every byte formats and parses back, at the widest line.
    let all: Vec<u8> = (0..=255).collect();
    for cs in [Charset::Ascii, Charset::Latin1, Charset::Windows1252] {
        let l = Layout::editor_010()
            .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
            .with_chars(Some(
                CharColumn::new(" ; ", "", "")
                    .with_charset(cs)
                    .with_gap(8, " "),
            ));
        let data: Vec<u8> = all
            .iter()
            .copied()
            .cycle()
            .take(Layout::MAX_BYTES_PER_LINE)
            .collect();
        let t = l.format(&data).unwrap();
        assert_eq!(l.parse(&t).unwrap(), data);
    }
}

#[test]
fn high_byte_columns_are_detected() {
    // 010 Editor with its default ANSI character set (Windows-1252):
    // bytes 0x80..=0xFF shown as characters.
    let data = b"caf\xe9 \x80 5 \x99 \x81\x9d, \xabok\xbb";
    let w1252 = Layout::editor_010().with_chars(Some(
        CharColumn::new(" ; ", "", "").with_charset(Charset::Windows1252),
    ));
    let text = w1252.format(data).unwrap();
    assert_eq!(
        text,
        "0000h: 63 61 66 E9 20 80 20 35 20 99 20 81 9D 2C 20 AB ; café € 5 ™ .., «\n\
         0010h: 6F 6B BB                                        ; ok»\n"
    );
    assert_eq!(detect(&text).unwrap(), w1252);
    assert_eq!(parse_auto(&text).unwrap(), data);
    // Latin-1 only: the Latin-1 layout comes first.
    let latin1 = Layout::editor_010().with_chars(Some(
        CharColumn::new(" ; ", "", "").with_charset(Charset::Latin1),
    ));
    let t = latin1.format(b"na\xefve \x85 and more text").unwrap();
    assert!(t.contains("naïve ."), "{t}");
    assert_eq!(detect(&t).unwrap(), latin1);
    // The charsets differ on a later line only: each text is read in its
    // own (0x80 is `.` in Latin-1, `€` in Windows-1252).
    let data = b"na\xefve, 16 bytes!\x80";
    let t = latin1.format(data).unwrap();
    assert!(t.ends_with("; .\n"), "{t}");
    assert_eq!(detect(&t).unwrap(), latin1);
    let t = w1252.format(data).unwrap();
    assert!(t.ends_with("; €\n"), "{t}");
    assert_eq!(detect(&t).unwrap(), w1252);
    // Wireshark, with the character gap.
    let ws = wireshark_char_gap().with_chars(Some(
        CharColumn::new("   ", "", "")
            .with_charset(Charset::Windows1252)
            .with_gap(8, " "),
    ));
    let t = ws.format(b"\x93quoted\x94 \xa3 and \xe9").unwrap();
    assert_eq!(detect(&t).unwrap(), ws);
    // A pure-ASCII text keeps the ASCII layout.
    let ascii = Layout::editor_010()
        .format(b"plain ASCII, two lines")
        .unwrap();
    assert_eq!(detect(&ascii).unwrap(), Layout::editor_010());
    // A column showing the wrong character is still rejected.
    assert_eq!(
        parse_auto("0000h: 80 ; \u{e9}\n").unwrap_err().kind(),
        ErrorKind::UnrecognizedFormat
    );
}

fn charsets() -> impl Strategy<Value = Charset> {
    prop_oneof![
        Just(Charset::Ascii),
        Just(Charset::Latin1),
        Just(Charset::Windows1252)
    ]
}

fn layouts() -> impl Strategy<Value = Layout> {
    let ws = (
        prop_oneof![Just("  "), Just("   ")],
        any::<bool>(),
        prop::option::of(prop_oneof![Just("  "), Just("   ")]),
        any::<bool>(),
    )
        .prop_map(|(s, g, c, u)| wireshark(s, g, c).with_uppercase(u));
    // Wireshark with a gap after the eighth character, any charset.
    let ws_gap = (any::<bool>(), any::<bool>(), charsets()).prop_map(|(g, u, cs)| {
        wireshark("  ", g, None)
            .with_uppercase(u)
            .with_padding(true)
            .with_chars(Some(
                CharColumn::new("   ", "", "")
                    .with_charset(cs)
                    .with_gap(8, " "),
            ))
    });
    let t2p = (any::<bool>(), 3usize..9).prop_map(|(u, w)| {
        Layout::text2pcap()
            .with_uppercase(u)
            .with_offset(Some(OffsetFormat::hex(w).with_uppercase(u)))
            .with_final_offset(Some(u))
    });
    let e010 = (any::<bool>(), any::<bool>(), 4usize..17, charsets()).prop_map(|(u, c, w, cs)| {
        let l = Layout::editor_010().with_uppercase(u).with_offset(Some(
            OffsetFormat::hex(w).with_uppercase(u).with_suffix("h:"),
        ));
        if c {
            l.with_chars(Some(CharColumn::new(" ; ", "", "").with_charset(cs)))
        } else {
            l.with_chars(None).with_padding(false)
        }
    });
    prop_oneof![ws, ws_gap, t2p, e010]
}

fn trim(text: &str) -> String {
    text.lines()
        .map(|l| format!("{}\n", l.trim_end_matches([' ', '\t'])))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Every dump in these layouts is detected without ambiguity and reads
    /// back, as made, with trailing spaces removed, and with CRLF ends.
    #[test]
    fn detected_without_ambiguity(
        l in layouts(),
        d in prop::collection::vec(prop_oneof![any::<u8>(), Just(b' '), b'0'..=b'9', b'a'..=b'f'], 1..70),
    ) {
        let text = l.format(&d).unwrap();
        let found = detect(&text);
        prop_assert!(found.is_ok(), "{:?}\n{}", found, text);
        // A column of spaces may not show: the layout found reads the
        // text, but need not print it the same.
        prop_assert_eq!(found.unwrap().parse(&text), Ok(d.clone()));
        prop_assert_eq!(parse_auto(&text), Ok(d.clone()));
        prop_assert_eq!(decode_any(&text), Ok(d.clone()));
        prop_assert_eq!(parse_auto_with(&text, &ParseOptions::strict()).map(|p| p.data), Ok(d.clone()));
        prop_assert_eq!(parse_auto(&trim(&text)), Ok(d.clone()));
        prop_assert_eq!(parse_auto(&text.replace('\n', "\r\n")), Ok(d.clone()));
        // Trailing whitespace added to every line is ignored too.
        let padded: String = text.lines().map(|l| format!("{l} \t\n")).collect();
        prop_assert_eq!(parse_auto(&padded), Ok(d.clone()));
    }

    /// Parsing arbitrary text in the new presets never panics, and the
    /// streamed parser agrees with the in-memory one.
    #[test]
    fn never_panics(text in "[0-9a-fA-Fh:; .\t\n]{0,200}") {
        let _ = detect(&text);
        for l in [Layout::text2pcap(), Layout::editor_010()] {
            let a = l.parse(&text);
            let mut r = utilify_hexdump::DumpReader::new(text.as_bytes(), l, ParseOptions::new()).unwrap();
            let mut out = Vec::new();
            let b = std::io::Read::read_to_end(&mut r, &mut out).map(|_| out);
            prop_assert_eq!(a.is_ok(), b.is_ok());
            if let (Ok(a), Ok(b)) = (a, b) {
                prop_assert_eq!(a, b);
            }
        }
    }
}
