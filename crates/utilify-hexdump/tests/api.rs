//! The public surface: presets, builders, displays, conversions and the
//! error type.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

use std::io;

use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{
    CharColumn, Charset, Error, ErrorKind, Hexdump, Layout, OffsetFormat, ParseOptions, Position,
    Radix,
};

const HD: Layout = Layout::hexdump_canonical();
const XXD: Layout = Layout::xxd_with(8, 4, true);
const OD: Layout = Layout::od(None);
const STRICT: ParseOptions = ParseOptions::strict();
const COLUMN: CharColumn = CharColumn::xxd()
    .with_charset(Charset::Latin1)
    .with_replacement('?');
const OFFSET: OffsetFormat = OffsetFormat::new(Radix::Octal, 6).with_uppercase(true);
const OPTS: EncodeOptions = EncodeOptions::new(Delimiter::Colon)
    .uppercase(true)
    .bytes_per_line(4);

#[test]
fn const_presets() {
    assert_eq!(HD, Layout::default());
    assert_eq!(XXD.bytes_per_line(), 8);
    assert!(OD.offset().is_none());
    assert_eq!(
        (STRICT.ignore_case, STRICT.require_final_offset),
        (false, true)
    );
    assert!(ParseOptions::lenient().any_start_offset);
    assert_eq!(COLUMN.replacement, '?');
    assert_eq!(OFFSET.radix, Radix::Octal);
    assert_eq!(
        hex::encode(b"\xab\xcd\xef\x01\x02", &OPTS),
        "AB:CD:EF:01:\n02"
    );
}

#[test]
fn bytes_per_line_is_clamped() {
    let l = Layout::hexdump_canonical().with_bytes_per_line(usize::MAX);
    assert_eq!(l.bytes_per_line(), Layout::MAX_BYTES_PER_LINE);
    assert_eq!(Layout::xxd_with(0, 2, false).bytes_per_line(), 1);
    // Formatting a byte in the widest layout pads one line, quickly.
    let text = l.format(b"x").unwrap();
    assert_eq!(l.parse(&text).unwrap(), b"x");
}

#[test]
fn displays() {
    let d = b"FreeBSD: The power to serve\n";
    assert_eq!(Hexdump::new(d).to_string(), HD.format(d).unwrap());
    assert_eq!(
        format!("{}", XXD.display(d).unwrap()),
        XXD.format(d).unwrap()
    );
    assert_eq!(Hexdump::new(d).layout(), &HD);
    let mut s = String::new();
    Hexdump::new(d).with_start(5).write_to(&mut s).unwrap();
    assert_eq!(s, HD.format_at(d, 5).unwrap());
    let h = hex::display(b"\x01\x02", &EncodeOptions::new(Delimiter::BackslashX));
    assert_eq!(h.to_string(), "\\x01\\x02");
    assert_eq!(hex::encode_bare(b"\xff"), "ff");
}

#[test]
fn into_variants_append() {
    let mut out = vec![9];
    let start = XXD
        .parse_into(
            &XXD.format_at(b"abc", 7).unwrap(),
            &ParseOptions::lenient(),
            &mut out,
        )
        .unwrap();
    assert_eq!((out.as_slice(), start), (&[9, b'a', b'b', b'c'][..], 7));
    // Unchanged on error.
    assert!(
        XXD.parse_into("nope", &ParseOptions::new(), &mut out)
            .is_err()
    );
    assert_eq!(out.len(), 4);
    let mut out = vec![1];
    hex::decode_into("02 03", None, &mut out).unwrap();
    assert_eq!(out, [1, 2, 3]);
    assert!(hex::decode_into("04 0", None, &mut out).is_err());
    assert_eq!(out, [1, 2, 3]);
    let mut s = String::from(">");
    hex::encode_into(b"\x10", &EncodeOptions::default(), &mut s);
    assert_eq!(s, ">10");
}

