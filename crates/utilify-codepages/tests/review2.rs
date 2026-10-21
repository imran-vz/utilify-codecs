//! Regression tests for library review round 2: retryable I/O during
//! finalisation, one budget per poll, caller buffers that do not grow ahead
//! of validated output, finalisation requested before the first drain.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use utilify_codepages::{CodePage, EncodeWriter, Options};

fn cp(n: u32) -> CodePage {
    CodePage::new(n).unwrap()
}

#[test]
fn caller_buffers_do_not_grow_on_error() {
    for incremental in [false, true] {
        let mut out = vec![b'x'; 1024 * 1024];
        let cap = out.capacity();
        let r = if incremental {
            cp(20127)
                .encoder(Options::STRICT)
                .encode_to_vec("é", &mut out, true)
        } else {
            cp(20127).encode_into("é", &mut out, &Options::STRICT)
        };
        assert!(r.is_err());
        assert_eq!((out.len(), out.capacity()), (1024 * 1024, cap));
        let mut out = "x".repeat(1024 * 1024);
        let cap = out.capacity();
        let r = if incremental {
            cp(65001)
                .decoder(Options::STRICT)
                .decode_to_string(b"\xff", &mut out, true)
        } else {
            cp(65001).decode_into(b"\xff", &mut out, &Options::STRICT)
        };
        assert!(r.is_err());
        assert_eq!((out.len(), out.capacity()), (1024 * 1024, cap));
    }
    // Large valid input still converts in one call (in bounded steps).
    let text = "日本語".repeat(20_000);
    let bytes = cp(932).encode(&text, &Options::STRICT).unwrap();
    let mut s = String::new();
    cp(932)
        .decode_into(&bytes, &mut s, &Options::STRICT)
        .unwrap();
    assert_eq!(s, text);
}

#[derive(Default, Debug)]
struct State {
    out: Vec<u8>,
    fail: bool,
    calls: usize,
}

#[derive(Clone)]
struct Shared(Rc<RefCell<State>>);

impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut s = self.0.borrow_mut();
        s.calls += 1;
        if s.fail {
            s.fail = false;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        s.out.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A failure of the wrapped writer during finishing can be retried; the
/// retry writes all outstanding bytes. Data errors are sticky.
#[test]
fn sync_finish_retries_io_errors() {
    let s = Rc::new(RefCell::new(State::default()));
    let mut w = EncodeWriter::new(Shared(s.clone()), cp(65000).encoder(Options::STRICT));
    w.write_all("☺".as_bytes()).unwrap();
    s.borrow_mut().fail = true;
    assert_eq!(
        w.try_finish().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(w.write(b"x").is_err(), "writes after finishing began");
    w.try_finish().unwrap();
    assert_eq!(s.borrow().out, b"+Jjo-");
    w.finish().unwrap();
    assert_eq!(s.borrow().out, b"+Jjo-");
    // Data error: the same error every time.
    let mut w = EncodeWriter::new(Vec::new(), cp(65001).encoder(Options::STRICT));
    w.write_all(b"abc\xC3").unwrap();
    let e1 = w.try_finish().unwrap_err();
    let e2 = w.try_finish().unwrap_err();
    assert_eq!(
        (e1.kind(), e2.kind()),
        (io::ErrorKind::InvalidData, io::ErrorKind::InvalidData)
    );
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod sink {
    use std::io;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Default)]
    pub struct Sink {
        pub out: Vec<u8>,
        pub calls: usize,
        pub close_calls: usize,
        pub fail_write: bool,
        pub fail_close: bool,
        pub one: bool,
        pub pending: bool,
    }

    impl Sink {
        fn write(&mut self, b: &[u8]) -> Poll<io::Result<usize>> {
            self.calls += 1;
            if self.pending {
                return Poll::Pending;
            }
            if self.fail_write {
                self.fail_write = false;
                return Poll::Ready(Err(io::ErrorKind::WouldBlock.into()));
            }
            let n = if self.one { b.len().min(1) } else { b.len() };
            self.out.extend_from_slice(&b[..n]);
            Poll::Ready(Ok(n))
        }
        fn close(&mut self) -> Poll<io::Result<()>> {
            self.close_calls += 1;
            if self.fail_close {
                self.fail_close = false;
                Poll::Ready(Err(io::ErrorKind::WouldBlock.into()))
            } else {
                Poll::Ready(Ok(()))
            }
        }
    }

    #[cfg(feature = "tokio")]
    impl tokio::io::AsyncWrite for Sink {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.get_mut().write(b)
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.get_mut().close()
        }
    }

    #[cfg(feature = "futures-io")]
    impl futures_io::AsyncWrite for Sink {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.get_mut().write(b)
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.get_mut().close()
        }
    }
}

