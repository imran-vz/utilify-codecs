//! Building alphabets from arbitrary strings never panics; every alphabet
//! that builds round-trips data and decodes arbitrary bytes without
//! panicking.
//!
//! Input layout: `[selector, alphabet bytes…, payload…]`.
//! - Even selector: the first 62 characters of the (lossily decoded) rest
//!   are passed to `Alphabet::new`, which rejects them if they repeat a
//!   character or are fewer than 62; the remainder is the payload.
//! - Odd selector: the next 62 bytes drive a shuffle of a fixed pool of 70
//!   distinct symbols (ASCII and non-ASCII), so construction must succeed;
//!   the remainder is the payload.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base62::{Alphabet, ErrorKind, LeadingZeros, Options};

const EXTRA: [char; 8] = ['é', '€', '中', '😀', '_', '~', '\u{85}', 'Ω'];

fn check(alphabet: Alphabet, payload: &[u8]) {
    for zeros in [
        LeadingZeros::Preserve,
        LeadingZeros::Integer,
        LeadingZeros::FixedWidth,
    ] {
        let opts = Options::new()
            .with_alphabet(alphabet.clone())
            .with_leading_zeros(zeros);
        let encoded = opts.encode(payload);
        assert!(encoded.chars().all(|c| alphabet.digit(c).is_some()));
        let back = opts.decode(&encoded).expect("encoder output decodes");
        if zeros == LeadingZeros::Integer {
            assert_eq!(opts.encode(&back), encoded);
        } else {
            assert_eq!(back, payload);
        }
        let _ = opts.decode(payload);
        let v = opts.encode_u64(payload.len() as u64 * 0x0123_4567_89ab);
        assert_eq!(
            opts.decode_u64(&*v),
            Ok(payload.len() as u64 * 0x0123_4567_89ab)
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    if selector & 1 == 0 {
        let text = String::from_utf8_lossy(rest);
        let split = text.char_indices().nth(62).map_or(text.len(), |(i, _)| i);
        let (spec, payload) = text.split_at(split);
        match Alphabet::new(spec) {
            Ok(alphabet) => {
                assert_eq!(alphabet.to_string(), spec);
                check(alphabet, payload.as_bytes());
            }
            Err(e) => match e.kind() {
                ErrorKind::AlphabetLength { len } => assert!(len < 62),
                ErrorKind::DuplicateSymbol(_) => {}
                other => panic!("unexpected error {other:?}"),
            },
        }
        if let Ok(bytes) = <&[u8; 62]>::try_from(&rest[..rest.len().min(62)]) {
            let _ = Alphabet::from_ascii(bytes);
        }
    } else {
        let (shuffle, payload) = rest.split_at(rest.len().min(62));
        let mut pool: Vec<char> = Alphabet::GMP.symbols().to_vec();
        pool.extend(EXTRA);
        for (i, &b) in shuffle.iter().enumerate() {
            let j = usize::from(b) % pool.len();
            pool.swap(i, j);
        }
        let spec: String = pool[..62].iter().collect();
        let alphabet = Alphabet::new(&spec).expect("62 distinct symbols");
        check(alphabet, payload);
    }
});
