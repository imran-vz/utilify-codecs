//! The tokio and futures-io adapters.
#![cfg(any(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used)]

use std::pin::Pin;
use std::task::{Context, Poll};

/// A writer that is pending every other call and takes one byte at a time.
#[derive(Default)]
struct Slow {
    data: Vec<u8>,
    calls: usize,
    shut: bool,
}

impl Slow {
    fn tick(&mut self, cx: &mut Context<'_>) -> bool {
        self.calls += 1;
        if self.calls % 2 == 0 {
            cx.waker().wake_by_ref();
            return false;
        }
        true
    }
}

/// A reader that is pending every other call and yields one byte at a time.
struct Drip<'a> {
    data: &'a [u8],
    calls: usize,
}

#[cfg(feature = "tokio")]
mod tokio_impls {
    use super::*;
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    impl AsyncWrite for Slow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if !self.tick(cx) {
                return Poll::Pending;
            }
            match buf.first() {
                Some(&b) => {
                    self.data.push(b);
                    Poll::Ready(Ok(1))
                }
                None => Poll::Ready(Ok(0)),
            }
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.shut = true;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncRead for Drip<'_> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.calls += 1;
            if self.calls % 2 == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            if let Some((&b, rest)) = self.data.split_first() {
                buf.put_slice(&[b]);
                self.data = rest;
            }
            Poll::Ready(Ok(()))
        }
    }
}

#[cfg(feature = "futures-io")]
mod futures_impls {
    use super::*;
    use futures_io::{AsyncRead, AsyncWrite};

    impl AsyncWrite for Slow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if !self.tick(cx) {
                return Poll::Pending;
            }
            match buf.first() {
                Some(&b) => {
                    self.data.push(b);
                    Poll::Ready(Ok(1))
                }
                None => Poll::Ready(Ok(0)),
            }
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            self.shut = true;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncRead for Drip<'_> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            self.calls += 1;
            if self.calls % 2 == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            match (self.data.split_first(), buf.first_mut()) {
                (Some((&b, rest)), Some(slot)) => {
                    *slot = b;
                    self.data = rest;
                    Poll::Ready(Ok(1))
                }
                _ => Poll::Ready(Ok(0)),
            }
        }
    }
}

const HTML: &str = "caf&eacute; &lt;b&gt; &#x1F600 &amp";
const TEXT: &str = "café <b> 😀 &";

#[cfg(feature = "tokio")]
#[test]
fn tokio_adapters() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use utilify_html_entities::tokio::{
        DecoderReader, DecoderWriter, EncoderReader, EncoderWriter,
    };
    use utilify_html_entities::{DecodeOptions, EncodeOptions, Error, ErrorKind};
    tokio_test::block_on(async {
        let mut s = String::new();
        let r = Drip {
            data: HTML.as_bytes(),
            calls: 0,
        };
        DecoderReader::new(r, DecodeOptions::RECOVER)
            .read_to_string(&mut s)
            .await
            .unwrap();
        assert_eq!(s, TEXT);

        let mut w = DecoderWriter::new(Slow::default(), DecodeOptions::RECOVER);
        w.write_all(HTML.as_bytes()).await.unwrap();
        w.flush().await.unwrap();
        w.shutdown().await.unwrap();
        let inner = w.into_inner();
        assert!(inner.shut);
        assert_eq!(inner.data, TEXT.as_bytes());

        let mut s = String::new();
        EncoderReader::new(TEXT.as_bytes(), EncodeOptions::NAMED)
            .read_to_string(&mut s)
            .await
            .unwrap();
        assert_eq!(s, "caf&eacute; &lt;b&gt; &#128512; &amp;");

        let mut w = EncoderWriter::new(Slow::default(), EncodeOptions::DEFAULT);
        w.write_all(b"<&>").await.unwrap();
        w.shutdown().await.unwrap();
        assert_eq!(w.into_inner().data, b"&lt;&amp;&gt;");

        // Strict errors surface as InvalidData with the crate's Error inside.
        let mut s = String::new();
        let e = DecoderReader::new(&b"&amp"[..], DecodeOptions::STRICT)
            .read_to_string(&mut s)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
        let inner = e.get_ref().unwrap().downcast_ref::<Error>().unwrap();
        assert!(matches!(inner.kind(), ErrorKind::Parse(_)));
        let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
        w.write_all(b"&#").await.unwrap();
        assert!(w.shutdown().await.is_err());
        assert!(w.shutdown().await.is_err());
    });
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_adapters() {
    use futures_util::io::{AsyncReadExt, AsyncWriteExt};
    use utilify_html_entities::futures_io::{
        DecoderReader, DecoderWriter, EncoderReader, EncoderWriter,
    };
    use utilify_html_entities::{DecodeOptions, EncodeOptions};
    tokio_test::block_on(async {
        let mut s = String::new();
        let r = Drip {
            data: HTML.as_bytes(),
            calls: 0,
        };
        DecoderReader::new(r, DecodeOptions::RECOVER)
            .read_to_string(&mut s)
            .await
            .unwrap();
        assert_eq!(s, TEXT);

        let mut w = DecoderWriter::new(Slow::default(), DecodeOptions::RECOVER);
        w.write_all(HTML.as_bytes()).await.unwrap();
        w.close().await.unwrap();
        let inner = w.into_inner();
        assert!(inner.shut);
        assert_eq!(inner.data, TEXT.as_bytes());

        let mut s = String::new();
        let r = Drip {
            data: TEXT.as_bytes(),
            calls: 0,
        };
        EncoderReader::new(r, EncodeOptions::ASCII_ONLY)
            .read_to_string(&mut s)
            .await
            .unwrap();
        assert_eq!(s, "caf&#xe9; &lt;b&gt; &#x1f600; &amp;");

        let mut w = EncoderWriter::new(Slow::default(), EncodeOptions::DEFAULT);
        w.write_all(b"<&>").await.unwrap();
        w.close().await.unwrap();
        assert_eq!(w.into_inner().data, b"&lt;&amp;&gt;");

        let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
        w.write_all(b"&#").await.unwrap();
        let e = w.close().await.unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    });
}

