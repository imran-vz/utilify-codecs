//! Async frame readers and writers (tokio and futures-io) and the
//! `tokio-util` codec: same results as the sync API, under partial reads,
//! `Pending`, cancellation and errors.

#![cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#![allow(clippy::unwrap_used, clippy::panic)]

#[cfg(any(feature = "tokio", feature = "futures-io"))]
use std::io;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
use std::pin::Pin;
#[cfg(any(feature = "tokio", feature = "futures-io"))]
use std::task::{Context, Poll};

use utilify_cobs::{ErrorKind, FrameReader, Options, encode_with};

/// Frames and their wire form, with a bad frame in the middle.
fn sample() -> (Vec<u8>, Vec<Result<Vec<u8>, ErrorKind>>) {
    let opts = Options::STANDARD.delimiter(true);
    let mut wire = Vec::new();
    wire.extend(encode_with(b"\x11\x00\x22", &opts));
    wire.extend(b"\x07ab\x00");
    wire.extend(encode_with(&[0xAB; 600], &opts));
    wire.extend(encode_with(b"", &opts));
    let expect = FrameReader::new(&wire[..], Options::STANDARD)
        .map(|r| r.map_err(|e| e.kind()))
        .collect();
    (wire, expect)
}

/// A reader that hands out at most `chunk` bytes per poll and returns
/// `Pending` (waking itself) on every other poll.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
struct Trickle {
    data: Vec<u8>,
    at: usize,
    chunk: usize,
    pending: bool,
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl Trickle {
    fn new(data: Vec<u8>, chunk: usize) -> Self {
        Self {
            data,
            at: 0,
            chunk,
            pending: false,
        }
    }

    fn next(&mut self, cx: &mut Context<'_>, room: usize) -> Poll<io::Result<&[u8]>> {
        self.pending = !self.pending;
        if self.pending {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let n = self.chunk.min(room).min(self.data.len() - self.at);
        let start = self.at;
        self.at += n;
        Poll::Ready(Ok(&self.data[start..start + n]))
    }
}

#[cfg(feature = "tokio")]
mod tokio_io {
    use super::*;
    use tokio::io::ReadBuf;
    use utilify_cobs::tokio::{FrameReader, FrameWriter};

    impl tokio::io::AsyncRead for Trickle {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            let room = buf.remaining();
            match this.next(cx, room) {
                Poll::Ready(Ok(data)) => {
                    buf.put_slice(data);
                    Poll::Ready(Ok(()))
                }
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                Poll::Pending => Poll::Pending,
            }
        }
    }

    async fn read_all<R: tokio::io::AsyncRead + Unpin>(
        r: &mut FrameReader<R>,
    ) -> Vec<Result<Vec<u8>, ErrorKind>> {
        let mut out = Vec::new();
        loop {
            match r.read_frame_vec().await {
                Ok(Some(f)) => out.push(Ok(f)),
                Ok(None) => return out,
                Err(e) => out.push(Err(e.kind())),
            }
        }
    }

    #[tokio::test]
    async fn reader_matches_sync() {
        let (wire, expect) = sample();
        for chunk in [1, 3, 64, 10_000] {
            let mut r = FrameReader::new(Trickle::new(wire.clone(), chunk), Options::STANDARD);
            assert_eq!(read_all(&mut r).await, expect, "chunk {chunk}");
        }
    }

    #[tokio::test]
    async fn read_frame_is_cancel_safe() {
        let (wire, expect) = sample();
        let mut r = FrameReader::new(Trickle::new(wire, 2), Options::STANDARD);
        let mut out = Vec::new();
        // Poll each read once, dropping it whenever it is not ready.
        let waker = futures_util::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        loop {
            let res = {
                let fut = std::pin::pin!(r.read_frame_vec());
                fut.poll(&mut cx)
            };
            match res {
                Poll::Pending => continue,
                Poll::Ready(Ok(Some(f))) => out.push(Ok(f)),
                Poll::Ready(Ok(None)) => break,
                Poll::Ready(Err(e)) => out.push(Err(e.kind())),
            }
        }
        assert_eq!(out, expect);
    }

    /// Always ready, never ends: a stream of `0x00` (empty frames). Counts
    /// its reads.
    struct Zeros {
        reads: usize,
    }

    impl tokio::io::AsyncRead for Zeros {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.get_mut().reads += 1;
            let n = buf.remaining();
            buf.put_slice(&vec![0u8; n]);
            Poll::Ready(Ok(()))
        }
    }

    /// Always `Interrupted`.
    struct Interrupts;

