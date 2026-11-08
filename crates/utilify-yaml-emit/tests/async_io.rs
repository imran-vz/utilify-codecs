//! The async emitters and writer helpers produce the same bytes as the
//! sync API, flush in bounded chunks, and report I/O errors.
#![cfg(any(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use utilify_yaml_emit::{Collection, Emitter, Event, Options, Scalar};

fn events(n: i128) -> Vec<Event<'static>> {
    let mut v = vec![Event::MappingStart(Collection::new())];
    for i in 0..n {
        v.push(Event::Scalar(Scalar::int(i)));
        v.push(Event::Scalar(Scalar::str("value")));
    }
    v.push(Event::MappingEnd);
    v.push(Event::Scalar(Scalar::str("keep\n\n")));
    v
}

fn sync_output(evs: &[Event<'_>], opts: Options) -> String {
    let mut e = Emitter::with_options(String::new(), opts);
    for ev in evs {
        e.emit(*ev).unwrap();
    }
    e.finish().unwrap()
}

/// Counts writes and the largest one, to check the chunked flushing.
#[cfg(feature = "tokio")]
mod counting {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Default)]
    pub struct Counting {
        pub data: Vec<u8>,
        pub writes: usize,
        pub largest: usize,
        pub fail: bool,
    }

    impl tokio::io::AsyncWrite for Counting {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if self.fail {
                return Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()));
            }
            self.writes += 1;
            self.largest = self.largest.max(buf.len());
            self.data.extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_emitter_matches_sync_and_streams() {
    let evs = events(50_000);
    let opts = Options::YAML_1_1_SAFE;
    let mut e =
        utilify_yaml_emit::tokio::Emitter::with_options(counting::Counting::default(), opts);
    for ev in &evs {
        e.emit(*ev).await.unwrap();
        assert!(e.buffered() < 8 * 1024 + 64, "{}", e.buffered());
    }
    e.finish().await.unwrap();
    let w = e.into_inner();
    let want = sync_output(&evs, opts);
    assert_eq!(String::from_utf8(w.data).unwrap(), want);
    assert!(w.writes > 10, "written in chunks");
    assert!(w.largest <= 8 * 1024, "bounded writes: {}", w.largest);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn io_errors_are_retried_without_loss() {
    let evs = events(5_000);
    let mut w = counting::Counting {
        fail: true,
        ..Default::default()
    };
    let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut w);
    let mut failed = 0;
    for ev in &evs {
        loop {
            let before = e.events();
            match e.emit(*ev).await {
                Ok(()) => break,
                Err(x) => {
                    use utilify_yaml_emit::ErrorKind;
                    let reset = std::io::ErrorKind::ConnectionReset;
                    assert!(
                        x.kind() == &ErrorKind::Io(reset)
                            || x.kind() == &ErrorKind::OutputPending(reset),
                        "{x}"
                    );
                    failed += 1;
                    e.get_mut().fail = failed < 3; // the sink recovers
                    // Refused events are emitted again; taken ones are not.
                    if e.events() > before {
                        break;
                    }
                }
            }
        }
    }
    assert!(failed >= 3);
    e.finish().await.unwrap();
    drop(e);
    assert_eq!(
        String::from_utf8(w.data).unwrap(),
        sync_output(&evs, Options::YAML_1_2)
    );
}

/// A sink that accepts `budget` bytes, then returns `Pending` (without
/// waking) until `budget` is raised.
#[cfg(feature = "futures-io")]
mod throttled {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Default)]
    pub struct Throttled {
        pub data: Vec<u8>,
        pub budget: usize,
    }

    impl futures_io::AsyncWrite for Throttled {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if self.budget == 0 {
                return Poll::Pending;
            }
            let n = buf.len().min(self.budget);
            self.budget -= n;
            self.data.extend_from_slice(&buf[..n]);
            Poll::Ready(Ok(n))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
}

