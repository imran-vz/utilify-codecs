//! Property tests: round trips, agreement between entry points, bounds and
//! "never panics".

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use proptest::prelude::*;
use utilify_base62::{Alphabet, ErrorKind, InvalidSymbols, LeadingZeros, Options};

fn alphabet() -> impl Strategy<Value = Alphabet> {
    prop_oneof![
        Just(Alphabet::GMP),
        Just(Alphabet::INVERTED),
        // A permutation of 62 symbols drawn from ASCII and beyond.
        Just(()).prop_perturb(|_, mut rng| {
            let mut pool: Vec<char> = Alphabet::GMP.symbols().to_vec();
            pool.extend(['é', '€', '中', '😀', '_', '~', '\u{85}', 'Ω']);
            for i in (1..pool.len()).rev() {
                let j = (rng.next_u32() as usize) % (i + 1);
                pool.swap(i, j);
            }
            Alphabet::new(&pool[..62].iter().collect::<String>()).expect("62 distinct symbols")
        }),
    ]
}

fn policy() -> impl Strategy<Value = LeadingZeros> {
    prop_oneof![
        Just(LeadingZeros::Preserve),
        Just(LeadingZeros::Integer),
        Just(LeadingZeros::FixedWidth),
    ]
}

fn options() -> impl Strategy<Value = Options> {
    (
        alphabet(),
        policy(),
        prop_oneof![Just(InvalidSymbols::Reject), Just(InvalidSymbols::Skip)],
    )
        .prop_map(|(a, z, s)| {
            Options::new()
                .with_alphabet(a)
                .with_leading_zeros(z)
                .with_invalid_symbols(s)
        })
}

/// Bytes with a good chance of leading zeros.
fn bytes() -> impl Strategy<Value = Vec<u8>> {
    (0usize..5, prop::collection::vec(any::<u8>(), 0..200)).prop_map(|(z, mut v)| {
        let mut out = vec![0; z];
        out.append(&mut v);
        out
    })
}

fn minimal(data: &[u8]) -> Vec<u8> {
    match data.iter().position(|&b| b != 0) {
        Some(i) => data[i..].to_vec(),
        None if data.is_empty() => Vec::new(),
        None => vec![0],
    }
}

