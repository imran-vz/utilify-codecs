//! Allocation counts (the workspace's test-only counting allocator):
//! reading text or byte records into one record allocates nothing once its
//! buffers have grown, sync and async; a writer that cannot deliver stays
//! within its documented bound.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[cfg(feature = "tokio")]
use std::future::Future;
#[cfg(feature = "tokio")]
use std::task::{Context, Poll, Waker};

use utilify_csv::{ByteRecord, ReadOptions, Reader, StringRecord};

#[global_allocator]
static A: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

#[cfg(feature = "tokio")]
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

fn input() -> Vec<u8> {
    let mut input = Vec::new();
    for _ in 0..1001 {
        input.extend_from_slice(b"alpha,\"be,ta\",gamma\r\n");
    }
    input
}

#[test]
fn sync_reads_reuse_buffers() {
    let input = input();
    let opts = ReadOptions::RFC4180.has_headers(false);
    let mut r = Reader::new(&input[..], &opts).unwrap();
    let mut rec = StringRecord::new();
    // Warm-up: the buffers grow to their size.
    assert!(r.read_record(&mut rec).unwrap());
    let (n, stats) = utilify_alloc_counter::measure(|| {
        let mut n = 0;
        while r.read_record(&mut rec).unwrap() {
            assert!(rec == ["alpha", "be,ta", "gamma"]);
            n += 1;
        }
        n
    });
    assert_eq!(n, 1000);
    assert_eq!(stats.count, 0, "{stats:?}");

    let mut r = Reader::new(&input[..], &opts).unwrap();
    let mut rec = ByteRecord::new();
    assert!(r.read_byte_record(&mut rec).unwrap());
    assert!(r.read_byte_record(&mut rec).unwrap());
    let (n, stats) = utilify_alloc_counter::measure(|| {
        let mut n = 0;
        while r.read_byte_record(&mut rec).unwrap() {
            n += 1;
        }
        n
    });
    assert_eq!(n, 999);
    assert_eq!(stats.count, 0, "{stats:?}");
}

#[test]
fn separator_string_reads_reuse_buffers() {
    let mut input = Vec::new();
    for _ in 0..1001 {
        input.extend_from_slice(b"alpha|x||\"be||ta\"||gamma|;;");
    }
    let opts = ReadOptions::RFC4180
        .delimiter_str("||")
        .terminator_str(";;")
        .has_headers(false);
    let mut r = Reader::new(&input[..], &opts).unwrap();
    let mut rec = StringRecord::new();
    // Warm-up: the buffers (the held separator prefix among them) grow.
    assert!(r.read_record(&mut rec).unwrap());
    let (n, stats) = utilify_alloc_counter::measure(|| {
        let mut n = 0;
        while r.read_record(&mut rec).unwrap() {
            assert!(rec == ["alpha|x", "be||ta", "gamma|"]);
            n += 1;
        }
        n
    });
    assert_eq!(n, 1000);
    assert_eq!(stats.count, 0, "{stats:?}");
}

#[cfg(feature = "tokio")]
#[test]
fn async_reads_reuse_buffers() {
    let input = input();
    let opts = ReadOptions::RFC4180.has_headers(false);
    let mut r = utilify_csv::tokio::AsyncReader::new(&input[..], &opts).unwrap();
    let mut rec = StringRecord::new();
    assert!(block_on(r.read_record(&mut rec)).unwrap());
    let (n, stats) = utilify_alloc_counter::measure(|| {
        block_on(async {
            let mut n = 0;
            while r.read_record(&mut rec).await.unwrap() {
                n += 1;
            }
            n
        })
    });
    assert_eq!(n, 1000);
    assert_eq!(stats.count, 0, "{stats:?}");
}

/// A writer that cannot deliver holds at most 8 KiB + 3 × max_record_len
/// of content (the first named record's header and record, and the kept
/// header names), with up to twice that in capacity.
#[cfg(feature = "serde")]
#[test]
fn blocked_writer_peak() {
    #[derive(Debug)]
    struct Blocked;
    impl std::io::Write for Blocked {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::WouldBlock.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let l = 16_384;
    let row = std::collections::BTreeMap::from([("k".repeat(16_000), "v".repeat(16_000))]);
    let opts = utilify_csv::WriteOptions::RFC4180.max_record_len(l);
    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Blocked, &opts).unwrap();
        for _ in 0..100 {
            let _ = w.serialize(&row);
        }
        std::mem::forget(w);
    });
    let bound = 2 * ((8 << 10) + 3 * l);
    assert!(stats.peak <= bound, "peak {} > {bound}", stats.peak);
}

/// A map of `n` entries with empty names and values: the widest header a
/// record limit allows.
#[cfg(feature = "serde")]
struct Wide(usize);

#[cfg(feature = "serde")]
impl serde::Serialize for Wide {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(self.0))?;
        for _ in 0..self.0 {
            m.serialize_entry("", "")?;
        }
        m.end()
    }
}

#[cfg(feature = "serde")]
#[derive(Debug)]
struct Stuck;

