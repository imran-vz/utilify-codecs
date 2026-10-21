//! Regressions for library review round 9: the async serde writers
//! re-encode (deterministic, self-described) cooperatively after the
//! caller's `Serialize`, with bounded allocations and frees per poll, and
//! keep that state across cancellation.
#![cfg(all(feature = "tokio", feature = "serde"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::future::Future;
use std::task::{Context, Poll, Waker};

use utilify_cbor::EncodeOptions;

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// At most 32 steps of 2,048 units per poll, one allocation or free each.
const MAX_PER_POLL: usize = 70_000;

/// Polls `f` to completion; returns the output, the number of polls and
/// the most allocations and frees in one poll after the first (the first
/// runs the caller's `Serialize`).
fn polls<F: Future>(f: F) -> (F::Output, usize, usize, usize) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    let (mut n, mut allocs, mut frees) = (0, 0, 0);
    loop {
        n += 1;
        let (p, stats) = utilify_alloc_counter::measure(|| f.as_mut().poll(&mut cx));
        if n > 1 {
            allocs = allocs.max(stats.count);
            frees = frees.max(stats.frees);
        }
        if let Poll::Ready(v) = p {
            return (v, n, allocs, frees);
        }
    }
}

fn items() -> Vec<String> {
    (0..300_000).map(|i| format!("{}", i % 1000)).collect()
}

macro_rules! runtime_tests {
    ($m:ident) => {
        mod $m {
            use super::*;

            #[test]
            fn reencoding_yields_with_bounded_work_per_poll() {
                let v = items();
                for opts in [
                    EncodeOptions::DETERMINISTIC,
                    EncodeOptions::PREFERRED
                        .self_described(true)
                        .definite_lengths(true),
                ] {
                    let want = utilify_cbor::to_vec_with(&v, &opts).unwrap();
                    let mut w = utilify_cbor::$m::SequenceWriter::new(Vec::new(), opts.clone());
                    let (r, n, allocs, frees) = polls(w.serialize(&v));
                    r.unwrap();
                    assert!(n > 10, "{n} polls");
                    assert!(allocs <= MAX_PER_POLL, "{allocs} allocations in one poll");
                    assert!(frees <= MAX_PER_POLL, "{frees} frees in one poll");
                    assert_eq!(w.into_inner(), want);
                }
            }

            #[test]
            fn self_described_plain_items_are_written_as_serialized() {
                let v = items();
                let opts = EncodeOptions::PREFERRED.self_described(true);
                let want = utilify_cbor::to_vec_with(&v, &opts).unwrap();
                let mut w = utilify_cbor::$m::SequenceWriter::new(Vec::new(), opts);
                let (r, _, allocs, _) = polls(w.serialize(&v));
                r.unwrap();
                assert!(allocs <= 4, "{allocs}");
                assert_eq!(w.into_inner(), want);
                // The tag counts against the item limit.
                let mut w = utilify_cbor::$m::SequenceWriter::new(
                    Vec::new(),
                    EncodeOptions::PREFERRED.self_described(true),
                )
                .max_item_size(3);
                let (r, ..) = polls(w.serialize(&1u8));
                assert!(r.is_err());
                let (r, ..) = polls(w.serialize(&()));
                assert!(r.is_err());
                assert!(w.into_inner().is_empty());
            }

            #[test]
            fn cancelled_reencoding_is_dropped_in_steps_by_the_next_call() {
                let v = items();
                let mut cx = Context::from_waker(Waker::noop());
                let mut w =
                    utilify_cbor::$m::SequenceWriter::new(Vec::new(), EncodeOptions::DETERMINISTIC);
                {
                    let mut f = Box::pin(w.serialize(&v));
                    for _ in 0..3 {
                        assert!(f.as_mut().poll(&mut cx).is_pending());
                    }
                    let (_, stats) = utilify_alloc_counter::measure(|| drop(f));
                    assert!(stats.frees <= MAX_PER_POLL, "{} frees on drop", stats.frees);
                }
                // Nothing was written: the writer goes on.
                let (r, _, _, frees) = polls(w.serialize(&1u8));
                r.unwrap();
                assert!(frees <= MAX_PER_POLL, "{frees} frees in one poll");
                assert_eq!(w.into_inner(), [0x01]);
            }

            #[test]
            fn cancelling_at_any_point_frees_little() {
                let v: std::collections::HashMap<String, u8> =
                    (0..60_000).map(|i| (format!("k{i}"), 0)).collect();
                let mut cx = Context::from_waker(Waker::noop());
                let mut k = 1;
                loop {
                    let mut w = utilify_cbor::$m::SequenceWriter::new(
                        Vec::new(),
                        EncodeOptions::DETERMINISTIC,
                    );
                    let mut f = Box::pin(w.serialize(&v));
                    let mut ready = false;
                    for _ in 0..k {
                        if f.as_mut().poll(&mut cx).is_ready() {
                            ready = true;
                            break;
                        }
                    }
                    let (_, stats) = utilify_alloc_counter::measure(|| drop(f));
                    assert!(
                        stats.frees <= MAX_PER_POLL,
                        "{} frees on drop at {k}",
                        stats.frees
                    );
                    // The next call finishes the cleanup in steps.
                    let (r, _, _, frees) = polls(w.flush());
                    r.unwrap();
                    assert!(frees <= MAX_PER_POLL);
                    let (_, _, _, frees) = polls(w.serialize(&1u8));
                    assert!(frees <= MAX_PER_POLL, "{frees} frees in one poll");
                    if ready {
                        break;
                    }
                    k += 1 + k / 2;
                }
            }
        }
    };
}

runtime_tests!(tokio);
#[cfg(feature = "futures-io")]
runtime_tests!(futures);
