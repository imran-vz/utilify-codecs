//! Regression tests for library review round 2: one per-call budget over
//! every inner call, cancellation through persistent adapters, the shared
//! serialisation buffer budget, incremental scheduling of container
//! children, non-human-readable vector elements, and `encode_into`
//! leaving the caller's capacity alone.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use serde::Serialize;
use serde::ser::SerializeSeq;
use utilify_amf::{DecodeOptions, EncodeOptions, ErrorKind, amf0, amf3};

/// Inner calls per poll, as documented by the async modules.
const POLL_BUDGET_FOR_TESTS: usize = 64;

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// A scripted reader/writer: counts calls, can answer `Interrupted`, cap
/// each write, or be pending once at a position.
#[derive(Default)]
struct Io {
    calls: Rc<Cell<usize>>,
    interrupt: usize,
    max: usize,
    bytes: Vec<u8>,
    pos: usize,
    pause_at: Option<usize>,
}

impl Io {
    fn write(&mut self, b: &[u8]) -> Poll<std::io::Result<usize>> {
        self.calls.set(self.calls.get() + 1);
        if self.interrupt > 0 {
            self.interrupt -= 1;
            return Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()));
        }
        if self.pause_at == Some(self.pos) {
            self.pause_at = None;
            return Poll::Pending;
        }
        let n = b
            .len()
            .min(if self.max == 0 { usize::MAX } else { self.max });
        self.pos += n;
        self.bytes.extend_from_slice(&b[..n]);
        Poll::Ready(Ok(n))
    }

    fn read(&mut self, b: &mut [u8]) -> Poll<std::io::Result<usize>> {
        self.calls.set(self.calls.get() + 1);
        if self.interrupt > 0 {
            self.interrupt -= 1;
            return Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()));
        }
        if self.pause_at == Some(self.pos) {
            self.pause_at = None;
            return Poll::Pending;
        }
        let n = b.len().min(self.bytes.len() - self.pos);
        b[..n].copy_from_slice(&self.bytes[self.pos..self.pos + n]);
        self.pos += n;
        Poll::Ready(Ok(n))
    }
}

impl futures_io::AsyncWrite for Io {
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

impl tokio::io::AsyncWrite for Io {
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

impl futures_io::AsyncRead for Io {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        self.read(b)
    }
}

impl tokio::io::AsyncRead for Io {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.read(b.initialize_unfilled()) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(n)) => {
                b.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
        }
    }
}

fn poll_once<T>(f: &mut Pin<Box<dyn Future<Output = T> + '_>>) -> Poll<T> {
    f.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

/// Polls to completion; returns the result and the most inner calls made
/// in one poll.
fn drive<T>(mut f: Pin<Box<dyn Future<Output = T> + '_>>, calls: &Rc<Cell<usize>>) -> (T, usize) {
    let mut most = 0;
    loop {
        let before = calls.get();
        let p = poll_once(&mut f);
        most = most.max(calls.get() - before);
        if let Poll::Ready(v) = p {
            return (v, most);
        }
    }
}

#[test]
fn one_budget_covers_every_inner_call() {
    let v = amf3::Value::ByteArray(vec![7; 100_000]);
    let expected = amf3::encode(&v).unwrap();
    for tokio in [false, true] {
        // A writer that takes one byte per call.
        let mut w = Io {
            max: 1,
            ..Io::default()
        };
        let calls = w.calls.clone();
        let opts = EncodeOptions::DEFAULT;
        let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
            Box::pin(async {
                amf3::tokio::Writer::new(&mut w, &opts)
                    .write_value(&v)
                    .await
            })
        } else {
            Box::pin(async {
                amf3::futures_io::Writer::new(&mut w, &opts)
                    .write_value(&v)
                    .await
            })
        };
        let (r, most) = drive(f, &calls);
        r.unwrap();
        assert!(most <= POLL_BUDGET_FOR_TESTS, "{most}");
        assert_eq!(w.bytes, expected);
        // serde too.
        let mut w = Io {
            max: 1,
            ..Io::default()
        };
        let calls = w.calls.clone();
        let data = serde_bytes::ByteBuf::from(vec![7; 10_000]);
        let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
            Box::pin(async {
                amf3::tokio::Writer::new(&mut w, &opts)
                    .serialize(&data)
                    .await
            })
        } else {
            Box::pin(async {
                amf3::futures_io::Writer::new(&mut w, &opts)
                    .serialize(&data)
                    .await
            })
        };
        let (r, most) = drive(f, &calls);
        r.unwrap();
        assert!(most <= POLL_BUDGET_FOR_TESTS, "{most}");
        // Interrupted calls count too.
        let mut r = Io {
            bytes: vec![1],
            interrupt: 10_000,
            ..Io::default()
        };
        let calls = r.calls.clone();
        let dec = DecodeOptions::STRICT;
        let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
            Box::pin(async { amf3::tokio::Reader::new(&mut r, &dec).read_value().await })
        } else {
            Box::pin(async {
                amf3::futures_io::Reader::new(&mut r, &dec)
                    .read_value()
                    .await
            })
        };
        let (v, most) = drive(f, &calls);
        assert_eq!(v.unwrap(), Some(amf3::Value::Null));
        assert!(most <= POLL_BUDGET_FOR_TESTS, "{most}");
        let mut w = Io {
            interrupt: 10_000,
            ..Io::default()
        };
        let calls = w.calls.clone();
        let f: Pin<Box<dyn Future<Output = _>>> = if tokio {
            Box::pin(async {
                amf3::tokio::Writer::new(&mut w, &opts)
                    .write_value(&amf3::Value::Null)
                    .await
            })
        } else {
            Box::pin(async {
                amf3::futures_io::Writer::new(&mut w, &opts)
                    .write_value(&amf3::Value::Null)
                    .await
            })
        };
        let (r, most) = drive(f, &calls);
        r.unwrap();
        assert!(most <= POLL_BUDGET_FOR_TESTS, "{most}");
        assert_eq!(w.bytes, [0x01]);
    }
}

