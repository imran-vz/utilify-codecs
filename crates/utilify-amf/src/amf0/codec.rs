//! `tokio_util::codec` for AMF 0 values (feature `tokio-util`): [`Codec`]
//! (values) and [`MessageCodec`] (raw frames), one frame per call.

crate::codec::codecs! {
    version: amf0,
    name: "AMF 0",
    encode: super::encode::write_value_to,
}
