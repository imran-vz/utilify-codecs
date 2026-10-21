#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;

mod alphabet;
mod display;
mod engine;
mod error;
#[cfg(feature = "std")]
mod io;
mod options;
mod slice;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

pub use alphabet::{ALPHABET, EMPTY_MARKER};
pub use display::Base92Display;
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{DecoderReader, EncoderWriter};
pub use options::Options;
#[cfg(feature = "alloc")]
pub use slice::{decode, decode_into, decode_with, encode, encode_into, encode_with};
pub use slice::{decode_to_slice, encode_to_slice, encoded_len, max_decoded_len};

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::engine::{bytes_for_chars, tail_len};
    use super::*;

    /// Reference values computed in `u128`, where nothing overflows.
    fn decoded_ref(len: usize) -> u128 {
        let len = len as u128;
        (len / 16) * 13 + (13 * ((len % 16) / 2) + 6 * (len % 2)) / 8
    }

    fn encoded_ref(n: usize) -> u128 {
        let n = n as u128;
        let bits = 8 * (n % 13);
        let rem = bits % 13;
        16 * (n / 13)
            + 2 * (bits / 13)
            + match rem {
                0 => 0,
                1..=6 => 1,
                _ => 2,
            }
    }

    /// Lengths around every power of two, a few points where naive
    /// multiplication overflows a 32-bit `usize`, and the top of `usize`.
    fn interesting_lengths() -> Vec<usize> {
        let mut v = vec![0, 1, 2, 613_566_756, 613_566_757, 613_566_758];
        for shift in 0..usize::BITS {
            let p = 1usize << shift;
            v.extend([p - 1, p, p.wrapping_add(1)]);
        }
        for d in 0..64 {
            v.push(usize::MAX - d);
            v.push(usize::MAX / 7 - 32 + d);
            v.push(usize::MAX / 16 * 13 - d);
        }
        v
    }

    #[test]
    fn decoded_len_does_not_overflow() {
        for len in interesting_lengths() {
            assert_eq!(max_decoded_len(len) as u128, decoded_ref(len), "len {len}");
        }
        assert_eq!(
            u128::from(bytes_for_chars(u64::MAX)),
            (u128::from(u64::MAX) / 16) * 13 + (13 * 7 + 6) / 8
        );
    }

    #[test]
    fn encoded_len_matches_wide_arithmetic() {
        for n in interesting_lengths() {
            let want = encoded_ref(n);
            let got = encoded_len(n, Options::SPEC.empty_marker(false));
            if want <= usize::MAX as u128 {
                assert_eq!(got.map(|g| g as u128), Some(want), "n {n}");
            } else {
                assert_eq!(got, None, "n {n}");
            }
        }
        assert_eq!(encoded_len(0, Options::SPEC), Some(1));
        for m in 0..13 {
            assert!(tail_len(m) < 16);
        }
    }

    #[test]
    fn public_types_are_send_sync() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Error>();
        check::<Options>();
        check::<Base92Display<'static>>();
        check::<EncoderWriter<Vec<u8>>>();
        check::<DecoderReader<&'static [u8]>>();
    }
}
