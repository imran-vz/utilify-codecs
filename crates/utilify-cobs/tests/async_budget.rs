//! Cooperative-async budget (LIBRARY_STANDARD §3): one budget per poll of a
//! public future, shared by every phase and charged for every inner call,
//! for both the tokio and the futures-io integrations.

#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll};

use utilify_cobs::{Options, encode_with};

/// Always ready. Accepts up to `chunk` bytes per call, optionally failing
/// the next write or shutdown once. Counts calls and bytes.
struct Writer {
    chunk: usize,
    calls: usize,
    out: Vec<u8>,
    fail_write: bool,
    fail_close: bool,
    closed: usize,
}

impl Writer {
    fn new(chunk: usize) -> Self {
        Self {
            chunk,
            calls: 0,
            out: Vec::new(),
            fail_write: false,
            fail_close: false,
            closed: 0,
        }
    }

    fn write(&mut self, b: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.fail_write {
            self.fail_write = false;
            return Poll::Ready(Err(io::ErrorKind::WouldBlock.into()));
        }
        let n = b.len().min(self.chunk);
        self.out.extend_from_slice(&b[..n]);
        Poll::Ready(Ok(n))
    }

    fn close(&mut self) -> Poll<io::Result<()>> {
        self.calls += 1;
        self.closed += 1;
        if self.fail_close {
            self.fail_close = false;
            return Poll::Ready(Err(io::ErrorKind::WouldBlock.into()));
        }
        Poll::Ready(Ok(()))
    }
}

impl ::tokio::io::AsyncWrite for Writer {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().calls += 1;
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().close()
    }
}

impl ::futures_io::AsyncWrite for Writer {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().calls += 1;
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().close()
    }
}

/// Always ready: 15 `Interrupted`, then one `0x00` byte, repeating.
struct Reader {
    calls: usize,
}

impl Reader {
    fn next(&mut self) -> bool {
        self.calls += 1;
        self.calls % 16 == 0
    }
}

impl ::tokio::io::AsyncRead for Reader {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ::tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.get_mut().next() {
            buf.put_slice(&[0]);
            Poll::Ready(Ok(()))
        } else {
            Poll::Ready(Err(io::ErrorKind::Interrupted.into()))
        }
    }
}

impl ::futures_io::AsyncRead for Reader {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.get_mut().next() {
            buf[0] = 0;
            Poll::Ready(Ok(1))
        } else {
            Poll::Ready(Err(io::ErrorKind::Interrupted.into()))
        }
    }
}

macro_rules! budget_tests {
    ($module:ident, $close:ident) => {
        mod $module {
            use super::*;
            use utilify_cobs::$module::{FrameReader, FrameWriter};

            fn cx() -> Context<'static> {
                Context::from_waker(futures_util::task::noop_waker_ref())
            }

            /// (a) A writer that takes everything still gets at most
            /// 64 KiB per poll; the frame completes over several polls.
            #[test]
            fn large_frame_is_split_across_polls() {
                let mut cx = cx();
                let data = vec![7u8; 1 << 20];
                let wire = encode_with(&data, &Options::STANDARD.delimiter(true));
                let mut w = FrameWriter::new(Writer::new(usize::MAX), Options::STANDARD);
                let mut polls = 0;
                {
                    let mut fut = pin!(w.write_frame(&data));
                    loop {
                        polls += 1;
                        if fut.as_mut().poll(&mut cx).is_ready() {
                            break;
                        }
                    }
                }
                assert_eq!(w.get_ref().out, wire);
                assert_eq!(polls, wire.len().div_ceil(64 * 1024));
            }

            /// (b) Draining a cancelled frame and writing the new one share
            /// one budget: 16 inner calls per poll in total.
            #[test]
            fn drain_and_write_share_one_budget() {
                let mut cx = cx();
                let mut w = FrameWriter::new(Writer::new(1), Options::STANDARD);
                let data = [7u8; 30];
                assert!(pin!(w.write_frame(&data)).poll(&mut cx).is_pending());
                assert_eq!(w.get_ref().calls, 16);
                assert!(!w.pending().is_empty());
                assert!(pin!(w.write_frame(&data)).poll(&mut cx).is_pending());
                assert_eq!(w.get_ref().calls, 32);
                // That poll finished the old frame and accepted the new one
                // (now pending) before the budget ran out; dropping the
                // future keeps it. Finish, and check every frame is whole.
                tokio_test::block_on(async {
                    w.write_frame(&data).await.unwrap();
                    w.flush().await.unwrap();
                });
                let back: Vec<Vec<u8>> =
                    utilify_cobs::FrameReader::new(&w.get_ref().out[..], Options::STANDARD)
                        .collect::<Result<_, _>>()
                        .unwrap();
                assert_eq!(back, [data.to_vec(), data.to_vec(), data.to_vec()]);
            }

            /// Failed close keeps the pending bytes and is retryable with a
            /// full redo.
            #[test]
            fn close_is_retryable() {
                let mut cx = cx();
                let mut w = FrameWriter::new(Writer::new(1), Options::STANDARD);
                assert!(pin!(w.write_frame(&[7u8; 30])).poll(&mut cx).is_pending());
                w.get_mut().fail_write = true;
                w.get_mut().fail_close = true;
                assert!(matches!(
                    pin!(w.$close()).poll(&mut cx),
                    Poll::Ready(Err(_))
                ));
                assert!(!w.pending().is_empty());
                loop {
                    let before = w.get_ref().calls;
                    let r = pin!(w.$close()).poll(&mut cx);
                    assert!(w.get_ref().calls - before <= 16);
                    match r {
                        Poll::Pending => {}
                        Poll::Ready(Err(_)) => break,
                        other => panic!("{other:?}"),
                    }
                }
                assert!(w.pending().is_empty());
                assert!(matches!(
                    pin!(w.$close()).poll(&mut cx),
                    Poll::Ready(Ok(()))
                ));
                assert_eq!(w.get_ref().closed, 2);
            }

            /// (c) `Interrupted` and successful reads draw on the same
            /// budget: 16 inner reads per poll.
            #[test]
            fn reader_budget_counts_every_call() {
                let mut cx = cx();
                let mut r = FrameReader::new(
                    Reader { calls: 0 },
                    Options::STANDARD.skip_empty_frames(true),
                );
                {
                    let mut fut = pin!(r.read_frame_vec());
                    for _ in 0..4 {
                        assert!(fut.as_mut().poll(&mut cx).is_pending());
                    }
                }
                assert_eq!(r.get_ref().calls, 4 * 16);
            }
        }
    };
}

budget_tests!(tokio, shutdown);
budget_tests!(futures_io, close);
