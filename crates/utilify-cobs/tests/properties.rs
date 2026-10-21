//! Property tests: round trips under every option combination, output
//! invariants, agreement with a literal transcription of the paper's
//! Listings 1 and 2, and "never panics" on arbitrary input.

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use proptest::prelude::*;
use utilify_cobs::{
    Options, Variant, decode_in_place, decode_into, decode_to_slice, decode_with, decoded_len,
    encode_into, encode_to_slice, encode_with, encoded_len, max_encoded_len,
};

fn all_options() -> Vec<Options> {
    let mut v = Vec::new();
    for variant in [Variant::Cobs, Variant::CobsR] {
        for delimiter in [false, true] {
            for phantom in [false, true] {
                for lenient in [false, true] {
                    v.push(
                        Options::STANDARD
                            .variant(variant)
                            .delimiter(delimiter)
                            .always_append_phantom(phantom)
                            .lenient(lenient),
                    );
                }
            }
        }
    }
    v
}

/// Bytes with a tunable share of zeros and long non-zero runs, so block
/// boundaries at 254 are exercised.
fn data() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..600),
        proptest::collection::vec(prop_oneof![9 => 1u8..=255, 1 => Just(0u8)], 0..1100),
        proptest::collection::vec(1u8..=255, 250..=520),
        proptest::collection::vec(prop_oneof![Just(0u8), Just(1u8), Just(0xFFu8)], 0..40),
    ]
}

/// Cheshire & Baker 1999, Appendix, Listing 1 (`StuffData`), transcribed.
fn listing1(input: &[u8]) -> Vec<u8> {
    let mut dst = vec![0u8];
    let mut code_ptr = 0usize;
    let mut code = 1u8;
    for &b in input {
        if b == 0 {
            dst[code_ptr] = code;
            code_ptr = dst.len();
            dst.push(0);
            code = 1;
        } else {
            dst.push(b);
            code += 1;
            if code == 0xFF {
                dst[code_ptr] = code;
                code_ptr = dst.len();
                dst.push(0);
                code = 1;
            }
        }
    }
    dst[code_ptr] = code;
    dst
}

