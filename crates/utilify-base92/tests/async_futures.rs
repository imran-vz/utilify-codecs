//! The futures-io adapters mirror the std ones.

#![cfg(feature = "futures-io")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_io::{AsyncRead, AsyncWrite};
use futures_util::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base92::futures_io::{DecoderReader, EncoderWriter};
use utilify_base92::{Error, ErrorKind, Options, decode_with, encode};

/// Returns `Pending` (waking at once) every other call and moves at most
/// `max` bytes per call.
struct Trickle {
    data: Vec<u8>,
    pos: usize,
    max: usize,
    tick: bool,
}

impl Trickle {
    fn new(data: Vec<u8>, max: usize) -> Self {
        Self {
            data,
            pos: 0,
            max,
            tick: false,
        }
    }

    fn pending(&mut self, cx: &mut Context<'_>) -> bool {
        self.tick = !self.tick;
        if self.tick {
            cx.waker().wake_by_ref();
        }
        self.tick
    }
}

impl AsyncRead for Trickle {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.pending(cx) {
            return Poll::Pending;
        }
        let n = self.max.min(buf.len()).min(self.data.len() - self.pos);
        let start = self.pos;
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        self.pos += n;
        Poll::Ready(Ok(n))
    }
}

impl AsyncWrite for Trickle {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.pending(cx) {
            return Poll::Pending;
        }
        let n = self.max.min(buf.len());
        self.data.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 + i / 7) as u8).collect()
}

#[test]
fn round_trip_with_pending_io() {
    tokio_test::block_on(async {
        for (n, max) in [(0, 1), (1, 1), (11, 2), (5000, 3), (20_000, 1500)] {
            let input = data(n);
            let mut enc = EncoderWriter::new(Trickle::new(Vec::new(), max));
            enc.write_all(&input).await.unwrap();
            enc.flush().await.unwrap();
            enc.close().await.unwrap();
            let text = enc.into_inner().data;
            assert_eq!(text, encode(&input).into_bytes());

            let mut dec = DecoderReader::new(Trickle::new(text, max));
            let mut out = Vec::new();
            dec.read_to_end(&mut out).await.unwrap();
            assert_eq!(out, input);
        }
    });
}

#[test]
fn errors_match_slice_decoding() {
    tokio_test::block_on(async {
        for (input, opts) in [
            (&b"Fc_$aOTdKnsM*l"[..], Options::SPEC),
            (b"Fc_$ aO", Options::SPEC),
            (b"}}", Options::LENIENT),
            (b"!!!!!!", Options::SPEC),
            (b"D,~", Options::SPEC),
        ] {
            let want = decode_with(input, opts).unwrap_err();
            let mut dec = DecoderReader::with_options(Trickle::new(input.to_vec(), 1), opts);
            let mut out = Vec::new();
            let err = dec.read_to_end(&mut out).await.unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            let got = *err.get_ref().unwrap().downcast_ref::<Error>().unwrap();
            assert_eq!(got, want);
            // Sticky.
            assert!(dec.read(&mut [0; 4]).await.is_err());
        }
        let mut dec = DecoderReader::with_options(&b"D-\n"[..], Options::LENIENT);
        let mut out = Vec::new();
        dec.read_to_end(&mut out).await.unwrap();
        assert_eq!(out, b"a");
        assert_eq!(
            decode_with("D-", Options::SPEC).unwrap_err().kind(),
            ErrorKind::NonZeroPadding
        );
    });
}

#[test]
fn writer_after_shutdown_and_accessors() {
    tokio_test::block_on(async {
        let mut enc = EncoderWriter::with_options(
            futures_util::io::Cursor::new(Vec::new()),
            Options::SPEC.empty_marker(false),
        );
        assert_eq!(enc.write(b"").await.unwrap(), 0);
        enc.close().await.unwrap();
        assert!(enc.get_ref().get_ref().is_empty());
        assert!(enc.write(b"x").await.is_err());
        // Shutdown is idempotent.
        enc.close().await.unwrap();
        let _ = enc.get_mut();
        assert!(format!("{enc:?}").contains("EncoderWriter"));
        let dec = DecoderReader::new(&b""[..]);
        assert!(format!("{dec:?}").contains("DecoderReader"));
        let _ = dec.get_ref();
        let _ = dec.into_inner();
    });
}

/// An endless, always-ready source of whitespace.
struct Spaces {
    reads: usize,
}

impl AsyncRead for Spaces {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.reads += 1;
        buf.fill(b'\t');
        Poll::Ready(Ok(buf.len()))
    }
}

#[test]
fn whitespace_flood_yields() {
    let mut dec = DecoderReader::with_options(Spaces { reads: 0 }, Options::LENIENT);
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut out = [0u8; 16];
    for _ in 0..3 {
        let before = dec.get_ref().reads;
        assert!(Pin::new(&mut dec).poll_read(&mut cx, &mut out).is_pending());
        let reads = dec.get_ref().reads - before;
        assert!((1..=64).contains(&reads), "{reads} inner reads in one poll");
    }
}

/// Fails once at the `fail_at`-th write, and once at flush and shutdown if
/// asked; then behaves.
struct OneShot {
    out: Vec<u8>,
    calls: usize,
    fail_at: usize,
    fail_end: bool,
    ends: usize,
    interrupt_forever: bool,
}

