//! Regressions for library review round 1: stack-safe JSON trees on every
//! path, allocation bounded by validated work, cooperative async, limits
//! for empty containers and declared counts, bignum normalisation, options
//! through tags, serde_json feature independence, diagnostic notation.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_cbor::{DecodeOptions, ErrorKind, Value, decode, diag};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[cfg(feature = "serde_json")]
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(feature = "serde_json")]
fn deep(n: usize) -> Value {
    let mut v = Value::Null;
    for _ in 0..n {
        v = Value::from(vec![v]);
    }
    v
}

#[cfg(feature = "serde_json")]
mod json_trees {
    use super::*;
    use utilify_cbor::TaggedValue;
    use utilify_cbor::json::{DuplicateNames, KeyConversion, ToJsonOptions, to_serde_json};

    /// A conversion that fails after building a deep partial result.
    #[test]
    fn failing_conversion_after_a_deep_part() {
        on_small_stack(|| {
            let v = Value::from(vec![deep(20_000), Value::Negative(u64::MAX)]);
            let r = to_serde_json(&v, &ToJsonOptions::RFC8949.exact_integers(true));
            assert_eq!(r.unwrap_err().kind(), &ErrorKind::InexactInteger);
            let mut m = utilify_cbor::Map::new();
            m.push("k", deep(20_000));
            m.push("k", 0);
            let e = to_serde_json(&Value::Map(m), &ToJsonOptions::RFC8949).unwrap_err();
            assert_eq!(e.kind(), &ErrorKind::DuplicateJsonKey);
        });
    }

    /// LastWins replaces (and takes apart) a deep member.
    #[test]
    fn replaced_deep_member() {
        on_small_stack(|| {
            let mut m = utilify_cbor::Map::new();
            m.push("k", deep(20_000));
            m.push("k", 0);
            let lw = ToJsonOptions::RFC8949.duplicate_names(DuplicateNames::LastWins);
            let j = to_serde_json(&Value::Map(m), &lw).unwrap();
            assert_eq!(j, serde_json::json!({"k": 0}));
        });
    }

    /// A tag converter producing a deep key: stringified and dropped
    /// without recursion; the text does not depend on map order.
    #[test]
    fn deep_converted_key() {
        fn c(t: &TaggedValue) -> Option<Value> {
            (t.number == 99).then(|| deep(20_000))
        }
        fn d(t: &TaggedValue) -> Option<Value> {
            (t.number == 99).then(|| "{\"b\": 1, \"a\": 2}".parse().unwrap())
        }
        on_small_stack(|| {
            let mut m = utilify_cbor::Map::new();
            m.push(Value::Tag(TaggedValue::new(99, 0)), 0);
            let v = Value::Map(m);
            let j = to_serde_json(&v, &ToJsonOptions::RFC8949.tag_converter(c)).unwrap();
            let key = j.as_object().unwrap().keys().next().unwrap().clone();
            assert_eq!(key.len(), 40_000 + 4);
            assert!(
                to_serde_json(
                    &v,
                    &ToJsonOptions::RFC8949
                        .tag_converter(c)
                        .keys(KeyConversion::Reject)
                )
                .is_err()
            );
            let j = to_serde_json(&v, &ToJsonOptions::RFC8949.tag_converter(d)).unwrap();
            // Sorted, whether or not serde_json keeps insertion order.
            assert_eq!(
                j.as_object().unwrap().keys().next().unwrap(),
                r#"{"a":2,"b":1}"#
            );
        });
    }

    /// Results do not depend on serde_json's features.
    #[test]
    fn serde_json_feature_independence() {
        use utilify_cbor::json::{FromJsonOptions, from_serde_json};
        let rfc = FromJsonOptions::RFC8949;
        let neg0: serde_json::Value = serde_json::from_str("-0").unwrap();
        let v = from_serde_json(&neg0, &rfc).unwrap();
        assert_eq!(v.as_f64().map(f64::to_bits), Some((-0.0f64).to_bits()));
        let neg0f: serde_json::Value = serde_json::from_str("-0.0").unwrap();
        assert_eq!(from_serde_json(&neg0f, &rfc).unwrap(), v);
        // Out of the binary64 range: rejected (serde_json rejects it at
        // parse time without `arbitrary_precision`).
        if let Ok(big) = serde_json::from_str::<serde_json::Value>("1e400") {
            let e = from_serde_json(&big, &rfc).unwrap_err();
            assert!(matches!(e.kind(), ErrorKind::Unsupported { .. }), "{e}");
        }
    }
}

