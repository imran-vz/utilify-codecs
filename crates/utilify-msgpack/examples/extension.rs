//! An application extension type through `ExtensionType`, the `Ext`
//! wrapper and the `ext` field helper.
//!
//! `cargo run --example extension --features serde`

use serde::{Deserialize, Serialize};
use utilify_msgpack::{
    Ext, Extension, ExtensionError, ExtensionType, Payload, Value, decode, to_vec,
};

/// An IPv4 address as extension type 10 (4 bytes).
#[derive(Debug, PartialEq, Clone, Copy)]
struct Ipv4([u8; 4]);

impl ExtensionType for Ipv4 {
    const TYPE_ID: i8 = 10;
    fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
        out.write(&self.0)
    }
    fn from_payload(data: &[u8]) -> Result<Self, ExtensionError> {
        data.try_into()
            .map(Ipv4)
            .map_err(|_| ExtensionError::new("an IPv4 address is 4 bytes"))
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Peer {
    #[serde(with = "utilify_msgpack::ext")]
    addr: Ipv4,
    backup: Option<Ext<Ipv4>>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let peer = Peer {
        addr: Ipv4([10, 0, 0, 1]),
        backup: Some(Ext(Ipv4([10, 0, 0, 2]))),
    };
    let bytes = to_vec(&peer)?;
    println!("{bytes:02x?}");
    assert_eq!(utilify_msgpack::from_slice::<Peer>(&bytes)?, peer);

    // The same bytes as a dynamic Value hold raw extensions.
    let v = decode(&bytes)?;
    let addr = v
        .as_map()
        .and_then(|m| m.get_str("addr"))
        .and_then(Value::as_extension);
    let ip: Ipv4 = addr
        .map(Extension::to_typed)
        .transpose()?
        .ok_or("no addr")?;
    println!("addr = {ip:?}");
    Ok(())
}
