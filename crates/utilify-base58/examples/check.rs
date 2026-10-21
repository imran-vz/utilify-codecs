//! Base58Check: Bitcoin addresses and XRP Ledger accounts.
//!
//! `cargo run --example check -p utilify-base58 --features check`

use utilify_base58::{Alphabet, DecodeErrorKind};

fn main() {
    let address = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
    let payload = utilify_base58::decode_check(address).expect("valid address");
    println!(
        "version {:#04x}, hash160 {:02x?}",
        payload[0],
        &payload[1..]
    );

    // One wrong character is caught by the checksum.
    let typo = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNb";
    match utilify_base58::decode_check(typo).map_err(|e| e.kind()) {
        Err(DecodeErrorKind::ChecksumMismatch { expected, found }) => {
            println!("checksum mismatch: expected {expected:02x?}, found {found:02x?}");
        }
        other => println!("unexpected: {other:?}"),
    }

    // Into a caller buffer (no allocation for a payload this short), in the
    // Ripple alphabet.
    let mut buf = [0u8; 64];
    let n = Alphabet::RIPPLE
        .encode_check_to_slice(&[0; 21], &mut buf)
        .expect("buffer is large enough");
    println!(
        "ACCOUNT_ZERO = {}",
        core::str::from_utf8(&buf[..n]).expect("ASCII")
    );
}
