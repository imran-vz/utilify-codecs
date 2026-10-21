//! Regression tests for library review round 2.
#![cfg(all(feature = "tokio", feature = "serde", feature = "serde_json"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use utilify_csv::{
    ErrorKind, FlattenOptions, Limit, ReadOptions, Reader, SliceReader, StringRecord, WriteOptions,
    Writer,
};

fn once<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = once(f.as_mut()) {
            return v;
        }
    }
}

fn objects(n: usize) -> Value {
    let mut v = Value::Null;
    for _ in 0..n {
        v = Value::Object(Map::from_iter([("x".into(), v)]));
    }
    v
}

/// Takes a value apart without recursion (serde_json drops recursively).
fn dismantle(mut v: Value) {
    let mut stack = Vec::new();
    loop {
        match &mut v {
            Value::Array(a) => stack.append(a),
            Value::Object(o) => {
                let keys: Vec<String> = o.keys().cloned().collect();
                for k in keys {
                    if let Some(c) = o.remove(&k) {
                        stack.push(c);
                    }
                }
            }
            _ => {}
        }
        match stack.pop() {
            Some(n) => v = n,
            None => return,
        }
    }
}

fn small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// Finding 1: values kept whole are capped at 128 levels, all checked
/// before any is copied, and a kept 128-level value drops on 512 KiB.
#[test]
fn retained_depth_is_capped() {
    small_stack(|| {
        let root = Value::Object(Map::from_iter([
            ("a".into(), objects(1024)),
            ("b".into(), objects(1025)),
        ]));
        let opts = FlattenOptions::DEFAULT.keep_arrays(true).max_levels(1);
        let e = utilify_csv::json::flatten(&root, &opts).unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::DepthLimit { limit: 128 });
        let ok = Value::Object(Map::from_iter([("keep".into(), objects(128))]));
        let flat = utilify_csv::json::flatten(&ok, &opts).unwrap();
        assert_eq!(flat.len(), 1);
        // The result drops normally on the small stack.
        drop(flat);
        dismantle(root);
        dismantle(ok);
    });
}

/// Findings 2 and 10: a header that is not text stops text iterators after
/// one error, with the input position of the bad byte.
#[test]
fn bad_header_text() {
    let data = &b"\xff\r\nx\r\n"[..];
    let mut r = Reader::from_reader(data);
    assert_eq!(r.records().take(5).count(), 1);
    let mut r = SliceReader::new(data, &ReadOptions::RFC4180).unwrap();
    assert_eq!(r.records().take(5).count(), 1);
    let mut r = Reader::from_reader(data);
    assert_eq!(r.deserialize::<(String,)>().take(5).count(), 1);
    let mut r = SliceReader::new(data, &ReadOptions::RFC4180).unwrap();
    assert_eq!(r.deserialize::<(String,)>().take(5).count(), 1);
    // Byte reads still work.
    let mut r = Reader::from_reader(data);
    assert!(r.headers().is_err());
    assert_eq!(r.byte_records().count(), 1);
    // Positions are those of the input.
    let mut r = Reader::from_reader(&b"a,\xff\r\nx,y\r\n"[..]);
    let e = r.headers().unwrap_err();
    let want = ReadOptions::RFC4180
        .read_bytes(b"a,\xff\r\nx,y\r\n")
        .unwrap_err();
    assert_eq!(e, want);
    assert_eq!(e.position().unwrap().byte, 2);
}

