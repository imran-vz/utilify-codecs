//! Encoder: X.690 examples under each rule set, CER clause 9, SET sorting,
//! and "everything the encoder writes decodes under the same rules".
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::{decode_hex, is_err};
use utilify_asn1::{
    BitString, DecodeOptions, EncodeOptions, Encoder, ErrorKind, Integer, Oid, Real, Rules,
    StringType, Tag, TimeFields, Value, parse,
};

fn h(s: &str) -> Vec<u8> {
    decode_hex(s).unwrap()
}

fn enc(opts: EncodeOptions, f: impl FnOnce(&mut Encoder) -> utilify_asn1::Result<()>) -> Vec<u8> {
    let mut e = Encoder::new(opts);
    f(&mut e).unwrap();
    let out = e.finish().unwrap();
    // Every encoding the encoder produces decodes under the same rules.
    let dec = DecodeOptions::with_rules(opts.rules).allow_unvalidated_strings(true);
    parse(&out, &dec).unwrap_or_else(|err| panic!("{err}: {out:02x?}"));
    out
}

// X.690 8.9.3 (SEQUENCE), 8.2 (BOOLEAN), 8.19.5 (OID {2 999 3}).
#[test]
fn spec_examples_der() {
    let out = enc(EncodeOptions::der(), |e| {
        e.sequence(|e| {
            e.ia5_string("Smith")?;
            e.boolean(true)
        })
    });
    assert_eq!(out, h("30 0A 16 05 536D697468 01 01 FF"));
    let out = enc(EncodeOptions::der(), |e| e.oid(&"2.999.3".parse::<Oid>()?));
    assert_eq!(out, h("06 03 88 37 03"));
    // 8.14 tagging examples: [APPLICATION 3] IMPLICIT VisibleString "Jones"
    // and [2] EXPLICIT of that.
    let out = enc(EncodeOptions::der(), |e| {
        e.implicit(Tag::application(3, false))
            .string(StringType::Visible, "Jones")
    });
    assert_eq!(out, h("43 05 4A6F6E6573"));
    let out = enc(EncodeOptions::der(), |e| {
        e.explicit(Tag::context(2, true), |e| {
            e.implicit(Tag::application(3, false))
                .string(StringType::Visible, "Jones")
        })
    });
    assert_eq!(out, h("A2 07 43 05 4A6F6E6573"));
    // 8.6.4.2: '0A3B5F291CD'H as a primitive BIT STRING.
    let bits = BitString::from_bits(&h("0A3B5F291CD0"), 44).unwrap();
    let out = enc(EncodeOptions::der(), |e| e.bit_string(&bits));
    assert_eq!(out, h("03 07 04 0A3B5F291CD0"));
}

#[test]
fn integers_and_reals() {
    for (v, hex) in [
        (0i64, "02 01 00"),
        (127, "02 01 7F"),
        (128, "02 02 0080"),
        (-128, "02 01 80"),
        (-129, "02 02 FF7F"),
        (256, "02 02 0100"),
    ] {
        assert_eq!(enc(EncodeOptions::der(), |e| e.integer(v)), h(hex), "{v}");
    }
    assert_eq!(
        enc(EncodeOptions::der(), |e| e.integer(u128::MAX)),
        h("02 11 00 FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF")
    );
    // REAL: canonical binary (11.3.1), zero and special values (8.5.2-8.5.9).
    assert_eq!(enc(EncodeOptions::der(), |e| e.real(0.0)), h("09 00"));
    assert_eq!(enc(EncodeOptions::der(), |e| e.real(-0.0)), h("09 01 43"));
    assert_eq!(
        enc(EncodeOptions::der(), |e| e.real(f64::INFINITY)),
        h("09 01 40")
    );
    assert_eq!(
        enc(EncodeOptions::der(), |e| e.real(1.0)),
        h("09 03 80 00 01")
    );
    let out = enc(EncodeOptions::der(), |e| e.real(-1.5e-300));
    let el = parse(&out, &DecodeOptions::der()).unwrap();
    match el.value() {
        Some(Value::Real(r)) => assert_eq!(r.to_f64(), -1.5e-300),
        other => panic!("{other:?}"),
    }
    // A non-canonical REAL is accepted by the BER encoder only.
    let r = Real::new(h("80 FF 02")).unwrap(); // 2 × 2^-1: mantissa even
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(is_err(&e.real_value(&r), ErrorKind::NotCanonical, None));
    enc(EncodeOptions::ber(), |e| e.real_value(&r));
}

