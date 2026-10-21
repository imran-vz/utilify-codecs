#![no_main]
//! `Dumper`, `DumpWriter` and `Hexdump` written in arbitrary pieces produce
//! exactly `Layout::format_at`.
use std::io::Write;

use libfuzzer_sys::fuzz_target;
use utilify_hexdump::{DumpWriter, Dumper, Hexdump};

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let Some((&[sel, split, start], bytes)) = data.split_first_chunk::<3>() else {
        return;
    };
    let layout = common::preset(sel);
    let start = u64::from(start).wrapping_mul(0x0101_0101_0101_0101);
    let expected = layout.format_at(bytes, start).unwrap();

    let step = 1 + split as usize;
    let mut d = Dumper::new(layout.clone()).unwrap().with_start(start);
    let mut out = String::new();
    let mut w = DumpWriter::new(Vec::new(), layout.clone())
        .unwrap()
        .with_start(start);
    for (i, piece) in bytes.chunks(step).enumerate() {
        // Uneven pieces: every other one is split again.
        let (a, b) = piece.split_at(if i % 2 == 0 { piece.len() / 2 } else { 0 });
        for p in [a, b] {
            d.write(p, &mut out).unwrap();
            w.write_all(p).unwrap();
        }
    }
    d.finish(&mut out).unwrap();
    assert_eq!(out, expected);
    assert_eq!(w.finish().unwrap(), expected.as_bytes());
    assert_eq!(
        Hexdump::new(bytes)
            .with_layout(&layout)
            .unwrap()
            .with_start(start)
            .to_string(),
        expected
    );
});
