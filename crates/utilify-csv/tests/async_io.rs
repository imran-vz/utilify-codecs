//! The async reader and writer (tokio and futures-io) give exactly what
//! the sync ones give, whatever the chunking, with readers and writers that
//! return `Pending` and short reads/writes.
#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use proptest::prelude::*;
use utilify_csv::{
    ByteRecord, Error, ErrorKind, ReadOptions, Reader, StringRecord, WriteOptions, Writer,
};

/// A minimal executor: polls until ready (the futures here make progress
/// on every poll after a `Pending`, waking themselves).
fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

/// Gives `data` in chunks, returning `Pending` before every other chunk.
struct Slow {
    data: Vec<u8>,
    sizes: Vec<usize>,
    i: usize,
    pending: bool,
}

impl Slow {
    fn new(data: &[u8], sizes: &[usize]) -> Slow {
        Slow {
            data: data.to_vec(),
            sizes: sizes.to_vec(),
            i: 0,
            pending: false,
        }
    }

    fn next(&mut self, cx: &mut Context<'_>, room: usize) -> Poll<usize> {
        self.pending = !self.pending;
        if self.pending {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let size = self.sizes[self.i % self.sizes.len()].max(1);
        self.i += 1;
        Poll::Ready(size.min(room).min(self.data.len()))
    }
}

impl tokio::io::AsyncRead for Slow {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let room = buf.remaining();
        match self.next(cx, room) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(n) => {
                let chunk: Vec<u8> = self.data.drain(..n).collect();
                buf.put_slice(&chunk);
                Poll::Ready(Ok(()))
            }
        }
    }
}

impl futures_io::AsyncRead for Slow {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        match self.next(cx, buf.len()) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(n) => {
                for (d, s) in buf.iter_mut().zip(self.data.drain(..n)) {
                    *d = s;
                }
                Poll::Ready(Ok(n))
            }
        }
    }
}

/// Takes at most 3 bytes per write, after a `Pending`.
#[derive(Default)]
struct SlowSink {
    out: Vec<u8>,
    pending: bool,
    closed: bool,
}

impl SlowSink {
    fn take(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.pending = !self.pending;
        if self.pending {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let n = buf.len().min(3);
        self.out.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }
}

impl tokio::io::AsyncWrite for SlowSink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.take(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.closed = true;
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncWrite for SlowSink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.take(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.closed = true;
        Poll::Ready(Ok(()))
    }
}

type Records = Result<(Option<StringRecord>, Vec<StringRecord>), Error>;

fn sync_read(data: &[u8], opts: &ReadOptions) -> Records {
    let mut r = Reader::new(data, opts)?;
    let h = r.headers()?.cloned();
    let mut out = Vec::new();
    let mut rec = StringRecord::new();
    while r.read_record(&mut rec)? {
        out.push(rec.clone());
    }
    Ok((h, out))
}

macro_rules! async_read {
    ($m:ident, $data:expr, $sizes:expr, $opts:expr) => {
        block_on(async {
            let mut r = utilify_csv::$m::AsyncReader::new(Slow::new($data, $sizes), $opts)?;
            let h = r.headers().await?.cloned();
            let mut out = Vec::new();
            let mut rec = StringRecord::new();
            while r.read_record(&mut rec).await? {
                out.push(rec.clone());
            }
            Ok::<_, Error>((h, out))
        })
    };
}

fn input() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(
        prop_oneof![
            Just(b','),
            Just(b'"'),
            Just(b'\r'),
            Just(b'\n'),
            Just(b'a'),
            Just(0xC3),
            Just(0xA9),
            Just(0xFF),
            any::<u8>(),
        ],
        0..60,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn async_readers_mirror_the_sync_one(
        data in input(),
        sizes in prop::collection::vec(1usize..6, 1..3),
        lenient in any::<bool>(),
    ) {
        let opts = if lenient { ReadOptions::LENIENT } else { ReadOptions::RFC4180 };
        let want = sync_read(&data, &opts);
        prop_assert_eq!(&async_read!(tokio, &data, &sizes, &opts), &want);
        prop_assert_eq!(&async_read!(futures, &data, &sizes, &opts), &want);
    }

    #[test]
    fn async_writers_mirror_the_sync_one(
        recs in prop::collection::vec(prop::collection::vec("[a,\"\r\n]{0,5}", 2), 0..5),
    ) {
        let mut w = Writer::from_writer(Vec::new());
        for r in &recs {
            w.write_record(r).unwrap();
        }
        let want = w.into_inner().unwrap();
        let tokio_out = block_on(async {
            let mut w = utilify_csv::tokio::AsyncWriter::from_writer(SlowSink::default());
            for r in &recs {
                w.write_record(r).await.unwrap();
            }
            w.shutdown().await.unwrap();
            let sink = w.into_inner().await.unwrap();
            assert!(sink.closed);
            sink.out
        });
        prop_assert_eq!(&tokio_out, &want);
        let futures_out = block_on(async {
            let mut w = utilify_csv::futures::AsyncWriter::new(SlowSink::default(), &WriteOptions::RFC4180).unwrap();
            for r in &recs {
                w.write_record(r).await.unwrap();
            }
            w.into_inner().await.unwrap().out
        });
        prop_assert_eq!(&futures_out, &want);
    }
}

#[test]
fn limits_and_errors_are_the_same() {
    let opts = ReadOptions::RFC4180.max_record_len(4).has_headers(false);
    let data = b"ab\r\nabcdef\r\n";
    let want = sync_read(data, &opts).unwrap_err();
    assert!(matches!(want.kind(), ErrorKind::LimitExceeded { .. }));
    assert_eq!(async_read!(tokio, data, &[1], &opts).unwrap_err(), want);
    assert_eq!(async_read!(futures, data, &[2], &opts).unwrap_err(), want);
    assert!(
        utilify_csv::tokio::AsyncReader::new(
            Slow::new(b"", &[1]),
            &ReadOptions::RFC4180.quote(Some(','))
        )
        .is_err()
    );
}

#[test]
fn tokio_runtime_and_byte_records() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut r = utilify_csv::tokio::AsyncReader::from_reader(&b"h,i\r\n\xff,x\r\n"[..]);
        assert_eq!(
            r.byte_headers().await.unwrap().unwrap(),
            &ByteRecord::from(vec!["h", "i"])
        );
        let mut rec = ByteRecord::new();
        assert!(r.read_byte_record(&mut rec).await.unwrap());
        assert_eq!(rec.get(0), Some(&b"\xff"[..]));
        assert!(!r.read_byte_record(&mut rec).await.unwrap());
        assert!(r.is_done());
    });
}

#[cfg(feature = "serde")]
#[test]
fn async_serde() {
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct Row {
        a: u8,
        b: String,
    }
    let rows = vec![
        Row {
            a: 1,
            b: "x,y".into(),
        },
        Row {
            a: 2,
            b: String::new(),
        },
    ];
    let bytes = block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(SlowSink::default());
        for r in &rows {
            w.ready().await.unwrap();
            w.serialize(r).unwrap();
        }
        w.into_inner().await.unwrap().out
    });
    assert_eq!(bytes, utilify_csv::to_vec(&rows).unwrap());
    let back = block_on(async {
        let mut r = utilify_csv::futures::AsyncReader::from_reader(Slow::new(&bytes, &[2]));
        let mut out = Vec::new();
        while let Some(row) = r.deserialize_next::<Row>().await.unwrap() {
            out.push(row);
        }
        out
    });
    assert_eq!(back, rows);
}
