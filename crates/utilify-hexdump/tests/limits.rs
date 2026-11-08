//! Configurable layout limits (`LayoutLimits`): defaults unchanged,
//! clamping, wider lines when raised, and the ceiling.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};

use proptest::prelude::*;
use utilify_hexdump::{
    DumpParser, DumpReader, DumpWriter, Dumper, ErrorKind, Hexdump, Layout, LayoutLimits,
    ParseOptions,
};

/// 65,536 bytes a line, as wide as `hexdump -C` then needs (about 264 KiB).
const WIDE: LayoutLimits = LayoutLimits::new()
    .with_max_bytes_per_line(65_536)
    .with_max_line_len(512 << 10);

fn wide() -> Layout {
    Layout::hexdump_canonical()
        .with_limits(WIDE)
        .with_bytes_per_line(65_536)
}

fn invalid(r: Result<impl std::fmt::Debug, utilify_hexdump::Error>) -> bool {
    matches!(r.unwrap_err().kind(), ErrorKind::InvalidLayout { .. })
}

#[test]
fn defaults_are_unchanged() {
    assert_eq!(LayoutLimits::default(), LayoutLimits::DEFAULT);
    assert_eq!(LayoutLimits::new(), LayoutLimits::DEFAULT);
    assert_eq!(
        LayoutLimits::DEFAULT.max_bytes_per_line,
        Layout::MAX_BYTES_PER_LINE
    );
    assert_eq!(LayoutLimits::DEFAULT.max_line_len, Layout::MAX_LINE_LEN);
    for l in [
        Layout::hexdump_canonical(),
        Layout::xxd(),
        Layout::xxd_with(65_536, 2, false),
        Layout::od(None),
        Layout::default(),
    ] {
        assert_eq!(l.limits(), LayoutLimits::DEFAULT);
    }
    // Builders still clamp to 4,096 under the default limits.
    assert_eq!(Layout::xxd_with(65_536, 2, false).bytes_per_line(), 4096);
    assert_eq!(
        Layout::xxd().with_bytes_per_line(65_536).bytes_per_line(),
        4096
    );
}

#[test]
fn setters_clamp_to_the_ceiling() {
    let l = LayoutLimits::new()
        .with_max_bytes_per_line(usize::MAX)
        .with_max_line_len(usize::MAX);
    assert_eq!(l, LayoutLimits::MAX);
    assert_eq!(LayoutLimits::MAX.max_bytes_per_line, 1 << 20);
    assert_eq!(LayoutLimits::MAX.max_line_len, 16 << 20);
    assert_eq!(
        LayoutLimits::new()
            .with_max_bytes_per_line(0)
            .max_bytes_per_line,
        1
    );
    let l = Layout::xxd()
        .with_limits(LayoutLimits::MAX)
        .with_bytes_per_line(usize::MAX);
    assert_eq!(l.bytes_per_line(), 1 << 20);
    // 1 Mi bytes in `xxd` form are about 3.5 MiB a line: within the ceiling.
    l.validate().unwrap();
    // With a 16-byte prefix a line is over 16 MiB: refused.
    assert!(invalid(l.with_byte_prefix("0x".repeat(8)).validate()));
}

