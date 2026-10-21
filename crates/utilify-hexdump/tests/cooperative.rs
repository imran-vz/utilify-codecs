//! The async adapters cooperate: every public `poll_*` call does a bounded
//! amount of work, however small the pieces an always-ready inner stream
//! moves (or however often it is `Interrupted`), and keeps its progress in
//! the adapter, so retries and wakes neither lose nor repeat output.
#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{Error, ErrorKind, Layout, ParseOptions};

/// Inner calls one poll may make: a 64 KiB budget, each call charged at
/// least 256 bytes.
const CALLS_PER_POLL: usize = 256;

/// A writer that is always ready: it takes at most `step` bytes per call,
/// first fails with `Interrupted` `interrupts` times, and fails once with
/// `BrokenPipe` on write call number `fail_at`.
#[derive(Default)]
struct Sink {
    out: Vec<u8>,
    step: usize,
    interrupts: usize,
    fail_at: Option<usize>,
    calls: usize,
}

impl Sink {
    fn new(step: usize) -> Self {
        Sink {
            step,
            ..Sink::default()
        }
    }

    fn write(&mut self, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.fail_at == Some(self.calls) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if self.interrupts > 0 {
            self.interrupts -= 1;
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        let k = self.step.min(buf.len());
        self.out.extend_from_slice(&buf[..k]);
        Poll::Ready(Ok(k))
    }
}

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl futures_io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// An always-ready buffered reader handing out everything it has.
struct Source<'a> {
    data: &'a [u8],
    consumed: usize,
}

impl tokio::io::AsyncRead for Source<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl tokio::io::AsyncBufRead for Source<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        Poll::Ready(Ok(self.get_mut().data))
    }
    fn consume(self: Pin<&mut Self>, n: usize) {
        let this = self.get_mut();
        this.data = &this.data[n..];
        this.consumed += n;
    }
}

impl futures_io::AsyncRead for Source<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl futures_io::AsyncBufRead for Source<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        tokio::io::AsyncBufRead::poll_fill_buf(self, cx)
    }
    fn consume(self: Pin<&mut Self>, n: usize) {
        tokio::io::AsyncBufRead::consume(self, n);
    }
}

/// A waker counting its wakes.
#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// Polls until ready, checking that no poll makes more than
/// [`CALLS_PER_POLL`] inner calls (`calls` reads the inner call count) and
/// that every `Pending` woke the task. Returns the result and the polls.
fn drive<T, S>(
    state: &mut S,
    calls: impl Fn(&S) -> usize,
    mut poll: impl FnMut(&mut S, &mut Context<'_>) -> Poll<T>,
) -> (T, usize) {
    let count = Arc::new(Count::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut polls = 0;
    loop {
        let before = calls(state);
        let wakes = count.0.load(Ordering::Relaxed);
        let r = poll(state, &mut cx);
        polls += 1;
        let made = calls(state) - before;
        assert!(made <= CALLS_PER_POLL, "{made} inner calls in one poll");
        match r {
            Poll::Ready(v) => return (v, polls),
            Poll::Pending => assert_eq!(count.0.load(Ordering::Relaxed), wakes + 1),
        }
    }
}

fn data() -> Vec<u8> {
    (0..8192u32).map(|i| (i * 31 % 251) as u8).collect()
}

#[test]
fn tokio_writer_on_a_one_byte_sink() {
    use tokio::io::AsyncWrite;
    let d = data();
    let opts = EncodeOptions::new(Delimiter::Space);
    let mut w = utilify_hexdump::tokio::hex::EncoderWriter::new(Sink::new(1), opts);
    let calls = |w: &utilify_hexdump::tokio::hex::EncoderWriter<Sink>| w.get_ref().calls;
    // The chunk is accepted and its length returned, though most of its
    // output is still pending.
    let mut rest = &d[..];
    while !rest.is_empty() {
        let (n, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_write(cx, rest));
        rest = &rest[n.unwrap()..];
    }
    let (r, polls) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_shutdown(cx));
    r.unwrap();
    assert!(polls > 1);
    assert_eq!(w.get_ref().out, hex::encode(&d, &opts).as_bytes());
}

#[test]
fn futures_writer_on_a_one_byte_sink() {
    use futures_io::AsyncWrite;
    let d = data();
    let l = Layout::xxd();
    let mut w = utilify_hexdump::futures_io::DumpWriter::new(Sink::new(1), l.clone()).unwrap();
    let calls = |w: &utilify_hexdump::futures_io::DumpWriter<Sink>| w.get_ref().calls;
    // Each write takes what half a budget renders; the rest of its
    // output stays pending.
    let mut rest = &d[..];
    while !rest.is_empty() {
        let (n, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_write(cx, rest));
        rest = &rest[n.unwrap()..];
    }
    let want = l.format(&d).unwrap();
    let pending = want.len() - w.get_ref().out.len();
    assert!(pending > CALLS_PER_POLL, "{pending}");
    // A byte per call: as many polls as calls allow.
    let (r, polls) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_flush(cx));
    r.unwrap();
    assert!(
        polls >= pending / CALLS_PER_POLL,
        "{polls} polls for {pending}"
    );
    let (r, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_close(cx));
    r.unwrap();
    assert_eq!(w.get_ref().out, want.as_bytes());
}

