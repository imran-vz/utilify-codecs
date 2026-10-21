//! The async writers' cooperative budget: one budget per public `poll_*`
//! call, shared by the drain and the inner flush / shutdown, charged for
//! every inner call (one-byte writes, `Interrupted`, the final call).
#![cfg(any(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used)]

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};

/// Inner calls one poll may make.
const BUDGET: usize = 16;

/// A writer that takes one byte per call, or fails every call (writes,
/// flushes and shutdowns alike) with `Interrupted` while `interrupt` is
/// set. Counts every call.
#[derive(Default)]
struct Trickle {
    data: Vec<u8>,
    calls: usize,
    interrupt: bool,
    ends: usize,
}

impl Trickle {
    fn call(&mut self) -> io::Result<()> {
        self.calls += 1;
        if self.interrupt {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.call()?;
        match buf.first() {
            Some(&b) => {
                self.data.push(b);
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn end(&mut self) -> io::Result<()> {
        self.call()?;
        self.ends += 1;
        Ok(())
    }
}

#[cfg(feature = "tokio")]
impl tokio::io::AsyncWrite for Trickle {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(self.get_mut().write(b))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().call())
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().end())
    }
}

#[cfg(feature = "futures-io")]
impl futures_io::AsyncWrite for Trickle {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(self.get_mut().write(b))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().call())
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().end())
    }
}

#[derive(Default)]
struct Woke(AtomicBool);

impl Wake for Woke {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Polls `f` until it is ready. Each poll makes at most [`BUDGET`] inner
/// calls and wakes the task when it returns `Pending`. Returns the value
/// and the number of `Pending`s.
fn drive<W, T>(
    w: &mut W,
    calls: fn(&W) -> usize,
    mut f: impl FnMut(&mut W, &mut Context<'_>) -> Poll<io::Result<T>>,
) -> (T, usize) {
    let woke = Arc::new(Woke::default());
    let waker = Waker::from(woke.clone());
    let mut cx = Context::from_waker(&waker);
    let mut pendings = 0;
    loop {
        let before = calls(w);
        let p = f(w, &mut cx);
        assert!(
            calls(w) - before <= BUDGET,
            "{} inner calls",
            calls(w) - before
        );
        match p {
            Poll::Ready(v) => return (v.unwrap(), pendings),
            Poll::Pending => {
                assert!(
                    woke.0.swap(false, Ordering::SeqCst),
                    "Pending without a wake"
                );
                pendings += 1;
            }
        }
    }
}

macro_rules! budget_tests {
    ($feature:literal, $module:ident, $rt:ident, $Write:path, $end:ident) => {
        #[cfg(feature = $feature)]
        mod $module {
            use super::*;
            use utilify_html_entities::$rt::{DecoderWriter, EncoderWriter};
            use utilify_html_entities::{DecodeOptions, EncodeOptions};
            use $Write as _;

            fn calls<W: AsRef<Trickle>>(w: &W) -> usize {
                w.as_ref().calls
            }

            impl AsRef<Trickle> for EncoderWriter<Trickle> {
                fn as_ref(&self) -> &Trickle {
                    self.get_ref()
                }
            }
            impl AsRef<Trickle> for DecoderWriter<Trickle> {
                fn as_ref(&self) -> &Trickle {
                    self.get_ref()
                }
            }

            /// Writes `data`; returns the number of `Pending`s.
            fn write_all<W: AsRef<Trickle> + $Write + Unpin>(w: &mut W, mut data: &[u8]) -> usize {
                let mut pendings = 0;
                while !data.is_empty() {
                    let (n, p) = drive(w, calls, |w, cx| Pin::new(w).poll_write(cx, data));
                    data = &data[n..];
                    pendings += p;
                }
                pendings
            }

            #[test]
            fn one_byte_writer_is_bounded_per_poll() {
                let data = vec![b'&'; 3 * 4096 + 7];
                let mut w = EncoderWriter::new(Trickle::default(), EncodeOptions::DEFAULT);
                // The audit case: 4096 `&` once made 20 480 one-byte writes in
                // one poll.
                let waker = Waker::noop();
                let mut cx = Context::from_waker(waker);
                let p = Pin::new(&mut w).poll_write(&mut cx, &data[..4096]);
                assert!(matches!(p, Poll::Ready(Ok(4096))));
                assert!(w.get_ref().calls <= BUDGET, "{}", w.get_ref().calls);
                let p = write_all(&mut w, &data[4096..]);
                assert!(p > 1000, "{p}");
                let ((), p) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_flush(cx));
                assert!(p > 0, "{p}");
                let ((), _) = drive(&mut w, calls, |w, cx| Pin::new(w).$end(cx));
                let want = utilify_html_entities::encode_with(
                    core::str::from_utf8(&data).unwrap(),
                    &EncodeOptions::DEFAULT,
                );
                assert_eq!(w.get_ref().data, want.as_bytes());
                assert_eq!(w.get_ref().ends, 1);

                // Shutdown / close alone drains on the same budget.
                let mut w = DecoderWriter::new(Trickle::default(), DecodeOptions::STRICT);
                write_all(&mut w, "&eacute;".repeat(500).as_bytes());
                let ((), p) = drive(&mut w, calls, |w, cx| Pin::new(w).$end(cx));
                assert!(p > 10, "{p}");
                assert_eq!(w.get_ref().data, "é".repeat(500).as_bytes());
                assert_eq!(w.get_ref().ends, 1);
            }

            #[test]
            fn interrupted_writer_is_charged_and_retried() {
                let text = "<a href=\"x\">&</a>".repeat(64);
                let mut w = EncoderWriter::new(Trickle::default(), EncodeOptions::DEFAULT);
                write_all(&mut w, text.as_bytes());
                let waker = Waker::noop();
                let mut cx = Context::from_waker(waker);
                // Always `Interrupted`: every poll is bounded and yields; nothing
                // is lost or written twice.
                w.get_mut().interrupt = true;
                let len = w.get_ref().data.len();
                for _ in 0..50 {
                    let before = w.get_ref().calls;
                    assert!(Pin::new(&mut w).poll_flush(&mut cx).is_pending());
                    assert_eq!(w.get_ref().calls - before, BUDGET);
                    assert!(Pin::new(&mut w).poll_write(&mut cx, b"x").is_pending());
                    assert_eq!(w.get_ref().calls - before, 2 * BUDGET);
                }
                assert_eq!(w.get_ref().data.len(), len);
                w.get_mut().interrupt = false;
                let ((), _) = drive(&mut w, calls, |w, cx| Pin::new(w).poll_flush(cx));
                // The final inner call is charged too: with nothing pending, an
                // `Interrupted` shutdown / close still yields after the budget.
                w.get_mut().interrupt = true;
                let before = w.get_ref().calls;
                assert!(Pin::new(&mut w).$end(&mut cx).is_pending());
                assert_eq!(w.get_ref().calls - before, BUDGET);
                w.get_mut().interrupt = false;
                let ((), _) = drive(&mut w, calls, |w, cx| Pin::new(w).$end(cx));
                let want = utilify_html_entities::encode_with(&text, &EncodeOptions::DEFAULT);
                assert_eq!(w.get_ref().data, want.as_bytes());
                assert_eq!(w.get_ref().ends, 1);
            }
        }
    };
}

budget_tests!(
    "tokio",
    tokio_budget,
    tokio,
    tokio::io::AsyncWrite,
    poll_shutdown
);
budget_tests!(
    "futures-io",
    futures_budget,
    futures_io,
    futures_io::AsyncWrite,
    poll_close
);