/// serde size hints never come from declared lengths: 64 nested arrays
/// claiming 2^32-1 items each allocate (almost) nothing.
#[cfg(feature = "serde")]
#[test]
fn declared_lengths_allocate_nothing() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct N(Vec<N>);
    let mut b = [0x9a, 255, 255, 255, 255].repeat(64);
    b.resize(64 * 1024, 0xff);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        utilify_cbor::from_slice_with::<N>(&b, &DecodeOptions::LENIENT).map(drop)
    });
    assert!(r.is_err());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

/// Writers stream: a 16 MiB byte string is written without a whole copy.
#[test]
fn writers_stream() {
    let v = Value::Bytes(vec![7; 16 << 20]);
    let mut sink = std::io::sink();
    let (r, stats) = utilify_alloc_counter::measure(|| {
        utilify_cbor::io::write_value(&mut sink, &v, &utilify_cbor::EncodeOptions::PREFERRED)
    });
    r.unwrap();
    assert!(stats.peak < 1 << 20, "{stats:?}");
    let mut w = utilify_cbor::io::SequenceWriter::new(
        std::io::sink(),
        utilify_cbor::EncodeOptions::PREFERRED,
    );
    let (r, stats) = utilify_alloc_counter::measure(|| w.write_value(&v));
    r.unwrap();
    assert!(stats.peak < 1 << 20, "{stats:?}");
}

#[cfg(feature = "tokio")]
mod cooperative {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    /// Always ready, one byte per read; counts reads.
    struct OneByte {
        data: Vec<u8>,
        pos: usize,
        reads: usize,
    }

    impl AsyncRead for OneByte {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.reads += 1;
            if self.pos < self.data.len() && buf.remaining() > 0 {
                let b = self.data[self.pos];
                buf.put_slice(&[b]);
                self.pos += 1;
            }
            Poll::Ready(Ok(()))
        }
    }

    /// Accepts one byte per write, always ready; counts writes.
    #[derive(Default)]
    struct OneByteSink {
        written: Vec<u8>,
        writes: usize,
    }

    impl AsyncWrite for OneByteSink {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.writes += 1;
            self.written.push(buf[0]);
            Poll::Ready(Ok(1))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn one_poll_does_bounded_work() {
        // A flat array of 100,000 items read one byte at a time.
        let mut data = vec![0x9f];
        data.extend(std::iter::repeat_n(0x00, 100_000));
        data.push(0xff);
        let mut r = utilify_cbor::tokio::SequenceReader::new(OneByte {
            data,
            pos: 0,
            reads: 0,
        });
        let mut cx = Context::from_waker(Waker::noop());
        let mut polls = 0;
        loop {
            let before = r.get_ref().reads;
            // Each future is dropped after one poll (reads are cancel-safe).
            let p = {
                let mut fut = Box::pin(r.read_value());
                fut.as_mut().poll(&mut cx)
            };
            polls += 1;
            assert!(
                r.get_ref().reads - before <= 64,
                "one poll did {} reads",
                r.get_ref().reads - before
            );
            if let Poll::Ready(v) = p {
                assert_eq!(v.unwrap().unwrap().as_array().unwrap().len(), 100_000);
                break;
            }
        }
        assert!(polls > 1000);

        // A writer that accepts a byte at a time.
        let v = Value::Bytes(vec![1; 10_000]);
        let mut w = utilify_cbor::tokio::SequenceWriter::new(
            OneByteSink::default(),
            utilify_cbor::EncodeOptions::PREFERRED,
        );
        let mut fut = Box::pin(w.write_value(&v));
        let mut polls = 0;
        while fut.as_mut().poll(&mut cx).is_pending() {
            polls += 1;
        }
        drop(fut);
        assert!(polls > 100);
        assert_eq!(w.get_ref().written, utilify_cbor::encode(&v));
    }

    /// A cancelled write poisons the writer instead of continuing a corrupt
    /// sequence.
    #[test]
    fn cancelled_write_poisons() {
        let v = Value::Bytes(vec![1; 1000]);
        let mut w = utilify_cbor::tokio::SequenceWriter::new(
            OneByteSink::default(),
            utilify_cbor::EncodeOptions::PREFERRED,
        );
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut fut = Box::pin(w.write_value(&v));
            assert!(fut.as_mut().poll(&mut cx).is_pending());
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let e = rt.block_on(w.write_value(&Value::from(1))).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::Unsupported { .. }));
    }

    /// Async writers stream too.
    #[test]
    fn async_writer_streams() {
        let v = Value::Bytes(vec![7; 16 << 20]);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (r, stats) = utilify_alloc_counter::measure(|| {
            rt.block_on(utilify_cbor::tokio::write_value(
                tokio::io::sink(),
                &v,
                &utilify_cbor::EncodeOptions::PREFERRED,
            ))
        });
        r.unwrap();
        assert!(stats.peak < 1 << 20, "{stats:?}");
    }
}

