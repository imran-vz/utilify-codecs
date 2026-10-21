//! Regressions for library review round 10: serde bignums (tags 2 and 3 on
//! byte strings) are written in preferred form by the serializer itself,
//! so every serde path — sync, tokio, futures-io, `SerdeCodec`, with and
//! without the self-described tag — gives the same bytes.
#![cfg(all(
    feature = "tokio",
    feature = "futures-io",
    feature = "tokio-util",
    feature = "serde"
))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::future::Future;
use std::task::{Context, Poll, Waker};

use serde::Serialize;
use serde_bytes::ByteBuf;
use utilify_cbor::{EncodeOptions, Tagged, TaggedValue, Value};

fn block<F: Future>(f: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn big(tag: u64, b: &[u8]) -> Tagged<ByteBuf> {
    Tagged::new(tag, ByteBuf::from(b.to_vec()))
}

/// Every path's output for `v` with `opts` (and `limit`).
fn outputs<T: Serialize>(
    v: &T,
    opts: &EncodeOptions,
    limit: usize,
) -> Vec<Result<Vec<u8>, String>> {
    use tokio_util::codec::Encoder;
    let e = |r: Result<(), utilify_cbor::Error>| r.map_err(|e| e.to_string());
    let mut out = Vec::new();
    out.push(
        utilify_cbor::to_vec_with(v, opts)
            .map_err(|e| e.to_string())
            .and_then(|b| {
                if b.len() > limit {
                    Err("too large".into())
                } else {
                    Ok(b)
                }
            }),
    );
    let mut w = Vec::new();
    out.push(
        e(utilify_cbor::to_writer_with(&mut w, v, opts)).and_then(|()| {
            if w.len() > limit {
                Err("too large".into())
            } else {
                Ok(w)
            }
        }),
    );
    let mut s = utilify_cbor::io::SequenceWriter::new(Vec::new(), opts.clone());
    out.push(e(s.serialize(v)).and_then(|()| {
        let w = s.into_inner();
        if w.len() > limit {
            Err("too large".into())
        } else {
            Ok(w)
        }
    }));
    let mut t =
        utilify_cbor::tokio::SequenceWriter::new(Vec::new(), opts.clone()).max_item_size(limit);
    out.push(e(block(t.serialize(v))).map(|()| t.into_inner()));
    let mut f =
        utilify_cbor::futures::SequenceWriter::new(Vec::new(), opts.clone()).max_item_size(limit);
    out.push(e(block(f.serialize(v))).map(|()| f.into_inner()));
    let mut c: utilify_cbor::codec::SerdeCodec<Value> =
        utilify_cbor::codec::SerdeCodec::with_options(
            utilify_cbor::DecodeOptions::LENIENT,
            opts.clone(),
        )
        .max_frame_size(limit);
    let mut dst = bytes::BytesMut::new();
    out.push(e(c.encode(v, &mut dst)).map(|()| dst.to_vec()));
    out
}

fn option_sets() -> Vec<EncodeOptions> {
    let mut v = Vec::new();
    for o in [
        EncodeOptions::PREFERRED,
        EncodeOptions::DETERMINISTIC,
        EncodeOptions::LENGTH_FIRST_DETERMINISTIC,
        EncodeOptions::PREFERRED.preferred_bignums(false),
    ] {
        v.push(o.clone().self_described(true));
        v.push(o);
    }
    v
}

fn check<T: Serialize>(v: &T, limit: usize) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    for opts in option_sets() {
        let outs = outputs(v, &opts, limit);
        let first = outs[0].clone();
        for (i, o) in outs.iter().enumerate() {
            match (&first, o) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "path {i}, {opts:?}"),
                (Err(_), Err(_)) => {}
                (a, b) => panic!("path {i}, {opts:?}: {a:?} vs {b:?}"),
            }
        }
        all.push(first.unwrap_or_default());
    }
    all
}

#[test]
fn bignums_are_preferred_on_every_path() {
    let sd = [0xd9, 0xd9, 0xf7];
    // (tag, content, preferred encoding)
    let cases: [(u64, &[u8], &[u8]); 7] = [
        (2, &[0, 1], &[0x01]),
        (3, &[0, 1], &[0x21]),
        (2, &[], &[0x00]),
        (
            3,
            &[0xff; 8],
            &[0x3b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ),
        (
            2,
            &[0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            &[0xc2, 0x49, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        ),
        (
            3,
            &[1, 0, 0, 0, 0, 0, 0, 0, 0],
            &[0xc3, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
        (2, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2a], &[0x18, 0x2a]),
    ];
    for (tag, content, want) in cases {
        let v = big(tag, content);
        let outs = check(&v, usize::MAX);
        // PREFERRED + self-described, then PREFERRED.
        assert_eq!(outs[0], [&sd[..], want].concat(), "{tag} {content:02x?}");
        assert_eq!(outs[1], want, "{tag} {content:02x?}");
        // Bignums kept as given when asked.
        let mut kept = vec![0xc0 | tag as u8];
        kept.push(0x40 | content.len() as u8);
        kept.extend_from_slice(content);
        assert_eq!(outs[7], kept);
    }
}

#[test]
fn tagged_and_nested_cases_match() {
    // A bignum inside another tag, in arrays and as map keys.
    check(&Tagged::new(55799, big(2, &[0, 5])), usize::MAX);
    check(
        &Tagged::new(2, Tagged::new(5, ByteBuf::from(vec![0, 1]))),
        usize::MAX,
    );
    check(
        &vec![big(2, &[0, 1]), big(3, &[0, 0]), big(2, &[9; 12])],
        usize::MAX,
    );
    let m: std::collections::BTreeMap<u8, Tagged<ByteBuf>> = [
        (3, big(2, &[0, 0, 7])),
        (1, big(3, &[0, 2])),
        (2, big(2, &[0; 20])),
    ]
    .into();
    check(&m, usize::MAX);
    check(&Tagged::new(2, "not bytes"), usize::MAX);
    let v = Value::Tag(TaggedValue::new(2, Value::Bytes(vec![0, 0, 5])));
    check(&v, usize::MAX);
}

#[test]
fn the_limit_counts_the_preferred_form() {
    // `d9 d9 f7 01`: four bytes on every path.
    let v = big(2, &[0, 1]);
    let opts = EncodeOptions::PREFERRED.self_described(true);
    for o in outputs(&v, &opts, 4) {
        assert_eq!(o.unwrap(), [0xd9, 0xd9, 0xf7, 0x01]);
    }
    for o in outputs(&v, &opts, 3) {
        assert!(o.is_err());
    }
}