#[test]
fn encoded_len_and_slices() {
    for d in [&b""[..], b"a", b"abcdefghij"] {
        for delim in Delimiter::ALL {
            for bpl in [0, 1, 3] {
                let o = EncodeOptions::new(delim).bytes_per_line(bpl);
                assert_eq!(
                    hex::encoded_len(d.len(), &o),
                    Some(hex::encode(d, &o).len())
                );
            }
        }
    }
    assert_eq!(
        hex::encoded_len(usize::MAX, &EncodeOptions::default()),
        None
    );
    let mut buf = [0u8; 2];
    let e = hex::decode_to_slice("01 02 03", None, &mut buf).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::BufferTooSmall);
    assert_eq!(e.position(), Some(Position::new(1, 7, 6)));
    assert_eq!(buf, [1, 2]);
}

#[test]
fn delimiter_names() {
    for d in Delimiter::ALL {
        assert_eq!(d.to_string().parse::<Delimiter>(), Ok(d));
        assert_eq!(d.name().to_uppercase().parse::<Delimiter>(), Ok(d));
    }
    assert!("tab".parse::<Delimiter>().is_err());
    assert_eq!(hex::UnknownDelimiter.to_string(), "unknown delimiter name");
}

#[test]
fn error_type() {
    let e = HD.parse("00000000  41 4g").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidHexDigit { found: Some('g') });
    assert_eq!(e.position(), Some(Position::new(1, 15, 14)));
    assert_eq!(
        e.to_string(),
        "line 1, column 15: expected a hex digit, found 'g'"
    );
    assert!(std::error::Error::source(&e).is_none());
    let e2 = e.clone();
    assert_eq!(e, e2);
    let no_pos = utilify_hexdump::detect("x").unwrap_err();
    assert_eq!(no_pos.position(), None);
    assert_eq!(no_pos.to_string(), "not a recognised hex dump format");
    assert_eq!(
        Error::new(ErrorKind::TooLarge, None).to_string(),
        "output would exceed the maximum length"
    );

    // Into io::Error and back.
    let io_err: io::Error = e.clone().into();
    assert_eq!(io_err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(Error::from(io_err), e);

    // An io::Error wrapped, kept as the source, and given back.
    let wrapped = Error::from(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
    assert_eq!(wrapped.kind(), ErrorKind::Io(io::ErrorKind::BrokenPipe));
    assert_eq!(wrapped.to_string(), "I/O error: gone");
    assert_eq!(
        std::error::Error::source(&wrapped).unwrap().to_string(),
        "gone"
    );
    let shared = wrapped.clone();
    let back: io::Error = wrapped.into();
    assert_eq!(back.kind(), io::ErrorKind::BrokenPipe);
    // A clone shares the I/O error, so it is wrapped rather than given back.
    let back2: io::Error = shared.into();
    assert_eq!(
        (back2.kind(), back2.to_string()),
        (io::ErrorKind::BrokenPipe, "I/O error: gone".into())
    );
    fn send_sync<T: Send + Sync + 'static>() {}
    send_sync::<Error>();
}

/// Byte offsets of a few errors, by hand.
#[test]
fn error_offsets() {
    let dump = HD.format(b"0123456789abcdefXYZ").unwrap();
    let second = dump.find('\n').unwrap() + 1;
    let bad = dump.replacen("58 59", "58 5z", 1);
    let e = HD.parse(&bad).unwrap_err();
    assert_eq!(e.line(), Some(2));
    assert_eq!(e.offset(), Some((second + e.column().unwrap() - 1) as u64));
    let e = HD.parse(&format!("{dump}junk\n")).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (ErrorKind::TrailingData, Some(dump.len() as u64))
    );
    // Multi-byte characters count once in columns, by their length in offsets.
    let e = hex::decode("é", None).unwrap_err();
    assert_eq!(e.position(), Some(Position::new(1, 1, 0)));
    let e = hex::decode("41 é", None).unwrap_err();
    assert_eq!(e.position(), Some(Position::new(1, 4, 3)));
    let e = XXD.parse("00000000: 41é").unwrap_err();
    assert_eq!((e.column(), e.offset()), (Some(13), Some(12)));
}
