//! Property tests: round trips and "never panics".
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used)]

mod support;

use support::strategies::{custom, data, delimiter, preset, tool_preset, wild};

use proptest::prelude::*;
use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{Layout, ParseOptions, Radix, decode_any, detect, parse_auto};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn preset_round_trip(layout in preset(), d in data()) {
        let text = layout.format(&d).unwrap();
        prop_assert_eq!(layout.parse(&text), Ok(d.clone()));
        let strict = ParseOptions::new().ignore_case(false).ignore_trailing_whitespace(false).require_final_offset(true);
        prop_assert_eq!(layout.parse_with(&text, &strict).map(|p| p.data), Ok(d.clone()));
        // Without checking the character column too.
        prop_assert_eq!(layout.parse_with(&text, &ParseOptions::new().verify_chars(false)).map(|p| p.data), Ok(d.clone()));
    }

    #[test]
    fn custom_round_trip(layout in custom(), d in data(), start in prop_oneof![Just(0u64), any::<u32>().prop_map(u64::from), (0u64..2048).prop_map(|k| u64::MAX - k)]) {
        let text = layout.format_at(&d, start).unwrap();
        let p = layout.parse_with(&text, &ParseOptions::new().any_start_offset(true));
        prop_assert!(p.is_ok(), "{:?}\n{}", p, text);
        let p = p.unwrap();
        prop_assert_eq!(&p.data, &d);
        if layout.offset().is_some() && !d.is_empty() {
            prop_assert_eq!(p.start, start);
        }
    }

    /// A layout that validates formats dumps its parser reads back, with
    /// the default and the strict options; one that does not formats
    /// nothing.
    #[test]
    fn valid_layouts_round_trip(layout in wild(), d in data(), start in prop_oneof![Just(0u64), (0u64..64).prop_map(|k| u64::MAX - k)]) {
        match layout.validate() {
            Ok(()) => {
                let text = layout.format_at(&d, start).unwrap();
                for opts in [ParseOptions::new(), ParseOptions::strict()] {
                    let p = layout.parse_with(&text, &opts.any_start_offset(true));
                    prop_assert!(p.is_ok(), "{:?}\n{:?}\n{:?}", p, layout, text);
                    prop_assert_eq!(&p.unwrap().data, &d);
                }
            }
            Err(e) => {
                let invalid = matches!(e.kind(), utilify_hexdump::ErrorKind::InvalidLayout { .. });
                prop_assert!(invalid);
                prop_assert_eq!(layout.format(&d), Err(e));
            }
        }
    }

    #[test]
    fn detected_round_trip(layout in tool_preset(), d in data()) {
        let text = layout.format(&d).unwrap();
        if layout.offset().is_some() && !d.is_empty() {
            match parse_auto(&text) {
                Err(e) if e.kind() == utilify_hexdump::ErrorKind::AmbiguousFormat => {}
                got => prop_assert_eq!(got, Ok(d.clone())),
            }
        }
    }

    #[test]
    fn hex_round_trip(d in prop::collection::vec(any::<u8>(), 0..200), delim in delimiter(), bpl in 0usize..20, upper: bool) {
        let opts = EncodeOptions::new(delim).bytes_per_line(bpl).uppercase(upper);
        let text = hex::encode(&d, &opts);
        prop_assert_eq!(hex::decode(&text, Some(delim)), Ok(d.clone()));
        prop_assert_eq!(hex::decode(&text, None), Ok(d.clone()));
        prop_assert_eq!(hex::decode(&format!("{text}\n"), Some(delim)), Ok(d.clone()));
    }

    #[test]
    fn never_panics(s in "\\PC{0,400}", layout in preset()) {
        let _ = layout.parse(&s);
        let _ = layout.parse_with(&s, &ParseOptions::new().verify_chars(false).any_start_offset(true).max_len(1 << 16));
        let _ = hex::decode(&s, None);
    }

    #[test]
    fn never_panics_hexish(s in "[0-9a-fA-F :|*\\n\\r\\t.x%,;\\\\-]{0,400}", layout in preset(), delim in delimiter()) {
        let opts = ParseOptions::new().max_len(1 << 16);
        let _ = layout.parse_with(&s, &opts);
        let _ = detect(&s);
        let _ = decode_any(&s);
        let _ = hex::decode(&s, Some(delim));
    }

    #[test]
    fn mutated_dumps_never_panic(layout in preset(), d in data(), edits in prop::collection::vec((any::<prop::sample::Index>(), any::<char>()), 1..6)) {
        let mut chars: Vec<char> = layout.format(&d).unwrap().chars().collect();
        for (i, c) in edits {
            if chars.is_empty() { chars.push(c); continue; }
            let k = i.index(chars.len());
            chars[k] = c;
        }
        let text: String = chars.into_iter().collect();
        let _ = layout.parse_with(&text, &ParseOptions::new().max_len(1 << 20));
        let _ = parse_auto(&text);
    }
}

/// Decoding on a thread with the 512 KiB stack Utilify uses; nothing in the
/// crate recurses, so this only guards against regressions.
#[test]
fn small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let d: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
            for l in [
                Layout::hexdump_canonical(),
                Layout::xxd(),
                Layout::od(Some(Radix::Hex)),
            ] {
                let t = l.format(&d).unwrap();
                assert_eq!(l.parse(&t).unwrap(), d);
                assert_eq!(parse_auto(&t).unwrap(), d);
            }
            let t = hex::encode(
                &d,
                &EncodeOptions::new(Delimiter::ZeroXComma).bytes_per_line(16),
            );
            assert_eq!(hex::decode(&t, None).unwrap(), d);
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Work is linear: a 4 MiB input formats and parses well within a few
/// seconds even unoptimised.
#[test]
fn large_input_linear() {
    let d: Vec<u8> = (0..4 << 20).map(|i: u32| (i % 253) as u8).collect();
    let t0 = std::time::Instant::now();
    let l = Layout::hexdump_canonical();
    let text = l.format(&d).unwrap();
    assert_eq!(l.parse(&text).unwrap().len(), d.len());
    assert!(t0.elapsed().as_secs() < 60);
}