/// Dropping an `emit` or `finish` future part-way never repeats or loses
/// output (regression: progress lived in the future, and a 1 MiB scalar
/// came back 100 bytes longer).
#[cfg(feature = "futures-io")]
#[test]
fn cancelled_futures_neither_repeat_nor_lose_output() {
    let big = "x".repeat(1 << 20);
    let mut w = throttled::Throttled {
        budget: 100,
        ..Default::default()
    };
    let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut w);
    // Poll until the sink has taken its 100 bytes and blocks, then drop.
    assert!(
        poll_n(e.emit(Scalar::str(&big)), 10_000).is_none(),
        "pending after 100 bytes"
    );
    assert_eq!(e.events(), 1, "taken: its output had started");
    // Cancel `finish` too, several times, each after a little progress.
    for _ in 0..5 {
        e.get_mut().budget = 1000;
        assert!(poll_n(e.finish(), 10_000).is_none());
    }
    e.get_mut().budget = usize::MAX;
    block(e.finish()).0.unwrap();
    drop(e);
    let mut want = big.clone();
    want.push('\n');
    assert_eq!(w.data.len(), want.len());
    assert_eq!(String::from_utf8(w.data).unwrap(), want);
}

/// Polls `f` to completion, waking being a no-op; returns the result and
/// the number of polls.
#[cfg(feature = "futures-io")]
fn block<F: std::future::Future>(f: F) -> (F::Output, usize) {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut f = std::pin::pin!(f);
    let mut polls = 0;
    loop {
        polls += 1;
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return (v, polls);
        }
    }
}

/// Accepts one byte per call and is always ready; counts calls in a
/// shared counter.
#[cfg(feature = "futures-io")]
#[derive(Default)]
struct OneByte {
    data: Vec<u8>,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(feature = "futures-io")]
impl futures_io::AsyncWrite for OneByte {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.data.push(buf[0]);
        std::task::Poll::Ready(Ok(1))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// One poll makes at most 32 sink calls, then wakes the task and returns
/// `Pending` (regression: a 1 MiB scalar and an always-ready one-byte sink
/// took 1,040,386 writes in one poll).
#[cfg(feature = "futures-io")]
#[test]
fn polls_are_bounded_with_an_always_ready_sink() {
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let wakes = Arc::new(Count(AtomicUsize::new(0)));
    let waker = std::task::Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);

    let big = "x".repeat(100_000);
    let mut w = OneByte::default();
    let calls = w.calls.clone();
    let mut polls = 0;
    {
        let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut w);
        for step in 0..2 {
            let mut fut: std::pin::Pin<
                Box<dyn Future<Output = utilify_yaml_emit::Result<()>> + '_>,
            > = if step == 0 {
                Box::pin(e.emit(Scalar::str(&big)))
            } else {
                Box::pin(e.finish())
            };
            loop {
                let before = calls.load(Ordering::SeqCst);
                let woke = wakes.0.load(Ordering::SeqCst);
                polls += 1;
                let ready = fut.as_mut().poll(&mut cx);
                let made = calls.load(Ordering::SeqCst) - before;
                assert!(made <= 32, "{made} sink calls in one poll");
                match ready {
                    Poll::Ready(r) => {
                        r.unwrap();
                        break;
                    }
                    Poll::Pending => {
                        assert!(
                            wakes.0.load(Ordering::SeqCst) > woke,
                            "Pending without a wake"
                        );
                    }
                }
            }
        }
    }
    assert!(polls > 3000, "{polls}");
    assert_eq!(w.data.len(), 100_001);
}

/// Against a sink that never accepts anything, cancelled `emit` futures
/// leave at most 8 KiB plus one event buffered (regression: sixteen 1 MiB
/// scalars kept 16.7 MB).
#[cfg(feature = "futures-io")]
#[test]
fn a_blocked_sink_keeps_at_most_one_event() {
    let big = "x".repeat(1 << 20);
    let mut w = throttled::Throttled::default(); // budget 0: always Pending
    let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut w);
    assert!(poll_n(e.emit(Event::SequenceStart(Collection::new())), 10).is_some());
    for _ in 0..16 {
        let _ = poll_n(e.emit(Scalar::str(&big)), 10_000);
    }
    // The taken scalar is written a step at a time: only one step's output
    // waits for the blocked sink.
    assert!(e.buffered() <= 8 * 1024 + 128 * 1024, "{}", e.buffered());
    assert_eq!(e.events(), 2, "one scalar taken, the others refused");
}