#[test]
fn set_and_set_of_sorting() {
    // SET: by tag (10.3), whatever the write order.
    let out = enc(EncodeOptions::der(), |e| {
        e.set(|e| {
            e.implicit(Tag::context(1, false)).integer(1)?;
            e.boolean(false)?;
            e.implicit(Tag::context(0, false)).integer(2)
        })
    });
    assert_eq!(out, h("31 09 01 01 00 80 01 02 81 01 01"));
    // SET OF: by encoding (11.6).
    let out = enc(EncodeOptions::der(), |e| {
        e.set_of(|e| {
            e.integer(300)?;
            e.integer(5)?;
            e.integer(-1)
        })
    });
    assert_eq!(out, h("31 0A 02 01 05 02 01 FF 02 02 01 2C"));
    // BER keeps the written order.
    let out = enc(EncodeOptions::ber(), |e| {
        e.set_of(|e| {
            e.integer(300)?;
            e.integer(5)
        })
    });
    assert_eq!(out, h("31 07 02 02 01 2C 02 01 05"));
    // A SET's components have distinct tags (X.680 27.3).
    let mut e = Encoder::new(EncodeOptions::der());
    let r = e.set(|e| {
        e.integer(1)?;
        e.integer(2)
    });
    assert!(is_err(&r, ErrorKind::InvalidInput, None));
    // The failed SET was rolled back; the encoder is still usable.
    e.null().unwrap();
    assert_eq!(e.finish().unwrap(), h("05 00"));
}

#[test]
fn ber_indefinite() {
    let opts = EncodeOptions::ber().indefinite_length(true);
    let out = enc(opts, |e| e.sequence(|e| e.sequence(|e| e.null())));
    assert_eq!(out, h("30 80 30 80 05 00 00 00 00 00"));
}

// X.690 9.1: CER uses the indefinite form for constructed encodings; 9.2:
// strings longer than 1000 octets are 1000-octet primitive fragments.
#[test]
fn cer_clause_9() {
    let out = enc(EncodeOptions::cer(), |e| e.sequence(|e| e.integer(5)));
    assert_eq!(out, h("30 80 02 01 05 00 00"));
    let data: Vec<u8> = (0..2500u32).map(|i| i as u8).collect();
    let out = enc(EncodeOptions::cer(), |e| e.octet_string(&data));
    let el = parse(&out, &DecodeOptions::cer()).unwrap();
    let lens: Vec<usize> = el
        .children()
        .iter()
        .map(|c| c.primitive_bytes().unwrap().len())
        .collect();
    assert_eq!(lens, [1000, 1000, 500]);
    assert_eq!(el.value(), Some(Value::OctetString(data.clone().into())));
    // Exactly 1000 octets stay primitive.
    let out = enc(EncodeOptions::cer(), |e| e.octet_string(&data[..1000]));
    assert_eq!(&out[..4], h("04 82 03 E8"));
    // BIT STRING fragments carry 999 bits octets plus the unused-bits octet.
    let bits = BitString::from_bits(&data[..1998], 1998 * 8 - 3).unwrap();
    let out = enc(EncodeOptions::cer(), |e| e.bit_string(&bits));
    let el = parse(&out, &DecodeOptions::cer()).unwrap();
    let firsts: Vec<(usize, u8)> = el
        .children()
        .iter()
        .map(|c| {
            let b = c.primitive_bytes().unwrap();
            (b.len(), b[0])
        })
        .collect();
    assert_eq!(firsts, [(1000, 0), (1000, 3)]);
    match el.value() {
        Some(Value::BitString(b)) => assert_eq!(b, bits),
        other => panic!("{other:?}"),
    }
}

