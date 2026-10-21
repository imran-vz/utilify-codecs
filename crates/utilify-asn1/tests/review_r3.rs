//! Regression tests for library review round 3 (encoder).
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::is_err;
use utilify_asn1::serde::{Explicit, to_writer_with};
use utilify_asn1::{
    BitString, DecodeOptions, EncodeOptions, Encoder, ErrorKind, Integer, IoOutput, Rules,
    StringType, Tag, parse,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Accepts `budget` bytes, then WouldBlock until `budget` is raised.
struct Valve {
    out: Vec<u8>,
    budget: usize,
}

impl std::io::Write for Valve {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = b.len().min(self.budget - self.out.len().min(self.budget));
        if n == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        self.out.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn opts_all() -> [EncodeOptions; 4] {
    [
        EncodeOptions::der(),
        EncodeOptions::cer(),
        EncodeOptions::ber(),
        EncodeOptions::ber().indefinite_length(true),
    ]
}

// Finding 1: EXPLICIT bookkeeping survives streaming; exactly one child.
#[test]
fn explicit_survives_partial_output() {
    for opts in opts_all() {
        let want = utilify_asn1::serde::to_vec_with(&Explicit::<_, 0>(257u16), opts).unwrap();
        for cut in 0..=want.len() {
            let mut sink = Valve {
                out: Vec::new(),
                budget: cut,
            };
            let r = to_writer_with(&mut sink, &Explicit::<_, 0>(257u16), opts);
            if cut >= want.len() {
                r.unwrap();
                assert_eq!(sink.out, want);
            } else {
                assert!(is_err(&r, ErrorKind::Io, None), "{opts:?} cut {cut}: {r:?}");
            }
            // Direct encoder: resume by raising the budget and closing.
            let mut e = Encoder::with_output(
                IoOutput(Valve {
                    out: Vec::new(),
                    budget: cut,
                }),
                opts,
            );
            e.explicit(Tag::context(0, true), |e| e.integer(257))
                .unwrap();
            e.output_mut().0.budget = usize::MAX;
            e.close().unwrap();
            assert_eq!(e.into_output().0.out, want, "{opts:?} cut {cut}");
        }
        let mut e = Encoder::new(opts);
        let r = e.explicit(Tag::context(0, true), |e| {
            e.integer(1)?;
            e.integer(2)
        });
        assert!(is_err(&r, ErrorKind::InvalidInput, None));
        let r = e.explicit(Tag::context(0, true), |_| Ok(()));
        assert!(is_err(&r, ErrorKind::InvalidInput, None));
    }
}

// Finding 2: the retry storage is bounded; a large value resumes by repeating
// the call.
#[test]
fn interrupted_large_value_resumes() {
    let data: Vec<u8> = (0..4u32 << 20).map(|i| i as u8).collect();
    for opts in [EncodeOptions::der(), EncodeOptions::cer()] {
        let opts = opts.max_buffered_len(1024);
        let mut e = Encoder::with_output(
            IoOutput(Valve {
                out: Vec::new(),
                budget: 1,
            }),
            opts,
        );
        let (r, stats) = utilify_alloc_counter::measure(|| e.octet_string(&data));
        assert!(is_err(&r, ErrorKind::Io, None));
        assert!(stats.peak < 128 * 1024, "{stats:?}");
        // Other calls refuse until the value is repeated.
        assert!(e.close().is_err());
        e.output_mut().0.budget = 1000;
        assert!(e.octet_string(&data).is_err()); // progress, still interrupted
        e.output_mut().0.budget = usize::MAX;
        e.octet_string(&data).unwrap();
        let out = e.finish().unwrap().0.out;
        let el = parse(&out, &DecodeOptions::with_rules(opts.rules)).unwrap();
        assert_eq!(
            el.value(),
            Some(utilify_asn1::Value::OctetString(data.clone().into()))
        );
        // Repeating with a different value is refused.
        let mut e = Encoder::with_output(
            IoOutput(Valve {
                out: Vec::new(),
                budget: 1,
            }),
            opts,
        );
        assert!(e.octet_string(&data).is_err());
        assert!(e.octet_string(&data[..10]).is_err());
    }
}

// Finding 3: rollback restores the enclosing frame; never a panic.
#[test]
fn rollback_restores_parent() {
    let mut e = Encoder::new(EncodeOptions::der());
    e.set_of(|e| {
        let r = e.sequence(|e| {
            e.integer(1)?;
            e.end() // closes the sequence early: misuse
        });
        assert!(r.is_err());
        e.integer(5)
    })
    .unwrap();
    assert_eq!(e.finish().unwrap(), [0x31, 3, 2, 1, 5]);
}

// Finding 4: validation uses the effective tag.
#[test]
fn effective_tag_is_validated() {
    for opts in opts_all() {
        let mut e = Encoder::new(opts);
        assert!(e.implicit(Tag::SEQUENCE).integer(7).is_err());
        assert!(e.implicit(Tag::BOOLEAN).integer(2).is_err());
        assert!(e.implicit(Tag::SET).begin(Tag::context(1, true)).is_err());
        assert!(e.constructed(Tag::universal(0, true), |_| Ok(())).is_err());
        assert!(e.primitive(Tag::universal(0, false), &[]).is_err());
        e = Encoder::new(opts);
        // The type's own UNIVERSAL tag is fine.
        e.implicit(Tag::INTEGER).integer(7).unwrap();
        e.implicit(Tag::context(3, false)).integer(7).unwrap();
        assert_eq!(e.finish().unwrap(), [2, 1, 7, 0x83, 1, 7]);
    }
}

// Finding 5: CER fragments count against the depth budget.
#[test]
fn cer_fragments_charge_depth() {
    let mut e = Encoder::new(EncodeOptions::cer().max_depth(1));
    let r = e.sequence(|e| e.octet_string(&[0; 1001]));
    assert!(is_err(&r, ErrorKind::DepthLimit, None));
    let mut e = Encoder::new(EncodeOptions::cer().max_depth(2));
    e.sequence(|e| e.octet_string(&[0; 1001])).unwrap();
    let out = e.finish().unwrap();
    assert!(parse(&out, &DecodeOptions::cer().max_depth(2)).is_ok());
}

// Finding 6: end() accounts for length octets / end-of-contents.
#[test]
fn end_overhead_within_limit() {
    for opts in [
        EncodeOptions::der(),
        EncodeOptions::ber().indefinite_length(true),
    ] {
        let mut e = Encoder::new(opts.max_buffered_len(16));
        let mut opened = 0;
        while e.begin(Tag::SEQUENCE).is_ok() {
            opened += 1;
        }
        let mut ended = 0;
        while e.end().is_ok() {
            ended += 1;
        }
        assert!(ended <= opened);
        if ended < opened {
            assert_eq!(e.depth(), opened - ended); // state preserved
        }
    }
}

// Finding 7: BIT STRING and BMP / Universal text stream without copies.
#[test]
fn typed_values_stream() {
    let bits = vec![0u8; 4 << 20];
    let text = "a".repeat(1 << 20);
    for opts in [EncodeOptions::der(), EncodeOptions::cer()] {
        let opts = opts.max_buffered_len(1024);
        let ((), stats) = utilify_alloc_counter::measure(|| {
            let mut e = Encoder::with_output(IoOutput(std::io::sink()), opts);
            e.bit_string(&BitString::from_bytes(&bits[..])).unwrap();
            e.string(StringType::Universal, &text).unwrap();
            e.string(StringType::Bmp, &text).unwrap();
            e.close().unwrap();
        });
        assert!(stats.peak < 64 * 1024, "{opts:?} {stats:?}");
    }
    // The output decodes to the same values.
    let mut e = Encoder::new(EncodeOptions::cer());
    e.string(StringType::Bmp, &"€".repeat(1200)).unwrap();
    let out = e.finish().unwrap();
    let el = parse(&out, &DecodeOptions::cer()).unwrap();
    assert!(
        matches!(el.value(), Some(utilify_asn1::Value::String(StringType::Bmp, s)) if s == "€".repeat(1200))
    );
}

// Finding 8: human-readable Integer text round-trips at any size.
#[test]
fn human_readable_integers() {
    for v in [
        Integer::from(i128::MIN),
        Integer::from(u128::MAX),
        Integer::from(0u8),
        Integer::from_unsigned_bytes(&[0x9a; 100]),
        Integer::from_signed_bytes(&[0x80; 200]),
        Integer::from_signed_bytes(&[0x7f; 200]),
    ] {
        let text = v.to_string();
        assert_eq!(Integer::parse_text(&text).unwrap(), v, "{text}");
    }
    assert!(Integer::parse_text("").is_err());
    assert!(Integer::parse_text("-").is_err());
    assert!(Integer::parse_text("0x").is_err());
    assert_eq!(Rules::default(), Rules::Der);
}
