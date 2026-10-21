//! Regression tests for library review round 11: the `tokio_util` codecs
//! process one bounded frame per call; the encoders never emit a frame
//! their decoders would reject; the frame-only `MessageCodec`.

#![allow(clippy::unwrap_used, clippy::panic)]

use bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder};
use utilify_alloc_counter::measure;
use utilify_amf::{DEFAULT_MAX_FRAME_LEN, DecodeOptions, EncodeOptions, ErrorKind, amf0, amf3};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn string3(len: usize) -> amf3::Value {
    amf3::Value::from("a".repeat(len).as_str())
}

/// Decodes everything in `bytes` fed `chunk` bytes at a time.
fn decode_all<D: Decoder>(codec: &mut D, bytes: &[u8], chunk: usize) -> Vec<D::Item>
where
    D::Error: std::fmt::Debug,
{
    let mut buf = BytesMut::new();
    let mut out = Vec::new();
    for piece in bytes.chunks(chunk.max(1)) {
        buf.extend_from_slice(piece);
        while let Some(item) = codec.decode(&mut buf).unwrap() {
            out.push(item);
        }
    }
    assert!(codec.decode_eof(&mut buf).unwrap().is_none());
    out
}

#[test]
fn defaults_refuse_what_the_decoder_would() {
    assert_eq!(DEFAULT_MAX_FRAME_LEN, 64 * 1024);
    let mut codec = amf3::Codec::default();
    let mut dst = BytesMut::with_capacity(16);
    dst.extend_from_slice(b"keep");
    let cap = dst.capacity();
    for v in [
        string3(64 << 20 | 1),
        amf3::Value::from(vec![amf3::Value::Null; 524_288]),
    ] {
        // Too long a frame, or too many steps for the decoder (2n + 2 for
        // 2^19 nulls): refused either way.
        let e = codec.encode(&v, &mut dst).unwrap_err();
        assert!(
            matches!(
                e.kind(),
                ErrorKind::MessageTooLong { .. } | ErrorKind::NodeLimitExceeded { .. }
            ),
            "{e:?}"
        );
        assert_eq!(&dst[..], b"keep");
        assert_eq!(dst.capacity(), cap);
    }
    let mut codec0 = amf0::Codec::default();
    let e = codec0
        .encode(&amf0::Value::from("a".repeat(2 << 20).as_str()), &mut dst)
        .unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::MessageTooLong { .. }));
    assert_eq!(&dst[..], b"keep");
}

#[test]
fn frame_limit_at_and_around() {
    // A string of `len` bytes encodes to `len + 4` bytes (marker, U29).
    for limit in [100usize, 4096, 70_000] {
        for len in [limit - 5, limit - 4, limit - 3] {
            let v = string3(len);
            let wire = amf3::encode(&v).unwrap();
            let fits = wire.len() <= limit;
            let mut codec = amf3::Codec::default().max_frame_len(limit);
            let mut dst = BytesMut::new();
            assert_eq!(
                codec.encode(&v, &mut dst).is_ok(),
                fits,
                "limit {limit} len {len}"
            );
            // The decoder agrees, whole or a byte at a time.
            for chunk in [wire.len(), 1, 7] {
                let mut dec = amf3::Codec::default().max_frame_len(limit);
                let mut buf = BytesMut::new();
                let mut got = None;
                for piece in wire.chunks(chunk) {
                    buf.extend_from_slice(piece);
                    match dec.decode(&mut buf) {
                        Ok(Some(x)) => {
                            got = Some(Ok(x));
                            break;
                        }
                        Ok(None) => {}
                        Err(e) => {
                            got = Some(Err(e));
                            break;
                        }
                    }
                }
                match got.unwrap() {
                    Ok(x) => {
                        assert!(fits);
                        assert_eq!(x, v);
                    }
                    Err(e) => {
                        assert!(!fits, "limit {limit} len {len} chunk {chunk}: {e:?}");
                        assert!(matches!(e.kind(), ErrorKind::MessageTooLong { .. }));
                    }
                }
            }
        }
    }
}

#[test]
fn encoders_match_the_value_limits() {
    // Nodes: an array of `n` nulls takes 2n + 2 steps.
    let nodes = DecodeOptions::STRICT.max_value_nodes(202);
    for n in [99usize, 100, 101] {
        let v = amf3::Value::from(vec![amf3::Value::Null; n]);
        let wire = amf3::encode(&v).unwrap();
        let accepted = amf3::decode_with(&wire, &nodes).is_ok();
        assert_eq!(accepted, n <= 100);
        let mut codec = amf3::Codec::new(nodes.clone(), EncodeOptions::DEFAULT);
        let mut dst = BytesMut::new();
        let r = codec.encode(&v, &mut dst);
        assert_eq!(r.is_ok(), accepted, "n {n}");
        if let Err(e) = r {
            assert!(matches!(e.kind(), ErrorKind::NodeLimitExceeded { .. }));
            assert!(dst.is_empty());
        } else {
            assert_eq!(decode_all(&mut codec, &dst, 3), vec![v]);
        }
    }
    // Bytes: the encoder emits exactly what the decoder accepts.
    let bytes = DecodeOptions::STRICT.max_value_bytes(10_000);
    let mut flips = 0;
    let mut last = None;
    for len in 9_800..10_000 {
        let v = string3(len);
        let accepted = amf3::decode_with(&amf3::encode(&v).unwrap(), &bytes).is_ok();
        let mut codec = amf3::Codec::new(bytes.clone(), EncodeOptions::DEFAULT);
        let mut dst = BytesMut::new();
        let r = codec.encode(&v, &mut dst);
        assert_eq!(r.is_ok(), accepted, "len {len}");
        if last.is_some_and(|l| l != accepted) {
            flips += 1;
        }
        last = Some(accepted);
    }
    assert_eq!(flips, 1, "the limit falls inside the range");
    // AMF 0 too, through an AVM+ value.
    let v0 = amf0::Value::AvmPlus(Box::new(amf3::Value::from(vec![amf3::Value::Null; 101])));
    let mut c0 = amf0::Codec::new(nodes.clone(), EncodeOptions::DEFAULT);
    assert!(c0.encode(&v0, &mut BytesMut::new()).is_err());
}

