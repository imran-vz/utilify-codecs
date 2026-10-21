#![no_main]
//! A byte-coded program drives the encoder; whatever it accepts decodes
//! under the same rules.
use libfuzzer_sys::fuzz_target;
use utilify_asn1::{
    BitString, DecodeOptions, EncodeOptions, Encoder, Oid, Rules, StringType, Tag, parse_all,
};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, prog)) = data.split_first() else {
        return;
    };
    let rules = [Rules::Ber, Rules::Cer, Rules::Der][usize::from(sel % 3)];
    let opts = EncodeOptions::with_rules(rules)
        .indefinite_length(sel & 4 != 0)
        .max_depth(20);
    let mut e = Encoder::new(opts);
    let mut it = prog.chunks(3);
    while let Some(op) = it.next() {
        let a = op.get(1).copied().unwrap_or(0);
        let b = op.get(2).copied().unwrap_or(0);
        let payload: Vec<u8> = std::iter::repeat_n(a, usize::from(b) * 5).collect();
        let _ = match op[0] % 16 {
            0 => e.begin(Tag::SEQUENCE),
            1 => e.begin_set(),
            2 => e.begin_set_of(),
            3 => e.end(),
            4 => e.integer(i64::from(a) * 1000 - i64::from(b)),
            5 => e.boolean(a & 1 == 1),
            6 => e.octet_string(&payload),
            7 => e.bit_string(
                &BitString::from_bits(
                    &payload,
                    (payload.len() * 8).saturating_sub(usize::from(b % 8)),
                )
                .unwrap_or_else(|_| BitString::from_bytes(&payload[..]).into_owned()),
            ),
            8 => e.real(f64::from(a) / (f64::from(b) - 7.0)),
            9 => e.string(StringType::Utf8, &String::from_utf8_lossy(&payload)),
            10 => e.oid(
                &Oid::from_arcs(&[u128::from(a % 3), u128::from(b % 40), u128::from(a) << 70])
                    .unwrap(),
            ),
            11 => {
                e.implicit(Tag::context(u64::from(a), false));
                Ok(())
            }
            12 => e.begin(Tag::context(u64::from(a), true)),
            13 => e.null(),
            14 => e.string(StringType::Printable, &String::from_utf8_lossy(&payload)),
            _ => e.primitive(
                Tag::new(utilify_asn1::Class::Private, false, u64::from(a)),
                &payload,
            ),
        };
    }
    while e.depth() > 0 {
        if e.end().is_err() {
            return;
        }
    }
    if let Ok(out) = e.finish() {
        if out.is_empty() {
            return;
        }
        let dec = DecodeOptions::with_rules(rules)
            .allow_unvalidated_strings(true)
            .max_depth(25);
        if let Err(err) = parse_all(&out, &dec) {
            panic!("encoder output does not decode: {err}: {out:02x?}");
        }
    }
});
