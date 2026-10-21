//! Regression tests for library review round 3: the serialisation buffer
//! budget covers probing, captures and `Value` traversal; async writers
//! resume after I/O errors; CPU work is budgeted per poll; externalizable
//! handlers are asked once per part; element deserialisers handle options,
//! newtypes and checked conversions; sync writers and codecs validate
//! first; packets refuse versions their decoder rejects.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::cell::Cell;
use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use serde::Serialize;
use serde::ser::{SerializeMap, SerializeStruct};
use utilify_amf::{
    DecodeOptions, EncodeOptions, ErrorKind, Externalizable, ExternalizableRegistry, PartKind,
    Parts, amf0, amf3, packet,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn poll_once<T>(f: &mut Pin<Box<dyn Future<Output = T> + '_>>) -> Poll<T> {
    f.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

fn finish<T>(mut f: Pin<Box<dyn Future<Output = T> + '_>>) -> (T, usize) {
    let mut polls = 0;
    loop {
        polls += 1;
        if let Poll::Ready(v) = poll_once(&mut f) {
            return (v, polls);
        }
    }
}

/// A writer that fails once with an I/O error after `fail_after` bytes.
#[derive(Default)]
struct Flaky {
    bytes: Vec<u8>,
    fail_after: Option<usize>,
}

impl Flaky {
    fn write(&mut self, b: &[u8]) -> Poll<std::io::Result<usize>> {
        if let Some(limit) = self.fail_after {
            if self.bytes.len() >= limit {
                self.fail_after = None;
                return Poll::Ready(Err(std::io::Error::other("transient")));
            }
            let n = b.len().min(limit - self.bytes.len());
            self.bytes.extend_from_slice(&b[..n]);
            return Poll::Ready(Ok(n));
        }
        self.bytes.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
}

impl tokio::io::AsyncWrite for Flaky {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncWrite for Flaky {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// An always-ready reader handing out `chunk` bytes per call.
struct Source {
    data: Vec<u8>,
    pos: usize,
    chunk: usize,
}

impl tokio::io::AsyncRead for Source {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = buf
            .remaining()
            .min(self.chunk)
            .min(self.data.len() - self.pos);
        let pos = self.pos;
        buf.put_slice(&self.data[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.chunk).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

// ---------------------------------------------------------------------------
// 1. The buffer budget covers every temporary allocation.

/// A struct of a million fields (one static name).
struct Wide;

impl Serialize for Wide {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("Wide", 1_000_000)?;
        for _ in 0..1_000_000 {
            st.serialize_field("f", &())?;
        }
        st.end()
    }
}

/// A map with one key of `n` bytes.
struct LongKey(usize);

impl Serialize for LongKey {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let key = "k".repeat(self.0);
        let mut m = s.serialize_map(Some(1))?;
        m.serialize_entry(key.as_str(), &())?;
        m.end()
    }
}

#[test]
fn the_buffer_budget_covers_probes_captures_and_value_traversal() {
    let opts = EncodeOptions::DEFAULT.max_buffered_bytes(128);
    // A million-field struct: its probed names are charged.
    let (r, stats) = utilify_alloc_counter::measure(|| amf3::to_vec_with(&Wide, &opts));
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::Unencodable { .. }
    ));
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let mut w = Flaky::default();
    let (r, stats) = utilify_alloc_counter::measure(|| {
        finish(Box::pin(async {
            amf3::tokio::Writer::new(&mut w, &opts)
                .serialize(&Wide)
                .await
        }))
        .0
    });
    assert!(r.is_err());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // Long map keys and class names are written, not copied.
    let key = LongKey(8 << 20);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        let mut w = Flaky::default();
        finish(Box::pin(async {
            amf3::tokio::Writer::new(&mut w, &opts)
                .serialize(&key)
                .await
        }))
        .0
    });
    assert!(r.is_err());
    assert!(stats.peak < (8 << 20) + 64 * 1024, "{stats:?}");
    let (r, stats) = utilify_alloc_counter::measure(|| amf0::to_vec_with(&LongKey(8 << 20), &opts));
    assert!(r.is_err());
    assert!(stats.peak < (8 << 20) + 64 * 1024, "{stats:?}");
    let ext = amf3::Externalized {
        class_name: "c".repeat(8 << 20),
        body: (),
    };
    let (r, stats) = utilify_alloc_counter::measure(|| {
        let mut w = Flaky::default();
        finish(Box::pin(async {
            amf3::tokio::Writer::new(&mut w, &opts)
                .serialize(&ext)
                .await
        }))
        .0
    });
    assert!(r.is_err());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // A million-element value: no traversal tables without references.
    let v = amf3::Value::from(vec![amf3::Value::Null; 1_000_000]);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        let mut w = Flaky::default();
        finish(Box::pin(async {
            amf3::tokio::Writer::new(&mut w, &opts).serialize(&v).await
        }))
        .0
    });
    assert!(r.is_err());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let (r, stats) = utilify_alloc_counter::measure(|| serde_json::to_writer(std::io::sink(), &v));
    assert!(r.is_ok());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // With references, the table holds what they need, within the budget.
    let mut items = vec![amf3::Value::Null; 100_000];
    items.push(amf3::Value::from(vec![amf3::Value::Integer(1)]));
    items.push(amf3::Value::Reference(1));
    let v = amf3::Value::from(items);
    let big = EncodeOptions::DEFAULT;
    let b = amf3::to_vec_with(&v, &big).unwrap();
    let back: serde_json::Value = amf3::from_slice(&b).unwrap();
    assert_eq!(back[100_001], serde_json::json!([1]));
    // Configured limits reach the value's traversal through serialize_with.
    let tiny = EncodeOptions::DEFAULT.max_buffered_bytes(8);
    assert!(amf3::to_vec_with(&v.serialize_with(&tiny), &tiny).is_err());
    assert!(serde_json::to_vec(&v.serialize_with(&tiny)).is_err());
    // One reference: one remembered target, however large the value.
    let (r, stats) = utilify_alloc_counter::measure(|| serde_json::to_writer(std::io::sink(), &v));
    assert!(r.is_ok());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