#[test]
fn readers_survive_a_dropped_future() {
    for tokio in [false, true] {
        // [null, null], pending once after the array header.
        let mut io = Io {
            bytes: vec![0x09, 0x05, 0x01, 0x01, 0x01, 0x04, 0x07],
            pause_at: Some(3),
            ..Io::default()
        };
        let dec = DecodeOptions::STRICT;
        macro_rules! run {
            ($reader:expr) => {{
                let mut reader = $reader;
                {
                    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(reader.read_value());
                    assert!(poll_once(&mut f).is_pending());
                    // Dropped mid-value.
                }
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(reader.read_value());
                let Poll::Ready(v) = poll_once(&mut f) else {
                    panic!()
                };
                drop(f);
                assert_eq!(
                    v.unwrap(),
                    Some(amf3::Value::from(vec![
                        amf3::Value::Null,
                        amf3::Value::Null
                    ]))
                );
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(reader.read_value());
                let Poll::Ready(v) = poll_once(&mut f) else {
                    panic!()
                };
                assert_eq!(v.unwrap(), Some(amf3::Value::Integer(7)));
            }};
        }
        if tokio {
            run!(amf3::tokio::Reader::new(&mut io, &dec));
        } else {
            run!(amf3::futures_io::Reader::new(&mut io, &dec));
        }
        assert_eq!(io.pos, 7);
    }
}

#[test]
fn writers_resume_a_cut_value() {
    let v = amf3::Value::ByteArray(vec![1, 2, 3]);
    // Its encoding does not start with the two bytes delivered.
    let other = amf3::Value::from("x");
    for tokio in [false, true] {
        let mut io = Io {
            max: 2,
            pause_at: Some(2),
            ..Io::default()
        };
        let opts = EncodeOptions::DEFAULT;
        macro_rules! run {
            ($writer:expr) => {{
                let mut writer = $writer;
                {
                    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&v));
                    assert!(poll_once(&mut f).is_pending());
                    // Dropped after two bytes were accepted.
                }
                // flush and another value refuse; the same value resumes.
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.flush());
                let Poll::Ready(r) = poll_once(&mut f) else {
                    panic!()
                };
                drop(f);
                assert_eq!(r.unwrap_err().kind(), &ErrorKind::PartialWrite);
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&other));
                let Poll::Ready(r) = poll_once(&mut f) else {
                    panic!()
                };
                drop(f);
                assert_eq!(r.unwrap_err().kind(), &ErrorKind::PartialWrite);
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&v));
                let Poll::Ready(r) = poll_once(&mut f) else {
                    panic!()
                };
                drop(f);
                r.unwrap();
                let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.flush());
                let Poll::Ready(r) = poll_once(&mut f) else {
                    panic!()
                };
                r.unwrap();
            }};
        }
        if tokio {
            run!(amf3::tokio::Writer::new(&mut io, &opts));
        } else {
            run!(amf3::futures_io::Writer::new(&mut io, &opts));
        }
        // Exactly one copy of the value; nothing duplicated or lost.
        assert_eq!(io.bytes, amf3::encode(&v).unwrap());
    }
    // A value that cannot be encoded is refused before any byte is
    // written, and the writer stays usable.
    let mut io = Io::default();
    let opts = EncodeOptions::DEFAULT;
    let mut writer = amf3::futures_io::Writer::new(&mut io, &opts);
    let bad = amf3::Value::from(vec![amf3::Value::Reference(4)]);
    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&bad));
    let Poll::Ready(r) = poll_once(&mut f) else {
        panic!()
    };
    assert!(r.is_err());
    drop(f);
    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(writer.write_value(&amf3::Value::Null));
    let Poll::Ready(r) = poll_once(&mut f) else {
        panic!()
    };
    r.unwrap();
    drop(f);
    assert_eq!(io.bytes, [0x01]);
}

/// An unknown-length sequence of `n` units.
struct Generated {
    n: usize,
    seen: Cell<usize>,
}

