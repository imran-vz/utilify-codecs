//! Short identifiers: integers and fixed-width, sortable byte IDs.
//!
//! `cargo run -p utilify-base62 --example short_ids`

use utilify_base62::{Alphabet, Options};

fn main() -> Result<(), utilify_base62::Error> {
    // A database row id as a compact token (no allocation).
    let token = utilify_base62::encode_u64(1_234_567_890);
    println!("row 1234567890 -> {token}");
    assert_eq!(utilify_base62::decode_u64(&*token)?, 1_234_567_890);

    // Lowercase-first digits, as many URL shorteners use.
    let inverted = Options::new().with_alphabet(Alphabet::INVERTED);
    println!(
        "same id, inverted alphabet -> {}",
        inverted.encode_u64(1_234_567_890)
    );

    // Fixed-width u128 IDs (22 symbols) sort like the numbers.
    let fixed = Options::FIXED_WIDTH;
    let a = fixed.encode_u128(42);
    let b = fixed.encode_u128(u128::MAX);
    println!("{a} < {b}");
    assert!(a < b);

    #[cfg(feature = "alloc")]
    {
        // A 20-byte KSUID-style ID is always 27 symbols.
        let raw = [0x0f_u8; 20];
        let text = fixed.encode(&raw);
        println!("20 bytes -> {text} ({} symbols)", text.len());
        assert_eq!(fixed.decode(&text)?, raw);
    }
    Ok(())
}
