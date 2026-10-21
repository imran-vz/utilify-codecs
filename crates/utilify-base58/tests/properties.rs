//! Property tests: round trips and "never panics" on arbitrary input.
#![cfg(feature = "std")]

use proptest::prelude::*;
use utilify_base58::Alphabet;

/// 58 distinct characters drawn from a mixed pool (ASCII, BMP, astral).
fn alphabet() -> impl Strategy<Value = Alphabet> {
    let pool: Vec<char> = ('!'..='~')
        .chain('α'..='ω')
        .chain('一'..='丿')
        .chain('😀'..='🙏')
        .collect();
    Just(pool)
        .prop_shuffle()
        .prop_map(|p| Alphabet::from_chars(&p[..58]).expect("distinct"))
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    (0usize..6, proptest::collection::vec(any::<u8>(), 0..200)).prop_map(|(zeros, rest)| {
        let mut v = vec![0; zeros];
        v.extend(rest);
        v
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn bitcoin_round_trip(data in bytes()) {
        let text = utilify_base58::encode(&data);
        prop_assert_eq!(utilify_base58::decode(&text), Ok(data.clone()));
        // Leading zero bytes map one-to-one to leading '1's.
        let zeros = data.iter().take_while(|&&b| b == 0).count();
        prop_assert_eq!(text.chars().take_while(|&c| c == '1').count(), zeros);
    }

    #[test]
    fn custom_alphabet_round_trip(a in alphabet(), data in bytes()) {
        let text = a.encode(&data);
        prop_assert!(text.chars().all(|c| a.digit(c).is_some()));
        prop_assert_eq!(a.decode(&text), Ok(data));
    }

    #[test]
    fn decode_never_panics(a in alphabet(), input in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = a.decode(&input);
        let _ = utilify_base58::decode(&input);
    }

    #[test]
    fn decode_string_never_panics(input in ".{0,100}") {
        if let Err(e) = utilify_base58::decode(&input) {
            let _ = e.to_string();
        }
    }

    #[test]
    fn decode_then_encode_is_canonical(a in alphabet(), digits in proptest::collection::vec(0u8..58, 0..120)) {
        // Every symbol string is valid and re-encodes to itself.
        let text: String = digits.iter().map(|&d| a.symbols()[usize::from(d)]).collect();
        let bytes = a.decode(&text).expect("all symbols valid");
        prop_assert_eq!(a.encode(&bytes), text);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn slice_apis_match_allocating_apis(
        a in alphabet(),
        zeros in 0usize..6,
        rest in proptest::collection::vec(any::<u8>(), 0..320),
        slack in 0usize..3,
    ) {
        let mut data = vec![0; zeros];
        data.extend(rest);
        let text = a.encode(&data);
        // Exact size and a little more succeed; one less fails.
        let mut buf = vec![0u8; text.len() + slack];
        prop_assert_eq!(a.encode_to_slice(&data, &mut buf), Ok(text.len()));
        prop_assert_eq!(&buf[..text.len()], text.as_bytes());
        if !text.is_empty() {
            let mut short = vec![0u8; text.len() - 1];
            prop_assert!(a.encode_to_slice(&data, &mut short).is_err());
        }
        let mut out = vec![0u8; data.len() + slack];
        prop_assert_eq!(a.decode_to_slice(&text, &mut out), Ok(data.len()));
        prop_assert_eq!(&out[..data.len()], &data[..]);
        if !data.is_empty() {
            let mut short = vec![0u8; data.len() - 1];
            prop_assert!(a.decode_to_slice(&text, &mut short).is_err());
        }
    }

    #[test]
    fn decode_to_slice_never_panics(
        a in alphabet(),
        input in proptest::collection::vec(any::<u8>(), 0..300),
        size in 0usize..400,
    ) {
        let mut buf = vec![0u8; size];
        let r = a.decode_to_slice(&input, &mut buf);
        let full = a.decode(&input);
        match (r, full) {
            (Ok(n), Ok(v)) => prop_assert_eq!(&buf[..n], &v[..]),
            (Err(e), Err(f)) => prop_assert_eq!(e, f),
            (Err(e), Ok(v)) => {
                prop_assert_eq!(e.kind(), utilify_base58::DecodeErrorKind::BufferTooSmall);
                prop_assert!(v.len() > size);
            }
            (Ok(_), Err(f)) => prop_assert!(false, "slice accepted what decode rejected: {f}"),
        }
    }
}
