//! Decoding arbitrary bytes never panics, under every option combination;
//! whatever decodes re-encodes to text that decodes to the same bytes; the
//! `_into` / `_to_slice` variants agree with `decode`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base62::{Alphabet, ErrorKind, InvalidSymbols, LeadingZeros, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let alphabet = if selector & 1 == 0 {
        Alphabet::GMP
    } else {
        Alphabet::INVERTED
    };
    let zeros = match (selector >> 1) % 3 {
        0 => LeadingZeros::Preserve,
        1 => LeadingZeros::Integer,
        _ => LeadingZeros::FixedWidth,
    };
    let skip = if selector & 0x10 == 0 {
        InvalidSymbols::Reject
    } else {
        InvalidSymbols::Skip
    };
    let limit = if selector & 0x20 == 0 {
        usize::MAX
    } else {
        usize::from(selector >> 6) * 8
    };
    let opts = Options::new()
        .with_alphabet(alphabet)
        .with_leading_zeros(zeros)
        .with_invalid_symbols(skip)
        .with_max_input_len(limit);
    let result = opts.decode(rest);
    let mut appended = vec![1, 2];
    match opts.decode_into(rest, &mut appended) {
        Ok(n) => assert_eq!(
            Some(&appended[2..]),
            result.as_deref().ok().filter(|r| r.len() == n)
        ),
        Err(e) => {
            assert_eq!(appended, [1, 2]);
            assert_eq!(Err(e), result);
        }
    }
    match result {
        Ok(bytes) => {
            assert!(bytes.len() <= opts.max_decoded_len(rest.len()));
            let mut buf = vec![0; opts.max_decoded_len(rest.len())];
            let n = opts.decode_to_slice(rest, &mut buf).expect("fits");
            assert_eq!(buf[..n], bytes[..]);
            let again = opts.encode(&bytes);
            let back = opts.with_max_input_len(usize::MAX).decode(&again);
            assert_eq!(back.ok(), Some(bytes));
        }
        Err(e) => match e.kind() {
            ErrorKind::InvalidUtf8 => {
                assert_eq!(
                    std::str::from_utf8(rest).map_err(|e| e.valid_up_to()),
                    Err(e.position().unwrap_or(usize::MAX))
                );
            }
            ErrorKind::InvalidSymbol(_) => assert_eq!(skip, InvalidSymbols::Reject),
            ErrorKind::InputTooLong { limit: l } => {
                assert_eq!(l, limit);
                assert!(rest.len() > limit);
            }
            ErrorKind::InvalidLength { .. } | ErrorKind::Overflow => {
                assert_eq!(zeros, LeadingZeros::FixedWidth);
            }
            other => panic!("unexpected error {other:?}"),
        },
    }
});
