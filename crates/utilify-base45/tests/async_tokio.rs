//! Async adapters over `tokio::io`.
#![cfg(feature = "tokio")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use utilify_base45::tokio::{DecoderReader, EncoderWriter};
use utilify_base45::{Error, ErrorKind, NonAlphabet, Options};

/// Returns `Pending` (after waking) on every other call and moves at most
/// `chunk` bytes per call.
struct Stutter<T> {
    inner: T,
    flip: bool,
    chunk: usize,
}

impl<T> Stutter<T> {
    fn pending(&mut self, cx: &mut Context<'_>) -> bool {
        self.flip = !self.flip;
        if self.flip {
            cx.waker().wake_by_ref();
        }
        self.flip
    }
}

impl AsyncRead for Stutter<&[u8]> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.pending(cx) {
            return Poll::Pending;
        }
        let n = this.inner.len().min(this.chunk).min(buf.remaining());
        buf.put_slice(&this.inner[..n]);
        this.inner = &this.inner[n..];
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Stutter<Vec<u8>> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.pending(cx) {
            return Poll::Pending;
        }
        let n = buf.len().min(this.chunk);
        this.inner.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn round_trip_with_pending_inner_io() {
    let data: Vec<u8> = (0..20_000u32).map(|i| (i * 13 % 256) as u8).collect();
    let sink = Stutter {
        inner: Vec::new(),
        flip: false,
        chunk: 37,
    };
    let mut enc = EncoderWriter::new(sink);
    for piece in data.chunks(999) {
        enc.write_all(piece).await.unwrap();
    }
    enc.flush().await.unwrap();
    enc.shutdown().await.unwrap();
    // Shut down: no more writes.
    assert!(enc.write(b"x").await.is_err());
    let text = enc.into_inner().inner;
    assert_eq!(text, utilify_base45::encode(&data).as_bytes());

    let src = Stutter {
        inner: &text[..],
        flip: false,
        chunk: 11,
    };
    let mut out = Vec::new();
    DecoderReader::new(src).read_to_end(&mut out).await.unwrap();
    assert_eq!(out, data);
}

#[tokio::test]
async fn duplex_pipe() {
    let (a, b) = tokio::io::duplex(8);
    let writer = async move {
        let mut enc = EncoderWriter::new(a);
        enc.write_all(b"Hello!!").await.unwrap();
        enc.shutdown().await.unwrap();
    };
    let reader = async move {
        let mut out = Vec::new();
        DecoderReader::new(b).read_to_end(&mut out).await.unwrap();
        out
    };
    let ((), out) = tokio::join!(writer, reader);
    assert_eq!(out, b"Hello!!");
}

#[tokio::test]
async fn errors_match_the_sync_decoder() {
    for input in [&b"BB8GGW"[..], b"BB8A", b"V5", b"BB\xe9", b"BB8\n"] {
        let expected = utilify_base45::decode(input).unwrap_err();
        let src = Stutter {
            inner: input,
            flip: false,
            chunk: 1,
        };
        let e = DecoderReader::new(src)
            .read_to_end(&mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let got = *e.get_ref().unwrap().downcast_ref::<Error>().unwrap();
        assert_eq!(got, expected);
    }
}

#[tokio::test]
async fn options_apply() {
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut r = DecoderReader::with_options(&b"BB8\nA"[..], opts);
    let mut out = Vec::new();
    // The newline is skipped; "A" is left dangling.
    let e = r.read_to_end(&mut out).await.unwrap_err();
    let got = *e.get_ref().unwrap().downcast_ref::<Error>().unwrap();
    assert_eq!((got.kind(), got.position()), (ErrorKind::DanglingSymbol, 4));
    let mut r = DecoderReader::with_options(&b"B\nB8"[..], opts);
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.unwrap();
    assert_eq!(out, b"AB");
    assert_eq!(r.options(), &opts);
}

/// Always ready; yields `noise` bytes forever, counting polls.
struct Noise {
    polls: usize,
}

impl AsyncRead for Noise {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.polls += 1;
        let n = buf.remaining();
        buf.put_slice(&vec![b'a'; n]);
        Poll::Ready(Ok(()))
    }
}

/// Regression (review round 1): with `NonAlphabet::Skip`, an always-ready
/// reader of skipped characters kept one `poll_read` running forever.
#[test]
fn skipped_noise_yields_after_a_bounded_budget() {
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut r = DecoderReader::with_options(Noise { polls: 0 }, opts);
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut storage = [0u8; 64];
    for round in 1..=3 {
        let mut buf = ReadBuf::new(&mut storage);
        assert!(Pin::new(&mut r).poll_read(&mut cx, &mut buf).is_pending());
        assert!(r.get_ref().polls <= 16 * round, "{}", r.get_ref().polls);
    }
}

/// The decoder state survives the yields: noise, then data.
#[tokio::test]
async fn decoding_resumes_after_yielding() {
    let mut text = vec![b'a'; 100_000];
    text.extend_from_slice(b"%69 VD92EX0");
    let opts = Options::RFC9285.with_non_alphabet(NonAlphabet::Skip);
    let mut out = Vec::new();
    DecoderReader::with_options(&text[..], opts)
        .read_to_end(&mut out)
        .await
        .unwrap();
    assert_eq!(out, b"Hello!!");
}

/// Fails once on write call `fail_at` and once on the first shutdown.
struct FailOnce {
    out: Vec<u8>,
    calls: usize,
    fail_at: usize,
    closes: usize,
}

impl AsyncWrite for FailOnce {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.calls += 1;
        if this.calls == this.fail_at {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        let n = buf.len().min(5);
        this.out.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.closes += 1;
        if this.closes == 1 {
            return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
        }
        Poll::Ready(Ok(()))
    }
}

/// Review round 2: inner write and shutdown errors may be retried; the retry
/// writes all outstanding output, calls the inner shutdown again, and only
/// then succeeds. No byte is lost or repeated.
#[test]
fn retried_inner_errors_never_drop_or_repeat_output() {
    tokio_test::block_on(async {
        for len in [0usize, 1, 2, 7, 333] {
            let data: Vec<u8> = (0..len).map(|i| (i * 37) as u8).collect();
            let expected = utilify_base45::encode(&data);
            for fail_at in 1..=(expected.len() / 5 + 3) {
                let sink = FailOnce {
                    out: Vec::new(),
                    calls: 0,
                    fail_at,
                    closes: 0,
                };
                let mut enc = EncoderWriter::new(sink);
                let mut rest = &data[..];
                while !rest.is_empty() {
                    match enc.write(rest).await {
                        Ok(n) => rest = &rest[n..],
                        Err(e) => assert_eq!(e.kind(), io::ErrorKind::BrokenPipe),
                    }
                }
                let mut errors = Vec::new();
                loop {
                    match enc.shutdown().await {
                        Ok(()) => break,
                        Err(e) => errors.push(e.kind()),
                    }
                }
                assert!(errors.contains(&io::ErrorKind::ConnectionReset));
                let sink = enc.into_inner();
                assert_eq!(sink.closes, 2);
                assert_eq!(sink.out, expected.as_bytes(), "len {len} fail_at {fail_at}");
            }
        }
    });
}