#[test]
fn decoders_look_at_one_frame_at_most() {
    // A frame of 2 MiB arriving whole, with a 64 KiB limit: refused after
    // looking at no more than the limit.
    let wire = amf3::encode(&string3(2 << 20)).unwrap();
    let mut codec = amf3::Codec::default();
    let mut buf = BytesMut::from(&wire[..]);
    let (r, stats) = measure(|| codec.decode(&mut buf));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::MessageTooLong { limit } if *limit == DEFAULT_MAX_FRAME_LEN
    ));
    assert!(stats.peak < 256 * 1024, "{stats:?}");
}

#[test]
fn message_codecs_round_trip_in_any_split() {
    let values3 = [
        amf3::Value::from("hi"),
        amf3::Value::from(vec![amf3::Value::Integer(1), amf3::Value::from("x")]),
        string3(70_000),
        amf3::Value::Null,
    ];
    let frames3: Vec<Vec<u8>> = values3.iter().map(|v| amf3::encode(v).unwrap()).collect();
    let mut enc = amf3::MessageCodec::default().max_frame_len(1 << 20);
    let mut wire = BytesMut::new();
    for f in &frames3 {
        enc.encode(&f[..], &mut wire).unwrap();
    }
    for chunk in [1, 2, 5, 100, 8192, wire.len()] {
        let mut dec = amf3::MessageCodec::default().max_frame_len(1 << 20);
        assert_eq!(decode_all(&mut dec, &wire, chunk), frames3, "chunk {chunk}");
        let mut vals = amf3::Codec::default().max_frame_len(1 << 20);
        assert_eq!(
            decode_all(&mut vals, &wire, chunk),
            values3,
            "chunk {chunk}"
        );
    }

    let values0 = [amf0::Value::from("hi"), amf0::Value::Number(2.0)];
    let frames0: Vec<Vec<u8>> = values0.iter().map(|v| amf0::encode(v).unwrap()).collect();
    let mut enc0 = amf0::MessageCodec::default();
    let mut wire0 = BytesMut::new();
    for f in &frames0 {
        enc0.encode(f.clone(), &mut wire0).unwrap();
    }
    for chunk in [1, 3, wire0.len()] {
        let mut dec = amf0::MessageCodec::default();
        assert_eq!(decode_all(&mut dec, &wire0, chunk), frames0);
    }
}

#[test]
fn message_encoders_check_the_frame() {
    let one = amf3::encode(&amf3::Value::from("hi")).unwrap();
    let mut two = one.clone();
    two.extend_from_slice(&one);
    let mut codec = amf3::MessageCodec::default().max_frame_len(64);
    let mut dst = BytesMut::new();
    dst.extend_from_slice(b"keep");
    type Check = fn(&ErrorKind) -> bool;
    let cases: [(&[u8], Check); 5] = [
        (&two, |k| matches!(k, ErrorKind::TrailingBytes)),
        (&one[..2], |k| matches!(k, ErrorKind::UnexpectedEof)),
        (&[], |k| matches!(k, ErrorKind::UnexpectedEof)),
        (&[0xFF], |k| matches!(k, ErrorKind::UnknownMarker { .. })),
        (&[0x06; 100], |k| {
            matches!(k, ErrorKind::MessageTooLong { limit: 64 })
        }),
    ];
    for (bytes, want) in cases {
        let e = codec.encode(bytes, &mut dst).unwrap_err();
        assert!(want(e.kind()), "{bytes:?}: {e:?}");
        assert_eq!(&dst[..], b"keep");
    }
    codec.encode(&one[..], &mut dst).unwrap();
    assert_eq!(&dst[4..], &one[..]);
    // The frame-only decoder applies the value limits during framing.
    let nulls = amf3::encode(&amf3::Value::from(vec![amf3::Value::Null; 101])).unwrap();
    let mut dec = amf3::MessageCodec::new(DecodeOptions::STRICT.max_value_nodes(202));
    let mut buf = BytesMut::from(&nulls[..]);
    assert!(matches!(
        dec.decode(&mut buf).unwrap_err().kind(),
        ErrorKind::NodeLimitExceeded { .. }
    ));
}

#[test]
fn repeated_strings_still_go_by_reference_near_the_limit() {
    // The second copy is a 1-byte reference although the string would not
    // fit inline in the room left.
    let s = string3(60);
    let v = amf3::Value::from(vec![s.clone(), s]);
    let wire = amf3::encode(&v).unwrap();
    assert!(wire.len() < 70);
    let mut codec = amf3::Codec::default().max_frame_len(wire.len());
    let mut dst = BytesMut::new();
    codec.encode(&v, &mut dst).unwrap();
    assert_eq!(&dst[..], &wire[..]);
    let mut tight = amf3::Codec::default().max_frame_len(wire.len() - 1);
    assert!(tight.encode(&v, &mut BytesMut::new()).is_err());
}
