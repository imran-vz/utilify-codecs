//! Regression tests for library review round 1: serde stack use per path,
//! expansion budgets of the value types' `Serialize`, name and key
//! charging, `is_human_readable`, cooperative and streaming async I/O,
//! wide integers, `_into` rollback, codec EOF offsets, bounded memory.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use serde::{Deserialize, Serialize};
use utilify_amf::{
    DEFAULT_SERDE_MAX_DEPTH, DecodeOptions, EncodeOptions, ErrorKind, Externalizable,
    ExternalizableRegistry, PartKind, Parts, SingleValue, amf0, amf3,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

fn push_u29(b: &mut Vec<u8>, v: u32) {
    if v < 0x80 {
        b.push(v as u8)
    } else if v < 0x4000 {
        b.extend([(v >> 7) as u8 | 0x80, (v & 0x7f) as u8])
    } else {
        b.extend([
            (v >> 14) as u8 | 0x80,
            (v >> 7) as u8 | 0x80,
            (v & 0x7f) as u8,
        ])
    }
}

/// A body of one byte, then one value.
struct ByteThenValue;

impl Externalizable for ByteThenValue {
    fn next_part(&self, _: &str, p: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        Ok(match p.len() {
            0 => PartKind::Bytes(1),
            1 => PartKind::Value,
            _ => PartKind::End,
        })
    }
}

/// `n` levels of one nesting path (as measured by the stack probe).
fn nested(kind: &str, n: usize) -> Vec<u8> {
    let mut b = Vec::new();
    match kind {
        "object3" => {
            b = [0x0a, 0x0b, 0x01, 0x03, b'x'].repeat(n);
            b.push(0x01);
            b.extend(vec![0x01; n]);
        }
        "sealed3" => {
            b = [0x0a, 0x13, 0x01, 0x03, b'x'].repeat(n);
            b.push(0x01);
        }
        "dense3" => {
            b = [0x09, 0x03, 0x01].repeat(n);
            b.push(0x01);
        }
        "mixed3" => {
            b = [0x09, 0x01, 0x03, b'k'].repeat(n);
            b.push(0x01);
            b.extend(vec![0x01; n]);
        }
        "dict3" => {
            b = [0x11, 0x03, 0x00, 0x04, 0x01].repeat(n);
            b.push(0x01);
        }
        "vector3" => {
            b = [0x10, 0x03, 0x00, 0x01].repeat(n);
            b.push(0x01);
        }
        "ext3" => {
            b.extend([0x0a, 0x07, 0x43]);
            b.extend(b"flex.messaging.io.ArrayCollection");
            for _ in 1..n {
                b.extend([0x0a, 0x01]);
            }
            b.push(0x01);
        }
        "extmulti3" => {
            b.extend([0x0a, 0x07, 0x03, b'M', 0xAA]);
            for _ in 1..n {
                b.extend([0x0a, 0x01, 0xAA]);
            }
            b.push(0x01);
        }
        "ref3" => {
            // [[], [ref 1], [ref 2], ...]: the last expands a chain of n.
            b.push(0x09);
            push_u29(&mut b, ((n as u32 + 1) << 1) | 1);
            b.push(0x01);
            b.extend([0x09, 0x03, 0x01, 0x01]);
            for i in 0..n {
                b.extend([0x09, 0x03, 0x01, 0x09]);
                push_u29(&mut b, (i as u32 + 1) << 1);
            }
        }
        "object0" => {
            b = [0x03, 0, 1, b'x'].repeat(n);
            b.push(0x05);
            b.extend([0, 0, 9].repeat(n));
        }
        "ecma0" => {
            b = [0x08, 0, 0, 0, 1, 0, 1, b'x'].repeat(n);
            b.push(0x05);
            b.extend([0, 0, 9].repeat(n));
        }
        "strict0" => {
            b = [0x0a, 0, 0, 0, 1].repeat(n);
            b.push(0x05);
        }
        "avm0" => {
            b = [0x0a, 0, 0, 0, 1].repeat(n / 2);
            b.push(0x11);
            b.extend([0x09, 0x03, 0x01].repeat(n - n / 2));
            b.push(0x01);
        }
        _ => panic!("{kind}"),
    }
    b
}

const KINDS: [&str; 13] = [
    "object3",
    "sealed3",
    "dense3",
    "mixed3",
    "dict3",
    "vector3",
    "ext3",
    "extmulti3",
    "ref3",
    "object0",
    "ecma0",
    "strict0",
    "avm0",
];

fn deserialize_all(kind: &str, b: &[u8], opts: &DecodeOptions) -> Vec<Result<(), ErrorKind>> {
    let k = |r: utilify_amf::Result<()>| r.map_err(|e| e.kind().clone());
    if kind.ends_with('0') {
        vec![
            k(amf0::from_slice_with::<serde_json::Value>(b, opts).map(drop)),
            k(amf0::from_slice_with::<amf0::Value>(b, opts).map(drop)),
            k(amf0::from_slice_with::<serde::de::IgnoredAny>(b, opts).map(drop)),
        ]
    } else {
        vec![
            k(amf3::from_slice_with::<serde_json::Value>(b, opts).map(drop)),
            k(amf3::from_slice_with::<amf3::Value>(b, opts).map(drop)),
            k(amf3::from_slice_with::<serde::de::IgnoredAny>(b, opts).map(drop)),
        ]
    }
}

#[test]
fn every_nesting_path_fits_a_small_stack_at_the_default_limit() {
    on_small_stack(|| {
        let opts = DecodeOptions::FLEX
            .externalizable(ExternalizableRegistry::FLEX.with("M", ByteThenValue));
        for kind in KINDS {
            // `ref3` adds the outer array and the empty innermost one.
            let n = if kind == "ref3" {
                DEFAULT_SERDE_MAX_DEPTH - 2
            } else {
                DEFAULT_SERDE_MAX_DEPTH
            };
            for r in deserialize_all(kind, &nested(kind, n), &opts) {
                // serde_json rejects byte parts and non-string keys: any
                // error but a depth error is fine; the point is the stack.
                assert!(
                    !matches!(r, Err(ErrorKind::DepthLimitExceeded { .. })),
                    "{kind}: {r:?}"
                );
            }
            for r in deserialize_all(kind, &nested(kind, n + 1), &opts) {
                assert!(r.is_err(), "{kind} past the limit");
            }
        }
    });
}

#[test]
fn value_serialize_charges_vector_elements_and_keys() {
    // 1,000-element vectors referenced 20,000 times: 20M elements.
    let mut items = vec![amf3::Value::VectorInt(amf3::Vector {
        fixed: false,
        items: vec![0; 1000],
    })];
    items.extend((0..20_000).map(|_| amf3::Value::Reference(1)));
    let v = amf3::Value::from(items);
    let e = serde_json::to_writer(std::io::sink(), &v).unwrap_err();
    assert!(e.to_string().contains("values"), "{e}");
    // 1 MiB keys referenced 129 times: 129 MiB of keys.
    let key = "x".repeat(1 << 20);
    let mut items = vec![amf3::Value::Object(amf3::Object::anonymous(vec![(
        key.into(),
        amf3::Value::Null,
    )]))];
    items.extend((0..129).map(|_| amf3::Value::Reference(1)));
    let e = serde_json::to_writer(std::io::sink(), &amf3::Value::from(items)).unwrap_err();
    assert!(e.to_string().contains("bytes"), "{e}");
    // AMF 0 property names too.
    let key = "x".repeat(1 << 20);
    let mut items = vec![amf0::Value::Object(amf0::Object {
        class_name: None,
        properties: vec![(key, amf0::Value::Null)],
    })];
    items.extend((0..129).map(|_| amf0::Value::Reference(1)));
    let e = serde_json::to_writer(std::io::sink(), &amf0::Value::from(items)).unwrap_err();
    assert!(e.to_string().contains("bytes"), "{e}");
}

#[test]
fn class_names_and_made_up_keys_are_charged() {
    let opts = DecodeOptions::STRICT
        .externalizable(ExternalizableRegistry::new().with("C", SingleValue))
        .max_expanded_bytes(0);
    // Two externalizable objects; the second names "C" through a traits
    // reference.
    let b = b"\x09\x05\x01\x0a\x07\x03C\x01\x0a\x01\x01";
    let e = amf3::from_slice_with::<Vec<amf3::Externalized<()>>>(b, &opts).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::StringExpansionLimitExceeded { limit: 0 }
    );
    // A referenced mixed array's dense indices are made up again.
    let v = amf3::Value::from(vec![
        amf3::Value::Array(amf3::Array {
            associative: vec![("a".into(), amf3::Value::Null)],
            dense: vec![amf3::Value::Null; 10],
        }),
        amf3::Value::Reference(1),
    ]);
    let b = amf3::encode(&v).unwrap();
    let opts = DecodeOptions::STRICT.max_expanded_bytes(1);
    let r = amf3::from_slice_with::<Vec<std::collections::BTreeMap<String, ()>>>(&b, &opts);
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::StringExpansionLimitExceeded { limit: 1 }
    );
}

