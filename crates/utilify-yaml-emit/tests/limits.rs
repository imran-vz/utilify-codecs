//! Review round 4: one rendering budget for every scalar (fixed tokens,
//! properties, indicators, keys and values alike), enforced before each
//! append; and integer keys compared at any size across radices.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

use utilify_yaml_emit::{
    Collection, Emitter, ErrorKind, Event, KeyMeasure, Options, Scalar, ScalarStyle, Tag,
};

fn run(opts: Options, events: &[Event<'_>]) -> utilify_yaml_emit::Result<String> {
    let mut e = Emitter::with_options(String::new(), opts);
    for ev in events {
        e.emit(*ev)?;
    }
    e.finish()
}

const MAP: Event<'static> = Event::MappingStart(Collection::new());
const END_MAP: Event<'static> = Event::MappingEnd;

fn as_key_and_value(s: Scalar<'_>) -> [Vec<Event<'_>>; 2] {
    let v = Event::Scalar(Scalar::str("v"));
    [
        vec![MAP, Event::Scalar(s), v, END_MAP],
        vec![MAP, v, Event::Scalar(s), END_MAP],
    ]
}

#[test]
fn fixed_tokens_and_properties_count() {
    let o = Options::YAML_1_2.max_rendered_len(1);
    let r = run(o, &[Event::Scalar(Scalar::int(i128::MAX))]);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 1 }
    );
    assert!(run(o, &[Event::Scalar(Scalar::int(7))]).is_ok());

    // 4 MiB of `!` would be written as 12 MiB of `%21`: refused before any
    // of it is allocated, as a key and as a value alike.
    let bangs = "!".repeat(4 << 20);
    let o = Options::YAML_1_2
        .max_rendered_len(64)
        .max_name_len(usize::MAX);
    for events in as_key_and_value(Scalar::str("x").tag(Tag::Local(&bangs))) {
        let (r, stats) = utilify_alloc_counter::measure(|| run(o, &events));
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::RenderedTooLarge { limit: 64 }
        );
        assert!(stats.peak < 64 * 1024, "{stats:?}");
    }
    // Collection properties too.
    let r = run(
        o,
        &[Event::SequenceStart(
            Collection::new().tag(Tag::Local(&bangs)),
        )],
    );
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 64 }
    );
    // Within the budget, keys and values agree.
    let ok = Options::YAML_1_2.max_rendered_len(6); // `!t abc`
    for events in as_key_and_value(Scalar::str("abc").tag(Tag::Local("t"))) {
        assert!(run(ok, &events).is_ok());
    }
    let tight = Options::YAML_1_2.max_rendered_len(5);
    for events in as_key_and_value(Scalar::str("abc").tag(Tag::Local("t"))) {
        assert_eq!(
            run(tight, &events).unwrap_err().kind(),
            &ErrorKind::RenderedTooLarge { limit: 5 }
        );
    }
}

#[test]
fn output_is_refused_before_it_is_allocated() {
    // 1 Mi control characters: the analysis takes 4 bytes per character,
    // but the escaped output (4 MiB) is never allocated past the budget.
    let n = 1 << 20;
    let ctl = "\u{1}".repeat(n);
    let o = Options::YAML_1_2.max_rendered_len(64);
    for events in as_key_and_value(Scalar::str(&ctl)) {
        let (r, stats) = utilify_alloc_counter::measure(|| run(o, &events));
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::RenderedTooLarge { limit: 64 }
        );
        assert!(stats.peak < 4 * n + 128 * 1024, "{stats:?}");
    }
    // Trailing line breaks of a keep-chomped block scalar.
    let tail = format!("a{}", "\n".repeat(n));
    let lit = Scalar::str(&tail).style(ScalarStyle::Literal);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        run(
            o,
            &[
                MAP,
                Event::Scalar(Scalar::str("k")),
                Event::Scalar(lit),
                END_MAP,
            ],
        )
    });
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 64 }
    );
    assert!(stats.peak < 4 * n + 128 * 1024, "{stats:?}");
    // Deep indentation: refused line by line.
    let lines = "x\n".repeat(n / 2);
    let mut events = vec![Event::SequenceStart(Collection::new()); 200];
    events.push(Event::Scalar(Scalar::str(&lines)));
    let (r, stats) = utilify_alloc_counter::measure(|| {
        run(Options::YAML_1_2.max_rendered_len(1 << 20), &events)
    });
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::RenderedTooLarge { limit: 1 << 20 }
    );
    assert!(stats.peak < 4 * n + 3 * (1 << 20), "{stats:?}");
}