// ---------------------------------------------------------------------------
// 2. Writers resume after an I/O error, like `BufWriter`.

#[test]
fn writers_resume_after_io_errors() {
    let v3 = amf3::Value::from(vec![amf3::Value::from("one"), amf3::Value::from("two")]);
    let v0 = amf0::Value::from(vec![amf0::Value::from("one"), amf0::Value::from("two")]);
    let e3 = amf3::encode(&v3).unwrap();
    let e0 = amf0::encode(&v0).unwrap();
    for fail_after in [0, 2, 5] {
        macro_rules! check {
            ($writer:expr, $value:expr, $expected:expr) => {{
                let mut w = Flaky {
                    fail_after: Some(fail_after),
                    ..Flaky::default()
                };
                {
                    let mut writer = $writer(&mut w);
                    let (r, _) = finish(Box::pin(writer.write_value($value)));
                    assert!(r.unwrap_err().is_io());
                    if fail_after > 0 {
                        // Part of the value is out: flush must not say Ok.
                        let (r, _) = finish(Box::pin(writer.flush()));
                        assert_eq!(r.unwrap_err().kind(), &ErrorKind::PartialWrite);
                    }
                    let (r, _) = finish(Box::pin(writer.write_value($value)));
                    r.unwrap();
                    let (r, _) = finish(Box::pin(writer.flush()));
                    r.unwrap();
                }
                assert_eq!(w.bytes, $expected, "fail after {fail_after}");
            }};
        }
        let opts = EncodeOptions::DEFAULT;
        check!(|w| amf3::tokio::Writer::new(w, &opts), &v3, e3);
        check!(|w| amf3::futures_io::Writer::new(w, &opts), &v3, e3);
        check!(|w| amf0::tokio::Writer::new(w, &opts), &v0, e0);
        check!(|w| amf0::futures_io::Writer::new(w, &opts), &v0, e0);
    }
    // serde values resume the same way.
    let mut w = Flaky {
        fail_after: Some(3),
        ..Flaky::default()
    };
    {
        let mut writer = amf3::tokio::Writer::new(&mut w, &EncodeOptions::DEFAULT);
        let (r, _) = finish(Box::pin(writer.serialize(&("abc", 7))));
        assert!(r.unwrap_err().is_io());
        let (r, _) = finish(Box::pin(writer.serialize(&("abc", 7))));
        r.unwrap();
    }
    assert_eq!(w.bytes, amf3::to_vec(&("abc", 7)).unwrap());
}

