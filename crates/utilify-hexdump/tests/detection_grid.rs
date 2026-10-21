//! Detection over a grid of layouts: whenever a dump parses in its own
//! layout, [`parse_auto_with`] and [`decode_any_with`] recover the same
//! bytes under the same options.
//!
//! The grid covers `xxd` (hex and decimal offsets, both cases) over
//! columns and group sizes, `hexdump -C` (with and without squeezing) and
//! `od` with hex, octal and decimal offsets; data lengths from 0 to two
//! lines; six data classes; LF and CRLF line ends; dumps as made and with
//! trailing whitespace removed from every line; default and strict
//! (`ignore_trailing_whitespace(false)`) options. An empty dump is empty
//! text, which no format reads, so it is skipped.
//!
//! `sampled_grid` runs by default (a dense, fixed sample of about 330,000
//! cases; a few seconds in debug builds). The exhaustive grid and a wide column/group scan are
//! `#[ignore]`d; run them with
//! `cargo test --release --test detection_grid -- --ignored`.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use utilify_hexdump::hex;
use utilify_hexdump::{
    Error, ErrorKind, Layout, LineEnding, OffsetFormat, ParseOptions, Radix, Squeeze,
    decode_any_with, parse_auto_with,
};

/// Data class `k`, `n` bytes: all spaces, printable ASCII, a mix of
/// bytes that matter to the formats (NUL, 0xff, space, hex letters, `|`,
/// `:`, newline, high bytes), zeros, 0xff, and NUL/0xff alternating.
fn data(k: usize, n: usize) -> Vec<u8> {
    const MIX: [u8; 12] = [
        0, 0xff, b' ', b'A', b'f', b'\n', b'|', 0x80, b' ', 0xab, b':', b' ',
    ];
    (0..n)
        .map(|i| match k {
            0 => b' ',
            1 => 32 + (i % 95) as u8,
            2 => MIX[i % MIX.len()],
            3 => 0,
            4 => 0xff,
            _ => [0, 0xff][i % 2],
        })
        .collect()
}

/// `text` with spaces and tabs removed before every line end (`\r\n` or
/// `\n`), line ends kept.
fn trim(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|l| {
            let (body, nl) = l.strip_suffix('\n').map_or((l, ""), |b| (b, "\n"));
            let (body, cr) = body.strip_suffix('\r').map_or((body, ""), |b| (b, "\r"));
            format!("{}{cr}{nl}", body.trim_end_matches([' ', '\t']))
        })
        .collect()
}

fn decimal() -> OffsetFormat {
    OffsetFormat::new(Radix::Decimal, 8).with_suffix(":")
}

/// Checks one layout and data in every variant; returns the number of
/// cases that parsed in the layout, and records failures.
fn check(layout: &Layout, d: &[u8], failures: &mut Vec<String>) -> usize {
    let mut cases = 0;
    for crlf in [false, true] {
        let l = if crlf {
            layout.clone().with_line_ending(LineEnding::CrLf)
        } else {
            layout.clone()
        };
        let made = l.format(d).unwrap();
        for trimmed in [false, true] {
            let text = if trimmed { trim(&made) } else { made.clone() };
            for strict in [false, true] {
                let opts = ParseOptions::new().ignore_trailing_whitespace(!strict);
                match l.parse_with(&text, &opts) {
                    Ok(p) => assert_eq!(p.data, d, "{text:?}"),
                    Err(_) => continue,
                }
                if d.is_empty() {
                    continue;
                }
                cases += 1;
                let auto = parse_auto_with(&text, &opts).map(|p| p.data);
                let any = decode_any_with(&text, &opts);
                let ok = |r: &Result<Vec<u8>, Error>, plain: bool| match r {
                    Ok(b) => b == d,
                    Err(e) if e.kind() == ErrorKind::AmbiguousFormat => {
                        ambiguous(&l, crlf, &text, &opts, d, plain)
                    }
                    Err(_) => false,
                };
                if !ok(&auto, false) || !ok(&any, true) {
                    failures.push(format!(
                        "{l:?} n={} strict={strict} trimmed={trimmed}: auto={auto:?} any={any:?}\n{text:?}",
                        d.len()
                    ));
                }
            }
        }
    }
    cases
}