#[test]
fn interrupted_writes_are_charged() {
    use tokio::io::AsyncWrite;
    let l = Layout::xxd();
    let mut sink = Sink::new(usize::MAX);
    sink.interrupts = 100_000;
    let mut w = utilify_hexdump::tokio::DumpWriter::new(sink, l.clone()).unwrap();
    let calls = |w: &utilify_hexdump::tokio::DumpWriter<Sink>| w.get_ref().calls;
    let (n, _) = drive(&mut w, calls, |w, cx| {
        Pin::new(w).poll_write(cx, b"0123456789abcdefXYZ")
    });
    assert_eq!(n.unwrap(), 19);
    let (r, polls) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_shutdown(cx));
    r.unwrap();
    assert!(polls >= 100_000 / CALLS_PER_POLL, "{polls}");
    assert_eq!(
        w.get_ref().out,
        l.format(b"0123456789abcdefXYZ").unwrap().as_bytes()
    );

    // The same through `poll_write` and `poll_flush` of the futures hex writer.
    let mut sink = Sink::new(3);
    sink.interrupts = 100_000;
    let opts = EncodeOptions::new(Delimiter::Colon);
    let mut w = utilify_hexdump::futures_io::hex::EncoderWriter::new(sink, opts);
    let calls = |w: &utilify_hexdump::futures_io::hex::EncoderWriter<Sink>| w.get_ref().calls;
    let (n, _) = drive(&mut w, calls, |w, cx| {
        futures_io::AsyncWrite::poll_write(Pin::new(w), cx, b"\x01\x02\x03")
    });
    assert_eq!(n.unwrap(), 3);
    let (r, _) = drive(&mut w, calls, |w, cx| {
        futures_io::AsyncWrite::poll_flush(Pin::new(w), cx)
    });
    r.unwrap();
    assert_eq!(w.get_ref().out, b"01:02:03");
}