#[derive(Debug, PartialEq)]
struct Adaptive(u32);

impl Serialize for Adaptive {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            s.serialize_str(&self.0.to_string())
        } else {
            s.serialize_u32(self.0)
        }
    }
}

impl<'de> Deserialize<'de> for Adaptive {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            let s = String::deserialize(d)?;
            s.parse().map(Adaptive).map_err(serde::de::Error::custom)
        } else {
            u32::deserialize(d).map(Adaptive)
        }
    }
}

#[test]
fn not_human_readable_both_ways() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Holder {
        a: Adaptive,
    }
    let h = Holder { a: Adaptive(7) };
    assert_eq!(
        amf0::from_slice::<Holder>(&amf0::to_vec(&h).unwrap()).unwrap(),
        h
    );
    assert_eq!(
        amf3::from_slice::<Holder>(&amf3::to_vec(&h).unwrap()).unwrap(),
        h
    );
    let mut ser = amf3::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
    h.serialize(&mut ser).unwrap();
    assert_eq!(amf3::from_slice::<Holder>(&ser.into_inner()).unwrap(), h);
}

#[test]
fn wide_integers_round_trip() {
    for i in [1u128 << 64, 1 << 80, 1 << 127] {
        assert_eq!(
            amf3::from_slice::<u128>(&amf3::to_vec(&i).unwrap()).unwrap(),
            i
        );
        assert_eq!(
            amf0::from_slice::<u128>(&amf0::to_vec(&i).unwrap()).unwrap(),
            i
        );
    }
    for i in [-(1i128 << 64), -(1 << 100), i128::MIN] {
        assert_eq!(
            amf3::from_slice::<i128>(&amf3::to_vec(&i).unwrap()).unwrap(),
            i
        );
    }
    // Still rejected when out of range for the target.
    assert!(amf3::from_slice::<u64>(&amf3::to_vec(&(1u128 << 64)).unwrap()).is_err());
}