// ---------------------------------------------------------------------------
// 3. CPU work is budgeted per poll.

#[test]
fn decoding_and_validation_yield_regularly() {
    // 8M integers: converted in pieces, so many polls each doing a little.
    let n = 2_000_000usize;
    let v = amf3::Value::VectorInt(amf3::Vector {
        fixed: false,
        items: (0..n as i32).collect(),
    });
    let bytes = amf3::encode(&v).unwrap();
    let mut src = Source {
        data: bytes.clone(),
        pos: 0,
        chunk: usize::MAX,
    };
    let opts = DecodeOptions::STRICT;
    let (r, polls) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts).read_value().await
    }));
    assert_eq!(r.unwrap().unwrap(), v);
    // At most 64 reads of 8 KiB per poll.
    assert!(polls >= bytes.len() / (64 * 8 * 1024), "{polls}");
    // Validating 4M AMF 0 nulls before writing yields too.
    let nulls = amf0::Value::from(vec![amf0::Value::Null; 4_000_000]);
    let mut w = Flaky::default();
    let opts = EncodeOptions::DEFAULT;
    let mut writer = amf0::tokio::Writer::new(&mut w, &opts);
    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&nulls));
    assert!(poll_once(&mut f).is_pending());
    let (r, polls) = finish(f);
    r.unwrap();
    assert!(polls > 50, "{polls}");
    drop(writer);
    assert_eq!(w.bytes.len(), 5 + 4_000_000);
}

// ---------------------------------------------------------------------------
// 4. Handlers are asked once per part.

/// `Bytes(3)` on its first call, then `End`, whatever it is shown.
struct Stateful(Mutex<usize>);

impl Externalizable for Stateful {
    fn next_part(&self, _: &str, _: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        let mut calls = self.0.lock().unwrap();
        *calls += 1;
        Ok(if *calls == 1 {
            PartKind::Bytes(3)
        } else {
            PartKind::End
        })
    }
}

static CALLS: AtomicUsize = AtomicUsize::new(0);

struct Counting;

impl Externalizable for Counting {
    fn next_part(&self, _: &str, parts: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        CALLS.fetch_add(1, Ordering::Relaxed);
        Ok(if parts.is_empty() {
            PartKind::Bytes(100)
        } else {
            PartKind::End
        })
    }
}

#[test]
fn handlers_are_asked_once_per_part() {
    let mut bytes = vec![0x0A, 0x07, 0x03, b'S'];
    bytes.extend_from_slice(b"abc");
    for chunk in [1, 2, 64] {
        let opts = DecodeOptions::STRICT
            .externalizable(ExternalizableRegistry::new().with("S", Stateful(Mutex::new(0))));
        let mut src = Source {
            data: bytes.clone(),
            pos: 0,
            chunk,
        };
        let v = amf3::read_value(&mut src, &opts).unwrap().unwrap();
        assert_eq!(
            v.as_object().unwrap().external.as_deref(),
            Some(&[amf3::ExternalPart::Bytes(b"abc".to_vec())][..])
        );
        let opts = DecodeOptions::STRICT
            .externalizable(ExternalizableRegistry::new().with("S", Stateful(Mutex::new(0))));
        let mut src = Source {
            data: bytes.clone(),
            pos: 0,
            chunk,
        };
        let (v, _) = finish(Box::pin(async {
            amf3::tokio::Reader::new(&mut src, &opts).read_value().await
        }));
        assert_eq!(
            v.unwrap().unwrap().as_object().unwrap().external.as_deref(),
            Some(&[amf3::ExternalPart::Bytes(b"abc".to_vec())][..])
        );
    }
    // A 100-byte part read one byte at a time: two calls.
    let mut bytes = vec![0x0A, 0x07, 0x03, b'C'];
    bytes.extend_from_slice(&[7; 100]);
    let opts =
        DecodeOptions::STRICT.externalizable(ExternalizableRegistry::new().with("C", Counting));
    let mut src = Source {
        data: bytes,
        pos: 0,
        chunk: 1,
    };
    CALLS.store(0, Ordering::Relaxed);
    amf3::read_value(&mut src, &opts).unwrap().unwrap();
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
}

