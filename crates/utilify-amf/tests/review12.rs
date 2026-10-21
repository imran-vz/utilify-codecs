//! Regression tests for library review round 12: no long string is hashed
//! and no large traits signature is built, so codec preflight and async
//! writers stop at their limits; member names are checked as they are
//! reached.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use bytes::BytesMut;
use tokio_util::codec::Encoder;
use utilify_alloc_counter::measure;
use utilify_amf::{EncodeOptions, ErrorKind, amf0, amf3};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn many_names(n: usize) -> amf3::Value {
    let names: Vec<Arc<str>> = (0..n).map(|i| format!("n{i}").into()).collect();
    amf3::Value::Object(amf3::Object {
        traits: Arc::new(amf3::Traits {
            class_name: "C".into(),
            sealed_names: names,
            dynamic: false,
            externalizable: false,
        }),
        sealed: vec![amf3::Value::Null; n],
        dynamic: Vec::new(),
        external: None,
    })
}

#[test]
fn codec_preflight_stops_at_the_frame_limit() {
    let v = many_names(1 << 20);
    let mut codec = amf3::Codec::default();
    let mut dst = BytesMut::new();
    let (r, stats) = measure(|| codec.encode(&v, &mut dst));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::MessageTooLong { .. }
    ));
    // No signature of a million names (8 MiB) is collected; what is
    // kept (the names reached, by address) follows the 64 KiB frame.
    assert!(stats.largest < 1 << 20, "{stats:?}");
    assert!(stats.peak < 4 << 20, "{stats:?}");
    assert!(dst.is_empty());

    let v0 = amf0::Value::AvmPlus(Box::new(v));
    let mut codec0 = amf0::Codec::default().max_frame_len(64);
    let (r, stats) = measure(|| codec0.encode(&v0, &mut dst));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::MessageTooLong { limit: 64 }
    ));
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    assert!(dst.is_empty());
}

#[test]
fn member_names_are_checked_as_they_are_reached() {
    // A million members, the last with an empty name: under a small frame
    // limit the encoder stops at the limit instead of scanning every name
    // first (which would report the empty name).
    let n = 1 << 20;
    let mut members: Vec<(Arc<str>, amf3::Value)> = (0..n)
        .map(|i| (format!("k{i}").into(), amf3::Value::Null))
        .collect();
    members[n - 1].0 = "".into();
    let dynamic = amf3::Value::Object(amf3::Object::anonymous(members.clone()));
    let array = amf3::Value::Array(amf3::Array {
        associative: members,
        dense: Vec::new(),
    });
    for v in [&dynamic, &array] {
        let mut codec = amf3::Codec::default().max_frame_len(64);
        let e = codec.encode(v, &mut BytesMut::new()).unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::MessageTooLong { limit: 64 }),
            "{e:?}"
        );
        // Without a limit the empty name is still refused.
        let e = amf3::encode(v).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::Unencodable { .. }), "{e:?}");
    }
}

#[test]
fn long_repeated_strings_still_go_by_reference() {
    let s: Arc<str> = "q".repeat(1 << 16).into();
    let v = amf3::Value::from(vec![amf3::Value::String(s.clone()); 100]);
    let bytes = amf3::encode(&v).unwrap();
    assert!(bytes.len() < (1 << 16) + 300);
    assert_eq!(amf3::decode(&bytes).unwrap(), v);
    // Through the async writer too.
    let mut out = Vec::new();
    tokio_test::block_on(async {
        let mut w = amf3::tokio::Writer::new(&mut out, &EncodeOptions::DEFAULT);
        w.write_value(&v).await.unwrap();
    });
    assert_eq!(out, bytes);
}
