//! The examples of the macOS man pages `hexdump(1)` (June 29, 2020),
//! `xxd(1)` (xxd 2025-08-24) and `od(1)` (December 22, 2011). The man pages
//! render some runs of spaces as tabs; the expected strings below use the
//! exact spacing printed by the binaries, which the man pages abbreviate.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used)]

use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{Layout, OffsetFormat, ParseOptions, Radix, Squeeze, parse_auto};

/// hexdump(1), EXAMPLES: "Dump input in canonical (hex+ASCII) form".
#[test]
fn hexdump_canonical_example() {
    let input = b"FreeBSD: The power to serve\n";
    let dump = "\
00000000  46 72 65 65 42 53 44 3a  20 54 68 65 20 70 6f 77  |FreeBSD: The pow|
00000010  65 72 20 74 6f 20 73 65  72 76 65 0a              |er to serve.|
0000001c
";
    assert_eq!(Layout::hexdump_canonical().format(input).unwrap(), dump);
    assert_eq!(Layout::hexdump_canonical().parse(dump).unwrap(), input);
    assert_eq!(parse_auto(dump).unwrap(), input);
}

/// hexdump(1), EXAMPLES: "skipping the first 4 bytes of stdin and
/// interpreting only 3 bytes of input" (`-s 4 -n 3`).
#[test]
fn hexdump_skip_example() {
    let dump = "00000004  42 53 44                                          |BSD|\n00000007\n";
    let l = Layout::hexdump_canonical();
    assert_eq!(l.format_at(b"BSD", 4).unwrap(), dump);
    let p = l
        .parse_with(dump, &ParseOptions::new().any_start_offset(true))
        .unwrap();
    assert_eq!((p.data.as_slice(), p.start), (&b"BSD"[..], 4));
    // Without `any_start_offset` a dump must start at offset 0.
    assert!(l.parse(dump).is_err());
}

/// hexdump(1), `-v`: without it, "any number of groups of output lines,
/// which would be identical to the immediately preceding group of output
/// lines (except for the input offsets), are replaced with a line comprised
/// of a single asterisk".
#[test]
fn hexdump_squeeze() {
    let mut data = vec![b'A'; 64];
    data.push(b'B');
    let dump = "\
00000000  41 41 41 41 41 41 41 41  41 41 41 41 41 41 41 41  |AAAAAAAAAAAAAAAA|
*
00000040  42                                                |B|
00000041
";
    assert_eq!(Layout::hexdump_canonical().format(&data).unwrap(), dump);
    assert_eq!(Layout::hexdump_canonical().parse(dump).unwrap(), data);
    let v = Layout::hexdump_canonical()
        .with_squeeze(Squeeze::Off)
        .format(&data)
        .unwrap();
    assert_eq!(v.lines().count(), 6);
}

/// The text of the xxd(1) man page used by its examples (the first 120
/// bytes of `xxd.1`), recovered from the `-c 12` example below.
const XXD_C12: &str = r#"00000000: 2e54 4820 5858 4420 3120 224d  .TH XXD 1 "M
0000000c: 6179 2032 3032 3422 2022 4d61  ay 2024" "Ma
00000018: 6e75 616c 2070 6167 6520 666f  nual page fo
00000024: 7220 7878 6422 0a2e 5c22 0a2e  r xxd"..\"..
00000030: 5c22 2032 3173 7420 4d61 7920  \" 21st May
0000003c: 3139 3936 0a2e 5c22 204d 616e  1996..\" Man
00000048: 2070 6167 6520 6175 7468 6f72   page author
00000054: 3a0a 2e5c 2220 2020 2054 6f6e  :..\"    Ton
00000060: 7920 4e75 6765 6e74 203c 746f  y Nugent <to
0000006c: 6e79 4073 6374 6e75 6765 6e2e  ny@sctnugen.
"#;

/// xxd(1), EXAMPLES: "Print 120 bytes as a continuous hex dump with 20
/// octets per line" (`-l 120 -ps -c 20`).
const XXD_PS20: &str = "\
2e544820585844203120224d6179203230323422
20224d616e75616c207061676520666f72207878
64220a2e5c220a2e5c222032317374204d617920
313939360a2e5c22204d616e2070616765206175
74686f723a0a2e5c2220202020546f6e79204e75
67656e74203c746f6e79407363746e7567656e2e
";