proptest! {
    #[test]
    fn lossless_policies_round_trip(
        alphabet in alphabet(),
        fixed in any::<bool>(),
        data in bytes(),
    ) {
        let policy = if fixed { LeadingZeros::FixedWidth } else { LeadingZeros::Preserve };
        let opts = Options::new().with_alphabet(alphabet).with_leading_zeros(policy);
        let text = opts.encode(&data);
        prop_assert_eq!(opts.decode(&text).unwrap(), data);
    }

    #[test]
    fn integer_round_trips_the_value(alphabet in alphabet(), data in bytes()) {
        let opts = Options::new().with_alphabet(alphabet).with_leading_zeros(LeadingZeros::Integer);
        let text = opts.encode(&data);
        let back = opts.decode(&text).unwrap();
        prop_assert_eq!(&back, &minimal(&data));
        // Canonical text: re-encoding the decoded bytes gives the same text.
        prop_assert_eq!(opts.encode(&back), text);
    }

    #[test]
    fn entry_points_agree(opts in options(), data in bytes(), prefix in "[a-z]{0,3}") {
        let text = opts.encode(&data);
        prop_assert!(text.chars().all(|c| opts.alphabet().digit(c).is_some()));
        let mut appended = prefix.clone();
        opts.encode_into(&data, &mut appended);
        prop_assert_eq!(&appended[prefix.len()..], &text[..]);
        let mut fmt = String::new();
        opts.encode_to_fmt(&data, &mut fmt).unwrap();
        prop_assert_eq!(&fmt, &text);
        prop_assert_eq!(&opts.display(&data).to_string(), &text);
        let bound = opts.max_encoded_len(data.len()).unwrap();
        prop_assert!(text.len() <= bound);
        let mut buf = vec![0u8; bound];
        let n = opts.encode_to_slice(&data, &mut buf).unwrap();
        prop_assert_eq!(&buf[..n], text.as_bytes());
        // The limited encoders accept exactly the texts within the limit.
        let exact = opts.clone().with_max_input_len(text.len());
        prop_assert_eq!(exact.encode_to_slice(&data, &mut buf).unwrap(), text.len());
        if let Some(below) = text.len().checked_sub(1) {
            let e = opts.clone().with_max_input_len(below).encode_to_slice(&data, &mut buf);
            prop_assert_eq!(e.unwrap_err().kind(), ErrorKind::OutputTooLong { limit: below });
        }
        if opts.leading_zeros() == LeadingZeros::FixedWidth && opts.alphabet().is_ascii() {
            prop_assert_eq!(text.len(), bound);
        }

        let decoded = opts.decode(&text).unwrap();
        prop_assert!(decoded.len() <= opts.max_decoded_len(text.len()));
        let mut out = vec![7u8];
        prop_assert_eq!(opts.decode_into(&text, &mut out).unwrap(), decoded.len());
        prop_assert_eq!(&out[1..], &decoded[..]);
        let mut slice = vec![0u8; opts.max_decoded_len(text.len())];
        let n = opts.decode_to_slice(&text, &mut slice).unwrap();
        prop_assert_eq!(&slice[..n], &decoded[..]);
    }

    #[test]
    fn integers_round_trip(opts in options(), value in any::<u128>(), small in any::<u64>()) {
        let text = opts.encode_u128(value);
        prop_assert_eq!(opts.decode_u128(&*text).unwrap(), value);
        let text = opts.encode_u64(small);
        prop_assert_eq!(opts.decode_u64(&*text).unwrap(), small);
        // The integer forms agree with the byte forms of the big-endian value.
        let bytes = small.to_be_bytes();
        match opts.leading_zeros() {
            LeadingZeros::FixedWidth => prop_assert_eq!(text.as_str(), opts.encode(&bytes)),
            _ => prop_assert_eq!(
                text.as_str(),
                Options::new()
                    .with_alphabet(opts.alphabet().clone())
                    .with_leading_zeros(LeadingZeros::Integer)
                    .encode(&bytes)
            ),
        }
    }

    #[test]
    fn integer_decode_matches_bytes(opts in options(), text in "[0-9A-Za-z]{0,30}") {
        // Wherever both succeed, the integer and byte decoders agree.
        let integer = Options::new()
            .with_alphabet(opts.alphabet().clone())
            .with_leading_zeros(LeadingZeros::Integer)
            .with_invalid_symbols(opts.invalid_symbols());
        if let Ok(value) = integer.decode_u128(&text) {
            let bytes = integer.decode(&text).unwrap();
            prop_assert_eq!(bytes, minimal(&value.to_be_bytes()));
        }
    }

    #[test]
    fn fixed_width_sorts(a in prop::collection::vec(any::<u8>(), 12), b in prop::collection::vec(any::<u8>(), 12)) {
        let fixed = Options::FIXED_WIDTH;
        prop_assert_eq!(a.cmp(&b), fixed.encode(&a).cmp(&fixed.encode(&b)));
        let (x, y) = (u128::from_be_bytes([&a[..], &a[..4]].concat().try_into().unwrap()),
                      u128::from_be_bytes([&b[..], &b[..4]].concat().try_into().unwrap()));
        prop_assert_eq!(x.cmp(&y), fixed.encode_u128(x).cmp(&fixed.encode_u128(y)));
    }

    #[test]
    fn decode_never_panics(opts in options(), text in any::<String>()) {
        let result = opts.decode(&text);
        if opts.invalid_symbols() == InvalidSymbols::Skip
            && opts.leading_zeros() != LeadingZeros::FixedWidth
        {
            prop_assert!(result.is_ok());
        }
        let _ = opts.decode_u64(&text);
        let _ = opts.decode_u128(&text);
    }

    #[test]
    fn decode_never_panics_on_near_valid_text(
        opts in options(),
        text in "[0-9A-Za-z \n!é€]{0,80}",
    ) {
        if let Ok(bytes) = opts.decode(&text) {
            let again = opts.encode(&bytes);
            prop_assert_eq!(opts.decode(&again).unwrap(), bytes);
        }
        let _ = opts.decode_u64(&text);
    }

    #[test]
    fn decode_bytes_never_panics(opts in options(), data in prop::collection::vec(any::<u8>(), 0..200)) {
        let result = opts.decode(&data);
        match std::str::from_utf8(&data) {
            // Valid UTF-8 decodes exactly as the same text.
            Ok(text) => prop_assert_eq!(result, opts.decode(text)),
            Err(e) => {
                let e2 = result.unwrap_err();
                if opts.invalid_symbols() == InvalidSymbols::Skip {
                    prop_assert_eq!(e2.kind(), ErrorKind::InvalidUtf8);
                    prop_assert_eq!(e2.position(), Some(e.valid_up_to()));
                }
            }
        }
    }

    #[test]
    fn limit_is_enforced(opts in options(), limit in 0usize..40, text in "[0-9a-z]{0,60}") {
        let opts = opts.with_max_input_len(limit);
        if text.len() > limit {
            let e = opts.decode(&text).unwrap_err();
            prop_assert_eq!(e.kind(), ErrorKind::InputTooLong { limit });
            prop_assert_eq!(e.position(), Some(limit));
            prop_assert_eq!(opts.decode_u64(&text).unwrap_err().kind(), ErrorKind::InputTooLong { limit });
        }
    }

    #[test]
    fn alphabet_new_never_panics(s in any::<String>(), t in "[0-9A-Za-z+_.~\u{1F600}-\u{1F602} ]{60,64}") {
        let _ = Alphabet::new(&s);
        // Exactly 62 distinct characters build an alphabet with those
        // symbols in order; anything else is rejected.
        let chars: Vec<char> = t.chars().collect();
        let distinct = chars.iter().enumerate().all(|(i, c)| !chars[..i].contains(c));
        match Alphabet::new(&t) {
            Ok(a) => {
                prop_assert!(chars.len() == 62 && distinct);
                prop_assert_eq!(a.symbols().iter().collect::<String>(), t.clone());
                prop_assert_eq!(a.to_string(), t);
            }
            Err(_) => prop_assert!(chars.len() != 62 || !distinct),
        }
    }
}