    impl tokio::io::AsyncRead for Interrupts {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::ErrorKind::Interrupted.into()))
        }
    }

    #[test]
    fn read_frame_yields_on_input_without_frames() {
        let waker = futures_util::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut r = FrameReader::new(
            Zeros { reads: 0 },
            Options::STANDARD.skip_empty_frames(true),
        );
        let mut last = 0;
        {
            // Several polls of one future: every poll does at most 16 reads.
            let mut fut = std::pin::pin!(r.read_frame_vec());
            for _ in 0..5 {
                assert!(fut.as_mut().poll(&mut cx).is_pending());
            }
        }
        let reads = r.get_ref().reads;
        assert_eq!(reads, 5 * 16);
        last += reads;
        // A fresh future starts a fresh budget.
        {
            let fut = std::pin::pin!(r.read_frame_vec());
            assert!(fut.poll(&mut cx).is_pending());
        }
        assert_eq!(r.get_ref().reads - last, 16);

        let mut r = FrameReader::new(Interrupts, Options::STANDARD);
        let fut = std::pin::pin!(r.read_frame_vec());
        assert!(fut.poll(&mut cx).is_pending());
    }

    /// Always ready; accepts one byte per call and counts calls.
    struct OneByte {
        out: Vec<u8>,
        calls: usize,
    }

    impl tokio::io::AsyncWrite for OneByte {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            this.calls += 1;
            this.out.push(buf[0]);
            Poll::Ready(Ok(1))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn write_frame_yields_on_slow_progress() {
        let waker = futures_util::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let payload = vec![7u8; 1000];
        let mut w = FrameWriter::new(
            OneByte {
                out: Vec::new(),
                calls: 0,
            },
            Options::STANDARD,
        );
        let mut polls = 0;
        {
            let mut fut = std::pin::pin!(w.write_frame(&payload));
            let mut seen = 0;
            loop {
                polls += 1;
                let ready = fut.as_mut().poll(&mut cx);
                // `w` is borrowed by the future; count through the budget.
                if let Poll::Ready(r) = ready {
                    r.unwrap();
                    break;
                }
                seen += 1;
                assert!(seen < 1000);
            }
        }
        let wire = encode_with(&payload, &Options::STANDARD.delimiter(true));
        assert_eq!(w.get_ref().out, wire);
        // At most 16 inner calls per outer poll.
        assert_eq!(polls, wire.len().div_ceil(16));
    }

    /// Fails `poll_shutdown` once, then succeeds; refuses all writes.
    struct Stubborn {
        shutdowns: usize,
    }

    impl tokio::io::AsyncWrite for Stubborn {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            this.shutdowns += 1;
            if this.shutdowns == 1 {
                Poll::Ready(Err(io::Error::other("first")))
            } else {
                Poll::Ready(Ok(()))
            }
        }
    }

    #[tokio::test]
    async fn writer_contract_and_retryable_shutdown() {
        let mut w = FrameWriter::new(Stubborn { shutdowns: 0 }, Options::STANDARD);
        // Nothing was written: not accepted, nothing pending.
        let e = w.write_frame(b"abc").await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::BrokenPipe));
        assert!(w.pending().is_empty());
        let first = w.shutdown().await.unwrap_err();
        assert_eq!(first.to_string(), "I/O error: first");
        // An inner I/O failure is retryable: the retry redoes the shutdown.
        w.shutdown().await.unwrap();
        assert_eq!(w.get_ref().shutdowns, 2);
    }

    #[tokio::test]
    async fn writer_and_mock_io() {
        let opts = Options::STANDARD.delimiter(true);
        let mock = tokio_test::io::Builder::new()
            .write(&encode_with(b"one", &opts)[..2])
            .write(&encode_with(b"one", &opts)[2..])
            .write(&encode_with(b"\x00", &opts))
            .build();
        let mut w = FrameWriter::new(mock, Options::STANDARD);
        w.write_frame(b"one").await.unwrap();
        w.write_frame(b"\x00").await.unwrap();
        w.flush().await.unwrap();
        w.shutdown().await.unwrap();

        let e = FrameWriter::new(Vec::new(), Options::STANDARD.max_frame_len(1))
            .write_frame(b"ab")
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 1 });

        let mock = tokio_test::io::Builder::new()
            .read(b"\x02a")
            .read_error(io::Error::other("boom"))
            .read(b"\x00")
            .build();
        let mut r = FrameReader::new(mock, Options::STANDARD);
        let e = r.read_frame().await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Io(io::ErrorKind::Other));
        assert_eq!(r.read_frame().await.unwrap(), Some(&b"a"[..]));
        assert_eq!(r.read_frame().await.unwrap(), None);
    }
}

#[cfg(feature = "futures-io")]
mod futures {
    use super::*;
    use utilify_cobs::futures_io::{FrameReader, FrameWriter};

