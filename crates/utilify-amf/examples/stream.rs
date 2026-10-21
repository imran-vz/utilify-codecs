//! Several AMF values on one stream, and an AMF packet.

use std::io::{BufReader, Cursor};

use utilify_amf::packet::{self, Message, Packet};
use utilify_amf::{DecodeOptions, EncodeOptions, amf0, amf3};

fn main() -> Result<(), utilify_amf::Error> {
    // An RTMP-style command: name, transaction id, command object.
    let mut wire = Vec::new();
    let enc = EncodeOptions::DEFAULT;
    amf0::write_value(&mut wire, &amf0::Value::from("connect"), &enc)?;
    amf0::write_value(&mut wire, &amf0::Value::Number(1.0), &enc)?;
    amf0::write_value(
        &mut wire,
        &amf0::Value::Object(amf0::Object {
            class_name: None,
            properties: vec![("app".into(), amf0::Value::from("live"))],
        }),
        &enc,
    )?;

    // Read them back one by one; each read takes exactly one value.
    let mut reader = BufReader::new(Cursor::new(wire));
    while let Some(value) = amf0::read_value(&mut reader, &DecodeOptions::STRICT)? {
        println!("{value:?}");
    }

    // A Flash Remoting request (AMF 0 §4) whose body switches to AMF 3.
    let request = Packet {
        version: 3,
        headers: vec![],
        messages: vec![Message {
            target_uri: "echo".into(),
            response_uri: "/1".into(),
            value: amf0::Value::from(vec![amf0::Value::from(amf3::Value::from("hi"))]),
        }],
    };
    let bytes = packet::encode(&request)?;
    assert_eq!(packet::decode(&bytes)?, request);
    println!("packet: {} bytes", bytes.len());
    Ok(())
}
