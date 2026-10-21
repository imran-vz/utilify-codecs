//! `futures::{EncoderWriter, DecoderReader}` agree with the slice APIs,
//! including over streams that return `Pending` and short reads / writes.

#![cfg(feature = "futures-io")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use common::{BAD_INPUTS, Chunked, ChunkedSink, PRESETS, block_on, sample};
use futures_io::{AsyncRead, AsyncWrite};
use futures_util::io::{AsyncReadExt, AsyncWriteExt};
use utilify_base85::futures::{DecoderReader, EncoderWriter};
use utilify_base85::{Error, Options};

impl AsyncRead for Chunked<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.should_pend() {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(std::io::Read::read(this, buf))
    }
}

impl AsyncWrite for ChunkedSink {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.should_pend() {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(Ok(this.put(buf)))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().closed = true;
        Poll::Ready(Ok(()))
    }
}

async fn encode_stream(opts: Options, data: &[u8], wc: usize, sc: usize) -> io::Result<Vec<u8>> {
    let mut w = EncoderWriter::new(ChunkedSink::new(sc).pending(), opts)?;
    for c in data.chunks(wc) {
        w.write_all(c).await?;
    }
    w.flush().await?;
    w.close().await?;
    assert!(w.get_ref().closed);
    let _ = w.get_mut();
    Ok(w.into_inner().data)
}

async fn decode_stream(opts: Options, text: &[u8], ic: usize, bs: usize) -> Result<Vec<u8>, Error> {
    let mut r = DecoderReader::new(Chunked::new(text, ic).pending(), opts)?;
    let mut out = Vec::new();
    let mut b = vec![0u8; bs];
    loop {
        match r.read(&mut b).await {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&b[..n]),
            Err(e) => return Err(Error::try_from(e).unwrap()),
        }
    }
}

#[test]
fn encoder_matches_slices() {
    block_on(encoder_matches_slices_async());
}

async fn encoder_matches_slices_async() {
    for opts in PRESETS {
        for n in [0, 1, 4, 5, 17, 3000] {
            let data = sample(n);
            for (wc, sc) in [(1, 1), (3, 7), (5000, 5000)] {
                let got = encode_stream(opts, &data, wc, sc).await;
                match opts.encode(&data) {
                    Ok(s) => assert_eq!(got.unwrap(), s.as_bytes()),
                    Err(e) => assert_eq!(Error::try_from(got.unwrap_err()).unwrap(), e),
                }
            }
        }
    }
}

#[test]
fn decoder_matches_slices() {
    block_on(decoder_matches_slices_async());
}

async fn decoder_matches_slices_async() {
    for opts in PRESETS {
        for n in [0, 1, 4, 5, 17, 3000] {
            let data = sample(n);
            let Ok(text) = opts.encode(&data) else {
                continue;
            };
            for (ic, bs) in [(1, 1), (3, 2), (5000, 4096)] {
                assert_eq!(
                    decode_stream(opts, text.as_bytes(), ic, bs).await.unwrap(),
                    data
                );
            }
        }
        for bad in BAD_INPUTS {
            assert_eq!(
                decode_stream(opts, bad, 2, 3).await,
                opts.decode(bad),
                "{bad:?}"
            );
        }
    }
}

#[test]
fn read_to_end_and_accessors() {
    block_on(read_to_end_and_accessors_async());
}

async fn read_to_end_and_accessors_async() {
    let mut r = DecoderReader::new(&b"<~87cURD]i,\"Ebo80~>"[..], Options::ADOBE).unwrap();
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.unwrap();
    assert_eq!(out, b"Hello World!");
    assert!(r.get_ref().is_empty());
    let _ = r.get_mut();
    assert!(r.into_inner().is_empty());
    let mut w =
        EncoderWriter::new(futures_util::io::Cursor::new(Vec::new()), Options::Z85).unwrap();
    w.close().await.unwrap();
    assert!(w.write(b"x").await.is_err());
}

/// A failed finalisation keeps failing with the same error.
#[test]
fn finish_error_is_terminal() {
    block_on(finish_error_is_terminal_async());
}

async fn finish_error_is_terminal_async() {
    let mut w =
        EncoderWriter::new(futures_util::io::Cursor::new(Vec::new()), Options::Z85).unwrap();
    w.write_all(b"abc").await.unwrap();
    let e1 = Error::try_from(w.close().await.unwrap_err()).unwrap();
    let e2 = Error::try_from(w.close().await.unwrap_err()).unwrap();
    assert_eq!(e1, e2);
    assert_eq!(
        e1.kind(),
        utilify_base85::ErrorKind::InvalidInputLength { len: 3 }
    );
    assert!(w.write(b"d").await.is_err());
}