/// xxd(1), EXAMPLES: "Hex dump the first 120 bytes of this man page with
/// 12 octets per line" (`-l 120 -c 12`), and the same bytes as a plain dump.
#[test]
fn xxd_cols_example() {
    let l = Layout::xxd_with(12, 2, false);
    let data = l.parse(XXD_C12).unwrap();
    assert_eq!(data.len(), 120);
    // The ASCII column of line 5 ends in a space, which the constant above
    // cannot keep (editors strip it); the parser ignores trailing spaces.
    assert_eq!(
        l.format(&data).unwrap(),
        XXD_C12.replace("21st May\n", "21st May \n")
    );
    assert_eq!(parse_auto(XXD_C12).unwrap(), data);
    // The plain (-ps) example holds the same 120 bytes.
    assert_eq!(hex::decode(XXD_PS20, None).unwrap(), data);
    assert_eq!(hex::decode(XXD_PS20, Some(Delimiter::Bare)).unwrap(), data);
    let ps = hex::encode(
        &data,
        &EncodeOptions::new(Delimiter::Bare).bytes_per_line(20),
    ) + "\n";
    assert_eq!(ps, XXD_PS20);
}

/// xxd(1), EXAMPLES: "Display just the date from the file xxd.1"
/// (`-s 0x33 -l 13 -c 13`).
#[test]
fn xxd_seek_example() {
    let dump = "00000033: 3231 7374 204d 6179 2031 3939 36  21st May 1996\n";
    let l = Layout::xxd_with(13, 2, false);
    assert_eq!(l.format_at(b"21st May 1996", 0x33).unwrap(), dump);
    let p = l
        .parse_with(dump, &ParseOptions::new().any_start_offset(true))
        .unwrap();
    assert_eq!((p.data.as_slice(), p.start), (&b"21st May 1996"[..], 0x33));
}

/// xxd(1), EXAMPLES: a 65537-byte file of zeros ending in 'A', dumped with
/// autoskip (`-a -c 12`).
#[test]
fn xxd_autoskip_example() {
    let mut data = vec![0u8; 65536];
    data.push(b'A');
    let dump = "\
00000000: 0000 0000 0000 0000 0000 0000  ............
*
0000fffc: 0000 0000 41                   ....A
";
    let l = Layout::xxd_with(12, 2, false).with_squeeze(Squeeze::XxdNul);
    assert_eq!(l.format(&data).unwrap(), dump);
    assert_eq!(l.parse(dump).unwrap(), data);
    // The patching examples feed `xxd -r` single lines such as
    // "0000034: 3574 68"; with any start offset that is a 3-byte dump.
    let p = Layout::xxd_with(16, 2, false)
        .parse_with(
            "00000034: 3574 68                                  5th\n",
            &ParseOptions::new().any_start_offset(true),
        )
        .unwrap();
    assert_eq!((p.data.as_slice(), p.start), (&b"5th"[..], 0x34));
}

/// xxd(1), `-u` ("Use upper-case hex letters") and `-d` ("show offset in
/// decimal"), `-g 0` ("suppress grouping"), as printed by the binary.
#[test]
fn xxd_options() {
    let data: Vec<u8> = (0xa0..0xc4).collect();
    let up = Layout::xxd_with(16, 2, true).format(&data[..17]).unwrap();
    assert_eq!(
        up,
        "00000000: A0A1 A2A3 A4A5 A6A7 A8A9 AAAB ACAD AEAF  ................\n00000010: B0                                       .\n"
    );
    let dec = Layout::xxd_with(16, 0, false)
        .with_offset(Some(OffsetFormat::new(Radix::Decimal, 8).with_suffix(":")))
        .format(&data[..20])
        .unwrap();
    assert_eq!(
        dec,
        "00000000: a0a1a2a3a4a5a6a7a8a9aaabacadaeaf  ................\n00000016: b0b1b2b3                          ....\n"
    );
}

/// od(1): `-A base` ("x ... hexadecimal addresses or no address") and
/// `-t x1` (hexadecimal, one byte per unit), as printed by the binary for
/// the example input "FreeBSD\n".
#[test]
fn od_hex_bytes() {
    let dump =
        "0000000    46  72  65  65  42  53  44  0a                                \n0000008\n";
    assert_eq!(
        Layout::od(Some(Radix::Hex)).format(b"FreeBSD\n").unwrap(),
        dump
    );
    assert_eq!(
        Layout::od(Some(Radix::Hex)).parse(dump).unwrap(),
        b"FreeBSD\n"
    );
    // -A n: no addresses; the final line is empty.
    let n = Layout::od(None).format(b"FreeBSD\n").unwrap();
    assert_eq!(
        n,
        "           46  72  65  65  42  53  44  0a                                \n\n"
    );
    assert_eq!(Layout::od(None).parse(&n).unwrap(), b"FreeBSD\n");
}