/// Finding 3: serde collects names and formats fields within the limits.
#[test]
fn serde_collects_within_limits() {
    let start = Instant::now();
    let row = BTreeMap::from([("x".repeat(8 << 20), 1)]);
    let opts = WriteOptions::RFC4180.max_record_len(16).max_fields(1);
    let mut w = Writer::new(Vec::new(), &opts).unwrap();
    let e = w.serialize(&row).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::LimitExceeded { .. }));
    let two = BTreeMap::from([("a", 1), ("b", 2)]);
    let mut w = Writer::new(Vec::new(), &opts.max_record_len(1 << 10)).unwrap();
    assert_eq!(
        w.serialize(&two).unwrap_err().kind(),
        &ErrorKind::LimitExceeded {
            limit: Limit::Fields,
            max: 1
        }
    );
    struct Big;
    impl std::fmt::Display for Big {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            for _ in 0..8192 {
                f.write_str(&"x".repeat(1024))?;
            }
            Ok(())
        }
    }
    impl serde::Serialize for Big {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(self)
        }
    }
    let mut w = Writer::new(Vec::new(), &WriteOptions::RFC4180.max_record_len(16)).unwrap();
    assert!(matches!(
        w.serialize(&Big).unwrap_err().kind(),
        ErrorKind::LimitExceeded { .. }
    ));
    // Within the default 64 MiB limit, the 8 MiB field is fine.
    assert_eq!(
        utilify_csv::to_string(&vec![(Big,)])
            .map(|s| s.len())
            .unwrap(),
        (8 << 20) + 2
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    // A Display error is an error, not a truncated field.
    struct Bad;
    impl std::fmt::Display for Bad {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("partial")?;
            Err(std::fmt::Error)
        }
    }
    impl serde::Serialize for Bad {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(self)
        }
    }
    assert!(utilify_csv::to_string(&vec![(Bad,)]).is_err());
}

#[derive(Default, Debug)]
struct State {
    bytes: Vec<u8>,
    closed: bool,
    fail: bool,
    pending: bool,
}

#[derive(Clone, Debug)]
struct Sink(Arc<Mutex<State>>);

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        let mut s = self.0.lock().unwrap();
        if s.closed {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if s.fail {
            s.fail = false;
            return Poll::Ready(Err(io::ErrorKind::Other.into()));
        }
        if s.pending {
            return Poll::Pending;
        }
        s.bytes.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.lock().unwrap().closed = true;
        Poll::Ready(Ok(()))
    }
}

/// Finding 4: shutdown does not close the inner writer after a failed
/// flush.
#[test]
fn shutdown_after_failed_flush() {
    block_on(async {
        let state = Arc::new(Mutex::new(State {
            fail: true,
            ..State::default()
        }));
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink(state.clone()));
        w.write_record(["abcdef"]).await.unwrap();
        assert!(w.shutdown().await.is_err());
        assert!(!state.lock().unwrap().closed);
        w.shutdown().await.unwrap();
        let s = state.lock().unwrap();
        assert!(s.closed);
        assert_eq!(s.bytes, b"abcdef\r\n");
    });
}

/// Finding 5: oversized fields are refused by length, scans and the
/// error-path encoding are budgeted.
#[test]
fn field_checks_are_bounded_per_poll() {
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink(Arc::default()));
        let field = "x".repeat(64 << 20);
        let start = Instant::now();
        let mut f = std::pin::pin!(w.write_field(&field));
        let r = once(f.as_mut());
        assert!(matches!(
            r,
            Poll::Ready(Err(ref e)) if matches!(e.kind(), ErrorKind::LimitExceeded { .. })
        ));
        assert!(start.elapsed() < Duration::from_millis(100));
    });
    block_on(async {
        let state = Arc::new(Mutex::new(State {
            fail: true,
            ..State::default()
        }));
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink(state.clone()));
        let field = "x".repeat(16 << 20);
        {
            let start = Instant::now();
            let mut f = std::pin::pin!(w.write_field(&field));
            assert!(once(f.as_mut()).is_pending());
            assert!(start.elapsed() < Duration::from_millis(500));
            // Completes (the field accepted, the I/O error reported).
            let r = loop {
                if let Poll::Ready(r) = once(f.as_mut()) {
                    break r;
                }
            };
            assert!(r.unwrap_err().is_io());
        }
        w.end_record().await.unwrap();
        w.flush().await.unwrap();
        assert_eq!(state.lock().unwrap().bytes.len(), (16 << 20) + 2);
    });
}