impl Serialize for Generated {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(None)?;
        for _ in 0..self.n {
            seq.serialize_element(&())?;
            self.seen.set(self.seen.get() + 1);
        }
        seq.end()
    }
}

struct GeneratedMap(usize);

impl Serialize for GeneratedMap {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map((0..self.0).filter(|_| true).map(|i| (i, ())))
    }
}

#[test]
fn temporary_buffers_share_the_budget() {
    let opts = EncodeOptions::DEFAULT.max_buffered_bytes(128);
    for a0 in [false, true] {
        let v = Generated {
            n: 4_000_000,
            seen: Cell::new(0),
        };
        let (r, stats) = utilify_alloc_counter::measure(|| {
            if a0 {
                amf0::to_vec_with(&v, &opts)
            } else {
                amf3::to_vec_with(&v, &opts)
            }
        });
        assert!(matches!(
            r.unwrap_err().kind(),
            ErrorKind::Unencodable { .. }
        ));
        assert!(v.seen.get() <= 256, "{}", v.seen.get());
        assert!(stats.peak < 4096, "{stats:?}");
        // Through the async writer, the final buffer shares the budget.
        let mut w = Io::default();
        let mut f: Pin<Box<dyn Future<Output = _>>> = if a0 {
            Box::pin(async { amf0::tokio::Writer::new(&mut w, &opts).serialize(&v).await })
        } else {
            Box::pin(async { amf3::tokio::Writer::new(&mut w, &opts).serialize(&v).await })
        };
        let Poll::Ready(r) = poll_once(&mut f) else {
            panic!()
        };
        assert!(r.is_err());
    }
    // Unknown-length AMF 0 maps too.
    let r = amf0::to_vec_with(&GeneratedMap(1_000_000), &opts);
    assert!(matches!(
        r.unwrap_err().kind(),
        ErrorKind::Unencodable { .. }
    ));
    // Within the budget, unknown lengths still work.
    let small = Generated {
        n: 10,
        seen: Cell::new(0),
    };
    assert_eq!(
        amf3::from_slice::<Vec<()>>(&amf3::to_vec_with(&small, &opts).unwrap())
            .unwrap()
            .len(),
        10
    );
}

#[test]
fn wide_containers_are_scheduled_one_child_at_a_time() {
    let v3 = amf3::Value::from(vec![amf3::Value::Null; 1_000_000]);
    let v0 = amf0::Value::from(vec![amf0::Value::Null; 1_000_000]);
    for a0 in [false, true] {
        let mut w = Io::default();
        let opts = EncodeOptions::DEFAULT;
        let (r, stats) = utilify_alloc_counter::measure(|| {
            let mut f: Pin<Box<dyn Future<Output = _>>> = if a0 {
                Box::pin(async {
                    amf0::tokio::Writer::new(&mut w, &opts)
                        .write_value(&v0)
                        .await
                })
            } else {
                Box::pin(async {
                    amf3::tokio::Writer::new(&mut w, &opts)
                        .write_value(&v3)
                        .await
                })
            };
            loop {
                if let Poll::Ready(r) = poll_once(&mut f) {
                    return r;
                }
            }
        });
        r.unwrap();
        let output = w.bytes.capacity();
        assert!(stats.peak.saturating_sub(output) < 64 * 1024, "{stats:?}");
    }
    // The sync encoders likewise.
    let (_, stats) = utilify_alloc_counter::measure(|| {
        amf3::write_value(&mut std::io::sink(), &v3, &EncodeOptions::DEFAULT).unwrap();
        amf0::write_value(&mut std::io::sink(), &v0, &EncodeOptions::DEFAULT).unwrap();
    });
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

#[test]
fn vector_elements_are_not_human_readable() {
    #[derive(Debug)]
    struct Adaptive(u32);
    impl<'de> serde::Deserialize<'de> for Adaptive {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            if d.is_human_readable() {
                let s = String::deserialize(d)?;
                s.parse().map(Self).map_err(serde::de::Error::custom)
            } else {
                u32::deserialize(d).map(Self)
            }
        }
    }
    let b = amf3::encode(&amf3::Value::VectorInt(amf3::Vector {
        fixed: false,
        items: vec![7],
    }))
    .unwrap();
    assert_eq!(amf3::from_slice::<Vec<Adaptive>>(&b).unwrap()[0].0, 7);
}

#[test]
fn encode_into_keeps_the_capacity_on_error() {
    let mut b = vec![77; 1 << 20];
    b.shrink_to_fit();
    let cap = b.capacity();
    let v = amf3::Value::from(vec![amf3::Value::Null, amf3::Value::Reference(9)]);
    assert!(amf3::encode_into(&v, &mut b, &EncodeOptions::DEFAULT).is_err());
    assert_eq!((b.len(), b.capacity()), (1 << 20, cap));
    let v = amf0::Value::from(vec![amf0::Value::Null, amf0::Value::Reference(9)]);
    assert!(amf0::encode_into(&v, &mut b, &EncodeOptions::DEFAULT).is_err());
    assert_eq!((b.len(), b.capacity()), (1 << 20, cap));
}
