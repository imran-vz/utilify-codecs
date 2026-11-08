#![no_main]
//! Any layout built from the input: one that validates writes dumps its
//! parser reads back (default and strict options, in memory and streamed);
//! one that does not is refused by every formatting entry point. Some
//! layouts get small `LayoutLimits`: no line of a dump is then longer than
//! the limit.
use std::io::Read;

use libfuzzer_sys::fuzz_target;
use utilify_hexdump::{
    CharColumn, DumpReader, DumpWriter, Dumper, ErrorKind, Layout, LayoutLimits, LineEnding,
    OffsetFormat, ParseOptions, Radix, Squeeze,
};

const ALPHABET: &[u8] = b" :|x.*0aF9\t\n\r-";

/// Reads small values and short texts off the input.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((&b, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        b
    }
    fn text(&mut self) -> String {
        let n = self.byte() % 4;
        (0..n)
            .map(|_| ALPHABET[self.byte() as usize % ALPHABET.len()] as char)
            .collect()
    }
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes(data);
    let flags = b.byte();
    let more = b.byte();
    let offset = (flags & 1 != 0).then(|| {
        let radix = [Radix::Hex, Radix::Octal, Radix::Decimal][(more % 3) as usize];
        // Mostly narrow; sometimes around the limit (64).
        let w = b.byte();
        let width = if w & 0x80 != 0 {
            60 + (w % 8) as usize
        } else {
            (w % 10) as usize
        };
        OffsetFormat::new(radix, width)
            .with_uppercase(more & 4 != 0)
            .with_suffix(b.text())
    });
    let chars = (flags & 2 != 0).then(|| {
        let replacement = ALPHABET[b.byte() as usize % ALPHABET.len()] as char;
        CharColumn::new(b.text(), b.text(), b.text()).with_replacement(replacement)
    });
    let l = b.byte();
    let limits = if l & 0x80 != 0 {
        LayoutLimits::new()
            .with_max_bytes_per_line(1 + (l % 16) as usize)
            .with_max_line_len(16 + 2 * b.byte() as usize)
    } else {
        LayoutLimits::DEFAULT
    };
    let layout = Layout::hexdump_canonical()
        .with_limits(limits)
        .with_offset(offset)
        .with_offset_separator(b.text())
        .with_bytes_per_line(1 + (b.byte() % 20) as usize)
        .with_byte_prefix(b.text())
        .with_grouping((b.byte() % 5) as usize, b.text())
        .with_gap((b.byte() % 5) as usize, b.text())
        .with_hex_trailer(b.text())
        .with_uppercase(flags & 4 != 0)
        .with_padding(flags & 8 != 0)
        .with_chars(chars)
        .with_squeeze([Squeeze::Off, Squeeze::Repeated, Squeeze::XxdNul][(more >> 3) as usize % 3])
        .with_final_offset((flags & 16 != 0).then_some(more & 0x40 != 0))
        .with_line_ending(if flags & 32 != 0 {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        })
        .with_trailing_newline(flags & 64 != 0);
    let start = if flags & 128 != 0 {
        u64::MAX - u64::from(b.byte() % 64)
    } else {
        0
    };
    let bytes = b.0;
    match layout.validate() {
        Ok(()) => {
            let text = layout.format_at(bytes, start).unwrap();
            assert!(layout.bytes_per_line() <= limits.max_bytes_per_line);
            for line in text.split(['\n', '\r']) {
                assert!(line.len() <= limits.max_line_len, "{layout:?}\n{text:?}");
            }
            for opts in [ParseOptions::new(), ParseOptions::strict()] {
                let opts = opts.any_start_offset(true).max_line_len(usize::MAX);
                let p = layout.parse_with(&text, &opts);
                assert_eq!(
                    p.map(|p| p.data).as_deref(),
                    Ok(bytes),
                    "{layout:?}\n{text:?}"
                );
                let mut out = Vec::new();
                DumpReader::new(text.as_bytes(), layout.clone(), opts)
                    .unwrap()
                    .read_to_end(&mut out)
                    .unwrap();
                assert_eq!(out, bytes);
            }
        }
        Err(e) => {
            assert!(matches!(e.kind(), ErrorKind::InvalidLayout { .. }));
            // The size limits are the parsers' too.
            let wide = layout
                .offset()
                .is_some_and(|o| o.min_width > Layout::MAX_OFFSET_WIDTH);
            let refused = DumpReader::new(&b""[..], layout.clone(), ParseOptions::new()).is_err();
            if limits == LayoutLimits::DEFAULT {
                assert_eq!(refused, wide);
            } else {
                assert!(refused || !wide);
            }
            assert_eq!(layout.format(bytes), Err(e.clone()));
            assert!(Dumper::new(layout.clone()).is_err());
            assert!(DumpWriter::new(Vec::new(), layout).is_err());
        }
    }
});