#[test]
fn wide_lines_round_trip() {
    let l = wide();
    assert_eq!(l.bytes_per_line(), 65_536);
    let d: Vec<u8> = (0..150_000u32).map(|i| (i * 7 + i / 300) as u8).collect();
    let text = l.format(&d).unwrap();
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("00000000  "));
    assert_eq!(first.len(), 270_348);
    assert!(text.lines().nth(1).unwrap().starts_with("00010000  "));
    assert_eq!(text.lines().count(), 4);
    assert_eq!(l.parse(&text).unwrap(), d);
    assert_eq!(
        l.parse_with(&text, &ParseOptions::strict()).unwrap().data,
        d
    );
    // Every formatter agrees.
    assert_eq!(Hexdump::new(&d).with_layout(&l).unwrap().to_string(), text);
    let mut s = String::new();
    let mut dumper = Dumper::new(l.clone()).unwrap();
    for c in d.chunks(10_007) {
        dumper.write(c, &mut s).unwrap();
    }
    dumper.finish(&mut s).unwrap();
    assert_eq!(s, text);
    let mut w = DumpWriter::new(Vec::new(), l.clone()).unwrap();
    w.write_all(&d).unwrap();
    assert_eq!(w.finish().unwrap(), text.as_bytes());
    // Streamed parsing needs a longer `max_line_len` too.
    let mut out = Vec::new();
    let opts = ParseOptions::new().max_line_len(512 << 10);
    DumpReader::new(text.as_bytes(), l.clone(), opts)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    assert_eq!(out, d);
    let mut out = Vec::new();
    let e = DumpReader::new(text.as_bytes(), l.clone(), ParseOptions::new())
        .unwrap()
        .read_to_end(&mut out)
        .unwrap_err();
    let e = utilify_hexdump::Error::from(e);
    assert_eq!(e.kind(), ErrorKind::LineTooLong);
}

#[test]
fn wide_offsets_wrap() {
    let l = wide();
    let d = vec![0xab; 70_000];
    let start = u64::MAX - 10;
    let text = l.format_at(&d, start).unwrap();
    let p = l
        .parse_with(&text, &ParseOptions::new().any_start_offset(true))
        .unwrap();
    assert_eq!((p.start, p.data), (start, d));
}

#[test]
fn limits_are_checked_everywhere() {
    // Wide bytes per line but the default 64 KiB line limit: refused.
    let l = Layout::xxd()
        .with_limits(LayoutLimits::new().with_max_bytes_per_line(65_536))
        .with_bytes_per_line(65_536);
    assert!(invalid(l.validate()));
    assert!(invalid(l.format(b"x")));
    assert!(invalid(l.parse("")));
    assert!(invalid(DumpParser::new(l.clone(), ParseOptions::new())));
    assert!(invalid(Dumper::new(l.clone())));
    assert!(invalid(DumpWriter::new(Vec::new(), l.clone())));
    assert!(invalid(DumpReader::new(
        &b""[..],
        l.clone(),
        ParseOptions::new()
    )));
    // Limits lowered after the width was set: refused, not narrowed.
    let l = wide().with_limits(LayoutLimits::DEFAULT);
    assert_eq!(l.bytes_per_line(), 65_536);
    assert!(invalid(l.validate()));
    // Limits raised after the width was set: the width stays clamped.
    let l = Layout::hexdump_canonical()
        .with_bytes_per_line(65_536)
        .with_limits(WIDE);
    assert_eq!(l.bytes_per_line(), 4096);
    l.validate().unwrap();
    // A limit lower than the default refuses layouts the default allows.
    let small = LayoutLimits::new().with_max_line_len(60);
    assert!(invalid(
        Layout::hexdump_canonical().with_limits(small).validate()
    ));
    let narrow = LayoutLimits::new().with_max_bytes_per_line(8);
    let l = Layout::xxd().with_limits(narrow);
    assert!(invalid(l.validate()));
    let l = l.with_bytes_per_line(16);
    assert_eq!(l.bytes_per_line(), 8);
    l.validate().unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Any width up to 65,536 round-trips once the limits allow it.
    #[test]
    fn any_wide_width_round_trips(
        n in 4097usize..=65_536,
        d in proptest::collection::vec(any::<u8>(), 0..140_000),
        xxd in any::<bool>(),
    ) {
        let base = if xxd { Layout::xxd() } else { Layout::hexdump_canonical() };
        let l = base.with_limits(WIDE).with_bytes_per_line(n);
        prop_assert_eq!(l.bytes_per_line(), n);
        let text = l.format(&d).unwrap();
        prop_assert_eq!(l.parse(&text), Ok(d.clone()));
        let opts = ParseOptions::new().max_line_len(WIDE.max_line_len);
        let mut out = Vec::new();
        DumpReader::new(text.as_bytes(), l, opts).unwrap().read_to_end(&mut out).unwrap();
        prop_assert_eq!(out, d);
    }
}
