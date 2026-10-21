//! AMF to and from `serde_json`, with the JavaScript mapping.

use utilify_amf::{amf3, json};

fn main() -> Result<(), utilify_amf::Error> {
    // [{x: 1}, the same object by reference, a date].
    let bytes = b"\x09\x07\x01\x0A\x0B\x01\x03x\x04\x01\x01\x0A\x02\x08\x01\x42\x78\xD6\x8A\x6B\x64\x00\x00";
    let value = amf3::decode(bytes)?;
    // References become copies; dates ISO strings, as JSON.stringify does.
    let j = json::amf3_to_serde_json(&value)?;
    println!("{j}");

    let back = json::amf3_from_serde_json(&serde_json::json!({"list": [1, 2.5, "three"]}));
    println!("{} AMF 3 bytes", amf3::encode(&back)?.len());
    Ok(())
}