#[test]
fn cer_decoder_rejects_non_canonical() {
    let cer = DecodeOptions::cer();
    // 9.1: definite length on a constructed encoding.
    assert!(is_err(
        &parse(&h("30 03 02 01 05"), &cer),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    // 9.1: non-minimal length octets on a primitive encoding.
    assert!(is_err(
        &parse(&h("04 81 01 AA"), &cer),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    // 9.2: a short string in the constructed form.
    assert!(is_err(
        &parse(&h("24 80 04 01 AA 00 00"), &cer),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    // 9.2: a primitive string over 1000 octets.
    let mut long = h("04 82 03 E9");
    long.extend(std::iter::repeat_n(0u8, 1001));
    assert!(is_err(
        &parse(&long, &cer),
        ErrorKind::NotCanonical,
        Some(0)
    ));
    assert!(parse(&long, &DecodeOptions::der()).is_ok());
    // 9.2: a non-final fragment that is not 1000 octets.
    let mut frag = h("24 80 04 82 03 E7");
    frag.extend(std::iter::repeat_n(0u8, 999));
    frag.extend(h("04 02 00 00 00 00"));
    assert!(is_err(
        &parse(&frag, &cer),
        ErrorKind::NotCanonical,
        Some(2)
    ));
    assert!(parse(&frag, &DecodeOptions::ber()).is_ok());
    // Clause 11 applies to CER too: BOOLEAN TRUE is FF (11.1).
    assert!(is_err(
        &parse(&h("01 01 01"), &cer),
        ErrorKind::NotCanonical,
        None
    ));
    // SET OF order (11.6), inside an indefinite-length SET.
    assert!(is_err(
        &parse(&h("31 80 02 01 05 02 01 01 00 00"), &cer),
        ErrorKind::NotCanonical,
        Some(5)
    ));
}

#[test]
fn encoder_validates_contents() {
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(is_err(
        &e.printable_string("a@b"),
        ErrorKind::InvalidInput,
        None
    ));
    // DER: unused bits must be zero (11.2.1).
    let b = BitString::new(vec![0xff], 3).unwrap();
    assert!(is_err(&e.bit_string(&b), ErrorKind::NotCanonical, None));
    // UTCTime must be Z with seconds under DER (11.8).
    let mut t = TimeFields::utc(2024, 1, 2, 3, 4, 5);
    e.utc_time(&t).unwrap();
    t.second = None;
    assert!(e.utc_time(&t).is_err());
    // Raw elements are checked against the rules.
    assert!(e.raw(&h("30 80 05 00 00 00")).is_err());
    assert!(e.raw(&h("05 00 05 00")).is_err());
    e.raw(&h("05 00")).unwrap();
    // Constructed universal primitives are refused.
    assert!(e.begin(Tag::INTEGER).is_err());
    assert!(e.finish().is_ok());
}

#[test]
fn streaming_output_for_cer() {
    // Under CER the bytes of a finished component reach the output before
    // the enclosing element ends.
    let mut e = Encoder::new(EncodeOptions::cer());
    e.begin(Tag::SEQUENCE).unwrap();
    e.integer(1).unwrap();
    assert_eq!(e.output_mut().as_slice(), h("30 80 02 01 01"));
    e.end().unwrap();
    assert_eq!(e.finish().unwrap(), h("30 80 02 01 01 00 00"));
    // Under DER nothing is written until the top-level element ends.
    let mut e = Encoder::new(EncodeOptions::der());
    e.begin(Tag::SEQUENCE).unwrap();
    e.integer(1).unwrap();
    assert!(e.output_mut().is_empty());
    e.end().unwrap();
    assert_eq!(e.finish().unwrap(), h("30 03 02 01 01"));
}

#[test]
fn depth_limit_and_misuse() {
    let mut e = Encoder::new(EncodeOptions::der().max_depth(2));
    e.begin(Tag::SEQUENCE).unwrap();
    e.begin(Tag::SEQUENCE).unwrap();
    assert!(is_err(&e.begin(Tag::SEQUENCE), ErrorKind::DepthLimit, None));
    let mut e = Encoder::new(EncodeOptions::der());
    e.begin(Tag::SEQUENCE).unwrap();
    assert!(e.finish().is_err());
    let mut e = Encoder::new(EncodeOptions::der());
    assert!(e.end().is_err());
}

#[test]
fn rules_presets() {
    assert_eq!(EncodeOptions::default().rules, Rules::Der);
    assert_eq!(Integer::from(5u8).as_bytes(), [5]);
}
