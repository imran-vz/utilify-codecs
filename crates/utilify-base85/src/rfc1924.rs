//! RFC 1924, "A Compact Representation of IPv6 Addresses": a 128-bit address
//! as exactly 20 base-85 digits, most significant first (§4, §5), in the
//! alphabet of §4.2 ([`Alphabet::RFC1924`]).
//!
//! ```
//! use core::net::Ipv6Addr;
//! use utilify_base85::rfc1924;
//! let addr: Ipv6Addr = "1080::8:800:200C:417A".parse().unwrap();
//! assert_eq!(&rfc1924::encode_to_array(addr), b"4)+k&C#VzJ4br>0wv%Yp"); // RFC 1924 §5
//! assert_eq!(rfc1924::decode("4)+k&C#VzJ4br>0wv%Yp")?, addr);
//! # Ok::<(), utilify_base85::Error>(())
//! ```

use core::net::Ipv6Addr;

use crate::{Alphabet, Error, ErrorKind, Result};

/// The length of an encoded address.
pub const ENCODED_LEN: usize = 20;

/// Encodes an address as 20 symbols (leading zeros are kept, §6).
#[must_use]
pub fn encode_to_array(addr: Ipv6Addr) -> [u8; ENCODED_LEN] {
    let mut v = u128::from(addr);
    let mut digits = [0u8; ENCODED_LEN];
    for d in digits.iter_mut().rev() {
        *d = Alphabet::RFC1924.symbol((v % 85) as u32);
        v /= 85;
    }
    digits
}

/// Encodes an address as a 20-character string (leading zeros are kept,
/// §6).
///
/// ```
/// use core::net::Ipv6Addr;
/// assert_eq!(utilify_base85::rfc1924::encode(Ipv6Addr::UNSPECIFIED), "00000000000000000000");
/// ```
#[cfg(feature = "alloc")]
#[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
#[must_use]
pub fn encode(addr: Ipv6Addr) -> alloc::string::String {
    encode_to_array(addr)
        .iter()
        .map(|&b| char::from(b))
        .collect()
}

/// Decodes exactly 20 symbols into an address. Values of 2^128 and above
/// (85^20 > 2^128, §4.1) are rejected with [`ErrorKind::Overflow`] at
/// position 0.
pub fn decode(input: impl AsRef<[u8]>) -> Result<Ipv6Addr> {
    let input = input.as_ref();
    if input.len() != ENCODED_LEN {
        return Err(Error::bare(ErrorKind::InvalidAddressLength {
            len: input.len(),
        }));
    }
    let mut v: u128 = 0;
    for (position, &byte) in input.iter().enumerate() {
        let d = Alphabet::RFC1924
            .value(byte)
            .ok_or(Error::at(ErrorKind::InvalidByte { byte }, position as u64))?;
        v = v
            .checked_mul(85)
            .and_then(|v| v.checked_add(u128::from(d)))
            .ok_or(Error::at(ErrorKind::Overflow, 0))?;
    }
    Ok(Ipv6Addr::from(v))
}