/// Listing 2 (`UnStuffData`), transcribed, then the phantom zero removed.
/// Only for valid input.
fn listing2(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let code = input[i];
        i += 1;
        for _ in 1..code {
            out.push(input[i]);
            i += 1;
        }
        if code < 0xFF {
            out.push(0);
        }
    }
    // Remove the phantom zero, if the packet did not end with an 0xFF block.
    if out.last() == Some(&0) {
        out.pop();
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3000))]

    #[test]
    fn round_trip_all_options(raw in data()) {
        for o in all_options() {
            let enc = encode_with(&raw, &o);
            prop_assert_eq!(decode_with(&enc, &o).unwrap(), raw.clone(), "{:?}", o);
            let body = if o.has_delimiter() { &enc[..enc.len() - 1] } else { &enc[..] };
            prop_assert!(!body.contains(&0));
            if o.has_delimiter() {
                prop_assert_eq!(enc.last(), Some(&0));
            }
            prop_assert!(enc.len() <= max_encoded_len(raw.len(), &o));
            prop_assert_eq!(encoded_len(&raw, &o), enc.len());
            prop_assert_eq!(decoded_len(&enc, &o).unwrap(), raw.len());
            if o.get_variant() == Variant::Cobs {
                prop_assert!(enc.len() > raw.len());
            }

            let mut buf = vec![0xAAu8; max_encoded_len(raw.len(), &o)];
            let n = encode_to_slice(&raw, &mut buf, &o).unwrap();
            prop_assert_eq!(&buf[..n], &enc[..]);
            let mut exact = vec![0u8; enc.len()];
            prop_assert_eq!(encode_to_slice(&raw, &mut exact, &o).unwrap(), enc.len());
            let mut dbuf = vec![0u8; raw.len()];
            prop_assert_eq!(decode_to_slice(&enc, &mut dbuf, &o).unwrap(), raw.len());
            prop_assert_eq!(&dbuf, &raw);

            let mut in_place = enc.clone();
            let n = decode_in_place(&mut in_place, &o).unwrap();
            prop_assert_eq!(&in_place[..n], &raw[..]);

            #[cfg(feature = "bytes")]
            {
                let mut b = bytes::BytesMut::new();
                prop_assert_eq!(utilify_cobs::encode_to_buf(&raw, &mut b, &o).unwrap(), enc.len());
                prop_assert_eq!(&b[..], &enc[..]);
                let mut d = bytes::BytesMut::new();
                prop_assert_eq!(utilify_cobs::decode_to_buf(&enc, &mut d, &o).unwrap(), raw.len());
                prop_assert_eq!(&d[..], &raw[..]);
            }

            let mut v = vec![9u8];
            prop_assert_eq!(encode_into(&raw, &mut v, &o), enc.len());
            let mut w = vec![9u8];
            prop_assert_eq!(decode_into(&v[1..], &mut w, &o).unwrap(), raw.len());
            prop_assert_eq!(&w[1..], &raw[..]);
        }
    }

    #[test]
    fn standard_overhead_is_tight(raw in data()) {
        // At least one byte, at most one per 254 (§III.C, §IV.B).
        let enc = encode_with(&raw, &Options::STANDARD);
        let over = enc.len() - raw.len();
        prop_assert!(over >= 1 && over <= utilify_cobs::max_overhead(raw.len()));
        if !raw.contains(&0) {
            prop_assert_eq!(enc.len(), max_encoded_len(raw.len(), &Options::STANDARD));
        }
    }

    #[test]
    fn matches_paper_listings(raw in data()) {
        let listing = listing1(&raw);
        prop_assert_eq!(encode_with(&raw, &Options::PAPER_LISTING), listing.clone());
        prop_assert_eq!(decode_with(&listing, &Options::STANDARD).unwrap(), raw.clone());
        let std = encode_with(&raw, &Options::STANDARD);
        // The optimized form differs only by the dropped final 0x01.
        if std != listing {
            prop_assert_eq!(&listing[..listing.len() - 1], &std[..]);
            prop_assert_eq!(listing.last(), Some(&1));
        }
        prop_assert_eq!(listing2(&std), raw.clone());
        prop_assert_eq!(listing2(&listing), raw);
    }

    #[test]
    fn strict_decode_is_canonical(enc in proptest::collection::vec(any::<u8>(), 0..700)) {
        // Whenever the strict decoder accepts, re-encoding gives the input
        // back, or the input with the Listing 1 trailing 0x01.
        if let Ok(raw) = decode_with(&enc, &Options::STANDARD) {
            let re = encode_with(&raw, &Options::STANDARD);
            let re_listing = encode_with(&raw, &Options::PAPER_LISTING);
            prop_assert!(re == enc || re_listing == enc);
            // Lenient decoding agrees on valid input.
            prop_assert_eq!(decode_with(&enc, &Options::STANDARD.lenient(true)).unwrap(), raw);
        }
        // COBS/R decoders also accept the unreduced (plain COBS) form, since
        // the reduction is opportunistic.
        if let Ok(raw) = decode_with(&enc, &Options::COBS_R) {
            let forms = [
                Options::COBS_R,
                Options::COBS_R.always_append_phantom(true),
                Options::STANDARD,
                Options::PAPER_LISTING,
            ]
            .map(|o| encode_with(&raw, &o));
            prop_assert!(forms.contains(&enc));
        }
    }

    #[test]
    fn never_panics(enc in proptest::collection::vec(any::<u8>(), 0..1200), cap in 0usize..64) {
        for o in all_options() {
            let r = decode_with(&enc, &o);
            prop_assert_eq!(decoded_len(&enc, &o).ok(), r.as_ref().ok().map(Vec::len));
            let mut small = vec![0u8; cap];
            let s = decode_to_slice(&enc, &mut small, &o);
            if let (Ok(v), Ok(n)) = (&r, &s) {
                prop_assert_eq!(&small[..*n], &v[..]);
            }
            let _ = encode_to_slice(&enc, &mut small, &o);
            let mut in_place = enc.clone();
            match (decode_in_place(&mut in_place, &o), &r) {
                (Ok(n), Ok(v)) => prop_assert_eq!(&in_place[..n], &v[..]),
                (Err(a), Err(b)) => {
                    prop_assert_eq!(&a, b);
                    // Invalid input is left untouched.
                    prop_assert_eq!(&in_place, &enc);
                }
                (a, b) => prop_assert!(false, "{:?} vs {:?}", a, b),
            }
            #[cfg(feature = "bytes")]
            {
                let mut fixed = vec![0u8; cap];
                let mut dst = &mut fixed[..];
                let got = utilify_cobs::decode_to_buf(&enc, &mut dst, &o);
                if let (Ok(n), Ok(v)) = (&got, &r) {
                    prop_assert_eq!(&fixed[..*n], &v[..]);
                }
                let mut dst = &mut fixed[..];
                let _ = utilify_cobs::encode_to_buf(&enc, &mut dst, &o);
            }
            if let Err(e) = r {
                prop_assert!(!e.to_string().is_empty());
            }
        }
    }

    #[test]
    fn nonzero_input_decodes_leniently(enc in proptest::collection::vec(1u8..=255, 0..600)) {
        // Lenient decoding only rejects zero bytes.
        prop_assert!(decode_with(&enc, &Options::STANDARD.lenient(true)).is_ok());
    }
}
