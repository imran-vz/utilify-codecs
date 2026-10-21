//! Regression tests for library review round 13: the AMF 3 value
//! encoder's lookup tables are capped and hold no allocations per entry,
//! and async writers pause after a bounded number of encoding tasks, so no
//! poll does unbounded work or frees; references past the cap fall back to
//! inline encoding with the decoder's table indices kept right.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use utilify_alloc_counter::measure;
use utilify_amf::{EncodeOptions, amf0, amf3};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Polls `f` to completion; the most frees and allocations of one poll.
fn per_poll<T>(f: impl Future<Output = T>) -> (T, usize, usize) {
    let mut f = std::pin::pin!(f);
    let (mut frees, mut allocs) = (0, 0);
    loop {
        let (r, stats) = measure(|| f.as_mut().poll(&mut Context::from_waker(Waker::noop())));
        frees = frees.max(stats.frees);
        allocs = allocs.max(stats.count);
        if let Poll::Ready(v) = r {
            return (v, frees, allocs);
        }
    }
}

/// `n` objects, each with its own one-field traits.
fn distinct_traits(n: usize) -> amf3::Value {
    amf3::Value::from(
        (0..n)
            .map(|i| {
                amf3::Value::Object(amf3::Object {
                    traits: Arc::new(amf3::Traits {
                        class_name: format!("C{i}").into(),
                        sealed_names: vec![format!("f{i}").into()],
                        dynamic: false,
                        externalizable: false,
                    }),
                    sealed: vec![amf3::Value::Null],
                    dynamic: Vec::new(),
                    external: None,
                })
            })
            .collect::<Vec<_>>(),
    )
}

#[test]
fn writers_do_bounded_work_and_frees_per_poll() {
    let v = distinct_traits(100_000);
    let want = amf3::encode(&v).unwrap();

    let mut out = Vec::new();
    let mut w = amf3::tokio::Writer::new(&mut out, &EncodeOptions::DEFAULT);
    let (r, frees, allocs) = per_poll(w.write_value(&v));
    r.unwrap();
    assert_eq!(out, want);
    // The two encoding contexts are dropped at the end in constant work.
    assert!(frees < 1000, "{frees} frees in one poll");
    assert!(allocs < 1000, "{allocs} allocations in one poll");

    let v0 = amf0::Value::AvmPlus(Box::new(v));
    let want0 = amf0::encode(&v0).unwrap();
    let mut out = Vec::new();
    let mut w = amf0::futures_io::Writer::new(futures_sink(&mut out), &EncodeOptions::DEFAULT);
    let (r, frees, allocs) = per_poll(w.write_value(&v0));
    r.unwrap();
    assert_eq!(out, want0);
    assert!(frees < 1000, "{frees} frees in one poll");
    assert!(allocs < 1000, "{allocs} allocations in one poll");
}

/// A `futures_io::AsyncWrite` over a `Vec`.
fn futures_sink(v: &mut Vec<u8>) -> Sink<'_> {
    Sink(v)
}

struct Sink<'a>(&'a mut Vec<u8>);

impl futures_io::AsyncWrite for Sink<'_> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[test]
fn references_past_the_cap_go_inline_and_decode_right() {
    // 10 distinct short strings (separate allocations), each twice, plus
    // traits: with room for 4 entries, later repeats go inline, earlier
    // references still point at the right table slots.
    let strings: Vec<amf3::Value> = (0..10)
        .map(|i| amf3::Value::from(format!("s{i}").as_str()))
        .collect();
    let mut items: Vec<amf3::Value> = strings.clone();
    items.extend(strings.iter().cloned().rev());
    let objects = match distinct_traits(10) {
        amf3::Value::Array(mut a) => std::mem::take(&mut a.dense),
        _ => unreachable!(),
    };
    items.extend(objects.iter().cloned());
    items.extend(objects);
    let v = amf3::Value::from(items);
    let roomy = amf3::encode(&v).unwrap();
    for cap in [0, 1, 4, 9, 1 << 14] {
        let opts = EncodeOptions::DEFAULT.max_reference_entries(cap);
        let bytes = amf3::encode_with(&v, &opts).unwrap();
        assert_eq!(amf3::decode(&bytes).unwrap(), v, "cap {cap}");
        if cap >= 1 << 14 {
            assert_eq!(bytes, roomy);
        } else {
            assert!(bytes.len() > roomy.len(), "cap {cap}");
        }
        // The async writer and the sync encoder agree.
        let mut out = Vec::new();
        tokio_test::block_on(async {
            amf3::tokio::Writer::new(&mut out, &opts)
                .write_value(&v)
                .await
                .unwrap();
        });
        assert_eq!(out, bytes);
    }
}

/// Peak memory of writing `v` to a sink with the async writer.
fn write_peak(v: &amf3::Value, opts: &EncodeOptions) -> usize {
    let (r, stats) = measure(|| {
        tokio_test::block_on(async {
            amf3::tokio::Writer::new(tokio::io::sink(), opts)
                .write_value(v)
                .await
        })
    });
    r.unwrap();
    stats.peak
}

#[test]
fn full_tables_keep_memory_flat() {
    // The tables are filled by 4 strings, then one new shared string is
    // repeated many times: nothing more is kept per occurrence.
    let late: Arc<str> = "late".into();
    let value = |repeats: usize| {
        let mut items: Vec<amf3::Value> = (0..4)
            .map(|i| amf3::Value::from(format!("e{i}").as_str()))
            .collect();
        items.extend((0..repeats).map(|_| amf3::Value::String(late.clone())));
        amf3::Value::from(items)
    };
    for opts in [
        EncodeOptions::DEFAULT.max_reference_entries(4),
        EncodeOptions::DEFAULT.max_reference_entries(0),
    ] {
        let small = value(100_000);
        let big = value(1_000_000);
        let (p_small, p_big) = (write_peak(&small, &opts), write_peak(&big, &opts));
        assert!(p_big < 256 * 1024, "{p_big}");
        assert!(p_big <= p_small + 4096, "{p_small} vs {p_big}");
        assert_eq!(
            amf3::decode(&amf3::encode_with(&small, &opts).unwrap()).unwrap(),
            small
        );
    }
}
