//! Proptest strategies shared by the property and streaming tests.

use proptest::prelude::*;
use utilify_hexdump::hex::Delimiter;
use utilify_hexdump::{CharColumn, Charset, Layout, LineEnding, OffsetFormat, Radix, Squeeze};

pub fn data() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..300),
        // Runs of repeated lines, for squeezing.
        (
            prop::collection::vec(prop_oneof![Just(0u8), Just(0x41), any::<u8>()], 1..4),
            1usize..12,
            0usize..20
        )
            .prop_map(|(unit, reps, tail)| {
                let line: Vec<u8> = unit.iter().cycle().take(16).copied().collect();
                let mut v: Vec<u8> = line.iter().cycle().take(16 * reps).copied().collect();
                v.extend(std::iter::repeat_n(0, tail));
                v
            }),
    ]
}

/// The tool layouts, which [`detect`] knows.
pub fn tool_preset() -> impl Strategy<Value = Layout> {
    prop_oneof![
        Just(Layout::hexdump_canonical()),
        Just(Layout::hexdump_canonical().with_squeeze(Squeeze::Off)),
        (1usize..40, 0usize..10, any::<bool>(), any::<bool>()).prop_map(|(c, g, u, a)| {
            let l = Layout::xxd_with(c, g, u);
            if a {
                l.with_squeeze(Squeeze::XxdNul)
            } else {
                l
            }
        }),
        prop_oneof![Just(Radix::Hex), Just(Radix::Octal), Just(Radix::Decimal)]
            .prop_map(|r| Layout::od(Some(r))),
        Just(Layout::od(None).with_squeeze(Squeeze::Off)),
    ]
}

pub fn preset() -> impl Strategy<Value = Layout> {
    prop_oneof![
        tool_preset(),
        (1usize..40, any::<bool>()).prop_map(|(w, f)| {
            // No mid-line gap, no squeezing, no newline after the last line.
            Layout::hexdump_canonical()
                .with_bytes_per_line(w)
                .with_gap(0, "")
                .with_squeeze(Squeeze::Off)
                .with_final_offset(f.then_some(false))
                .with_trailing_newline(false)
        }),
    ]
}

/// Arbitrary layouts that keep the bytes recoverable: offsets present when
/// squeezing, and either padding or no character column.
pub fn custom() -> impl Strategy<Value = Layout> {
    let sep = prop_oneof![
        Just(""),
        Just(" "),
        Just("  "),
        Just(":"),
        Just("-"),
        Just(" | ")
    ];
    (
        (
            prop::option::of((
                prop_oneof![Just(Radix::Hex), Just(Radix::Octal), Just(Radix::Decimal)],
                0usize..12,
                any::<bool>(),
            )),
            sep.clone(),
            sep.clone(),
            1usize..33,
            prop_oneof![Just(""), Just(" "), Just("0x"), Just("\\x")],
        ),
        (
            0usize..9,
            sep.clone(),
            0usize..9,
            sep,
            any::<bool>(),
            any::<bool>(),
        ),
        (
            prop::option::of((
                prop_oneof![Just(Charset::Ascii), Just(Charset::Latin1)],
                prop_oneof![Just('.'), Just('?'), Just('·')],
            )),
            prop_oneof![
                Just(Squeeze::Off),
                Just(Squeeze::Repeated),
                Just(Squeeze::XxdNul)
            ],
            prop::option::of(any::<bool>()),
            any::<bool>(),
            any::<bool>(),
        ),
    )
        .prop_map(
            |(
                (off, osuf, osep, bpl, bpre),
                (gs, gsep, gap_every, gap, upper, pad),
                (chars, squeeze, fin, crlf, nl),
            )| {
                let has_offset = off.is_some();
                // The offset must be followed by a non-digit for parsing.
                let next = format!("{osuf}{osep}{bpre}").chars().next();
                let osep = if next.is_none_or(|c| c.is_ascii_hexdigit()) {
                    " "
                } else {
                    osep
                };
                Layout::hexdump_canonical()
                    .with_offset(off.map(|(radix, min_width, uppercase)| {
                        OffsetFormat::new(radix, min_width)
                            .with_uppercase(uppercase)
                            .with_suffix(osuf)
                    }))
                    .with_offset_separator(if has_offset { osep } else { "" })
                    .with_bytes_per_line(bpl)
                    .with_byte_prefix(bpre)
                    .with_grouping(gs, gsep)
                    .with_gap(gap_every, gap)
                    .with_hex_trailer(" ")
                    .with_uppercase(upper)
                    .with_padding(pad || chars.is_some())
                    .with_chars(chars.map(|(charset, replacement)| {
                        CharColumn::new("  ", "|", "|")
                            .with_charset(charset)
                            .with_replacement(replacement)
                    }))
                    .with_squeeze(if has_offset { squeeze } else { Squeeze::Off })
                    // Repeats at the end are only recoverable from the length.
                    .with_final_offset(if squeeze == Squeeze::Repeated && has_offset {
                        Some(fin.unwrap_or(false))
                    } else if !has_offset && !nl {
                        // An empty last line needs its newline.
                        None
                    } else {
                        fin
                    })
                    .with_line_ending(if crlf {
                        LineEnding::CrLf
                    } else {
                        LineEnding::Lf
                    })
                    .with_trailing_newline(nl)
            },
        )
}