#[test]
fn encode_into_leaves_the_buffer_on_error() {
    let mut b = vec![77];
    let v = amf3::Value::from(vec![amf3::Value::Null, amf3::Value::Reference(9)]);
    assert!(amf3::encode_into(&v, &mut b, &EncodeOptions::DEFAULT).is_err());
    assert_eq!(b, [77]);
    let v = amf0::Value::from(vec![amf0::Value::Null, amf0::Value::Reference(9)]);
    assert!(amf0::encode_into(&v, &mut b, &EncodeOptions::DEFAULT).is_err());
    assert_eq!(b, [77]);
    // Codecs too.
    use tokio_util::codec::Encoder;
    let mut dst = bytes::BytesMut::from(&b"x"[..]);
    let bad = amf3::Value::from(vec![amf3::Value::Reference(5)]);
    assert!(amf3::Codec::default().encode(&bad, &mut dst).is_err());
    assert_eq!(&dst[..], b"x");
}

#[test]
fn codec_eof_offsets_match_the_slice_decoders() {
    use tokio_util::codec::Decoder;
    for data in [vec![0x06, 0x07, b'a'], vec![0x09, 0x03, 0x01, 0x05, 0]] {
        let a = amf3::decode(&data).unwrap_err();
        let b = amf3::Codec::default()
            .decode_eof(&mut bytes::BytesMut::from(data.as_slice()))
            .unwrap_err();
        assert_eq!(a, b, "{data:?}");
    }
    let data = [0x02, 0, 3, b'a'];
    let a = amf0::decode(&data).unwrap_err();
    let b = amf0::Codec::default()
        .decode_eof(&mut bytes::BytesMut::from(&data[..]))
        .unwrap_err();
    assert_eq!(a, b);
}

