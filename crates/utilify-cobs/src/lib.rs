// The README's examples use `Vec` and `std::io`, so it is the crate
// documentation when `std` is on (always on docs.rs); without `std` a short
// summary stands in, and every doc link stays valid in each configuration.
#![cfg_attr(feature = "std", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "std"),
    doc = "Consistent Overhead Byte Stuffing (COBS, Cheshire & Baker 1999) and COBS/R.\n\n\
           This build has no `std`: see [`encode_to_slice`], [`decode_to_slice`], \
           [`decode_in_place`], [`max_encoded_len`], [`Encoder`], [`Decoder`] and \
           [`FrameDecoder`]. Enable the `std` feature for the full documentation.\n\n\
           ```\n\
           use utilify_cobs::{FrameDecoder, Options, decode_in_place};\n\
           let mut frame = *b\"\\x03\\x11\\x22\\x02\\x33\";\n\
           let n = decode_in_place(&mut frame, &Options::STANDARD).unwrap();\n\
           assert_eq!(&frame[..n], b\"\\x11\\x22\\x00\\x33\");\n\
           let mut rx = FrameDecoder::new([0u8; 8], Options::STANDARD);\n\
           for &b in b\"\\x02z\" { assert!(rx.push(b).unwrap().is_none()); }\n\
           assert_eq!(rx.push(0).unwrap(), Some(&b\"z\"[..]));\n\
           ```"
)]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod decoder;
mod encoder;
mod error;
mod options;
mod slice;

#[cfg(feature = "tokio-util")]
mod codec;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "std")]
mod stream;

#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

pub use decoder::{Decoder, Event, FrameDecoder};
pub use encoder::Encoder;
pub use error::{Error, ErrorKind, Result};
pub use options::{DEFAULT_MAX_FRAME_LEN, Options, Variant};
pub use slice::{
    decode_in_place, decode_to_slice, decoded_len, encode_to_slice, encoded_len, max_decoded_len,
    max_encoded_len, max_overhead,
};

#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
pub use slice::{decode, decode_into, decode_with, encode, encode_into, encode_with};

#[cfg(feature = "bytes")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytes")))]
pub use slice::{decode_to_buf, encode_to_buf};

#[cfg(feature = "tokio-util")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio-util")))]
pub use codec::CobsCodec;

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use io::{FrameReader, FrameWriter};

#[cfg(test)]
mod tests {
    extern crate alloc;
    use alloc::string::ToString;

    use super::*;

    #[test]
    fn display_messages() {
        let e = Error::at(
            ErrorKind::Truncated {
                code: 5,
                available: 1,
            },
            3,
        );
        assert_eq!(
            e.to_string(),
            "COBS code 0x05 needs 4 data bytes but only 1 remain at offset 3"
        );
        assert_eq!(
            Error::at(ErrorKind::ZeroByte, 7).to_string(),
            "zero byte in COBS data at offset 7"
        );
    }

    /// Review finding: a `Truncated` with `code: 0` (never produced by the
    /// decoder) must format without panicking.
    #[test]
    fn display_truncated_code_zero_does_not_panic() {
        let e = Error::at(
            ErrorKind::Truncated {
                code: 0,
                available: 0,
            },
            0,
        );
        assert_eq!(
            e.to_string(),
            "COBS code 0x00 needs 0 data bytes but only 0 remain at offset 0"
        );
    }
}