pub fn delimiter() -> impl Strategy<Value = Delimiter> {
    prop::sample::select(Delimiter::ALL.to_vec())
}

/// Any layout at all, its texts drawn from characters that can confuse a
/// parser (hex digits, line terminators, `*`, spaces): most do not
/// validate, and those that do must round-trip.
pub fn wild() -> impl Strategy<Value = Layout> {
    let text = || {
        prop_oneof![
            4 => "[ :|x.]{0,3}",
            4 => "[0-9a-fA-F \\t*:|x.]{0,3}",
            1 => "[0-9a-f \\n\\r*]{0,3}",
        ]
    };
    (
        (
            prop::option::of((
                prop_oneof![Just(Radix::Hex), Just(Radix::Octal), Just(Radix::Decimal)],
                0usize..10,
                any::<bool>(),
                text(),
            )),
            text(),
            1usize..20,
            text(),
            (0usize..5, text()),
            (0usize..5, text()),
            text(),
        ),
        (
            any::<bool>(),
            any::<bool>(),
            prop::option::of((
                text(),
                text(),
                text(),
                prop_oneof![
                    Just('.'),
                    Just(' '),
                    Just('a'),
                    Just('*'),
                    Just('\n'),
                    Just('\r')
                ],
            )),
            prop_oneof![
                Just(Squeeze::Off),
                Just(Squeeze::Repeated),
                Just(Squeeze::XxdNul)
            ],
            prop::option::of(any::<bool>()),
            any::<bool>(),
            any::<bool>(),
        ),
    )
        .prop_map(
            |(
                (off, osep, bpl, bpre, (gs, gsep), (ge, gap), trailer),
                (upper, pad, chars, squeeze, fin, crlf, nl),
            )| {
                Layout::hexdump_canonical()
                    .with_offset(off.map(|(radix, w, u, suffix)| {
                        OffsetFormat::new(radix, w)
                            .with_uppercase(u)
                            .with_suffix(suffix)
                    }))
                    .with_offset_separator(osep)
                    .with_bytes_per_line(bpl)
                    .with_byte_prefix(bpre)
                    .with_grouping(gs, gsep)
                    .with_gap(ge, gap)
                    .with_hex_trailer(trailer)
                    .with_uppercase(upper)
                    .with_padding(pad)
                    .with_chars(chars.map(|(sep, open, close, r)| {
                        CharColumn::new(sep, open, close).with_replacement(r)
                    }))
                    .with_squeeze(squeeze)
                    .with_final_offset(fin)
                    .with_line_ending(if crlf {
                        LineEnding::CrLf
                    } else {
                        LineEnding::Lf
                    })
                    .with_trailing_newline(nl)
            },
        )
}
