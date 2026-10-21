//! Every poll of an async emitter does a bounded amount of element-wise
//! work (reading, profiling and writing string scalars, freeing tracking
//! sets), on both runtimes (LIBRARY_STANDARD §3 "cooperative async").
#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use utilify_yaml_emit::{Collection, Emitter, Event, Options, Scalar};

/// An always-ready sink (both async traits) that counts bytes.
#[derive(Default)]
struct Sink {
    data: Vec<u8>,
}

impl futures_io::AsyncWrite for Sink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.data.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.data.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Per-poll maxima while driving a future to completion.
#[derive(Debug, Default)]
struct PerPoll {
    polls: usize,
    max_allocs: usize,
    max_frees: usize,
    max_bytes: usize,
    big_allocs: usize,
}

fn drive<F: Future>(f: F, sink_len: impl Fn() -> usize) -> (F::Output, PerPoll) {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut f = std::pin::pin!(f);
    let mut pp = PerPoll::default();
    loop {
        let before = sink_len();
        let (r, s) = utilify_alloc_counter::measure(|| f.as_mut().poll(&mut cx));
        pp.polls += 1;
        // A single exact reservation per scalar (its code points) is
        // allowed; nothing else large.
        pp.big_allocs += usize::from(s.largest > 1 << 20);
        pp.max_allocs = pp.max_allocs.max(s.count);
        pp.max_frees = pp.max_frees.max(s.frees);
        pp.max_bytes = pp.max_bytes.max(sink_len().saturating_sub(before));
        if let Poll::Ready(v) = r {
            return (v, pp);
        }
    }
}

