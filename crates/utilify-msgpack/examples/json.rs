//! MessagePack ⇄ `serde_json::Value`, strict and lenient.
//!
//! `cargo run --example json --features serde_json`

use utilify_msgpack::{
    BinaryRepr, FromJsonOptions, ToJsonOptions, decode, encode, from_serde_json, to_serde_json,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let j = serde_json::json!({"id": 7, "tags": ["a", "b"], "ratio": 0.25});
    let v = from_serde_json(&j, &FromJsonOptions::new())?;
    let bytes = encode(&v)?;
    println!(
        "{} bytes of MessagePack for {} bytes of JSON",
        bytes.len(),
        j.to_string().len()
    );

    // A binary has no JSON form: strict conversion says where it is.
    let with_bin = decode(b"\x81\xa4blob\xc4\x03\x01\x02\x03")?;
    match to_serde_json(&with_bin, &ToJsonOptions::STRICT) {
        Ok(_) => unreachable!(),
        Err(e) => println!("strict: {e}"),
    }
    let lenient = ToJsonOptions::LENIENT.binary(BinaryRepr::ByteArray);
    println!("lenient: {}", to_serde_json(&with_bin, &lenient)?);
    Ok(())
}