/// An always-ready reader and writer that counts calls.
struct Ready {
    data: Vec<u8>,
    pos: usize,
    reads: usize,
    written: Vec<u8>,
    largest_write: usize,
}

impl Ready {
    fn new(data: Vec<u8>) -> Self {
        Ready {
            data,
            pos: 0,
            reads: 0,
            written: Vec::new(),
            largest_write: 0,
        }
    }
}

impl futures_io::AsyncRead for Ready {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        self.reads += 1;
        let n = buf.len().min(self.data.len() - self.pos);
        let pos = self.pos;
        buf[..n].copy_from_slice(&self.data[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(n))
    }
}

impl tokio::io::AsyncRead for Ready {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.reads += 1;
        let n = buf.remaining().min(self.data.len() - self.pos);
        let pos = self.pos;
        buf.put_slice(&self.data[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncWrite for Ready {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.largest_write = self.largest_write.max(buf.len());
        self.written.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncWrite for Ready {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.largest_write = self.largest_write.max(buf.len());
        self.written.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Polls `f` to completion, returning the result and the number of polls.
fn poll_all<T>(mut f: Pin<Box<dyn Future<Output = T> + '_>>) -> (T, usize) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut polls = 0;
    loop {
        polls += 1;
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return (v, polls);
        }
    }
}

#[test]
fn async_readers_yield_on_always_ready_input() {
    // An array of 100,000 nulls: one small read per element.
    let n = 100_000u32;
    let mut b = vec![0x09];
    push_u29(&mut b, (n << 1) | 1);
    b.push(0x01);
    b.extend(vec![0x01; n as usize]);
    for tokio in [false, true] {
        let mut r = Ready::new(b.clone());
        let opts = DecodeOptions::STRICT;
        let (v, polls) = {
            let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
                Box::pin(async { amf3::tokio::Reader::new(&mut r, &opts).read_value().await })
            } else {
                Box::pin(async {
                    amf3::futures_io::Reader::new(&mut r, &opts)
                        .read_value()
                        .await
                })
            };
            poll_all(f)
        };
        let v = v.unwrap().unwrap();
        assert_eq!(v.as_array().unwrap().dense.len(), n as usize);
        // Each poll made at most a budget's worth of reads.
        assert!(polls >= r.reads / 65, "{polls} polls for {} reads", r.reads);
        assert_eq!(r.pos, b.len());
    }
}

#[test]
fn async_writers_stream_in_bounded_pieces() {
    let big = amf3::Value::from(vec![
        amf3::Value::ByteArray(vec![7; 4 << 20]),
        amf3::Value::from("s".repeat(1 << 20)),
        amf3::Value::VectorDouble(amf3::Vector {
            fixed: false,
            items: vec![1.5; 200_000],
        }),
    ]);
    let expected = amf3::encode(&big).unwrap();
    for tokio in [false, true] {
        let mut w = Ready::new(Vec::new());
        let opts = EncodeOptions::DEFAULT;
        let ((r, polls), stats) = utilify_alloc_counter::measure(|| {
            let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
                Box::pin(async {
                    amf3::tokio::Writer::new(&mut w, &opts)
                        .write_value(&big)
                        .await
                })
            } else {
                Box::pin(async {
                    amf3::futures_io::Writer::new(&mut w, &opts)
                        .write_value(&big)
                        .await
                })
            };
            poll_all(f)
        });
        r.unwrap();
        assert_eq!(w.written, expected);
        assert!(w.largest_write <= 64 * 1024, "{}", w.largest_write);
        assert!(polls > 10, "{polls}");
        // The writer's own buffer grew to hold the output; apart from
        // that, the encoder used little memory.
        let encoder_peak = stats.peak.saturating_sub(w.written.capacity());
        assert!(encoder_peak < 256 * 1024, "{stats:?}");
    }
    // AMF 0 with AVM+ values too.
    let v0 = amf0::Value::from(vec![
        amf0::Value::LongString("l".repeat(1 << 20)),
        amf0::Value::AvmPlus(Box::new(amf3::Value::ByteArray(vec![1; 1 << 20]))),
    ]);
    let mut w = Ready::new(Vec::new());
    let (r, _) = poll_all(Box::pin(async {
        amf0::futures_io::Writer::new(&mut w, &EncodeOptions::DEFAULT)
            .write_value(&v0)
            .await
    }));
    r.unwrap();
    assert_eq!(w.written, amf0::encode(&v0).unwrap());
    assert!(w.largest_write <= 64 * 1024);
}

#[test]
fn async_serde_writers_have_a_finite_buffer() {
    let opts = EncodeOptions::DEFAULT.max_buffered_bytes(1000);
    let mut w = Ready::new(Vec::new());
    let (r, _) = poll_all(Box::pin(async {
        amf3::tokio::Writer::new(&mut w, &opts)
            .serialize(&vec![0u8; 2000])
            .await
    }));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::Unencodable { .. }
    ));
    assert!(w.written.is_empty());
    let (r, _) = poll_all(Box::pin(async {
        amf0::futures_io::Writer::new(&mut w, &opts)
            .serialize(&"ok")
            .await
    }));
    r.unwrap();
    assert_eq!(w.written, amf0::to_vec(&"ok").unwrap());
}