macro_rules! async_writer_tests {
    ($name:ident, $feature:literal, $module:ident, $trait:path, $close:ident) => {
        #[cfg(feature = $feature)]
        #[test]
        fn $name() {
            use std::pin::Pin;
            use std::task::{Context, Poll, Waker};

            use $trait as _;
            use utilify_codepages::$module::EncodeWriter;

            use sink::Sink;

            let mut cx = Context::from_waker(Waker::noop());
            // One budget per poll: a writer that takes one byte at a time.
            let mut w = EncodeWriter::new(Sink { one: true, ..Sink::default() }, cp(12000).encoder(Options::STRICT));
            let r = Pin::new(&mut w).poll_write(&mut cx, &vec![b'x'; 8192]);
            assert!(matches!(r, Poll::Ready(Ok(n)) if n > 0), "{r:?}");
            assert!(w.get_ref().calls <= 128, "{}", w.get_ref().calls);
            let mut w = EncodeWriter::with_capacity(1024 * 1024, Sink { one: true, ..Sink::default() }, cp(65001).encoder(Options::STRICT));
            let r = Pin::new(&mut w).poll_write(&mut cx, &vec![b'x'; 1024 * 1024]);
            // At most 64 KiB of input is encoded per step, whatever the capacity.
            let Poll::Ready(Ok(accepted)) = r else { panic!("{r:?}") };
            assert_eq!(accepted, 64 * 1024);
            assert!(w.get_ref().calls <= 128, "{}", w.get_ref().calls);
            // Flush and close drain within budgets too, the final inner
            // close counted, and complete over polls.
            let mut polls = 0;
            loop {
                let before = w.get_ref().calls + w.get_ref().close_calls;
                let r = Pin::new(&mut w).$close(&mut cx);
                let used = w.get_ref().calls + w.get_ref().close_calls - before;
                assert!(used <= 64, "{used} inner calls in one poll");
                if r.is_ready() {
                    break;
                }
                polls += 1;
            }
            assert!(polls > 900);
            assert_eq!(w.get_ref().out.len(), accepted);
            // Exactly 64 one-byte writes pending: the drain spends the budget,
            // so the inner close waits for the next poll.
            let mut w = EncodeWriter::new(Sink { one: true, ..Sink::default() }, cp(65001).encoder(Options::STRICT));
            w.get_mut().pending = true;
            let _ = Pin::new(&mut w).poll_write(&mut cx, &[b'x'; 64]);
            w.get_mut().pending = false;
            let calls = w.get_ref().calls;
            assert!(Pin::new(&mut w).$close(&mut cx).is_pending());
            assert_eq!((w.get_ref().calls - calls, w.get_ref().close_calls), (64, 0));
            assert!(Pin::new(&mut w).$close(&mut cx).is_ready());
            assert_eq!(w.get_ref().close_calls, 1);

            // A one-time error of the inner writer while closing: the retry
            // writes everything.
            let mut w = EncodeWriter::new(Sink::default(), cp(65000).encoder(Options::STRICT));
            assert!(matches!(Pin::new(&mut w).poll_write(&mut cx, "☺".as_bytes()), Poll::Ready(Ok(3))));
            w.get_mut().fail_write = true;
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Err(_))));
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Ok(()))));
            assert_eq!(w.get_ref().out, b"+Jjo-");
            // A one-time error of the inner close is retried.
            let mut w = EncodeWriter::new(Sink { fail_close: true, ..Sink::default() }, cp(65001).encoder(Options::STRICT));
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Err(_))));
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Ok(()))));
            assert_eq!(w.get_ref().close_calls, 2);
            // Finishing requested before the first drain: a cancelled close
            // still rejects later writes.
            let mut w = EncodeWriter::new(Sink { pending: true, ..Sink::default() }, cp(65001).encoder(Options::STRICT));
            assert!(matches!(Pin::new(&mut w).poll_write(&mut cx, b"a"), Poll::Ready(Ok(1))));
            assert!(Pin::new(&mut w).$close(&mut cx).is_pending());
            w.get_mut().pending = false;
            assert!(matches!(Pin::new(&mut w).poll_write(&mut cx, b"b"), Poll::Ready(Err(_))));
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Ok(()))));
            assert_eq!(w.get_ref().out, b"a");
            // Data errors are sticky.
            let mut w = EncodeWriter::new(Sink::default(), cp(65001).encoder(Options::STRICT));
            let _ = Pin::new(&mut w).poll_write(&mut cx, b"abc\xC3");
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Err(_))));
            assert!(matches!(Pin::new(&mut w).$close(&mut cx), Poll::Ready(Err(_))));
        }
    };
}

async_writer_tests!(
    tokio_writer,
    "tokio",
    tokio,
    tokio::io::AsyncWrite,
    poll_shutdown
);
async_writer_tests!(
    futures_writer,
    "futures-io",
    futures_io,
    futures_io::AsyncWrite,
    poll_close
);
