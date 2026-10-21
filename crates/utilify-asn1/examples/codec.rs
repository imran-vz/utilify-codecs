//! Frame a byte stream into ASN.1 elements with tokio-util.
//!
//!     cargo run --example codec --features tokio-util
use bytes::BytesMut;
use tokio_util::codec::Decoder;
use utilify_asn1::DecodeOptions;
use utilify_asn1::codec::ElementCodec;

fn main() -> utilify_asn1::Result<()> {
    let mut codec = ElementCodec::new(DecodeOptions::ber());
    let mut buf = BytesMut::new();
    // Bytes arrive in arbitrary pieces; frames come out whole.
    let stream: &[&[u8]] = &[
        &[0x30, 0x80, 0x02],
        &[0x01, 0x05, 0x00],
        &[0x00, 0x05, 0x00],
    ];
    for piece in stream {
        buf.extend_from_slice(piece);
        while let Some(frame) = codec.decode(&mut buf)? {
            println!("frame: {:02x?}", &frame[..]);
        }
    }
    Ok(())
}