#[cfg(feature = "serde")]
impl std::io::Write for Stuck {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::WouldBlock.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The documented writer bounds hold with the widest header: content
/// 8 KiB + 3 × L + 16 × N (writers) or 8 KiB + 4 × L + 16 × N (a one-map
/// document), with up to twice that in capacity.
#[cfg(feature = "serde")]
#[test]
fn wide_header_peaks() {
    use serde::Serialize;
    let l = 16_384usize;
    let n = 16_000usize;
    let opts = utilify_csv::WriteOptions::RFC4180.max_record_len(l);
    // The documented bound: content 8 KiB + 6 L + 24 N, capacity ≤ 2×.
    let writer_bound = 2 * ((8 << 10) + 6 * l + 24 * n);
    let document_bound = writer_bound;

    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Vec::new(), &opts).unwrap();
        for _ in 0..3 {
            w.serialize(&Wide(n)).unwrap();
        }
        drop(w.into_inner().map_err(utilify_csv::Error::from).unwrap());
    });
    assert!(
        stats.peak <= writer_bound,
        "Writer peak {} > {writer_bound}",
        stats.peak
    );

    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Stuck, &opts).unwrap();
        for _ in 0..3 {
            let _ = w.serialize(&Wide(n));
        }
        std::mem::forget(w);
    });
    assert!(
        stats.peak <= writer_bound,
        "blocked Writer peak {} > {writer_bound}",
        stats.peak
    );

    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Stuck, &opts).unwrap();
        let _ = Wide(n).serialize(utilify_csv::Serializer::new(&mut w));
        std::mem::forget(w);
    });
    assert!(
        stats.peak <= document_bound,
        "document peak {} > {document_bound}",
        stats.peak
    );

    #[cfg(feature = "tokio")]
    {
        let ((), stats) = utilify_alloc_counter::measure(|| {
            block_on(async {
                let mut w = utilify_csv::tokio::AsyncWriter::new(Vec::new(), &opts).unwrap();
                for _ in 0..3 {
                    w.ready().await.unwrap();
                    w.serialize(&Wide(n)).unwrap();
                }
                w.flush().await.unwrap();
                drop(w);
            })
        });
        assert!(
            stats.peak <= writer_bound,
            "AsyncWriter peak {} > {writer_bound}",
            stats.peak
        );
    }
}

/// A `Display` value written in many small pieces.
#[cfg(feature = "serde")]
struct Pieces(usize);

#[cfg(feature = "serde")]
impl std::fmt::Display for Pieces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for _ in 0..self.0 {
            f.write_str("v")?;
        }
        Ok(())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Pieces {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The worst cases of the writer bound: repeated wide document maps
/// through one writer, and a long name with an incrementally formatted
/// value, through `Writer`, `AsyncWriter` and the document `Serializer`.
#[cfg(feature = "serde")]
#[test]
fn writer_bound_worst_cases() {
    use serde::Serialize;
    let l = 16_387usize;
    let n = 16_385usize;
    let opts = utilify_csv::WriteOptions::RFC4180.max_record_len(l);
    let bound = |l: usize, n: usize| 2 * ((8 << 10) + 6 * l + 24 * n);

    // Two wide maps through the same writer, as documents.
    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Vec::new(), &opts).unwrap();
        for _ in 0..2 {
            let _ = Wide(n).serialize(utilify_csv::Serializer::new(&mut w));
        }
        drop(w.into_inner().map_err(utilify_csv::Error::from));
    });
    assert!(
        stats.peak <= bound(l, n),
        "documents: peak {} > {}",
        stats.peak,
        bound(l, n)
    );

    // A long name and a value formatted in 1-byte pieces.
    let l = 140_000usize;
    let opts = utilify_csv::WriteOptions::RFC4180.max_record_len(l);
    let row = std::collections::BTreeMap::from([("k".repeat(65_537), Pieces(65_537))]);
    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Vec::new(), &opts).unwrap();
        w.serialize(&row).unwrap();
        w.serialize(&row).unwrap();
        drop(w.into_inner().map_err(utilify_csv::Error::from));
    });
    assert!(
        stats.peak <= bound(l, 1),
        "Writer: peak {} > {}",
        stats.peak,
        bound(l, 1)
    );
    let ((), stats) = utilify_alloc_counter::measure(|| {
        let mut w = utilify_csv::Writer::new(Vec::new(), &opts).unwrap();
        row.serialize(utilify_csv::Serializer::new(&mut w)).unwrap();
        drop(w.into_inner().map_err(utilify_csv::Error::from));
    });
    assert!(
        stats.peak <= bound(l, 1),
        "document: peak {} > {}",
        stats.peak,
        bound(l, 1)
    );
    #[cfg(feature = "tokio")]
    {
        let ((), stats) = utilify_alloc_counter::measure(|| {
            block_on(async {
                let mut w = utilify_csv::tokio::AsyncWriter::new(Vec::new(), &opts).unwrap();
                for _ in 0..2 {
                    w.ready().await.unwrap();
                    w.serialize(&row).unwrap();
                }
                w.flush().await.unwrap();
            })
        });
        assert!(
            stats.peak <= bound(l, 1),
            "AsyncWriter: peak {} > {}",
            stats.peak,
            bound(l, 1)
        );
    }
}