/// The codec does not grow the caller's buffer for an incomplete frame.
#[cfg(feature = "tokio-util")]
#[test]
fn codec_does_not_grow_buffers() {
    use tokio_util::codec::Decoder;
    let mut buf = bytes::BytesMut::with_capacity(4 << 20);
    buf.extend_from_slice(&hex("5a 00 80 00 00"));
    buf.resize(4 << 20, 0);
    let cap = buf.capacity();
    let mut codec = utilify_cbor::codec::CborCodec::with_options(
        DecodeOptions::STRICT.max_item_size(16 << 20),
        utilify_cbor::EncodeOptions::PREFERRED,
    )
    .max_frame_size(16 << 20);
    assert_eq!(codec.decode(&mut buf).unwrap(), None);
    assert_eq!(buf.capacity(), cap);
}

/// Declared item counts are checked against the size limit before more is
/// read.
#[test]
fn declared_counts_count_against_the_size_limit() {
    for h in ["9bffffffffffffffff", "bbffffffffffffffff", "82 9a ffffffff"] {
        let e = utilify_cbor::io::SequenceReader::new(&hex(h)[..])
            .read_value()
            .unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::ItemTooLarge { .. }),
            "{h}: {e}"
        );
    }
}

/// Empty containers are nesting levels on every path.
#[test]
fn empty_containers_count_as_levels() {
    let opts = DecodeOptions::LENIENT.max_depth(1);
    for h in ["81 80", "81 a0", "c1 80"] {
        let b = hex(h);
        let direct = opts.decode(&b).unwrap_err();
        assert!(
            matches!(direct.kind(), ErrorKind::DepthLimitExceeded { limit: 1 }),
            "{h}"
        );
        let r = utilify_cbor::io::SequenceReader::with_options(&b[..], opts.clone()).read_value();
        assert_eq!(r.unwrap_err(), direct, "{h}");
        #[cfg(feature = "serde")]
        assert!(
            utilify_cbor::from_slice_with::<Value>(&b, &opts).is_err(),
            "{h}"
        );
    }
    assert!(opts.decode(&hex("80")).is_ok());
    let p = diag::ParseOptions::new().max_depth(1);
    assert!(diag::parse_with("[[]]", &p).is_err());
    assert!(diag::parse_with("[<<>>]", &p).is_err());
    assert!(diag::parse_with("[]", &p).is_ok());
}

/// RFC 8746 §3.1.1: dimensions are positive.
#[test]
fn zero_dimensions_are_invalid() {
    for t in ["40([[0], []])", "1040([[0], []])", "40([[2, 0], []])"] {
        let b = utilify_cbor::encode(&diag::parse(t).unwrap());
        assert!(
            matches!(
                decode(&b).unwrap_err().kind(),
                ErrorKind::InvalidTagContent { .. }
            ),
            "{t}"
        );
    }
}

/// `Option` looks through transparent tags.
#[cfg(feature = "serde")]
#[test]
fn options_through_tags() {
    assert_eq!(
        utilify_cbor::from_slice::<Option<u8>>(&hex("d864 f6")).unwrap(),
        None
    );
    assert_eq!(
        utilify_cbor::from_slice::<Option<u8>>(&hex("d864 f7")).unwrap(),
        None
    );
    assert_eq!(
        utilify_cbor::from_slice::<Option<u8>>(&hex("d864 01")).unwrap(),
        Some(1)
    );
    assert_eq!(
        utilify_cbor::from_slice::<Option<u8>>(&hex("d864 d865 f6")).unwrap(),
        None
    );
    let deep = [vec![0xc6; 200], vec![0xf6]].concat();
    assert!(utilify_cbor::from_slice_with::<Option<u8>>(&deep, &DecodeOptions::LENIENT).is_err());
}

// ------------------------------------------------------------- round 2