#[test]
fn integer_keys_compare_at_any_size_and_radix() {
    let int = |s: &'static str| Scalar::str(s).tag(Tag::Yaml("int"));
    let pair = |a: Scalar<'static>, b: Scalar<'static>| {
        run(
            Options::YAML_1_2,
            &[
                MAP,
                Event::Scalar(a),
                Event::Scalar(Scalar::null()),
                Event::Scalar(b),
                Event::Scalar(Scalar::null()),
                END_MAP,
            ],
        )
    };
    // 2^128 in decimal, hex and octal.
    let two_128_dec = "340282366920938463463374607431768211456";
    let two_128_hex = "0x100000000000000000000000000000000";
    let two_128_oct: &'static str = Box::leak(format!("0o4{}", "0".repeat(42)).into_boxed_str());
    for (a, b) in [
        (two_128_dec, two_128_hex),
        (two_128_dec, two_128_oct),
        (two_128_hex, two_128_oct),
    ] {
        assert_eq!(
            pair(int(a), int(b)).unwrap_err().kind(),
            &ErrorKind::DuplicateKey,
            "{a} {b}"
        );
    }
    assert_eq!(
        pair(int("0x0"), Scalar::int(0)).unwrap_err().kind(),
        &ErrorKind::DuplicateKey
    );
    assert_eq!(
        pair(int("-0"), Scalar::int(0)).unwrap_err().kind(),
        &ErrorKind::DuplicateKey
    );
    assert_eq!(
        pair(int("0o17"), Scalar::int(15)).unwrap_err().kind(),
        &ErrorKind::DuplicateKey
    );
    assert!(
        pair(
            int("340282366920938463463374607431768211457"),
            int(two_128_hex)
        )
        .is_ok()
    );
    assert!(
        pair(
            int("-340282366920938463463374607431768211456"),
            int(two_128_dec)
        )
        .is_ok()
    );
    // Hex is compared up to the long-key length (16 Ki characters); longer
    // typed keys, and decimal beyond 10,000 digits, are refused.
    let long_hex: &'static str = Box::leak(format!("0x{}", "f".repeat(16_000)).into_boxed_str());
    let long_hex2: &'static str =
        Box::leak(format!("0x000{}", "F".repeat(16_000)).into_boxed_str());
    assert_eq!(
        pair(int(long_hex), int(long_hex2)).unwrap_err().kind(),
        &ErrorKind::DuplicateKey
    );
    let huge_hex: &'static str = Box::leak(format!("0x{}", "f".repeat(100_000)).into_boxed_str());
    assert_eq!(
        pair(int(huge_hex), Scalar::int(1)).unwrap_err().kind(),
        &ErrorKind::KeyTooLarge {
            limit: 16 * 1024,
            measure: KeyMeasure::Characters
        }
    );
    let long_dec: &'static str = Box::leak("9".repeat(10_001).into_boxed_str());
    assert_eq!(
        pair(int(long_dec), Scalar::int(1)).unwrap_err().kind(),
        &ErrorKind::KeyTooLarge {
            limit: 10_000,
            measure: KeyMeasure::DecimalDigits
        }
    );
    let ok_dec: &'static str = Box::leak("9".repeat(10_000).into_boxed_str());
    assert!(pair(int(ok_dec), Scalar::int(1)).is_ok());
}

/// Review round 5.
mod round5 {
    use super::*;
    use utilify_yaml_emit::ScalarValue;

    #[test]
    fn nan_keys_are_one_key() {
        // §3.2.1.3 / §10.2.1.4: NaN has one canonical form, `.nan`; js-yaml
        // and libyaml reject `.nan: 1` twice.
        let nan32 = Scalar::new(ScalarValue::Float32(f32::NAN));
        let tagged = Scalar::str(".NaN").tag(Tag::Yaml("float"));
        for b in [
            Scalar::float(-f64::NAN),
            nan32,
            tagged,
            Scalar::new(ScalarValue::Number(f64::NAN)),
        ] {
            let r = run(
                Options::YAML_1_2,
                &[
                    MAP,
                    Event::Scalar(Scalar::float(f64::NAN)),
                    Event::Scalar(Scalar::int(1)),
                    Event::Scalar(b),
                    Event::Scalar(Scalar::int(2)),
                    END_MAP,
                ],
            );
            assert_eq!(r.unwrap_err().kind(), &ErrorKind::DuplicateKey, "{b:?}");
        }
    }

    #[test]
    fn alias_keys_count_their_separator() {
        // An implicit alias key is written `*name :`; with a 1,023-character
        // anchor that is 1,025 characters, over the 1,024 limit (§7.4.2),
        // so it must be explicit (libyaml rejected it).
        let name = "a".repeat(1023);
        for flow in [None, Some(0)] {
            let o = Options::YAML_1_1_SAFE.flow_level(flow);
            let out = run(
                o,
                &[
                    Event::SequenceStart(Collection::new()),
                    Event::Scalar(Scalar::str("v").anchor(&name)),
                    MAP,
                    Event::Alias(&name),
                    Event::Scalar(Scalar::int(1)),
                    END_MAP,
                    Event::SequenceEnd,
                ],
            )
            .unwrap();
            assert!(out.contains(&format!("? *{name}")), "{flow:?}: {out}");
        }
        // 1,022 characters: `*name :` is 1,024, still implicit.
        let name = "a".repeat(1022);
        let out = run(
            Options::YAML_1_2,
            &[
                MAP,
                Event::Scalar(Scalar::str("k").anchor(&name)),
                Event::Scalar(Scalar::null()),
                Event::Alias(&name),
                Event::Scalar(Scalar::int(1)),
                END_MAP,
            ],
        )
        .unwrap();
        assert!(out.contains(&format!("\n*{name} : 1")), "{out}");
    }

