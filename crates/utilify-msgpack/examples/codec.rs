//! `tokio_util::codec`: split a byte stream into MessagePack objects,
//! however the bytes arrive.
//!
//! `cargo run --example codec --features tokio-util`

use bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder};
use utilify_msgpack::{Value, codec::ValueCodec};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut codec = ValueCodec::new();
    let mut wire = BytesMut::new();
    codec.encode(&Value::from("hello"), &mut wire)?;
    codec.encode(
        &Value::from(vec![Value::from(1), Value::from(2)]),
        &mut wire,
    )?;

    // Feed the decoder three bytes at a time.
    let mut buf = BytesMut::new();
    for chunk in wire.chunks(3) {
        buf.extend_from_slice(chunk);
        while let Some(v) = codec.decode(&mut buf)? {
            println!("{v:?}");
        }
    }
    assert_eq!(codec.decode_eof(&mut buf)?, None);
    Ok(())
}
