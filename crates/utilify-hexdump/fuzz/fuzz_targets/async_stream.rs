#![no_main]
//! The futures-io adapters over inner streams that move a few bytes at a
//! time, return `Pending` and fail with `Interrupted`, as the input says:
//! the output equals the in-memory result, every `Pending` from the
//! adapter woke the task, and no poll makes more than 256 inner calls.
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use futures_io::{AsyncBufRead, AsyncRead, AsyncWrite};
use libfuzzer_sys::fuzz_target;
use utilify_hexdump::futures_io::{DumpReader, DumpWriter, hex as ahex};
use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{Error, ParseOptions};

#[path = "common.rs"]
mod common;

const CALLS_PER_POLL: usize = 256;

/// What an inner call does, cycling through `plan`: move up to `n` bytes
/// (`n` 1..=63), return `Pending` (after waking), or fail with `Interrupted`.
struct Plan {
    plan: Vec<u8>,
    i: usize,
    calls: usize,
}

enum Step {
    Move(usize),
    Pending,
    Interrupted,
}

impl Plan {
    fn new(plan: &[u8]) -> Self {
        let mut plan = plan.to_vec();
        // Every cycle moves bytes, so the streams make progress.
        if plan.iter().all(|b| b >> 6 == 0) {
            plan.push(0x47);
        }
        Plan {
            plan,
            i: 0,
            calls: 0,
        }
    }
    fn next(&mut self, cx: &mut Context<'_>) -> Step {
        self.calls += 1;
        let b = self.plan[self.i % self.plan.len()];
        self.i += 1;
        match b >> 6 {
            0 if b & 1 == 0 => {
                cx.waker().wake_by_ref();
                Step::Pending
            }
            0 => Step::Interrupted,
            _ => Step::Move(1 + (b & 0x3f) as usize),
        }
    }
}

struct Sink {
    out: Vec<u8>,
    plan: Plan,
}

impl AsyncWrite for Sink {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match this.plan.next(cx) {
            Step::Pending => Poll::Pending,
            Step::Interrupted => Poll::Ready(Err(io::ErrorKind::Interrupted.into())),
            Step::Move(n) => {
                let k = n.min(buf.len());
                this.out.extend_from_slice(&buf[..k]);
                Poll::Ready(Ok(k))
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct Source<'a> {
    data: &'a [u8],
    plan: Plan,
    avail: usize,
}

impl AsyncRead for Source<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        unreachable!()
    }
}

impl AsyncBufRead for Source<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        match this.plan.next(cx) {
            Step::Pending => Poll::Pending,
            Step::Interrupted => Poll::Ready(Err(io::ErrorKind::Interrupted.into())),
            Step::Move(n) => {
                this.avail = n.min(this.data.len());
                Poll::Ready(Ok(&this.data[..this.avail]))
            }
        }
    }
    fn consume(self: Pin<&mut Self>, n: usize) {
        let this = self.get_mut();
        assert!(n <= this.avail);
        this.data = &this.data[n..];
        this.avail = 0;
    }
}

#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// Polls until ready, retrying `Interrupted`, with the checks above.
fn drive<S, T>(
    s: &mut S,
    calls: impl Fn(&S) -> usize,
    mut poll: impl FnMut(&mut S, &mut Context<'_>) -> Poll<io::Result<T>>,
) -> io::Result<T> {
    let count = Arc::new(Count::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    loop {
        let before = calls(s);
        let wakes = count.0.load(Ordering::Relaxed);
        let r = poll(s, &mut cx);
        assert!(calls(s) - before <= CALLS_PER_POLL);
        match r {
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
            Poll::Ready(r) => return r,
            Poll::Pending => assert!(count.0.load(Ordering::Relaxed) > wakes),
        }
    }
}

fn write_all<W: AsyncWrite + Unpin>(
    w: &mut W,
    calls: impl Fn(&W) -> usize + Copy,
    mut d: &[u8],
    chunk: usize,
) {
    while !d.is_empty() {
        let k = chunk.min(d.len());
        let n = drive(w, calls, |w, cx| Pin::new(w).poll_write(cx, &d[..k])).unwrap();
        assert!(n > 0 && n <= k);
        d = &d[n..];
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&[sel, wl, rl, chunk], rest)) = input.split_first_chunk::<4>() else {
        return;
    };
    let (wplan, rest) = rest.split_at((wl as usize % 8).min(rest.len()));
    let (rplan, data) = rest.split_at((rl as usize % 8).min(rest.len()));
    let chunk = 1 + chunk as usize * 64;
    let layout = common::preset(sel);

    let sink = Sink {
        out: Vec::new(),
        plan: Plan::new(wplan),
    };
    let mut w = DumpWriter::new(sink, layout.clone()).unwrap();
    let calls = |w: &DumpWriter<Sink>| w.get_ref().plan.calls;
    write_all(&mut w, calls, data, chunk);
    drive(&mut w, calls, |w, cx| Pin::new(w).poll_close(cx)).unwrap();
    let text = w.into_inner().out;
    assert_eq!(text, layout.format(data).unwrap().as_bytes());

    let opts = ParseOptions::new().max_line_len(1 << 20);
    let src = Source {
        data: &text,
        plan: Plan::new(rplan),
        avail: 0,
    };
    let mut r = DumpReader::new(src, layout.clone(), opts).unwrap();
    let calls = |r: &DumpReader<Source<'_>>| r.get_ref().plan.calls;
    let mut out = Vec::new();
    let mut buf = vec![0u8; chunk.min(4096)];
    let lossy = layout.offset().is_none() && layout.squeeze() != utilify_hexdump::Squeeze::Off;
    let res = loop {
        match drive(&mut r, calls, |r, cx| Pin::new(r).poll_read(cx, &mut buf)) {
            Ok(0) => break Ok(()),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => break Err(Error::from(e)),
        }
    };
    if !lossy {
        res.unwrap();
        assert_eq!(out, data);
    }

    // Plain hex both ways.
    let d = Delimiter::ALL[sel as usize % 11];
    let eopts = EncodeOptions::new(d).bytes_per_line((sel >> 4) as usize);
    let sink = Sink {
        out: Vec::new(),
        plan: Plan::new(rplan),
    };
    let mut w = ahex::EncoderWriter::new(sink, eopts);
    let calls = |w: &ahex::EncoderWriter<Sink>| w.get_ref().plan.calls;
    write_all(&mut w, calls, data, chunk);
    drive(&mut w, calls, |w, cx| Pin::new(w).poll_close(cx)).unwrap();
    let h = w.into_inner().out;
    assert_eq!(h, hex::encode(data, &eopts).as_bytes());
    let src = Source {
        data: &h,
        plan: Plan::new(wplan),
        avail: 0,
    };
    let mut r = ahex::DecoderReader::new(src, Some(d));
    let calls = |r: &ahex::DecoderReader<Source<'_>>| r.get_ref().plan.calls;
    let mut out = Vec::new();
    loop {
        match drive(&mut r, calls, |r, cx| Pin::new(r).poll_read(cx, &mut buf)).unwrap() {
            0 => break,
            n => out.extend_from_slice(&buf[..n]),
        }
    }
    assert_eq!(out, data);
});
