//! Regression tests for library review round 4.
#![cfg(all(feature = "tokio", feature = "serde"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::task::{Context, Poll, Waker};

use serde::ser::{Serialize, SerializeSeq, Serializer};
use utilify_csv::{ErrorKind, ReadOptions, StringRecord, WriteOptions, Writer};

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

/// A million-element sequence that counts the elements serialized.
struct Counted<'a>(&'a Cell<usize>);

impl Serialize for Counted<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(1_000_000))?;
        for _ in 0..1_000_000 {
            self.0.set(self.0.get() + 1);
            seq.serialize_element("x")?;
        }
        seq.end()
    }
}

/// Finding 1: the header pass does not walk a sequence's elements; the
/// limits stop the record pass at once.
#[test]
fn header_pass_skips_sequences() {
    let opts = WriteOptions::RFC4180.max_record_len(16).max_fields(1);
    let n = Cell::new(0);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    assert!(w.serialize(&Counted(&n)).is_err());
    assert!(n.get() <= 3, "{} elements visited", n.get());
    let n = Cell::new(0);
    let mut w = utilify_csv::tokio::AsyncWriter::new(Vec::new(), &opts).unwrap();
    assert!(w.serialize(&Counted(&n)).is_err());
    assert!(n.get() <= 3, "{} elements visited", n.get());
}

/// Finding 2: a stored data error wins over backpressure, in serialize
/// and in ready.
#[test]
fn sticky_error_before_backpressure() {
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Vec::new());
        let e = w.serialize(&("a".repeat(9000), "\0")).unwrap_err();
        assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
        assert_eq!(w.serialize(&("b", "c")).unwrap_err(), e);
        assert_eq!(w.ready().await.unwrap_err(), e);
    });
}

/// Finding 3: async text reads reuse the caller's record buffers.
#[test]
fn async_text_reads_reuse_buffers() {
    let mut input = Vec::new();
    for _ in 0..1000 {
        input.extend_from_slice(b"alpha,beta,gamma\r\n");
    }
    block_on(async {
        let opts = ReadOptions::RFC4180.has_headers(false);
        let mut r = utilify_csv::tokio::AsyncReader::new(&input[..], &opts).unwrap();
        let mut rec = StringRecord::new();
        assert!(r.read_record(&mut rec).await.unwrap());
        let p = rec.as_str().as_ptr();
        let mut n = 1;
        while r.read_record(&mut rec).await.unwrap() {
            assert_eq!(rec.as_str().as_ptr(), p, "record {n} reallocated");
            n += 1;
        }
        assert_eq!(n, 1000);
    });
}

#[derive(Debug)]
struct Blocked;

impl io::Write for Blocked {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Finding 4: the documented writer bound (8 KiB + 3 × max_record_len)
/// holds for the first named record, whose header is buffered with it.
#[test]
fn documented_writer_bound() {
    let l = 16_384;
    let opts = WriteOptions::RFC4180.max_record_len(l);
    let mut w = Writer::new(Blocked, &opts).unwrap();
    let row = BTreeMap::from([("k".repeat(16_000), "v".repeat(16_000))]);
    for _ in 0..10 {
        let _ = w.serialize(&row);
    }
    let held = usize::try_from(w.bytes_written()).unwrap();
    assert!(held <= (8 << 10) + 3 * l, "{held} bytes held");
}

#[derive(Debug, Clone, Copy)]
struct Never;

impl io::Write for Never {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tokio::io::AsyncWrite for Never {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Pending
    }
    fn poll_flush(self: std::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: std::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Round 5, finding 1: every accepting method reports the stored data
/// error before trying to deliver (a blocked output would otherwise give
/// `WouldBlock` or `Pending`).
#[test]
fn stored_error_first_everywhere() {
    let poison = ("a".repeat(9000), "\0");
    // Sync.
    let mut w = Writer::new(Never, &WriteOptions::RFC4180).unwrap();
    let e = w.serialize(&poison).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::InvalidOutputCharacter { .. }));
    assert_eq!(w.write_field("x").unwrap_err(), e);
    assert_eq!(w.write_record(["x"]).unwrap_err(), e);
    assert_eq!(
        w.write_byte_record(&utilify_csv::ByteRecord::from(vec!["x"]))
            .unwrap_err(),
        e
    );
    assert_eq!(
        w.write_string_record(&StringRecord::from(vec!["x"]))
            .unwrap_err(),
        e
    );
    assert_eq!(w.end_record().unwrap_err(), e);
    assert_eq!(w.serialize(&("b",)).unwrap_err(), e);
    assert_eq!(
        serde::Serialize::serialize(
            &BTreeMap::from([("k", 1)]),
            utilify_csv::Serializer::new(&mut w)
        )
        .unwrap_err(),
        e
    );
    std::mem::forget(w);
    // Async: each call completes on the first poll with the stored error.
    let mut w = utilify_csv::tokio::AsyncWriter::new(Never, &WriteOptions::RFC4180).unwrap();
    let e = w.serialize(&poison).unwrap_err();
    macro_rules! ready_err {
        ($f:expr) => {{
            let mut f = std::pin::pin!($f);
            match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(Err(got)) => assert_eq!(got, e),
                other => panic!("{other:?}"),
            }
        }};
    }
    ready_err!(w.write_field("x"));
    ready_err!(w.write_record(["x"]));
    let br = utilify_csv::ByteRecord::from(vec!["x"]);
    let sr = StringRecord::from(vec!["x"]);
    ready_err!(w.write_byte_record(&br));
    ready_err!(w.write_string_record(&sr));
    ready_err!(w.end_record());
    ready_err!(w.ready());
    assert_eq!(w.serialize(&("b",)).unwrap_err(), e);
}

/// Round 6, findings 1 and 2: every document serializer entry point checks
/// the stored error and an open record before anything else.
#[test]
fn document_serializer_guards() {
    use serde::Serialize as _;
    // A record left open by write_field (headers off) is not extended.
    let opts = WriteOptions::RFC4180.has_headers(false);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    w.write_field("prefix").unwrap();
    let e = BTreeMap::from([("k", 1)])
        .serialize(utilify_csv::Serializer::new(&mut w))
        .unwrap_err();
    assert!(e.to_string().contains("already open"), "{e}");
    // A poisoned writer: every entry point returns the stored error.
    let mut w = Writer::new(Vec::new(), &WriteOptions::RFC4180).unwrap();
    let e = w.serialize(&("a", "\0")).unwrap_err();
    let big = BTreeMap::from([("k", "x".repeat(100 << 20))]);
    assert_eq!(
        big.serialize(utilify_csv::Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
    assert_eq!(
        Vec::<(u8,)>::new()
            .serialize(utilify_csv::Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
    assert_eq!(
        ().serialize(utilify_csv::Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
    assert_eq!(
        None::<u8>
            .serialize(utilify_csv::Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
    assert_eq!(
        (1, 2)
            .serialize(utilify_csv::Serializer::new(&mut w))
            .unwrap_err(),
        e
    );
}