impl OneShot {
    fn new(fail_at: usize, fail_end: bool) -> Self {
        Self {
            out: Vec::new(),
            calls: 0,
            fail_at,
            fail_end,
            ends: 0,
            interrupt_forever: false,
        }
    }
}

impl AsyncWrite for OneShot {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.interrupt_forever {
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        if self.calls == self.fail_at {
            return Poll::Ready(Err(io::Error::other("once-write")));
        }
        let n = buf.len().min(5);
        self.out.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.fail_end {
            self.fail_end = false;
            return Poll::Ready(Err(io::Error::other("once-flush")));
        }
        Poll::Ready(Ok(()))
    }

    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.fail_end {
            self.fail_end = false;
            return Poll::Ready(Err(io::Error::other("once-close")));
        }
        self.ends += 1;
        Poll::Ready(Ok(()))
    }
}

#[test]
fn close_retries_write_everything() {
    tokio_test::block_on(async {
        let input = data(700);
        let want = encode(&input).into_bytes();
        for fail_at in 1..30 {
            for fail_end in [false, true] {
                let mut enc = EncoderWriter::new(OneShot::new(fail_at, fail_end));
                let mut rest = input.as_slice();
                let mut errors = 0;
                while !rest.is_empty() {
                    match enc.write(rest).await {
                        Ok(n) => rest = &rest[n..],
                        Err(_) => errors += 1,
                    }
                }
                while let Err(e) = enc.close().await {
                    assert!(e.to_string().starts_with("once-"), "{e}");
                    errors += 1;
                    assert!(errors <= 2);
                }
                let sink = enc.into_inner();
                assert_eq!(sink.out, want, "fail_at {fail_at}");
                assert_eq!(sink.ends, 1);
            }
        }
    });
}

#[test]
fn endless_interrupted_writes_yield() {
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut enc = EncoderWriter::new(OneShot::new(0, false));
    // The first write only buffers.
    assert!(matches!(
        Pin::new(&mut enc).poll_write(&mut cx, b"hello world"),
        Poll::Ready(Ok(11))
    ));
    enc.get_mut().interrupt_forever = true;
    for _ in 0..3 {
        let before = enc.get_ref().calls;
        assert!(Pin::new(&mut enc).poll_write(&mut cx, b"x").is_pending());
        assert!(Pin::new(&mut enc).poll_flush(&mut cx).is_pending());
        assert!(Pin::new(&mut enc).poll_close(&mut cx).is_pending());
        let calls = enc.get_ref().calls - before;
        assert!(calls <= 3 * 64, "{calls} inner writes in three polls");
    }
    // Buffered output is kept: once the writer behaves, close writes it.
    enc.get_mut().interrupt_forever = false;
    tokio_test::block_on(async { enc.close().await.unwrap() });
    assert_eq!(enc.get_ref().out, b"Fc_$aOTdKnsM*k");
}

/// Counts wakes.
struct WakeCount(std::sync::atomic::AtomicUsize);

impl std::task::Wake for WakeCount {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Always ready; accepts one byte per call, after `interrupts` `Interrupted`
/// results before each byte.
struct ByteSink {
    out: Vec<u8>,
    calls: usize,
    interrupts: usize,
    left: usize,
}

impl AsyncWrite for ByteSink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.left > 0 {
            self.left -= 1;
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        self.left = self.interrupts;
        self.out.push(buf[0]);
        Poll::Ready(Ok(1))
    }
    fn poll_flush(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.calls += 1;
        Poll::Ready(Ok(()))
    }
    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.calls += 1;
        Poll::Ready(Ok(()))
    }
}

/// Every public poll makes at most 32 inner calls, wakes when it yields,
/// and the output is complete in the end; for a one-byte sink and for one
/// that interrupts 32 times before each byte.
#[test]
fn one_budget_per_poll() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    for interrupts in [0, 32] {
        let wakes = Arc::new(WakeCount(Default::default()));
        let waker = std::task::Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let sink = ByteSink {
            out: Vec::new(),
            calls: 0,
            interrupts,
            left: interrupts,
        };
        let mut enc = EncoderWriter::new(sink);
        let input = data(2000);
        let mut rest = input.as_slice();
        let mut pendings = 0;
        let mut step = |enc: &mut EncoderWriter<ByteSink>, which: u8, rest: &mut &[u8]| {
            let before = enc.get_ref().calls;
            let woke = wakes.0.load(Ordering::Relaxed);
            let p = match which {
                0 => Pin::new(&mut *enc)
                    .poll_write(&mut cx, rest)
                    .map_ok(|n| *rest = &rest[n..]),
                1 => Pin::new(&mut *enc).poll_flush(&mut cx),
                _ => Pin::new(&mut *enc).poll_close(&mut cx),
            };
            let calls = enc.get_ref().calls - before;
            assert!(calls <= 32, "{calls} inner calls in one poll");
            match p {
                Poll::Pending => {
                    assert_eq!(
                        wakes.0.load(Ordering::Relaxed),
                        woke + 1,
                        "Pending without a wake"
                    );
                    true
                }
                Poll::Ready(r) => {
                    r.unwrap();
                    false
                }
            }
        };
        while !rest.is_empty() {
            pendings += usize::from(step(&mut enc, 0, &mut rest));
        }
        while step(&mut enc, 1, &mut rest) {
            pendings += 1;
        }
        while step(&mut enc, 2, &mut rest) {
            pendings += 1;
        }
        assert!(pendings > 10);
        assert_eq!(enc.into_inner().out, encode(&input).into_bytes());
    }
}