/// Polls `f` up to `n` times (waking being a no-op), then drops it.
#[cfg(feature = "futures-io")]
fn poll_n<F: std::future::Future>(f: F, n: usize) -> Option<F::Output> {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut f = std::pin::pin!(f);
    for _ in 0..n {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return Some(v);
        }
    }
    None
}

/// An event error stops the async emitter: `flush` and `finish` repeat it
/// (regression: `flush` returned `Ok`).
#[cfg(feature = "futures-io")]
#[test]
fn flush_repeats_an_event_error() {
    let (r, _) = block(async {
        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut out);
        let err = e.emit(Event::SequenceEnd).await.unwrap_err();
        assert_eq!(err.kind(), &utilify_yaml_emit::ErrorKind::UnexpectedEvent);
        let f = e.flush().await.unwrap_err();
        let g = e.finish().await.unwrap_err();
        (f, g)
    });
    assert_eq!(r.0.kind(), &utilify_yaml_emit::ErrorKind::UnexpectedEvent);
    assert_eq!(r.1.kind(), &utilify_yaml_emit::ErrorKind::UnexpectedEvent);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_flush_repeats_an_event_error() {
    let mut out = Vec::new();
    let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
    e.emit(Event::SequenceEnd).await.unwrap_err();
    let f = e.flush().await.unwrap_err();
    assert_eq!(f.kind(), &utilify_yaml_emit::ErrorKind::UnexpectedEvent);
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_io_emitter_matches_sync() {
    let evs = events(20_000);
    let (out, _) = block(async {
        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut out);
        for ev in &evs {
            e.emit(*ev).await.unwrap();
        }
        e.finish().await.unwrap();
        drop(e);
        out
    });
    assert_eq!(
        String::from_utf8(out).unwrap(),
        sync_output(&evs, Options::YAML_1_2)
    );
}

/// Exact styles and chomping requests behave the same through the async
/// emitter (output and errors), including long strings written in steps.
#[cfg(feature = "tokio")]
#[test]
fn exact_styles_match_the_sync_emitter() {
    use utilify_yaml_emit::{Chomping, ErrorKind, ScalarStyle, StyleMode, StyleRefusal};
    let long = "  lead\n".to_string() + &"word ".repeat(10_000) + "\n";
    let exact = |t, s| Scalar::str(t).style(s).style_mode(StyleMode::Require);
    let evs = vec![
        Event::MappingStart(Collection::new()),
        exact("k", ScalarStyle::DoubleQuoted).into(),
        exact(&long, ScalarStyle::Folded)
            .chomping(Chomping::Keep)
            .into(),
        Scalar::str("n")
            .style(ScalarStyle::Plain)
            .style_mode(StyleMode::Trusted)
            .into(),
        Scalar::str("1.e+21")
            .style(ScalarStyle::Plain)
            .style_mode(StyleMode::Trusted)
            .into(),
        Event::MappingEnd,
    ];
    let want = sync_output(&evs, Options::YAML_1_2);
    tokio_test::block_on(async {
        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
        for ev in &evs {
            e.emit(*ev).await.unwrap();
        }
        e.finish().await.unwrap();
        drop(e);
        assert_eq!(String::from_utf8(out).unwrap(), want);

        let mut out = Vec::new();
        let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut out);
        let err = e
            .emit(exact(" lead\n", ScalarStyle::Literal))
            .await
            .unwrap_err();
        assert_eq!(
            err.kind(),
            &ErrorKind::StyleNotAllowed {
                requested: ScalarStyle::Literal,
                reason: StyleRefusal::RootIndentationIndicator
            }
        );
    });
}
