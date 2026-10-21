//! `tokio_util::codec`: framing a byte stream into CBOR items.
use bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder};
use utilify_cbor::Value;
use utilify_cbor::codec::CborCodec;

fn main() -> Result<(), utilify_cbor::Error> {
    let mut codec = CborCodec::new();
    let mut wire = BytesMut::new();
    for text in ["[1, 2]", "{\"a\": h'00ff'}", "1(1700000000)"] {
        codec.encode(text.parse::<Value>()?, &mut wire)?;
    }
    // Feed the bytes in small pieces, as a socket would.
    let mut input = BytesMut::new();
    for piece in wire.chunks(3) {
        input.extend_from_slice(piece);
        while let Some(v) = codec.decode(&mut input)? {
            println!("{v}");
        }
    }
    assert!(codec.decode_eof(&mut input)?.is_none());
    Ok(())
}
