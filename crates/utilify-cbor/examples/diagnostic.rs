//! Diagnostic notation (RFC 8949 §8): hex in, notation out, and back.
fn main() -> Result<(), utilify_cbor::Error> {
    let text = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "bf6346756ef563416d7421ff".to_owned());
    let bytes: Vec<u8> = (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok())
        .collect();
    let v = utilify_cbor::decode(&bytes)?;
    println!("{v}");
    let again: utilify_cbor::Value = v.to_string().parse()?;
    assert_eq!(utilify_cbor::encode(&again), utilify_cbor::encode(&v));
    Ok(())
}