    impl futures_io::AsyncRead for Trickle {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            match this.next(cx, buf.len()) {
                Poll::Ready(Ok(data)) => {
                    buf[..data.len()].copy_from_slice(data);
                    Poll::Ready(Ok(data.len()))
                }
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                Poll::Pending => Poll::Pending,
            }
        }
    }

    /// Accepts `chunk` bytes per poll, `Pending` on every other poll.
    struct Slow {
        out: Vec<u8>,
        chunk: usize,
        pending: bool,
        closed: bool,
    }

    impl futures_io::AsyncWrite for Slow {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            this.pending = !this.pending;
            if this.pending {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let n = buf.len().min(this.chunk);
            this.out.extend_from_slice(&buf[..n]);
            Poll::Ready(Ok(n))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.get_mut().closed = true;
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn reader_matches_sync() {
        let (wire, expect) = sample();
        for chunk in [1, 5, 10_000] {
            let got = tokio_test::block_on(async {
                let mut r = FrameReader::new(Trickle::new(wire.clone(), chunk), Options::STANDARD);
                let mut out = Vec::new();
                loop {
                    match r.read_frame_vec().await {
                        Ok(Some(f)) => out.push(Ok(f)),
                        Ok(None) => return out,
                        Err(e) => out.push(Err(e.kind())),
                    }
                }
            });
            assert_eq!(got, expect, "chunk {chunk}");
        }
    }

    #[test]
    fn writer_completes_cancelled_frames() {
        let slow = Slow {
            out: Vec::new(),
            chunk: 2,
            pending: false,
            closed: false,
        };
        let mut w = FrameWriter::new(slow, Options::COBS_R);
        let waker = futures_util::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        // Start a frame and drop the future after one poll.
        {
            let fut = std::pin::pin!(w.write_frame(b"cancelled but whole"));
            assert!(fut.poll(&mut cx).is_pending());
        }
        assert!(!w.pending().is_empty());
        tokio_test::block_on(async {
            w.write_frame(b"next").await.unwrap();
            w.close().await.unwrap();
        });
        let slow = w.into_inner();
        assert!(slow.closed);
        let back: Vec<Vec<u8>> = utilify_cobs::FrameReader::new(&slow.out[..], Options::COBS_R)
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(back, [&b"cancelled but whole"[..], b"next"]);
    }
}

#[cfg(feature = "tokio-util")]
mod codec {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_util::codec::{FramedRead, FramedWrite};
    use utilify_cobs::CobsCodec;

    #[tokio::test]
    async fn framed_read_and_write() {
        let mut sink = FramedWrite::new(Vec::new(), CobsCodec::new(Options::STANDARD));
        sink.send(&b"\x11\x00\x22"[..]).await.unwrap();
        sink.send(vec![0xAB; 600]).await.unwrap();
        sink.send(bytes::Bytes::from_static(b"")).await.unwrap();
        let wire = sink.into_inner();
        let opts = Options::STANDARD.delimiter(true);
        let mut expect = encode_with(b"\x11\x00\x22", &opts);
        expect.extend(encode_with(&[0xAB; 600], &opts));
        expect.extend(encode_with(b"", &opts));
        assert_eq!(wire, expect);

        let frames: Vec<Vec<u8>> = FramedRead::new(&wire[..], CobsCodec::default())
            .map(|r| r.map(|b| b.to_vec()))
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(frames, [b"\x11\x00\x22".to_vec(), vec![0xAB; 600], vec![]]);
    }

    #[tokio::test]
    async fn framed_read_reports_errors() {
        let (wire, expect) = sample();
        let mut framed = FramedRead::new(&wire[..], CobsCodec::new(Options::STANDARD));
        let mut got = Vec::new();
        while let Some(r) = framed.next().await {
            got.push(r.map(|b| b.to_vec()).map_err(|e| e.kind()));
        }
        // FramedRead ends the stream at the first error.
        assert_eq!(got, expect[..2]);

        let mut codec = FramedWrite::new(
            Vec::new(),
            CobsCodec::new(Options::STANDARD.max_frame_len(3)),
        );
        let e = codec.send(&b"abcd"[..]).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 3 });
    }

    #[test]
    fn codec_limits_buffered_input() {
        use bytes::BytesMut;
        use tokio_util::codec::Decoder;
        let mut codec = CobsCodec::new(Options::STANDARD.max_frame_len(10));
        let mut buf = BytesMut::from(&[0x05u8; 11][..]);
        assert_eq!(codec.decode(&mut buf).unwrap(), None);
        buf.extend_from_slice(&[0x05; 2]);
        let e = codec.decode(&mut buf).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 10 });
        assert!(buf.is_empty());
        // Discarded up to the next delimiter, then back in sync.
        buf.extend_from_slice(b"\x05\x05\x00\x02z\x00");
        assert_eq!(&codec.decode(&mut buf).unwrap().unwrap()[..], b"z");
        // End of input inside a frame.
        buf.extend_from_slice(b"\x03a");
        let e = codec.decode_eof(&mut buf).unwrap_err();
        assert_eq!(
            (e.kind(), e.position()),
            (ErrorKind::MissingDelimiter, Some(2))
        );
        assert_eq!(codec.decode_eof(&mut buf).unwrap(), None);
    }
}
