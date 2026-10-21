//! tokio and futures-io adapters.
#![cfg(any(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use utilify_quoted_printable::{
    DecodeOptions, EncodeOptions, Error, Mode, decode_with, encode_with,
};

fn sample(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| match i % 89 {
            0 => b'\n',
            1 => b' ',
            n => (n as u8).wrapping_mul(53),
        })
        .collect()
}

#[cfg(feature = "tokio")]
mod tokio_io {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
    use utilify_quoted_printable::tokio::{DecoderReader, EncoderWriter};

    /// Returns `Pending` every other poll and at most 3 bytes at a time.
    struct Slow {
        data: Vec<u8>,
        pos: usize,
        flip: bool,
    }

    impl AsyncRead for Slow {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.flip = !self.flip;
            if self.flip {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let n = buf.remaining().min(3).min(self.data.len() - self.pos);
            let pos = self.pos;
            buf.put_slice(&self.data[pos..pos + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Slow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.flip = !self.flip;
            if self.flip {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let n = buf.len().min(3);
            self.data.extend_from_slice(&buf[..n]);
            Poll::Ready(Ok(n))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn round_trip_with_pending_streams() {
        let input = sample(20_000);
        let options = EncodeOptions::RFC2045.mode(Mode::Binary);
        let slow = Slow {
            data: Vec::new(),
            pos: 0,
            flip: false,
        };
        let mut writer = EncoderWriter::with_options(slow, options);
        for chunk in input.chunks(1000) {
            writer.write_all(chunk).await.unwrap();
        }
        writer.flush().await.unwrap();
        writer.shutdown().await.unwrap();
        assert!(writer.write_all(b"x").await.is_err());
        let encoded = writer.into_inner().data;
        assert_eq!(encoded, encode_with(&input, &options).as_bytes());

        let slow = Slow {
            data: encoded,
            pos: 0,
            flip: false,
        };
        let mut decoded = Vec::new();
        DecoderReader::new(slow)
            .read_to_end(&mut decoded)
            .await
            .unwrap();
        assert_eq!(decoded, input);
    }

    #[tokio::test]
    async fn text_mode_and_lenient() {
        let input = sample(5_000);
        let mut writer = EncoderWriter::new(Vec::new());
        writer.write_all(&input).await.unwrap();
        writer.shutdown().await.unwrap();
        let encoded = writer.into_inner();
        assert_eq!(
            encoded,
            encode_with(&input, &EncodeOptions::RFC2045).as_bytes()
        );
        let mut decoded = Vec::new();
        let mut reader = DecoderReader::with_options(&encoded[..], DecodeOptions::LENIENT);
        reader.read_to_end(&mut decoded).await.unwrap();
        assert_eq!(
            decoded,
            decode_with(&encoded, &DecodeOptions::LENIENT).unwrap()
        );
    }

    #[tokio::test]
    async fn decode_error() {
        let mut decoded = Vec::new();
        let error = DecoderReader::new(&b"ok =zz"[..])
            .read_to_end(&mut decoded)
            .await
            .unwrap_err();
        assert_eq!(decoded, b"ok ");
        let inner = error.get_ref().and_then(|e| e.downcast_ref::<Error>());
        assert_eq!(inner, Some(&Error::InvalidEscape { position: 3 }));
    }
}

#[cfg(feature = "futures-io")]
mod futures_io {
    use super::*;
    use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
    use utilify_quoted_printable::futures_io::{DecoderReader, EncoderWriter};

    #[test]
    fn round_trip() {
        tokio_test::block_on(async {
            let input = sample(20_000);
            for options in [
                EncodeOptions::RFC2045,
                EncodeOptions::RFC2045.mode(Mode::Binary),
            ] {
                let mut writer = EncoderWriter::with_options(Cursor::new(Vec::new()), options);
                for chunk in input.chunks(777) {
                    writer.write_all(chunk).await.unwrap();
                }
                writer.close().await.unwrap();
                assert!(writer.write_all(b"x").await.is_err());
                let encoded = writer.into_inner().into_inner();
                assert_eq!(encoded, encode_with(&input, &options).as_bytes());
                let mut decoded = Vec::new();
                DecoderReader::new(Cursor::new(&encoded))
                    .read_to_end(&mut decoded)
                    .await
                    .unwrap();
                assert_eq!(
                    decoded,
                    decode_with(&encoded, &DecodeOptions::STRICT).unwrap()
                );
            }
        });
    }

    #[test]
    fn decode_error() {
        tokio_test::block_on(async {
            let mut decoded = Vec::new();
            let error = DecoderReader::new(&b"ab="[..])
                .read_to_end(&mut decoded)
                .await
                .unwrap_err();
            let inner = error.get_ref().and_then(|e| e.downcast_ref::<Error>());
            assert_eq!(inner, Some(&Error::EqualsAtEnd { position: 2 }));
        });
    }
}

/// Input that decodes to nothing (padding) must not keep one poll busy.
#[cfg(feature = "tokio")]
#[test]
fn tokio_reader_yields_on_padding() {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use tokio::io::{AsyncRead, ReadBuf};
    let padding = vec![b' '; 4 << 20];
    let mut reader = utilify_quoted_printable::tokio::DecoderReader::new(&padding[..]);
    let mut cx = Context::from_waker(Waker::noop());
    let mut storage = [0u8; 64];
    let mut polls = 0;
    loop {
        let mut buf = ReadBuf::new(&mut storage);
        match Pin::new(&mut reader).poll_read(&mut cx, &mut buf) {
            Poll::Pending => polls += 1,
            Poll::Ready(result) => {
                result.unwrap();
                assert!(buf.filled().is_empty());
                break;
            }
        }
    }
    assert!(polls >= 10, "yielded {polls} times");
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_reader_yields_on_padding() {
    use futures_util::io::AsyncRead;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    let padding = vec![b' '; 4 << 20];
    let mut reader = utilify_quoted_printable::futures_io::DecoderReader::new(&padding[..]);
    let mut cx = Context::from_waker(Waker::noop());
    let mut buf = [0u8; 64];
    let mut polls = 0;
    loop {
        match Pin::new(&mut reader).poll_read(&mut cx, &mut buf) {
            Poll::Pending => polls += 1,
            Poll::Ready(result) => {
                assert_eq!(result.unwrap(), 0);
                break;
            }
        }
    }
    assert!(polls >= 10, "yielded {polls} times");
}

/// A writer that fails (transiently) on demand and accepts one byte per
/// call, counting shutdowns.
#[cfg(feature = "tokio")]
struct Moody {
    data: Vec<u8>,
    fail_writes: bool,
    fail_end: bool,
    ends: usize,
    calls: usize,
}

#[cfg(feature = "tokio")]
impl tokio::io::AsyncWrite for Moody {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.calls += 1;
        if self.fail_writes {
            return std::task::Poll::Ready(Err(std::io::ErrorKind::WouldBlock.into()));
        }
        self.data.push(buf[0]);
        std::task::Poll::Ready(Ok(1))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.ends += 1;
        if self.fail_end {
            return std::task::Poll::Ready(Err(std::io::Error::other("transient end")));
        }
        std::task::Poll::Ready(Ok(()))
    }
}

/// Transient errors in shutdown are retried in full; a one-byte-per-call
/// writer cannot keep one poll running.
#[cfg(feature = "tokio")]
#[test]
fn tokio_shutdown_retries_and_yields() {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use tokio::io::AsyncWrite;
    let mut cx = Context::from_waker(Waker::noop());
    let mut writer = utilify_quoted_printable::tokio::EncoderWriter::new(Moody {
        data: Vec::new(),
        fail_writes: false,
        fail_end: false,
        ends: 0,
        calls: 0,
    });
    let input = vec![b'a'; 1000];
    let mut rest = &input[..];
    while !rest.is_empty() {
        if let Poll::Ready(n) = Pin::new(&mut writer).poll_write(&mut cx, rest) {
            rest = &rest[n.unwrap()..];
        }
    }
    writer.get_mut().fail_writes = true;
    for _ in 0..2 {
        match Pin::new(&mut writer).poll_shutdown(&mut cx) {
            Poll::Ready(Err(e)) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            other => panic!("{other:?}"),
        }
    }
    writer.get_mut().fail_writes = false;
    writer.get_mut().fail_end = true;
    let mut pending = 0;
    loop {
        writer.get_mut().calls = 0;
        match Pin::new(&mut writer).poll_shutdown(&mut cx) {
            Poll::Pending => {
                pending += 1;
                assert!(writer.get_ref().calls <= 64, "bounded work per poll");
            }
            Poll::Ready(Err(e)) => {
                assert_eq!(e.to_string(), "transient end");
                break;
            }
            Poll::Ready(Ok(())) => panic!("must report the shutdown error"),
        }
    }
    assert!(pending > 0, "one-byte writer must make shutdown yield");
    writer.get_mut().fail_end = false;
    loop {
        if let Poll::Ready(result) = Pin::new(&mut writer).poll_shutdown(&mut cx) {
            result.unwrap();
            break;
        }
    }
    assert_eq!(writer.get_ref().data.len(), 1000 + 1000 / 75 * 3);
    assert_eq!(writer.get_ref().ends, 2);
}
