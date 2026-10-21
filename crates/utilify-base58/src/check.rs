//! Base58Check: Base58 of `payload || checksum`, where the checksum is the
//! first four bytes of SHA-256(SHA-256(payload)) (Bitcoin wiki, "Base58Check
//! encoding"; Bitcoin Core `src/base58.h`, `EncodeBase58Check` /
//! `DecodeBase58Check`). The payload, including any version prefix, is
//! opaque to this crate.

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

use sha2::{Digest, Sha256};

use crate::Alphabet;
use crate::error::{DecodeError, DecodeErrorKind, EncodeError};

/// Length of the Base58Check checksum in bytes.
pub const CHECKSUM_LEN: usize = 4;

fn checksum(payload: &[u8]) -> [u8; CHECKSUM_LEN] {
    let hash = Sha256::digest(Sha256::digest(payload));
    [hash[0], hash[1], hash[2], hash[3]]
}

/// Splits decoded bytes into the payload length, or reports why the
/// checksum is missing or wrong.
fn verify(decoded: &[u8]) -> Result<usize, DecodeError> {
    let Some(payload_len) = decoded.len().checked_sub(CHECKSUM_LEN) else {
        return Err(DecodeError::unpositioned(
            DecodeErrorKind::MissingChecksum { len: decoded.len() },
        ));
    };
    let (payload, tail) = decoded.split_at(payload_len);
    let expected = checksum(payload);
    let found = [tail[0], tail[1], tail[2], tail[3]];
    if expected == found {
        Ok(payload_len)
    } else {
        Err(DecodeError::unpositioned(
            DecodeErrorKind::ChecksumMismatch { expected, found },
        ))
    }
}

impl Alphabet {
    /// An upper bound on the UTF-8 length of the Base58Check encoding of a
    /// `len`-byte payload.
    #[must_use]
    pub const fn max_encoded_check_len(&self, len: usize) -> usize {
        self.max_encoded_len(len.saturating_add(CHECKSUM_LEN))
    }

    /// Base58Check-encodes `payload` into the caller's buffer `out`, with
    /// the allocation behaviour of [`encode_to_slice`](Self::encode_to_slice)
    /// (none up to 256 bytes of payload and checksum, or without `alloc`);
    /// size `out` with
    /// [`max_encoded_check_len`](Self::max_encoded_check_len).
    pub fn encode_check_to_slice(
        &self,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<usize, EncodeError> {
        self.encode_parts_to_slice(&[payload, &checksum(payload)], out)
    }

    /// Decodes Base58Check text into the caller's buffer `out`, with the
    /// allocation behaviour of [`decode_to_slice`](Self::decode_to_slice),
    /// and returns
    /// the payload length: `out[..n]` is the payload. `out` needs room for
    /// the payload and the 4-byte checksum (the input length always
    /// suffices). On error the contents of `out` are unspecified.
    pub fn decode_check_to_slice(
        &self,
        input: impl AsRef<[u8]>,
        out: &mut [u8],
    ) -> Result<usize, DecodeError> {
        let n = self.decode_to_slice(input, out)?;
        verify(&out[..n])
    }
}

#[cfg(feature = "alloc")]
impl Alphabet {
    /// Base58Check-encodes `payload` (version bytes included).
    ///
    /// ```
    /// use utilify_base58::Alphabet;
    ///
    /// // XRP Ledger ACCOUNT_ZERO: version 0x00 and a 20-byte zero account ID.
    /// assert_eq!(Alphabet::RIPPLE.encode_check(&[0; 21]), "rrrrrrrrrrrrrrrrrrrrrhoLvTp");
    /// ```
    #[must_use]
    pub fn encode_check(&self, payload: &[u8]) -> String {
        let mut out = String::new();
        self.encode_check_into(payload, &mut out);
        out
    }

    /// Appends the Base58Check encoding of `payload` to `out` and returns the
    /// number of bytes appended.
    pub fn encode_check_into(&self, payload: &[u8], out: &mut String) -> usize {
        self.encode_parts_into(&[payload, &checksum(payload)], out)
    }

    /// Decodes Base58Check text and returns the payload (version bytes
    /// included) after verifying the checksum.
    ///
    /// ```
    /// use utilify_base58::{Alphabet, DecodeErrorKind};
    ///
    /// let payload = Alphabet::RIPPLE.decode_check("rrrrrrrrrrrrrrrrrrrrrhoLvTp")?;
    /// assert_eq!(payload, [0; 21]);
    /// let err = Alphabet::RIPPLE.decode_check("rrrrrrrrrrrrrrrrrrrrrhoLvTr").unwrap_err();
    /// assert!(matches!(err.kind(), DecodeErrorKind::ChecksumMismatch { .. }));
    /// # Ok::<(), utilify_base58::DecodeError>(())
    /// ```
    pub fn decode_check(&self, input: impl AsRef<[u8]>) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::new();
        self.decode_check_into(input, &mut out)?;
        Ok(out)
    }

    /// Appends the verified payload of Base58Check text to `out` and returns
    /// its length. On error `out` is left unchanged.
    pub fn decode_check_into(
        &self,
        input: impl AsRef<[u8]>,
        out: &mut Vec<u8>,
    ) -> Result<usize, DecodeError> {
        let start = out.len();
        self.decode_into(input, out)?;
        match verify(&out[start..]) {
            Ok(n) => {
                out.truncate(start + n);
                Ok(n)
            }
            Err(e) => {
                out.truncate(start);
                Err(e)
            }
        }
    }
}