fn sync_output(events: &[Event<'_>]) -> String {
    let mut e = Emitter::new(String::new());
    for ev in events {
        e.emit(*ev).unwrap();
    }
    e.finish().unwrap()
}

/// An 8 MiB scalar (folded, with escapes and long lines) is read, profiled
/// and written over many polls, each bounded, with output identical to the
/// sync emitter (regression: one poll did all of it, about 43 ms).
#[test]
fn large_scalars_are_spread_over_polls() {
    let n = 8 << 20;
    let mut text = String::with_capacity(n);
    while text.len() + 64 < n {
        text.push_str("lorem ipsum dolor sit amet, \u{1}consectetur adipiscing elit\n");
    }
    let plain = "word ".repeat(n / 5);
    for value in [text.as_str(), plain.as_str()] {
        let events = [
            Event::MappingStart(Collection::new()),
            Event::Scalar(Scalar::str("k")),
            Event::Scalar(Scalar::str(value)),
            Event::MappingEnd,
        ];
        let want = sync_output(&events);

        // futures-io
        // The sink's own growth is not the emitter's: reserve it.
        let sink = std::cell::RefCell::new(Sink {
            data: Vec::with_capacity(4 * n),
        });
        {
            let mut guard = sink.borrow_mut();
            let w: &mut Sink = &mut guard;
            let mut e = utilify_yaml_emit::futures_io::Emitter::new(w);
            let len = std::cell::Cell::new(0usize);
            for ev in &events {
                let (r, pp) = drive(e.emit(*ev), || len.get());
                r.unwrap();
                if matches!(ev, Event::Scalar(s) if s.value == utilify_yaml_emit::ScalarValue::Str(value))
                {
                    assert!(pp.polls > 2 * n / (64 * 1024), "{pp:?}");
                    assert!(pp.max_allocs <= 64, "{pp:?}");
                    assert!(pp.big_allocs <= 1, "{pp:?}");
                }
            }
            let (r, _) = drive(e.finish(), || 0);
            r.unwrap();
        }
        assert_eq!(String::from_utf8(sink.into_inner().data).unwrap(), want);

        // tokio
        let mut sink = Sink {
            data: Vec::with_capacity(4 * n),
        };
        {
            let mut e = utilify_yaml_emit::tokio::Emitter::new(&mut sink);
            for ev in &events {
                let (r, pp) = drive(e.emit(*ev), || 0);
                r.unwrap();
                assert!(pp.max_allocs <= 64, "{pp:?}");
                assert!(pp.big_allocs <= 1, "{pp:?}");
            }
            drive(e.finish(), || 0).0.unwrap();
        }
        assert_eq!(String::from_utf8(sink.data).unwrap(), want);
    }
}

/// Ending a mapping with 20,000 tracked keys frees them a few hundred at a
/// time across polls (regression: 43,092 frees in one poll).
#[test]
fn tracking_sets_are_freed_over_polls() {
    let keys: Vec<String> = (0..20_000).map(|i| format!("key number {i}")).collect();
    let anchors: Vec<String> = (0..20_000).map(|i| format!("a{i}")).collect();
    for runtime in ["futures-io", "tokio"] {
        let mut sink = Sink::default();
        macro_rules! run {
            ($e:expr) => {{
                let mut e = $e;
                drive(e.emit(Event::SequenceStart(Collection::new())), || 0)
                    .0
                    .unwrap();
                drive(e.emit(Event::MappingStart(Collection::new())), || 0)
                    .0
                    .unwrap();
                for k in &keys {
                    drive(e.emit(Scalar::str(k)), || 0).0.unwrap();
                    drive(e.emit(Scalar::null()), || 0).0.unwrap();
                }
                let mut worst = 0;
                let (r, pp) = drive(e.emit(Event::MappingEnd), || 0);
                r.unwrap();
                worst = worst.max(pp.max_frees);
                for a in &anchors {
                    let (r, pp) = drive(e.emit(Scalar::null().anchor(a)), || 0);
                    r.unwrap();
                    worst = worst.max(pp.max_frees);
                }
                let (r, pp) = drive(e.emit(Event::SequenceEnd), || 0);
                r.unwrap();
                worst = worst.max(pp.max_frees);
                let (r, pp) = drive(e.finish(), || 0);
                r.unwrap();
                worst = worst.max(pp.max_frees);
                assert!(worst <= 4096, "{runtime}: {worst} frees in one poll");
                assert!(pp.polls > 10, "{runtime}: {pp:?}");
            }};
        }
        let o = Options::YAML_1_2;
        if runtime == "tokio" {
            run!(utilify_yaml_emit::tokio::Emitter::with_options(
                &mut sink, o
            ));
        } else {
            run!(utilify_yaml_emit::futures_io::Emitter::with_options(
                &mut sink, o
            ));
        }
    }
}

/// Block scalar indentation is written and charged a space at a time
/// (regression: 1,024 nested sequences around `"x\n"` × 4,096 wrote 16 MiB
/// of indentation in one poll).
#[test]
fn deep_indentation_is_spread_over_polls() {
    let text = "x\n".repeat(4096);
    let mut events = vec![Event::SequenceStart(Collection::new()); 1024];
    events.push(Event::Scalar(Scalar::str(&text)));
    events.extend(std::iter::repeat_n(Event::SequenceEnd, 1024));
    let want = sync_output(&events);
    let mut sink = Sink {
        data: Vec::with_capacity(4 * want.len()),
    };
    {
        let mut e = utilify_yaml_emit::futures_io::Emitter::new(&mut sink);
        for ev in &events {
            let mut cx = Context::from_waker(std::task::Waker::noop());
            let mut f = std::pin::pin!(e.emit(*ev));
            loop {
                let (r, s) = utilify_alloc_counter::measure(|| f.as_mut().poll(&mut cx));
                assert!(s.total < 1 << 20, "{s:?}");
                if let Poll::Ready(r) = r {
                    r.unwrap();
                    break;
                }
            }
        }
        drive(e.finish(), || 0).0.unwrap();
    }
    assert_eq!(String::from_utf8(sink.data).unwrap(), want);
}