/// Finding 6: into_inner gives the writer back on error.
#[test]
fn into_inner_error_returns_the_writer() {
    #[derive(Clone, Default, Debug)]
    struct Blocked(Arc<Mutex<(bool, Vec<u8>)>>);
    impl io::Write for Blocked {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let mut s = self.0.lock().unwrap();
            if s.0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            s.1.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let sink = Blocked::default();
    let state = sink.0.clone();
    state.lock().unwrap().0 = true;
    let mut w = Writer::from_writer(sink);
    w.write_record(["abcdef"]).unwrap();
    let e = w.into_inner().unwrap_err();
    assert_eq!(e.error().kind(), &ErrorKind::Io(io::ErrorKind::WouldBlock));
    let w = e.into_writer();
    state.lock().unwrap().0 = false;
    w.into_inner().unwrap();
    assert_eq!(state.lock().unwrap().1, b"abcdef\r\n");
    // Async too.
    block_on(async {
        let state = Arc::new(Mutex::new(State {
            fail: true,
            ..State::default()
        }));
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink(state.clone()));
        w.write_record(["x"]).await.unwrap();
        let w = w.into_inner().await.unwrap_err().into_writer();
        w.into_inner().await.unwrap();
        assert_eq!(state.lock().unwrap().bytes, b"x\r\n");
    });
}

/// Finding 7: zero-field records are within the record limit too.
#[test]
fn zero_field_records_are_limited() {
    let opts = WriteOptions::RFC4180.flexible(true).max_record_len(0);
    assert!(matches!(
        opts.write(&[Vec::<&str>::new()]).unwrap_err().kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::RecordLen,
            ..
        }
    ));
    let j = utilify_csv::JsonToCsvOptions::RFC4180.write(WriteOptions::RFC4180.max_record_len(1));
    assert!(utilify_csv::json::json_to_csv(&serde_json::json!([[]]), &j).is_err());
}

/// Finding 8: a field-count error at the end is reported once.
#[test]
fn final_field_count_once() {
    let opts = ReadOptions::RFC4180.has_headers(false);
    let mut rec = StringRecord::new();
    let mut r = SliceReader::from_str("a,b\r\nx", &opts).unwrap();
    assert!(r.read_record(&mut rec).unwrap());
    assert!(r.read_record(&mut rec).is_err());
    assert!(!r.read_record(&mut rec).unwrap());
    assert!(!r.read_record(&mut rec).unwrap());
}

/// Finding 9: unit targets do not swallow fields.
#[test]
fn unit_targets() {
    #[derive(Debug, serde::Deserialize)]
    struct Unit;
    assert!(utilify_csv::from_str::<Vec<Unit>>("a,b\r\nx,y\r\n").is_err());
    assert!(utilify_csv::from_str::<Vec<()>>("a,b\r\nx,y\r\n").is_err());
    assert_eq!(
        utilify_csv::from_str::<Vec<()>>("a\r\n\"\"\r\n").unwrap(),
        [()]
    );
}

/// A write_record interrupted by an I/O error mid-record is still
/// accepted whole, so a retried flush delivers exactly one record.
#[test]
fn record_completed_on_delivery_error() {
    let state = Arc::new(Mutex::new(State::default()));
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink(state.clone()));
        let big = "y".repeat(20 << 10);
        state.lock().unwrap().fail = true;
        let e = w.write_record([big.as_str(), "tail"]).await.unwrap_err();
        assert!(e.is_io());
        w.flush().await.unwrap();
        w.write_record(["z", "z"]).await.unwrap();
        w.flush().await.unwrap();
    });
    let bytes = state.lock().unwrap().bytes.clone();
    let rows = ReadOptions::RFC4180
        .has_headers(false)
        .read_bytes(&bytes)
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][1], "tail");
}