#[test]
fn readers_memory_follows_the_bytes_received() {
    // A byte array claiming 2^28 - 1 bytes with 10 present.
    let mut b = vec![0x0C, 0xFF, 0xFF, 0xFF, 0xFF];
    b.extend([0; 10]);
    // (Past the default `max_value_bytes`, it is refused before reading.)
    let err = amf3::read_value(&mut b.as_slice(), &DecodeOptions::STRICT).unwrap_err();
    assert!(matches!(
        err.kind(),
        ErrorKind::ValueSizeLimitExceeded { .. }
    ));
    let opts = DecodeOptions::STRICT.max_value_bytes(usize::MAX);
    let (r, stats) = utilify_alloc_counter::measure(|| amf3::read_value(&mut b.as_slice(), &opts));
    assert!(r.unwrap_err().is_eof());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

#[test]
fn serde_json_output_depth_is_bounded() {
    let mut deep = [0x09, 0x03, 0x01].repeat(200);
    deep.push(0x01);
    let v = amf3::decode(&deep).unwrap();
    let e = utilify_amf::json::amf3_to_serde_json(&v).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::DepthLimitExceeded { limit: 128 });
    let opts = utilify_amf::json::ToJsonOptions::DEFAULT.serde_json_max_depth(300);
    on_small_stack(move || {
        let j = utilify_amf::json::amf3_to_serde_json_with(&v, &opts).unwrap();
        // Ours dismantles failed conversions iteratively; this one the
        // caller drops (200 levels is fine).
        drop(j);
    });
}
