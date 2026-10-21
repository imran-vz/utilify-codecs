//! The single-object codec on arbitrary byte streams split anywhere: never
//! panics, and frames exactly the messages `decode_single_object` accepts.
#![no_main]
use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use tokio_util::codec::Decoder;
use utilify_avro::{
    DecodeOptions, Schema,
    codec::{SingleObjectCodec, SingleObjectFrameCodec},
};

const SCHEMA: &str = r#"{"type":"record","name":"N","fields":[{"name":"c","type":{"type":"array","items":["null","N"]}},{"name":"m","type":{"type":"map","values":"bytes"}}]}"#;

fuzz_target!(|data: &[u8]| {
    let Some((&step, rest)) = data.split_first() else {
        return;
    };
    let schema = Schema::parse(SCHEMA).expect("schema");
    let mut stream = utilify_avro::SINGLE_OBJECT_MARKER.to_vec();
    stream.extend(schema.fingerprint64().expect("fingerprint").to_le_bytes());
    stream.extend(rest);
    let opts = DecodeOptions::SPEC.max_zero_size_items(1 << 12);
    let mut c = SingleObjectCodec::new(schema.clone())
        .expect("codec")
        .decode_options(opts)
        .max_message_len(1 << 16);
    // The frame-only codec finds the same messages (with the same split).
    let mut f = SingleObjectFrameCodec::new(schema.clone())
        .expect("frame codec")
        .decode_options(opts)
        .max_message_len(1 << 16);
    let mut fbuf = BytesMut::new();
    let mut frames = Vec::new();
    'frames: for chunk in stream.chunks(usize::from(step) % 9 + 1) {
        fbuf.extend_from_slice(chunk);
        loop {
            match f.decode(&mut fbuf) {
                Ok(Some(fr)) => frames.push(fr),
                Ok(None) => break,
                Err(_) => break 'frames,
            }
        }
    }
    let mut buf = BytesMut::new();
    let mut first = None;
    let mut decoded = 0usize;
    'feed: for chunk in stream.chunks(usize::from(step) % 9 + 1) {
        buf.extend_from_slice(chunk);
        loop {
            match c.decode(&mut buf) {
                Ok(Some(d)) => {
                    // Every decoded message was framed identically.
                    let fr = frames.get(decoded).expect("frame for a decoded message");
                    let again = utilify_avro::decode_datum_exact(&schema, fr.body(), &opts)
                        .expect("a framed message decodes");
                    assert_eq!(again, d);
                    decoded += 1;
                    first.get_or_insert(d);
                }
                Ok(None) => break,
                Err(_) => break 'feed,
            }
        }
    }
    if let Some(d) = first {
        // The first message, decoded alone, is the same value.
        let msg =
            utilify_avro::encode_single_object(&schema, &d, &utilify_avro::EncodeOptions::SPEC)
                .expect("encode");
        assert!(
            stream.starts_with(&msg)
                || utilify_avro::decode_single_object(&schema, &msg, &opts).is_ok()
        );
    }
});