/// Always-ready white space: never more than a bounded amount of input per
/// poll; the reader yields with `Pending` and a wake-up.
struct Spaces {
    polls: usize,
}

impl AsyncRead for Spaces {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.polls += 1;
        buf.fill(b' ');
        Poll::Ready(Ok(buf.len()))
    }
}

#[test]
fn whitespace_flood_yields() {
    let mut r = DecoderReader::new(Spaces { polls: 0 }, Options::ASCII85_BARE).unwrap();
    let woke = std::sync::Arc::new(Flag(std::sync::atomic::AtomicBool::new(false)));
    let waker = std::task::Waker::from(woke.clone());
    let mut cx = Context::from_waker(&waker);
    let mut out = [0u8; 1];
    for round in 1..=3 {
        let res = poll_once(Pin::new(&mut r), &mut cx, &mut out);
        assert!(res.is_pending());
        assert!(woke.0.swap(false, std::sync::atomic::Ordering::SeqCst));
        assert!(r.get_ref().polls <= 16 * round, "{}", r.get_ref().polls);
    }
}

struct Flag(std::sync::atomic::AtomicBool);

impl std::task::Wake for Flag {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn poll_once<R: AsyncRead>(
    r: Pin<&mut R>,
    cx: &mut Context<'_>,
    out: &mut [u8],
) -> Poll<io::Result<usize>> {
    r.poll_read(cx, out)
}

/// Always ready, one byte per write; counts calls.
struct OneByte {
    data: Vec<u8>,
    writes: usize,
}

impl AsyncWrite for OneByte {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.writes += 1;
        this.data.extend_from_slice(&buf[..buf.len().min(1)]);
        Poll::Ready(Ok(buf.len().min(1)))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Polls `f` until ready, checking that every poll made at most 16 inner
/// writes and that every `Pending` came with a wake-up.
fn drive<T>(
    w: &mut EncoderWriter<OneByte>,
    mut f: impl FnMut(Pin<&mut EncoderWriter<OneByte>>, &mut Context<'_>) -> Poll<io::Result<T>>,
) -> (T, usize) {
    let woke = std::sync::Arc::new(Flag(std::sync::atomic::AtomicBool::new(false)));
    let waker = std::task::Waker::from(woke.clone());
    let mut cx = Context::from_waker(&waker);
    let mut pendings = 0;
    loop {
        let before = w.get_ref().writes;
        let res = f(Pin::new(&mut *w), &mut cx);
        assert!(
            w.get_ref().writes - before <= 16,
            "{}",
            w.get_ref().writes - before
        );
        match res {
            Poll::Ready(v) => return (v.unwrap(), pendings),
            Poll::Pending => {
                assert!(woke.0.swap(false, std::sync::atomic::Ordering::SeqCst));
                pendings += 1;
            }
        }
    }
}

#[test]
fn one_byte_writer_is_cooperative() {
    let data = sample(1024);
    let mut w = EncoderWriter::new(
        OneByte {
            data: Vec::new(),
            writes: 0,
        },
        Options::ADOBE,
    )
    .unwrap();
    // First write: nothing pending, the chunk is absorbed at once.
    let (n, _) = drive(&mut w, |w, cx| w.poll_write(cx, &data));
    assert_eq!(n, 1024);
    // Second write must first drain ~1.3 KiB one byte at a time.
    let (n, p1) = drive(&mut w, |w, cx| w.poll_write(cx, b"tail"));
    assert_eq!(n, 4);
    assert!(p1 > 50, "{p1}");
    let ((), _) = drive(&mut w, |w, cx| w.poll_flush(cx));
    let ((), _) = drive(&mut w, |w, cx| w.poll_close(cx));
    let mut all = data.clone();
    all.extend_from_slice(b"tail");
    assert_eq!(
        w.get_ref().data,
        Options::ADOBE.encode(&all).unwrap().as_bytes()
    );

    // Shutdown / close alone also drains cooperatively.
    let mut w = EncoderWriter::new(
        OneByte {
            data: Vec::new(),
            writes: 0,
        },
        Options::ADOBE,
    )
    .unwrap();
    let (n, _) = drive(&mut w, |w, cx| w.poll_write(cx, &data));
    assert_eq!(n, 1024);
    let ((), p) = drive(&mut w, |w, cx| w.poll_close(cx));
    assert!(p > 50);
    assert_eq!(
        w.get_ref().data,
        Options::ADOBE.encode(&data).unwrap().as_bytes()
    );
}