/// Always ready: `&#` then endless zeros, so the decoder never has output.
struct Digits {
    polls: usize,
    remaining: usize,
}

impl Digits {
    fn next(&mut self) -> &'static [u8] {
        self.polls += 1;
        if self.remaining == 0 {
            return b"";
        }
        self.remaining -= 1;
        if self.polls == 1 {
            b"&#000000"
        } else {
            b"00000000"
        }
    }
}

#[cfg(feature = "tokio")]
impl tokio::io::AsyncRead for Digits {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let c = self.next();
        buf.put_slice(c);
        Poll::Ready(Ok(()))
    }
}

#[cfg(feature = "futures-io")]
impl futures_io::AsyncRead for Digits {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        let c = self.next();
        buf[..c.len()].copy_from_slice(c);
        Poll::Ready(Ok(c.len()))
    }
}

#[cfg(feature = "tokio")]
#[test]
fn tokio_cooperative_and_transactional() {
    use utilify_html_entities::DecodeOptions;
    use utilify_html_entities::tokio::{DecoderReader, DecoderWriter};
    let mut cx = Context::from_waker(std::task::Waker::noop());
    // Bounded work per poll; the state survives and output arrives in the end.
    let mut r = DecoderReader::new(
        Digits {
            polls: 0,
            remaining: 100_000,
        },
        DecodeOptions::RECOVER,
    );
    let mut polls = 0;
    let mut bytes = [0u8; 8];
    loop {
        let before = r.get_ref().polls;
        let mut buf = tokio::io::ReadBuf::new(&mut bytes);
        let p = tokio::io::AsyncRead::poll_read(Pin::new(&mut r), &mut cx, &mut buf);
        assert!(r.get_ref().polls - before <= 16);
        polls += 1;
        if let Poll::Ready(res) = p {
            res.unwrap();
            assert_eq!(buf.filled(), "\u{FFFD}".as_bytes());
            break;
        }
    }
    assert!(polls > 1000);
    // A rejected poll_write accepts nothing.
    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    let p = tokio::io::AsyncWrite::poll_write(Pin::new(&mut w), &mut cx, b"accepted? &bogus;");
    assert!(matches!(p, Poll::Ready(Err(_))));
    assert!(tokio::io::AsyncWrite::poll_flush(Pin::new(&mut w), &mut cx).is_ready());
    assert_eq!(w.get_ref(), b"");
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_cooperative_and_transactional() {
    use utilify_html_entities::DecodeOptions;
    use utilify_html_entities::futures_io::{DecoderReader, DecoderWriter};
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = DecoderReader::new(
        Digits {
            polls: 0,
            remaining: 100_000,
        },
        DecodeOptions::RECOVER,
    );
    let mut bytes = [0u8; 8];
    loop {
        let before = r.get_ref().polls;
        let p = futures_io::AsyncRead::poll_read(Pin::new(&mut r), &mut cx, &mut bytes);
        assert!(r.get_ref().polls - before <= 16);
        if let Poll::Ready(res) = p {
            assert_eq!(&bytes[..res.unwrap()], "\u{FFFD}".as_bytes());
            break;
        }
    }
    let mut w = DecoderWriter::new(Vec::new(), DecodeOptions::STRICT);
    let p = futures_io::AsyncWrite::poll_write(Pin::new(&mut w), &mut cx, b"accepted? &bogus;");
    assert!(matches!(p, Poll::Ready(Err(_))));
    assert!(futures_io::AsyncWrite::poll_flush(Pin::new(&mut w), &mut cx).is_ready());
    assert_eq!(w.get_ref(), b"");
}

/// An async sink that fails once: its first write, or its first
/// shutdown/close.
#[derive(Default)]
struct FailOnce {
    fail_write: bool,
    fail_end: bool,
    data: Vec<u8>,
    ends: usize,
}

impl FailOnce {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.fail_write {
            self.fail_write = false;
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn end(&mut self) -> std::io::Result<()> {
        self.ends += 1;
        if self.fail_end {
            self.fail_end = false;
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

#[cfg(feature = "tokio")]
impl tokio::io::AsyncWrite for FailOnce {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(self.write(buf))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(self.end())
    }
}

#[cfg(feature = "futures-io")]
impl futures_io::AsyncWrite for FailOnce {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(self.write(buf))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(self.end())
    }
}

/// Runs `end` (shutdown or close) on a decoder writer and an encoder writer
/// whose sink fails once, then retries; checks the bytes are complete and
/// the inner end ran again.
macro_rules! retry_test {
    ($name:ident, $feature:literal, $module:ident, $trait:path, $write:ident, $end:ident) => {
        #[cfg(feature = $feature)]
        #[test]
        fn $name() {
            use utilify_html_entities::$module::{DecoderWriter, EncoderWriter};
            use utilify_html_entities::{DecodeOptions, EncodeOptions};
            use $trait as W;
            let mut cx = Context::from_waker(std::task::Waker::noop());
            for (fail_write, fail_end) in [(true, false), (false, true)] {
                let mut w = DecoderWriter::new(
                    FailOnce {
                        fail_end,
                        ..Default::default()
                    },
                    DecodeOptions::RECOVER,
                );
                let p = W::$write(Pin::new(&mut w), &mut cx, b"a &lt; b &amp");
                assert!(matches!(p, Poll::Ready(Ok(13))));
                w.get_mut().fail_write = fail_write;
                let p = W::$end(Pin::new(&mut w), &mut cx);
                assert!(matches!(p, Poll::Ready(Err(_))));
                assert!(matches!(
                    W::$end(Pin::new(&mut w), &mut cx),
                    Poll::Ready(Ok(()))
                ));
                assert_eq!(w.get_ref().data, b"a < b &");
                assert_eq!(w.get_ref().ends, if fail_end { 2 } else { 1 });

                let mut w = EncoderWriter::new(
                    FailOnce {
                        fail_write,
                        fail_end,
                        ..Default::default()
                    },
                    EncodeOptions::DEFAULT,
                );
                // A failing sink write inside poll_write leaves the output
                // pending (the input is still accepted); ending writes it.
                assert!(matches!(
                    W::$write(Pin::new(&mut w), &mut cx, b"<x>"),
                    Poll::Ready(Ok(3))
                ));
                if fail_end {
                    assert!(matches!(
                        W::$end(Pin::new(&mut w), &mut cx),
                        Poll::Ready(Err(_))
                    ));
                }
                assert!(matches!(
                    W::$end(Pin::new(&mut w), &mut cx),
                    Poll::Ready(Ok(()))
                ));
                assert_eq!(w.get_ref().ends, if fail_end { 2 } else { 1 });
                assert_eq!(w.get_ref().data, b"&lt;x&gt;");
            }
            // Codec errors stay sticky.
            let mut w = DecoderWriter::new(FailOnce::default(), DecodeOptions::STRICT);
            assert!(matches!(
                W::$write(Pin::new(&mut w), &mut cx, b"&amp"),
                Poll::Ready(Ok(4))
            ));
            for _ in 0..2 {
                match W::$end(Pin::new(&mut w), &mut cx) {
                    Poll::Ready(Err(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidData),
                    p => panic!("{p:?}"),
                }
            }
            let mut w = EncoderWriter::new(FailOnce::default(), EncodeOptions::DEFAULT);
            assert!(matches!(
                W::$write(Pin::new(&mut w), &mut cx, b"\xC3"),
                Poll::Ready(Ok(1))
            ));
            for _ in 0..2 {
                match W::$end(Pin::new(&mut w), &mut cx) {
                    Poll::Ready(Err(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidData),
                    p => panic!("{p:?}"),
                }
            }
        }
    };
}

retry_test!(
    tokio_shutdown_retry,
    "tokio",
    tokio,
    tokio::io::AsyncWrite,
    poll_write,
    poll_shutdown
);
retry_test!(
    futures_close_retry,
    "futures-io",
    futures_io,
    futures_io::AsyncWrite,
    poll_write,
    poll_close
);