/// Whether `text` (a dump of `d` in `l`) really is ambiguous: another
/// format detection tries (or plain hex, for `decode_any`) reads it as
/// different bytes. Only these are accepted as `AmbiguousFormat`; for
/// example an `od` dump with a `*` line, whose final offset `0000040` is
/// 32 bytes in octal and 64 in hex.
fn ambiguous(
    l: &Layout,
    crlf: bool,
    text: &str,
    opts: &ParseOptions,
    d: &[u8],
    plain: bool,
) -> bool {
    if plain && hex::decode(text, None).is_ok_and(|h| h != d) {
        return true;
    }
    let mut others = fixed_layouts();
    if l.offset().is_some_and(|o| o.suffix == ":") {
        others.push(l.clone().with_offset(Some(decimal())));
        others.push(
            l.clone()
                .with_offset(Some(OffsetFormat::hex(8).with_suffix(":"))),
        );
    }
    others.into_iter().any(|o| {
        let e = if crlf {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        o.with_line_ending(e)
            .parse_with(text, opts)
            .is_ok_and(|p| p.data != d)
    })
}

/// The `xxd` layouts for `cols` columns and group `group`: hex or decimal
/// offsets, lower or upper case.
fn xxd_family(cols: usize, group: usize) -> Vec<Layout> {
    let mut v = Vec::new();
    for upper in [false, true] {
        let l = Layout::xxd_with(cols, group, upper);
        v.push(l.clone().with_offset(Some(decimal())));
        v.push(l);
    }
    v
}

fn fixed_layouts() -> Vec<Layout> {
    vec![
        Layout::hexdump_canonical(),
        Layout::hexdump_canonical().with_squeeze(Squeeze::Off),
        Layout::od(Some(Radix::Hex)),
        Layout::od(Some(Radix::Octal)),
        Layout::od(Some(Radix::Decimal)),
    ]
}

/// Runs `jobs` on all cores; returns (cases, failures).
fn run(jobs: Vec<(Layout, Vec<usize>, Vec<usize>)>) -> (usize, Vec<String>) {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = std::sync::Mutex::new(jobs);
    let out = std::sync::Mutex::new((0usize, Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some((l, lens, classes)) = jobs.lock().unwrap().pop() else {
                        break;
                    };
                    let mut fails = Vec::new();
                    let mut cases = 0;
                    for &n in &lens {
                        for &k in &classes {
                            cases += check(&l, &data(k, n), &mut fails);
                        }
                    }
                    let mut o = out.lock().unwrap();
                    o.0 += cases;
                    o.1.extend(fails);
                }
            });
        }
    });
    out.into_inner().unwrap()
}

fn report(name: &str, (cases, failures): (usize, Vec<String>)) {
    eprintln!("{name}: {cases} cases, {} failures", failures.len());
    assert!(
        failures.is_empty(),
        "{} failures, first:\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
    assert!(cases > 0);
}

/// A dense fixed sample: columns 1 to 64 around the interesting sizes,
/// groups around 0, small, half, the columns and just past them, lengths
/// around 0, one line, and two lines.
#[test]
fn sampled_grid() {
    let cols = [
        1, 2, 3, 4, 5, 7, 8, 9, 12, 13, 15, 16, 17, 24, 31, 32, 33, 34, 48, 63, 64,
    ];
    let mut jobs = Vec::new();
    for &c in &cols {
        let groups: BTreeSet<usize> = [
            0,
            1,
            2,
            3,
            4,
            8,
            16,
            17,
            32,
            c / 2,
            c / 2 + 1,
            c - 1,
            c,
            c + 1,
        ]
        .into_iter()
        .filter(|&g| g <= c + 1)
        .collect();
        let lens: BTreeSet<usize> = [0, 1, 2, c / 2, c / 2 + 1, c - 1, c, c + 1, 2 * c - 1, 2 * c]
            .into_iter()
            .collect();
        for g in groups {
            for l in xxd_family(c, g) {
                jobs.push((l, lens.iter().copied().collect(), (0..6).collect()));
            }
        }
    }
    for l in fixed_layouts() {
        for upper in [false, true] {
            jobs.push((
                l.clone().with_uppercase(upper),
                (0..=32).collect(),
                (0..6).collect(),
            ));
        }
    }
    report("sampled grid", run(jobs));
}

/// Every `xxd` layout with 1 to 64 columns and groups 0 to columns + 1,
/// both cases, hex and decimal offsets, every length 0 to two lines,
/// every data class; plus the fixed layouts.
#[test]
#[ignore = "exhaustive; run in release"]
fn exhaustive_grid() {
    let mut jobs = Vec::new();
    for c in 1..=64usize {
        for g in 0..=c + 1 {
            for l in xxd_family(c, g) {
                jobs.push((l, (0..=2 * c).collect(), (0..6).collect()));
            }
        }
    }
    for l in fixed_layouts() {
        for upper in [false, true] {
            jobs.push((
                l.clone().with_uppercase(upper),
                (0..=48).collect(),
                (0..6).collect(),
            ));
        }
    }
    report("exhaustive grid", run(jobs));
}

/// Columns 1 to 256 (the most `xxd` allows) and groups 0 to 256, with
/// short lines of lengths at the group boundaries, zeros.
#[test]
#[ignore = "wide; run in release"]
fn wide_group_scan() {
    let mut jobs = Vec::new();
    for c in 1..=256usize {
        for g in 0..=256usize {
            let mut lens = BTreeSet::from([1, c - 1, c]);
            if g > 0 {
                lens.extend([g / 2 + 1, g - 1, g, g + 1]);
            }
            let lens = lens.into_iter().filter(|&n| n > 0 && n <= c).collect();
            jobs.push((Layout::xxd_with(c, g, false), lens, vec![3]));
        }
    }
    report("wide group scan", run(jobs));
}