/// No map key, in any format, is read as an internal transport.
#[cfg(all(feature = "serde", feature = "serde_json"))]
#[test]
fn no_magic_map_keys() {
    let v: Value = serde_json::from_str(r#"{"\u0000utilify_cbor::raw":"\u0001"}"#).unwrap();
    assert!(v.as_map().is_some(), "{v}");
    let v: Value = serde_json::from_str(r#"{"\u0000utilify_cbor::raw":[1]}"#).unwrap();
    assert!(v.as_map().is_some(), "{v}");
}

/// Encoders keep bounded state: a flat array of a million items, a 16 MiB
/// bignum and a 16 MiB string are written with small peaks.
#[test]
fn encoders_keep_bounded_state() {
    use utilify_cbor::{EncodeOptions, Encoder, TaggedValue};
    let flat = Value::from(vec![Value::Null; 1_000_000]);
    let big = Value::Tag(TaggedValue::new(
        2,
        Value::Bytes([vec![0, 0], vec![1; 16 << 20]].concat()),
    ));
    let chunked = Value::Tag(TaggedValue::new(
        3,
        Value::IndefiniteBytes(vec![vec![0], vec![1; 8 << 20], vec![2; 8 << 20]]),
    ));
    for v in [&flat, &big, &chunked] {
        for opts in [EncodeOptions::PREFERRED, EncodeOptions::DETERMINISTIC] {
            let (r, stats) =
                utilify_alloc_counter::measure(|| opts.encode_to_writer(v, &mut std::io::sink()));
            r.unwrap();
            assert!(stats.peak < 1 << 20, "{stats:?}");
        }
        let (r, stats) = utilify_alloc_counter::measure(|| {
            Encoder::new(std::io::sink())
                .value(v, &EncodeOptions::PREFERRED)
                .map(drop)
        });
        r.unwrap();
        assert!(stats.peak < 1 << 20, "{stats:?}");
    }
    // The bytes are still those of `encode`.
    let mut out = Vec::new();
    EncodeOptions::PREFERRED
        .encode_to_writer(&chunked, &mut out)
        .unwrap();
    assert_eq!(out, utilify_cbor::encode(&chunked));
    // One definite magnitude without the zero chunk, as the serde
    // serializer writes it.
    assert_eq!(&out[..3], [0xc3, 0x5a, 0x01]);
    #[cfg(feature = "serde")]
    assert_eq!(utilify_cbor::to_vec(&chunked).unwrap(), out);
}

/// Async serde writes stay within `max_item_size` at every step.
#[cfg(all(feature = "tokio", feature = "serde"))]
#[test]
fn async_serde_writes_respect_the_limit() {
    use utilify_cbor::EncodeOptions;
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let bytes = Value::Bytes(vec![7; 16 << 20]);
    // Text chunks stream through `collect_str`. (Byte chunks are joined
    // first: serde passes contiguous bytes only; see `Value`'s docs.)
    let chunks = Value::IndefiniteText(vec!["x".repeat(8 << 20); 2]);
    for opts in [
        EncodeOptions::PREFERRED,
        EncodeOptions::DETERMINISTIC,
        EncodeOptions::PREFERRED.self_described(true),
    ] {
        for v in [&bytes, &chunks] {
            let mut w = utilify_cbor::tokio::SequenceWriter::new(tokio::io::sink(), opts.clone())
                .max_item_size(1024);
            let (r, stats) = utilify_alloc_counter::measure(|| rt.block_on(w.serialize(v)));
            assert!(matches!(
                r.unwrap_err().kind(),
                ErrorKind::ItemTooLarge { limit: 1024 }
            ));
            assert!(stats.peak < 64 * 1024, "{stats:?}");
        }
    }
}

/// Transparent tags count against the serde depth limit.
#[cfg(feature = "serde")]
#[test]
fn tags_count_in_typed_decoding() {
    let one = DecodeOptions::LENIENT.max_depth(1);
    assert!(utilify_cbor::from_slice_with::<Vec<u8>>(&hex("c6 80"), &one).is_err());
    assert!(utilify_cbor::from_slice_with::<Vec<u8>>(&hex("80"), &one).is_ok());
    let zero = DecodeOptions::LENIENT.max_depth(0);
    assert!(utilify_cbor::from_slice_with::<u8>(&hex("c2 41 01"), &zero).is_err());
    assert!(utilify_cbor::from_slice_with::<u8>(&hex("01"), &zero).is_ok());
    assert!(utilify_cbor::from_slice_with::<u8>(&hex("c2 41 01"), &one).is_ok());
}
