//! Reading a custom externalizable class (AMF 3 §3.12) with a handler.

use utilify_amf::amf3::{self, ExternalPart};
use utilify_amf::{DecodeOptions, Externalizable, ExternalizableRegistry, PartKind, Parts, Result};

/// `com.example.Vec2` writes two doubles with `writeDouble`, then a label
/// with `writeObject`.
struct Vec2;

impl Externalizable for Vec2 {
    fn next_part(&self, _class: &str, parts: &Parts<'_>) -> Result<PartKind> {
        Ok(match parts.len() {
            0 => PartKind::Bytes(16),
            1 => PartKind::Value,
            _ => PartKind::End,
        })
    }
}

fn main() -> Result<()> {
    let registry = ExternalizableRegistry::FLEX.with("com.example.Vec2", Vec2);
    let options = DecodeOptions::STRICT.externalizable(registry);

    let mut bytes = vec![0x0A, 0x07, 0x21];
    bytes.extend_from_slice(b"com.example.Vec2");
    bytes.extend_from_slice(&1.5f64.to_be_bytes());
    bytes.extend_from_slice(&(-2.0f64).to_be_bytes());
    bytes.extend_from_slice(b"\x06\x07top");

    let value = amf3::decode_with(&bytes, &options)?;
    let object = value.as_object().expect("an object");
    for part in object.external.iter().flatten() {
        match part {
            ExternalPart::Bytes(b) => {
                let x = f64::from_be_bytes(b[..8].try_into().expect("8 bytes"));
                let y = f64::from_be_bytes(b[8..].try_into().expect("8 bytes"));
                println!("x = {x}, y = {y}");
            }
            ExternalPart::Value(v) => println!("label = {v:?}"),
        }
    }
    // The encoder writes the parts back as they were.
    assert_eq!(amf3::encode(&value)?, bytes);
    Ok(())
}