// ---------------------------------------------------------------------------
// 5. Element deserialisers.

#[test]
fn vector_elements_handle_options_newtypes_and_conversions() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Wrapped(i32);
    let ints = amf3::encode(&amf3::Value::VectorInt(amf3::Vector {
        fixed: false,
        items: vec![7],
    }))
    .unwrap();
    assert_eq!(
        amf3::from_slice::<Vec<Option<i32>>>(&ints).unwrap(),
        [Some(7)]
    );
    assert_eq!(
        amf3::from_slice::<Vec<Wrapped>>(&ints).unwrap(),
        [Wrapped(7)]
    );
    let doubles = amf3::encode(&amf3::Value::VectorDouble(amf3::Vector {
        fixed: false,
        items: vec![7.0],
    }))
    .unwrap();
    assert_eq!(amf3::from_slice::<Vec<i32>>(&doubles).unwrap(), [7]);
    let halves = amf3::encode(&amf3::Value::VectorDouble(amf3::Vector {
        fixed: false,
        items: vec![7.5],
    }))
    .unwrap();
    assert!(amf3::from_slice::<Vec<i32>>(&halves).is_err());
    assert_eq!(amf3::from_slice::<Vec<f64>>(&halves).unwrap(), [7.5]);
    // Map keys too.
    let m = amf3::to_vec(&std::collections::BTreeMap::from([("a", 1)])).unwrap();
    let back: std::collections::BTreeMap<Option<String>, i32> = amf3::from_slice(&m).unwrap();
    assert_eq!(back[&Some("a".to_string())], 1);
}

// ---------------------------------------------------------------------------
// 6 and 7. Validate before touching the destination.

#[test]
fn sync_writers_and_codecs_validate_first() {
    let bad3 = amf3::Value::from(vec![amf3::Value::Null, amf3::Value::Reference(99)]);
    let bad0 = amf0::Value::from(vec![amf0::Value::Null, amf0::Value::Reference(99)]);
    let mut out = Vec::new();
    assert!(amf3::write_value(&mut out, &bad3, &EncodeOptions::DEFAULT).is_err());
    assert!(amf0::write_value(&mut out, &bad0, &EncodeOptions::DEFAULT).is_err());
    assert!(out.is_empty());
    // serde: a value that fails late writes nothing.
    let late = (1, u64::MAX);
    assert!(amf0::to_writer(&mut out, &late).is_err());
    assert!(out.is_empty());
    use tokio_util::codec::Encoder;
    let mut dst = bytes::BytesMut::with_capacity(1 << 20);
    dst.extend_from_slice(&vec![1; 1 << 20]);
    let cap = dst.capacity();
    assert!(amf3::Codec::default().encode(&bad3, &mut dst).is_err());
    assert!(amf0::Codec::default().encode(&bad0, &mut dst).is_err());
    assert_eq!((dst.len(), dst.capacity()), (1 << 20, cap));
    // Packets: versions the decoder rejects are not encoded.
    let p = packet::Packet {
        version: 42,
        ..packet::Packet::default()
    };
    assert_eq!(
        packet::encode(&p).unwrap_err().kind(),
        &ErrorKind::UnsupportedVersion { version: 42 }
    );
    let _ = Cell::new(0);
}