    #[test]
    fn folding_is_lazy() {
        // Regression: style selection collected every fold boundary (64 MiB
        // for this input) before the render limit applied.
        let n = 1 << 20;
        let text = "a ".repeat(n / 2);
        let o = Options::YAML_1_2.line_width(Some(1)).max_rendered_len(64);
        let (r, stats) = utilify_alloc_counter::measure(|| {
            run(
                o,
                &[
                    MAP,
                    Event::Scalar(Scalar::str("k")),
                    Event::Scalar(Scalar::str(&text)),
                    END_MAP,
                ],
            )
        });
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::RenderedTooLarge { limit: 64 }
        );
        assert!(stats.peak < 4 * n + 128 * 1024, "{stats:?}");
    }

    #[test]
    fn empty_collection_properties_are_measured_first() {
        let limit = 1 << 20;
        let anchor = "a".repeat(limit - 1);
        let o = Options::YAML_1_2
            .max_rendered_len(limit)
            .max_name_len(usize::MAX);
        let (r, stats) = utilify_alloc_counter::measure(|| {
            run(
                o,
                &[
                    Event::SequenceStart(Collection::new().anchor(&anchor)),
                    Event::SequenceEnd,
                ],
            )
        });
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::RenderedTooLarge { limit }
        );
        // The properties (1 MiB) are rendered once and the anchor is kept
        // once for aliases (charged to `max_tracked`); the 2 MiB
        // properties-plus-token string is never built.
        assert!(stats.peak < 2 * limit + 64 * 1024, "{stats:?}");
        assert!(stats.largest <= limit, "{stats:?}");
        assert!(
            run(
                o,
                &[
                    Event::SequenceStart(Collection::new().anchor(&anchor[..limit - 4])),
                    Event::SequenceEnd
                ]
            )
            .is_ok()
        );
    }
}

#[test]
fn names_are_limited() {
    let long = "a".repeat(64 * 1024 + 1);
    for ev in [
        Event::Scalar(Scalar::str("x").anchor(&long)),
        Event::Scalar(Scalar::str("x").tag(Tag::Local(&long))),
        Event::SequenceStart(Collection::new().tag(Tag::Verbatim(&long))),
        Event::Alias(&long),
    ] {
        let r = run(Options::YAML_1_2, &[ev]);
        assert_eq!(
            r.unwrap_err().kind(),
            &ErrorKind::NameTooLong { limit: 64 * 1024 },
            "{ev:?}"
        );
    }
    assert!(
        run(
            Options::YAML_1_2,
            &[Event::Scalar(Scalar::str("x").anchor(&long[1..]))]
        )
        .is_ok()
    );
}

/// UTF-16 input is validated and counted before its code points are
/// allocated, and then reserved exactly once.
#[test]
fn utf16_is_validated_before_allocating() {
    use utilify_yaml_emit::{LoneSurrogates, ScalarValue};
    let n = 4 << 20;
    let highs = vec![0xD800u16; n];
    let o = Options::YAML_1_2.lone_surrogates(LoneSurrogates::Reject);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        run(o, &[Event::Scalar(Scalar::new(ScalarValue::Utf16(&highs)))])
    });
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::LoneSurrogate { unit: 0xD800 }
    );
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // Lone low surrogates (escaped): exactly one large reservation.
    let lows = vec![0xDC00u16; n / 4];
    let (r, stats) = utilify_alloc_counter::measure(|| {
        run(
            Options::YAML_1_2.max_rendered_len(usize::MAX),
            &[Event::Scalar(Scalar::new(ScalarValue::Utf16(&lows)))],
        )
    });
    let out = r.unwrap();
    assert!(out.starts_with("\"\\uDC00"));
    // The code points (4 bytes each), reserved exactly; the output grows.
    assert!(stats.largest >= 4 * (n / 4), "{stats:?}");
    // A pair split across steps is still one character.
    let mut pairs = vec![0x61u16; 16 * 1024 - 1];
    pairs.extend_from_slice(&[0xD83D, 0xDE00]);
    let r = run(o, &[Event::Scalar(Scalar::new(ScalarValue::Utf16(&pairs)))]).unwrap();
    assert!(r.contains('\u{1F600}'));
}
