//! The integer decoders never panic, agree with the byte decoder, and
//! round-trip; the integer encoders round-trip arbitrary values.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base62::{Alphabet, InvalidSymbols, LeadingZeros, Options};

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let alphabet = if selector & 1 == 0 {
        Alphabet::GMP
    } else {
        Alphabet::INVERTED
    };
    let zeros = if selector & 2 == 0 {
        LeadingZeros::Integer
    } else {
        LeadingZeros::FixedWidth
    };
    let skip = if selector & 4 == 0 {
        InvalidSymbols::Reject
    } else {
        InvalidSymbols::Skip
    };
    let opts = Options::new()
        .with_alphabet(alphabet.clone())
        .with_leading_zeros(zeros)
        .with_invalid_symbols(skip);
    if let Ok(v) = opts.decode_u128(rest) {
        assert_eq!(opts.decode_u128(&*opts.encode_u128(v)), Ok(v));
        let bytes = Options::new()
            .with_alphabet(alphabet)
            .with_leading_zeros(LeadingZeros::Integer)
            .with_invalid_symbols(skip)
            .decode(rest)
            .expect("integer text is byte text");
        let be = v.to_be_bytes();
        let first = be.iter().position(|&b| b != 0).unwrap_or(15);
        assert_eq!(bytes, &be[first..]);
    }
    if let Ok(v) = opts.decode_u64(rest) {
        if zeros == LeadingZeros::Integer {
            assert_eq!(opts.decode_u128(rest), Ok(u128::from(v)));
        }
        assert_eq!(opts.decode_u64(&*opts.encode_u64(v)), Ok(v));
    }
    let mut word = [0u8; 16];
    let n = rest.len().min(16);
    word[..n].copy_from_slice(&rest[..n]);
    let v = u128::from_le_bytes(word);
    assert_eq!(opts.decode_u128(&*opts.encode_u128(v)), Ok(v));
    let small = v as u64;
    assert_eq!(
        opts.decode_u64(opts.encode_u64(small).as_bytes()),
        Ok(small)
    );
});