/// A failure of the inner writer during shutdown may be retried: the retry
/// writes everything outstanding, exactly once.
#[test]
fn shutdown_retries_after_an_inner_error() {
    let d = data();
    let l = Layout::hexdump_canonical();
    let want = l.format(&d[..100]).unwrap();
    for fail_at in [1, 2, 5, 30] {
        use tokio::io::AsyncWrite;
        let mut sink = Sink::new(7);
        sink.fail_at = Some(fail_at);
        let mut w = utilify_hexdump::tokio::DumpWriter::new(sink, l.clone()).unwrap();
        let calls = |w: &utilify_hexdump::tokio::DumpWriter<Sink>| w.get_ref().calls;
        // Accepted before any inner call fails (the eager write may fail;
        // its output stays pending).
        let (n, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_write(cx, &d[..100]));
        assert_eq!(n.unwrap(), 100);
        let mut errors = 0;
        loop {
            let (r, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_shutdown(cx));
            match r {
                Ok(()) => break,
                Err(e) => {
                    assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
                    errors += 1;
                }
            }
        }
        assert!(errors <= 1);
        assert_eq!(
            String::from_utf8(w.into_inner().out).unwrap(),
            want,
            "{fail_at}"
        );
    }
    for fail_at in [1, 3, 40] {
        use futures_io::AsyncWrite;
        let mut sink = Sink::new(5);
        sink.fail_at = Some(fail_at);
        let mut w = utilify_hexdump::futures_io::DumpWriter::new(sink, l.clone()).unwrap();
        let calls = |w: &utilify_hexdump::futures_io::DumpWriter<Sink>| w.get_ref().calls;
        let (n, _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_write(cx, &d[..100]));
        assert_eq!(n.unwrap(), 100);
        while drive(&mut w, calls, |w, cx| Pin::new(w).poll_close(cx))
            .0
            .is_err()
        {}
        assert_eq!(
            String::from_utf8(w.into_inner().out).unwrap(),
            want,
            "{fail_at}"
        );
    }
}

/// A reader is fed no more of an always-ready buffer than its budget, even
/// when the line limit would allow far more: a 16 MiB limit and 8 MiB
/// available take 64 KiB per poll, not everything at once.
#[test]
fn readers_feed_within_the_budget() {
    let text = "g".repeat(8 << 20);
    let opts = ParseOptions::new().max_line_len(16 << 20);
    let mut buf = [0u8; 64];
    {
        let mut r = utilify_hexdump::tokio::DumpReader::new(
            Source {
                data: text.as_bytes(),
                consumed: 0,
            },
            Layout::xxd(),
            opts,
        )
        .unwrap();
        let mut rb = tokio::io::ReadBuf::new(&mut buf);
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        let p = tokio::io::AsyncRead::poll_read(Pin::new(&mut r), &mut cx, &mut rb);
        assert!(p.is_pending());
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert!(r.get_ref().consumed <= 64 << 10, "{}", r.get_ref().consumed);
        // It gets there in the end, a budget at a time.
        let (res, polls) = drive(
            &mut r,
            |_| 0,
            |r, cx| {
                let mut rb = tokio::io::ReadBuf::new(&mut buf);
                tokio::io::AsyncRead::poll_read(Pin::new(r), cx, &mut rb)
            },
        );
        assert_eq!(
            Error::from(res.unwrap_err()).kind(),
            ErrorKind::InvalidOffset
        );
        assert!(polls >= (8 << 20) / (64 << 10) - 1, "{polls}");
    }
    {
        let mut r = utilify_hexdump::futures_io::DumpReader::new(
            Source {
                data: text.as_bytes(),
                consumed: 0,
            },
            Layout::xxd(),
            opts,
        )
        .unwrap();
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        let p = futures_io::AsyncRead::poll_read(Pin::new(&mut r), &mut cx, &mut buf);
        assert!(p.is_pending());
        assert_eq!(count.0.load(Ordering::Relaxed), 1);
        assert!(r.get_ref().consumed <= 64 << 10, "{}", r.get_ref().consumed);
    }
    // Plain hex: output comes a chunk at a time.
    let hex_text = "00".repeat(1 << 20);
    let mut r = utilify_hexdump::tokio::hex::DecoderReader::new(
        Source {
            data: hex_text.as_bytes(),
            consumed: 0,
        },
        Some(Delimiter::Bare),
    );
    let mut rb = tokio::io::ReadBuf::new(&mut buf);
    let mut cx = Context::from_waker(Waker::noop());
    let p = tokio::io::AsyncRead::poll_read(Pin::new(&mut r), &mut cx, &mut rb);
    assert!(matches!(p, Poll::Ready(Ok(()))));
    assert_eq!(rb.filled().len(), 64);
    assert!(r.get_ref().consumed <= 64 << 10);
}
