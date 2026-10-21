//! The serde Deserializer and Serializer on arbitrary bytes: no panics;
//! `Value` through serde equals the slice decoder's value; what decodes
//! into typed data serializes back to something that decodes the same.
#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use serde::{Deserialize, Serialize};
use utilify_cbor::{
    DecodeOptions, EncodeOptions, Tagged, Value, from_slice_with, to_vec, to_vec_with,
};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum E {
    A,
    B(i64),
    C { x: Option<String>, y: Vec<f64> },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct S<'a> {
    #[serde(borrow)]
    name: Option<&'a str>,
    n: Option<i128>,
    #[serde(default, with = "serde_bytes")]
    b: Vec<u8>,
    e: Option<E>,
    m: Option<BTreeMap<u32, Tagged<Value>>>,
}

/// Raw bignums through `Tagged`: every serde path agrees, with and
/// without the self-described tag (and the 4-byte-ish limits around it).
fn bignum_parity(data: &[u8]) {
    use std::task::{Context, Poll, Waker};
    use tokio_util::codec::Encoder;
    let Some((&ctl, rest)) = data.split_first() else {
        return;
    };
    let k = rest.len().min(24);
    let v = Tagged::new(
        2 + u64::from(ctl & 1),
        serde_bytes::ByteBuf::from(rest[..k].to_vec()),
    );
    let limit = if ctl & 2 == 0 {
        usize::MAX
    } else {
        3 + (ctl as usize >> 3)
    };
    for eo in [
        EncodeOptions::PREFERRED.self_described(ctl & 4 != 0),
        EncodeOptions::DETERMINISTIC.self_described(ctl & 4 != 0),
        EncodeOptions::PREFERRED
            .preferred_bignums(false)
            .self_described(ctl & 4 != 0),
    ] {
        // More leading zeros than the limit are a resource rejection on
        // the limited paths (the unlimited one scans them all).
        if k > limit {
            continue;
        }
        let want = to_vec_with(&v, &eo).ok().filter(|b| b.len() <= limit);
        let mut cx = Context::from_waker(Waker::noop());
        let mut w =
            utilify_cbor::tokio::SequenceWriter::new(Vec::new(), eo.clone()).max_item_size(limit);
        let mut f = Box::pin(w.serialize(&v));
        let r = loop {
            if let Poll::Ready(r) = f.as_mut().poll(&mut cx) {
                break r;
            }
        };
        drop(f);
        assert_eq!(r.ok().map(|()| w.into_inner()), want, "{eo:?}");
        let mut c: utilify_cbor::codec::SerdeCodec<Value> =
            utilify_cbor::codec::SerdeCodec::with_options(DecodeOptions::LENIENT, eo.clone())
                .max_frame_size(limit);
        let mut dst = bytes::BytesMut::new();
        let r = c.encode(&v, &mut dst);
        assert_eq!(r.ok().map(|()| dst.to_vec()), want, "{eo:?}");
        if let Some(b) = &want {
            if eo.clone().self_described(false) == EncodeOptions::PREFERRED {
                // Preferred output decodes under the preferred check.
                let strict = DecodeOptions::STRICT.require(utilify_cbor::Conformance::Preferred);
                strict.decode(b).unwrap();
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    bignum_parity(data);
    for opts in [DecodeOptions::STRICT, DecodeOptions::LENIENT] {
        let direct = opts.decode(data);
        let via_serde = from_slice_with::<Value>(data, &opts);
        match (&direct, &via_serde) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(_), Err(_)) => {}
            _ => panic!("{direct:?} vs {via_serde:?}"),
        }
        if let Ok(v) = &direct {
            let _ = to_vec(v);
            let _ = to_vec_with(v, &EncodeOptions::DETERMINISTIC);
            // The async writer's cooperative re-encoding (polled to the
            // end, cancelled once part-way) matches the synchronous one.
            for eo in [
                EncodeOptions::DETERMINISTIC,
                EncodeOptions::PREFERRED.self_described(true),
                EncodeOptions::PREFERRED
                    .definite_lengths(true)
                    .canonical_nan(true),
            ] {
                use std::task::{Context, Poll, Waker};
                let want = to_vec_with(v, &eo);
                let mut cx = Context::from_waker(Waker::noop());
                let mut w = utilify_cbor::tokio::SequenceWriter::new(Vec::new(), eo.clone());
                {
                    let mut f = Box::pin(w.serialize(v));
                    let _ = f.as_mut().poll(&mut cx);
                }
                // A cancelled call that wrote nothing leaves the writer usable.
                let mut f = Box::pin(w.serialize(v));
                let got = loop {
                    if let Poll::Ready(r) = f.as_mut().poll(&mut cx) {
                        break r;
                    }
                };
                drop(f);
                match (&want, got) {
                    (Ok(a), Ok(())) => {
                        let out = w.into_inner();
                        // The first (cancelled) call may have completed.
                        assert!(out == *a || out == [a.as_slice(), a].concat(), "{eo:?}");
                    }
                    (Err(_), Err(_)) => {}
                    // The cancelled call was cut off part-way through writing.
                    (Ok(_), Err(e))
                        if matches!(e.kind(), utilify_cbor::ErrorKind::Unsupported { .. }) => {}
                    (a, b) => panic!("{a:?} vs {b:?}"),
                }
            }
        }
        let _ = from_slice_with::<serde_json::Value>(data, &opts);
        let _ = from_slice_with::<(u8, String, bool)>(data, &opts);
        if let Ok(s) = from_slice_with::<S<'_>>(data, &opts) {
            // Bignum tags are kept as tags (preferred serialization would
            // turn `Tagged` bignums that fit into integers).
            let keep = EncodeOptions::PREFERRED.preferred_bignums(false);
            let bytes = to_vec_with(&s, &keep).expect("serializes");
            let again: S<'_> =
                from_slice_with(&bytes, &DecodeOptions::LENIENT).expect("own output");
            // NaN != NaN in f64 fields; compare the encodings instead.
            assert_eq!(to_vec_with(&again, &keep).expect("serializes"), bytes);
            let _ = to_vec(&s).expect("serializes");
        }
        let _ = from_slice_with::<E>(data, &opts);
    }
});
