//! Property tests: round trips, agreement between every entry point, and
//! "never panics".
#![cfg(feature = "std")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

mod common;

use common::{stream_decode, stream_encode};
use proptest::prelude::*;
use utilify_base45::{
    Alphabet, ErrorKind, NonAlphabet, Options, decode, decoded_len_estimate, encode, encoded_len,
};

fn any_alphabet() -> impl Strategy<Value = Alphabet> {
    let chars = prop_oneof![any::<char>(), proptest::char::range(' ', '~')];
    prop::collection::vec(chars, 45..=200).prop_filter_map("too few distinct", |v| {
        let mut seen = std::collections::HashSet::new();
        let s: String = v.into_iter().filter(|c| seen.insert(*c)).take(45).collect();
        Alphabet::new(&s).ok()
    })
}

fn any_options() -> impl Strategy<Value = Options> {
    (
        prop_oneof![Just(Alphabet::RFC9285), any_alphabet()],
        prop_oneof![Just(NonAlphabet::Reject), Just(NonAlphabet::Skip)],
    )
        .prop_map(|(a, n)| Options::rfc9285().with_alphabet(a).with_non_alphabet(n))
}

/// Input that is mostly Base45-like text with some noise.
fn texty() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..200),
        "[0-9A-Z $%*+./:\\-a-z\\n日é😀]{0,80}".prop_map(String::into_bytes),
    ]
}

proptest! {
    #[test]
    fn round_trip_rfc(data in prop::collection::vec(any::<u8>(), 0..300)) {
        let e = encode(&data);
        prop_assert_eq!(Some(e.len()), encoded_len(data.len()));
        prop_assert!(e.chars().all(|c| Alphabet::RFC9285.value_of(c).is_some()));
        prop_assert_eq!(decoded_len_estimate(e.len()), data.len());
        prop_assert_eq!(decode(&e).unwrap(), data);
    }

    #[test]
    fn round_trip_custom(data in prop::collection::vec(any::<u8>(), 0..100), opts in any_options()) {
        let e = opts.encode(&data);
        prop_assert_eq!(Some(e.chars().count()), encoded_len(data.len()));
        prop_assert_eq!(Some(e.len()), opts.encoded_byte_len(&data));
        prop_assert_eq!(opts.decode(&e).unwrap(), data);
    }

    #[test]
    fn encoders_agree(data in prop::collection::vec(any::<u8>(), 0..3000), opts in any_options(), chunk in 1usize..64) {
        let e = opts.encode(&data);
        prop_assert_eq!(stream_encode(&data, &opts, chunk), e.as_bytes());
        let mut buf = vec![0u8; e.len()];
        prop_assert_eq!(opts.encode_to_slice(&data, &mut buf), Ok(e.len()));
        prop_assert_eq!(&buf[..], e.as_bytes());
        prop_assert_eq!(opts.display(&data).to_string(), e);
    }

    #[test]
    fn decoders_agree(input in texty(), opts in any_options(), chunk in 1usize..40) {
        let v = opts.decode(&input);
        prop_assert_eq!(stream_decode(&input, &opts, chunk), v.clone());
        let mut buf = vec![0u8; decoded_len_estimate(input.len())];
        let s = opts.decode_to_slice(&input, &mut buf).map(|n| buf[..n].to_vec());
        prop_assert_eq!(s, v);
    }

    #[test]
    fn decode_to_short_slice(input in texty(), opts in any_options(), len in 0usize..100) {
        let full = opts.decode(&input);
        let mut buf = vec![0u8; len];
        match opts.decode_to_slice(&input, &mut buf) {
            Ok(n) => prop_assert_eq!(Ok(&buf[..n]), full.as_deref()),
            Err(e) if e.kind() == ErrorKind::OutputTooSmall => {
                prop_assert!(full.map_or(true, |f| f.len() > len));
            }
            Err(e) => prop_assert_eq!(Err(e), full),
        }
    }

    #[test]
    fn skip_ignores_noise(data in prop::collection::vec(any::<u8>(), 0..60), noise in prop::collection::vec((any::<usize>(), "[a-z\\n\\t~#é日]"), 0..8)) {
        let mut s = encode(&data);
        for (at, n) in noise {
            let mut at = at % (s.len() + 1);
            while !s.is_char_boundary(at) { at -= 1; }
            s.insert_str(at, &n);
        }
        let opts = Options::rfc9285().with_non_alphabet(NonAlphabet::Skip);
        prop_assert_eq!(opts.decode(&s).unwrap(), data.clone());
        prop_assert_eq!(stream_decode(s.as_bytes(), &opts, 1).unwrap(), data);
    }

    #[test]
    fn decode_never_panics(input in prop::collection::vec(any::<u8>(), 0..200), opts in any_options()) {
        match opts.decode(&input) {
            Ok(v) => prop_assert!(v.len() <= decoded_len_estimate(input.len())),
            Err(e) => {
                prop_assert!(e.position() < input.len().max(1));
                let _ = e.to_string();
            }
        }
    }

    #[test]
    fn strict_rejects_exactly_bad_tails(input in "[0-9A-Z $%*+./:\\-]{0,40}") {
        let n = input.len();
        match decode(&input) {
            Ok(v) => {
                prop_assert_ne!(n % 3, 1);
                prop_assert_eq!(encode(&v), input);
            }
            Err(e) => match e.kind() {
                ErrorKind::DanglingSymbol => prop_assert_eq!(e.position(), n - 1),
                ErrorKind::PairOutOfRange { value } => {
                    prop_assert_eq!(e.position(), n - 2);
                    prop_assert!(value > 255);
                }
                ErrorKind::TripletOutOfRange { value } => {
                    prop_assert_eq!(e.position() % 3, 0);
                    prop_assert!(value > 65535);
                }
                k => prop_assert!(false, "unexpected {k:?}"),
            },
        }
    }
}
