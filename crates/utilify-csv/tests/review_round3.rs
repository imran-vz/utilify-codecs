//! Regression tests for library review round 3.
#![cfg(all(feature = "tokio", feature = "serde"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use serde::Serialize;
use utilify_csv::{
    ByteRecord, ErrorKind, ReadOptions, Serializer, StringRecord, WriteOptions, Writer,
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

/// Finding 1: every accepting call drains earlier output first, so a
/// writer that cannot deliver retains at most 8 KiB plus one record.
#[test]
fn accepting_calls_drain_first() {
    #[derive(Serialize)]
    struct Row<'a> {
        x: &'a str,
    }
    let big = "x".repeat(8000);
    let row = Row { x: &big };
    let opts = WriteOptions::RFC4180.max_record_len(8192);
    let mut w = Writer::new(Blocked, &opts).unwrap();
    for _ in 0..100 {
        let _ = row.serialize(Serializer::new(&mut w));
    }
    assert!(
        w.bytes_written() <= (8 << 10) + 2 * 8192,
        "{}",
        w.bytes_written()
    );

    let opts = WriteOptions::RFC4180.flexible(true).max_record_len(2);
    let mut w = Writer::new(Blocked, &opts).unwrap();
    for _ in 0..50_000 {
        let _ = w.end_record();
    }
    assert!(w.bytes_written() <= (8 << 10) + 2, "{}", w.bytes_written());

    let mut w = Writer::new(Blocked, &WriteOptions::RFC4180).unwrap();
    for _ in 0..10_000 {
        let _ = w.write_field("abcdef");
        let _ = w.serialize(&("a", 1));
    }
    assert!(w.bytes_written() <= (8 << 10) + 64, "{}", w.bytes_written());
}

/// Finding 2: a field of continuation bytes is scanned in budgeted pieces
/// like any other.
#[test]
fn continuation_bytes_scan_in_pieces() {
    block_on(async {
        let raw = vec![0x80u8; 16 << 20];
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Vec::new());
        let mut f = std::pin::pin!(w.write_field(&raw));
        let start = Instant::now();
        assert!(once(f.as_mut()).is_pending());
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "{:?}",
            start.elapsed()
        );
    });
}

/// Finding 3: header and record text conversion is budgeted, and async
/// serialize is a synchronous step bounded by the record limit.
#[test]
fn conversions_are_budgeted() {
    block_on(async {
        let mut data = vec![b'x'; 16 << 20];
        data.extend_from_slice(b"\r\n");
        let mut r = utilify_csv::tokio::AsyncReader::from_reader(data.as_slice());
        r.byte_headers().await.unwrap();
        {
            let start = Instant::now();
            let mut f = std::pin::pin!(r.headers());
            assert!(once(f.as_mut()).is_pending());
            assert!(start.elapsed() < Duration::from_millis(100));
        }
        // The progress is kept: the conversion completes.
        assert_eq!(r.headers().await.unwrap().unwrap().as_str().len(), 16 << 20);

        let mut data = vec![b','; 1_000_000];
        data.extend_from_slice(b"\r\n");
        let mut r = utilify_csv::tokio::AsyncReader::from_reader(data.as_slice());
        r.byte_headers().await.unwrap();
        {
            let mut f = std::pin::pin!(r.headers());
            assert!(once(f.as_mut()).is_pending());
        }
        assert_eq!(r.headers().await.unwrap().unwrap().len(), 1_000_001);

        // A large record converts over several polls.
        let mut data = b"h\r\n".to_vec();
        data.extend(vec![b'y'; 4 << 20]);
        data.extend_from_slice(b"\r\n");
        let mut r = utilify_csv::tokio::AsyncReader::from_reader(data.as_slice());
        r.headers().await.unwrap();
        let mut rec = StringRecord::new();
        let mut polls = 0;
        {
            let mut f = std::pin::pin!(r.read_record(&mut rec));
            loop {
                polls += 1;
                if let Poll::Ready(r) = once(f.as_mut()) {
                    assert!(r.unwrap());
                    break;
                }
            }
        }
        assert!(polls > 10, "{polls} polls");
        assert_eq!(rec.as_str().len(), 4 << 20);

        // serialize is synchronous and needs room.
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Vec::new());
        w.ready().await.unwrap();
        w.serialize(&vec!["x"; 10]).unwrap();
        let e = WriteOptions::RFC4180.max_record_len(16);
        let mut w2 = utilify_csv::tokio::AsyncWriter::new(Vec::new(), &e).unwrap();
        assert!(matches!(
            w2.serialize(&vec!["x"; 1_000_000]).unwrap_err().kind(),
            ErrorKind::LimitExceeded { .. }
        ));
        assert_eq!(w.into_inner().await.unwrap(), b"x,x,x,x,x,x,x,x,x,x\r\n");
    });
}

/// Finding 4: a text conversion that fails after a cancelled byte read is
/// sticky.
#[test]
fn conversion_failure_is_sticky() {
    struct Input(usize);
    impl tokio::io::AsyncRead for Input {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.0 += 1;
            match self.0 {
                1 => b.put_slice(b"\xff,"),
                2 => return Poll::Pending,
                3 => b.put_slice(b"a\r\nx,y\r\n"),
                _ => {}
            }
            Poll::Ready(Ok(()))
        }
    }
    block_on(async {
        let opts = ReadOptions::RFC4180.has_headers(false);
        let mut r = utilify_csv::tokio::AsyncReader::new(Input(0), &opts).unwrap();
        let mut b = ByteRecord::new();
        {
            let mut f = std::pin::pin!(r.read_byte_record(&mut b));
            assert!(once(f.as_mut()).is_pending());
        }
        let mut s = StringRecord::new();
        let e = r.read_record(&mut s).await.unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
        assert_eq!(e.position().unwrap().byte, 0);
        assert_eq!(r.read_record(&mut s).await.unwrap_err(), e);
        assert!(r.is_done());
    });
}

/// The stepped conversion makes progress with any budget, through 4-byte
/// characters and empty fields.
#[test]
fn stepped_conversion_progresses() {
    let text = "😀😀,,é😀\r\n";
    let mut r = utilify_csv::Reader::new(text.as_bytes(), &ReadOptions::RFC4180.has_headers(false))
        .unwrap();
    let rec = r.records().next().unwrap().unwrap();
    assert_eq!(rec, ["😀😀", "", "é😀"]);
    block_on(async {
        let mut r =
            utilify_csv::tokio::AsyncReader::new(text.as_bytes(), &ReadOptions::RFC4180).unwrap();
        assert_eq!(r.headers().await.unwrap().unwrap(), &["😀😀", "", "é😀"]);
    });
}
