//! `tokio_util::codec` for AMF 3 values (feature `tokio-util`): [`Codec`]
//! (values) and [`MessageCodec`] (raw frames), one frame per call.

crate::codec::codecs! {
    version: amf3,
    name: "AMF 3",
    encode: super::encode::write_to,
}
