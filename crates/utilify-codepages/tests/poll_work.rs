//! Audit regressions: the work of one poll does not scale with the
//! adapters' buffer capacity. Readers decode at most 64 KiB of read input per
//! step, and no more than the caller's buffer has room for; writers encode at
//! most 64 KiB per write and charge it to the per-poll budget.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(any(feature = "tokio", feature = "futures-io"))]

use std::task::{Context, Waker};

use utilify_codepages::{CodePage, Options};

const BIG: usize = 8 * 1024 * 1024;
const STEP: usize = 64 * 1024;

fn cp(n: u32) -> CodePage {
    CodePage::new(n).unwrap()
}

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// A writer that is never ready, counting its calls.
#[derive(Default)]
struct Stalled {
    calls: usize,
}

#[cfg(feature = "tokio")]
impl tokio::io::AsyncWrite for Stalled {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.get_mut().calls += 1;
        std::task::Poll::Pending
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Pending
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Pending
    }
}

#[cfg(feature = "futures-io")]
impl futures_io::AsyncWrite for Stalled {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.get_mut().calls += 1;
        std::task::Poll::Pending
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Pending
    }
    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Pending
    }
}

macro_rules! poll_work_tests {
    ($mod:ident, $feature:literal, $rt:ident, $write:path, $read:expr) => {
        #[cfg(feature = $feature)]
        mod $mod {
            use std::pin::Pin;
            use std::task::Poll;

            use $write;
            use utilify_codepages::$rt::{DecodeReader, EncodeWriter};
            use utilify_codepages::Options;

            use super::{BIG, STEP, Stalled, cp, cx};

            /// Polls one read into a buffer of `len` bytes.
            fn read_once(r: &mut DecodeReader<&[u8]>, len: usize) -> Poll<usize> {
                let read: fn(&mut DecodeReader<&[u8]>, &mut [u8]) -> Poll<usize> = $read;
                let mut buf = vec![0; len];
                read(r, &mut buf)
            }

            #[test]
            fn reader_work_follows_the_callers_buffer() {
                let input = vec![b'a'; BIG];
                for (len, most) in [(1, 16), (100, 100), (STEP, STEP), (BIG, STEP)] {
                    let mut r = DecodeReader::with_capacity(
                        BIG,
                        &input[..],
                        cp(1252).decoder(Options::STRICT),
                    );
                    let p = read_once(&mut r, len);
                    assert_eq!(p, Poll::Ready(len.min(STEP)), "buffer {len}");
                    let decoded = r.decoder().position();
                    assert!(decoded <= most, "buffer {len}: decoded {decoded}");
                }
                // Reading on keeps going in bounded steps, to the same text.
                let mut r =
                    DecodeReader::with_capacity(BIG, &input[..], cp(1252).decoder(Options::STRICT));
                let mut total = 0;
                loop {
                    let before = r.decoder().position();
                    match read_once(&mut r, 4096) {
                        Poll::Ready(0) => break,
                        Poll::Ready(n) => total += n,
                        Poll::Pending => {}
                    }
                    assert!(r.decoder().position().saturating_sub(before) <= 4096);
                }
                assert_eq!(total, BIG);
            }

            #[test]
            fn fill_buf_converts_one_step() {
                use super::fill_buf_len;

                let input = vec![b'a'; BIG];
                let mut r =
                    DecodeReader::with_capacity(BIG, &input[..], cp(1252).decoder(Options::STRICT));
                assert_eq!(fill_buf_len(&mut r), Poll::Ready(STEP));
                assert_eq!(r.decoder().position(), STEP);
            }

            #[test]
            fn silent_input_is_budgeted_per_poll() {
                // HZ line continuations decode to nothing.
                let input = b"~\n".repeat(BIG / 2);
                let mut r = DecodeReader::with_capacity(
                    BIG,
                    &input[..],
                    cp(52936).decoder(Options::STRICT),
                );
                let mut polls = 0;
                loop {
                    let before = r.decoder().position();
                    let p = read_once(&mut r, BIG);
                    // At most 64 steps of 64 KiB (one is the read on the first poll).
                    assert!(r.decoder().position().saturating_sub(before) <= 64 * STEP);
                    polls += 1;
                    if p == Poll::Ready(0) {
                        break;
                    }
                    assert!(p.is_pending());
                }
                assert!(polls > BIG / (64 * STEP), "{polls}");
            }

            #[test]
            fn writer_work_does_not_follow_capacity() {
                let text = "a".repeat(BIG);
                let mut w = EncodeWriter::with_capacity(
                    BIG,
                    Stalled::default(),
                    cp(1252).encoder(Options::STRICT),
                );
                let p = Pin::new(&mut w).poll_write(&mut cx(), text.as_bytes());
                assert!(matches!(p, Poll::Ready(Ok(n)) if n == STEP), "{p:?}");
                assert_eq!(w.encoder().position(), STEP);
                // Its output is pending: the next poll accepts nothing.
                let p = Pin::new(&mut w).poll_write(&mut cx(), text.as_bytes());
                assert!(p.is_pending());
                assert_eq!(w.encoder().position(), STEP);
                assert_eq!(w.get_ref().calls, 2);
            }
        }
    };
}

