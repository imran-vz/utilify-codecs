//! The `_to_slice` API, which is all a `default-features = false`
//! (`no_std`, no `alloc`) build offers; in that build it never allocates.
//!
//! `cargo run --example no_alloc -p utilify-base58 --no-default-features`

use utilify_base58::{Alphabet, DecodeErrorKind};

fn main() {
    let a = Alphabet::BITCOIN;
    let key = [0u8, 0x28, 0x7f, 0xb4, 0xcd];

    let mut text = [0u8; 16];
    let n = a
        .encode_to_slice(&key, &mut text)
        .expect("16 >= max_encoded_len(5)");
    let text = &text[..n];
    println!("{}", core::str::from_utf8(text).expect("ASCII alphabet"));

    let mut bytes = [0u8; 16];
    let m = a.decode_to_slice(text, &mut bytes).expect("valid");
    assert_eq!(&bytes[..m], key);

    // Errors carry the position.
    match a.decode_to_slice("12O4", &mut bytes) {
        Err(e) if e.kind() == DecodeErrorKind::InvalidCharacter { character: 'O' } => {
            println!("'O' rejected at byte {:?}", e.byte_offset());
        }
        other => println!("unexpected: {other:?}"),
    }
}
