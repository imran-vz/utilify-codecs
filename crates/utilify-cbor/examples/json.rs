//! RFC 8949 §6: CBOR to JSON and back with serde_json.
use utilify_cbor::json::{FromJsonOptions, ToJsonOptions, from_serde_json, to_serde_json};
use utilify_cbor::{EncodeOptions, Value};

fn main() -> Result<(), utilify_cbor::Error> {
    let v: Value =
        r#"{"id": 1, "blob": h'cafe', "big": 2(h'010000000000000000'), 1: 22(h'00')}"#.parse()?;
    let j = to_serde_json(&v, &ToJsonOptions::RFC8949)?;
    println!("{j}");
    let back = from_serde_json(&j, &FromJsonOptions::RFC8949)?;
    println!("{back}");
    println!("{:02x?}", EncodeOptions::DETERMINISTIC.encode(&back));
    Ok(())
}