#[cfg(feature = "tokio")]
fn tokio_read(
    r: &mut utilify_codepages::tokio::DecodeReader<&[u8]>,
    buf: &mut [u8],
) -> std::task::Poll<usize> {
    use tokio::io::{AsyncRead, ReadBuf};
    let mut rb = ReadBuf::new(buf);
    match std::pin::Pin::new(r).poll_read(&mut cx(), &mut rb) {
        std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(rb.filled().len()),
        std::task::Poll::Ready(Err(e)) => panic!("{e}"),
        std::task::Poll::Pending => std::task::Poll::Pending,
    }
}

#[cfg(feature = "futures-io")]
fn futures_read(
    r: &mut utilify_codepages::futures_io::DecodeReader<&[u8]>,
    buf: &mut [u8],
) -> std::task::Poll<usize> {
    use futures_io::AsyncRead;
    match std::pin::Pin::new(r).poll_read(&mut cx(), buf) {
        std::task::Poll::Ready(Ok(n)) => std::task::Poll::Ready(n),
        std::task::Poll::Ready(Err(e)) => panic!("{e}"),
        std::task::Poll::Pending => std::task::Poll::Pending,
    }
}

trait FillBufLen {
    fn fill_buf_len(&mut self) -> std::task::Poll<usize>;
}

#[cfg(feature = "tokio")]
impl FillBufLen for utilify_codepages::tokio::DecodeReader<&[u8]> {
    fn fill_buf_len(&mut self) -> std::task::Poll<usize> {
        use tokio::io::AsyncBufRead;
        std::pin::Pin::new(self)
            .poll_fill_buf(&mut cx())
            .map(|r| r.unwrap().len())
    }
}

#[cfg(feature = "futures-io")]
impl FillBufLen for utilify_codepages::futures_io::DecodeReader<&[u8]> {
    fn fill_buf_len(&mut self) -> std::task::Poll<usize> {
        use futures_io::AsyncBufRead;
        std::pin::Pin::new(self)
            .poll_fill_buf(&mut cx())
            .map(|r| r.unwrap().len())
    }
}

fn fill_buf_len(r: &mut impl FillBufLen) -> std::task::Poll<usize> {
    r.fill_buf_len()
}

poll_work_tests!(
    with_tokio,
    "tokio",
    tokio,
    tokio::io::AsyncWrite,
    super::tokio_read
);
poll_work_tests!(
    with_futures,
    "futures-io",
    futures_io,
    futures_io::AsyncWrite,
    super::futures_read
);

#[test]
fn sync_adapters_step_too() {
    use std::io::{Read, Write};

    let input = vec![b'a'; BIG];
    let mut r = utilify_codepages::DecodeReader::with_capacity(
        BIG,
        &input[..],
        cp(1252).decoder(Options::STRICT),
    );
    let mut one = [0];
    assert_eq!(r.read(&mut one).unwrap(), 1);
    assert!(r.decoder().position() <= 16);
    let mut w = utilify_codepages::EncodeWriter::with_capacity(
        BIG,
        Vec::new(),
        cp(1252).encoder(Options::STRICT),
    );
    assert_eq!(w.write(&input).unwrap(), STEP);
}

#[cfg(feature = "tokio")]
#[test]
fn tokio_initialises_only_what_it_fills() {
    use std::mem::MaybeUninit;

    use tokio::io::{AsyncRead, ReadBuf};

    let input = vec![b'a'; BIG];
    let mut r = utilify_codepages::tokio::DecodeReader::with_capacity(
        BIG,
        &input[..],
        cp(1252).decoder(Options::STRICT),
    );
    let mut dst = vec![MaybeUninit::<u8>::uninit(); BIG];
    let mut rb = ReadBuf::uninit(&mut dst);
    let p = std::pin::Pin::new(&mut r).poll_read(&mut cx(), &mut rb);
    assert!(matches!(p, std::task::Poll::Ready(Ok(()))));
    assert_eq!((rb.filled().len(), rb.initialized().len()), (STEP, STEP));
}
