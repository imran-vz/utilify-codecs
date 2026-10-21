//! Resource limits and I/O contracts on the encoding, streaming and async
//! paths: allocation is bounded by validated work (checked with a counting
//! allocator), writers lose nothing on failed or partial writes, async
//! operations are cooperative and cancel-safe, collections are read whole.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use utilify_avro::{
    ContainerReader, ContainerWriter, Datum, DecodeOptions, Error, JsonReadOptions, Schema,
    WriterOptions, from_json, from_json_with, read_container, write_container,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn zz(out: &mut Vec<u8>, n: i64) {
    let mut v = ((n << 1) ^ (n >> 63)) as u64;
    while v >= 128 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

/// A writer that fails once when armed, and can accept a few bytes per call.
#[derive(Clone)]
struct Faulty(Arc<Mutex<(Vec<u8>, bool, usize)>>);

impl Faulty {
    fn new(per_call: usize) -> Faulty {
        Faulty(Arc::new(Mutex::new((Vec::new(), false, per_call))))
    }
    fn arm(&self) {
        self.0.lock().unwrap().1 = true;
    }
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().0.clone()
    }
}

impl Write for Faulty {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut x = self.0.lock().unwrap();
        if x.1 {
            x.1 = false;
            return Err(io::ErrorKind::Other.into());
        }
        let n = b.len().min(x.2);
        x.0.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn writer_failures_lose_nothing() {
    // Review finding: a failed block write lost the block; a retry
    // reported Ok with zero records.
    let s = Schema::parse("\"long\"").unwrap();
    for per_call in [1, 3, usize::MAX] {
        let f = Faulty::new(per_call);
        let mut w =
            ContainerWriter::new(f.clone(), &s, &WriterOptions::new().block_size(8)).unwrap();
        let mut expected = Vec::new();
        let mut failures = 0;
        for i in 0..50 {
            if i % 7 == 3 {
                f.arm();
            }
            // An `Err` means the record was not accepted: retrying it is
            // correct, and loses or duplicates nothing.
            loop {
                match w.append(&Datum::Long(i)) {
                    Ok(()) => break,
                    Err(Error::Io(_)) => failures += 1,
                    Err(e) => panic!("{e}"),
                }
            }
            expected.push(Datum::Long(i));
        }
        assert!(failures > 0);
        f.arm();
        assert!(w.flush().is_err());
        w.flush().unwrap();
        w.append(&Datum::Long(99)).unwrap();
        expected.push(Datum::Long(99));
        f.arm();
        let w = match w.finish() {
            Err(e) => {
                assert!(matches!(e.error(), Error::Io(_)));
                e.into_writer()
            }
            Ok(_) => panic!("the armed fault"),
        };
        w.finish().unwrap();
        let c = read_container(&f.bytes(), &DecodeOptions::SPEC).unwrap();
        assert_eq!(c.records, expected, "{per_call}");
    }
}

#[test]
fn streaming_reads_do_not_trust_claimed_sizes() {
    // Review finding: a truncated file claiming a 128 MiB block allocated
    // 134 MB before EOF.
    let s = Schema::parse("\"long\"").unwrap();
    let mut file = write_container(&s, &[], &WriterOptions::new().sync_marker([7; 16])).unwrap();
    zz(&mut file, 1);
    zz(&mut file, 128 << 20);
    file.extend([0u8; 16384]);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        let mut r = ContainerReader::new(&file[..], DecodeOptions::SPEC).unwrap();
        r.next_record()
    });
    assert!(matches!(r, Some(Err(Error::UnexpectedEof { .. }))));
    assert!(stats.peak < 1 << 20, "{stats:?}");
}

#[test]
fn json_defaults_are_charged_before_they_are_built() {
    // Review finding: a 100,000-null default was built (7 MB) before the
    // zero-size budget was charged.
    let defaults = vec!["null"; 100_000].join(",");
    let schema = Schema::parse(&format!(
        r#"{{"type":"record","name":"Big","fields":[{{"name":"d","type":{{"type":"array","items":"null"}},"default":[{defaults}]}}]}}"#
    ))
    .unwrap();
    let o = JsonReadOptions::SPEC.missing_fields_use_defaults(true);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        from_json_with(&schema, schema.root(), "{}", &o.max_zero_size_items(0)).map(|_| ())
    });
    assert!(matches!(r, Err(Error::LimitExceeded { .. })));
    assert!(stats.peak < 64 << 10, "{stats:?}");
    assert!(
        from_json_with(
            &schema,
            schema.root(),
            "{}",
            &o.max_zero_size_items(100_001)
        )
        .is_ok()
    );
    // Defaults count against the depth limit too.
    let deep = Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"v","type":{"type":"array","items":{"type":"array","items":"int"}},"default":[[1]]}]}"#).unwrap();
    assert!(matches!(
        from_json_with(&deep, deep.root(), "{}", &o.max_depth(2)),
        Err(Error::DepthLimitExceeded { .. })
    ));
    assert!(from_json_with(&deep, deep.root(), "{}", &o.max_depth(3)).is_ok());
}

#[test]
fn json_null_branch_is_bare_null_and_counts_a_level() {
    let s = Schema::parse(r#"["null","int"]"#).unwrap();
    assert!(from_json(&s, r#"{"null":null}"#).is_err());
    assert_eq!(
        from_json(&s, "null").unwrap(),
        Datum::Union(0, Box::new(Datum::Null))
    );
    // A union is a nesting level in every reader.
    assert!(matches!(
        from_json_with(&s, s.root(), "null", &JsonReadOptions::SPEC.max_depth(0)),
        Err(Error::DepthLimitExceeded { .. })
    ));
    assert!(utilify_avro::decode_datum_exact(&s, &[0], &DecodeOptions::SPEC.max_depth(0)).is_err());
}

#[cfg(feature = "bzip2")]
#[test]
fn bzip2_trailing_data_is_rejected() {
    trailing_rejected(utilify_avro::Codec::Bzip2);
}

#[cfg(feature = "xz")]
#[test]
fn xz_trailing_data_is_rejected() {
    trailing_rejected(utilify_avro::Codec::Xz);
}

#[cfg(feature = "zstandard")]
#[test]
fn zstandard_trailing_data_is_rejected() {
    trailing_rejected(utilify_avro::Codec::Zstandard);
}

#[allow(dead_code)]
fn trailing_rejected(codec: utilify_avro::Codec) {
    fn read_long(b: &[u8], at: &mut usize) -> i64 {
        let (mut u, mut shift) = (0u64, 0);
        loop {
            let x = b[*at];
            *at += 1;
            u |= u64::from(x & 127) << shift;
            if x < 128 {
                return ((u >> 1) as i64) ^ -((u & 1) as i64);
            }
            shift += 7;
        }
    }
    let s = Schema::parse("\"long\"").unwrap();
    let opts = WriterOptions::new().codec(codec).sync_marker([7; 16]);
    let header = write_container(&s, &[], &opts).unwrap();
    let file = write_container(&s, &[Datum::Long(42)], &opts).unwrap();
    let mut at = header.len();
    let count = read_long(&file, &mut at);
    let n = read_long(&file, &mut at) as usize;
    let mut bad = header;
    zz(&mut bad, count);
    zz(&mut bad, (n + 2) as i64);
    bad.extend(&file[at..at + n]);
    bad.extend([0x55, 0x66]);
    bad.extend([7; 16]);
    assert!(
        matches!(
            read_container(&bad, &DecodeOptions::SPEC),
            Err(Error::Codec { .. })
        ),
        "{codec}"
    );
    let lenient = DecodeOptions::SPEC.check_block_sizes(false);
    if codec != utilify_avro::Codec::Zstandard {
        assert_eq!(
            read_container(&bad, &lenient).unwrap().records,
            [Datum::Long(42)]
        );
    }
}

#[cfg(feature = "serde")]
#[test]
fn serde_reads_collections_whole_and_limits_serialization() {
    use utilify_avro::serde::{from_slice, to_vec};
    // Review finding: an incomplete array and a too-long fixed were accepted.
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    assert!(from_slice::<[(); 1]>(&[0x04], &s).is_err());
    assert!(from_slice::<[(); 1]>(&[0x04, 0x00], &s).is_err());
    assert!(from_slice::<[(); 2]>(&[0x04, 0x00], &s).is_ok());
    let f = Schema::parse(r#"{"type":"fixed","name":"F","size":2}"#).unwrap();
    assert!(from_slice::<[u8; 1]>(&[1, 2], &f).is_err());
    assert_eq!(from_slice::<[u8; 2]>(&[1, 2], &f).unwrap(), [1, 2]);
    let r = Schema::parse(r#"{"type":"record","name":"P","fields":[{"name":"a","type":"int"},{"name":"b","type":"int"}]}"#).unwrap();
    assert!(from_slice::<(i32,)>(&[2, 4], &r).is_err());
    // Review finding: a 5,000-link recursive value overflowed the stack.
    #[derive(serde::Serialize)]
    struct Node {
        next: Option<Box<Node>>,
    }
    let schema = Schema::parse(
        r#"{"type":"record","name":"Node","fields":[{"name":"next","type":["null","Node"]}]}"#,
    )
    .unwrap();
    let mut n = Node { next: None };
    for _ in 0..5000 {
        n = Node {
            next: Some(Box::new(n)),
        };
    }
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            assert!(matches!(
                to_vec(&n, &schema),
                Err(Error::DepthLimitExceeded { .. })
            ));
            // Dismantle iteratively.
            let mut cur = n.next.take();
            while let Some(mut b) = cur {
                cur = b.next.take();
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(feature = "serde_json")]
#[test]
fn serde_json_conversions_are_bounded() {
    use utilify_avro::{JsonOptions, datum_from_json_value, datum_to_json_value};
    // Review finding: serde_json storage was charged as text length.
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    let d = Datum::Array(vec![Datum::Null; 1000]);
    let (r, stats) = utilify_alloc_counter::measure(|| {
        datum_to_json_value(&s, s.root(), &d, &JsonOptions::COMPACT.max_output_len(5001))
            .map(|_| ())
    });
    assert!(matches!(r, Err(Error::OutputLimitExceeded { .. })));
    assert!(stats.peak < 16 << 10, "{stats:?}");
    let size = std::mem::size_of::<serde_json::Value>();
    assert!(
        datum_to_json_value(
            &s,
            s.root(),
            &d,
            &JsonOptions::COMPACT.max_output_len(1001 * size)
        )
        .is_ok()
    );
    // Review finding: deep serde_json values were stringified recursively.
    let deep = Schema::parse(r#"{"type":"array","items":{"type":"array","items":"int"}}"#).unwrap();
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let mut v = serde_json::Value::Array(vec![]);
            for _ in 0..10_000 {
                v = serde_json::Value::Array(vec![v]);
            }
            assert!(datum_from_json_value(&deep, deep.root(), &v, &JsonReadOptions::SPEC).is_err());
            // Dismantle iteratively.
            let mut stack = vec![v];
            while let Some(mut x) = stack.pop() {
                if let serde_json::Value::Array(a) = &mut x {
                    stack.append(a);
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(feature = "tokio")]
mod tokio_io {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use utilify_avro::tokio as atokio;

    static READS: AtomicUsize = AtomicUsize::new(0);

    /// Always-ready input, `step` bytes per read; `Pending` once when gated.
    struct Gate {
        bytes: Vec<u8>,
        pos: usize,
        step: usize,
        pend_at: Option<usize>,
    }

    impl tokio::io::AsyncRead for Gate {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            READS.fetch_add(1, Ordering::Relaxed);
            if self.pend_at.is_some_and(|p| self.pos >= p) {
                self.pend_at = None;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let n = (self.bytes.len() - self.pos)
                .min(buf.remaining())
                .min(self.step);
            let pos = self.pos;
            buf.put_slice(&self.bytes[pos..pos + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn polls_are_bounded_and_cancel_safe() {
        let s = Schema::parse("\"long\"").unwrap();
        // 10,000 empty blocks: one poll does a bounded amount of work.
        let mut data =
            write_container(&s, &[], &WriterOptions::new().sync_marker([7; 16])).unwrap();
        for _ in 0..10_000 {
            data.extend([0, 0]);
            data.extend([7; 16]);
        }
        let gate = Gate {
            bytes: data,
            pos: 0,
            step: 7,
            pend_at: None,
        };
        let mut r =
            futures::executor::block_on(atokio::ContainerReader::new(gate, DecodeOptions::SPEC))
                .unwrap();
        READS.store(0, Ordering::Relaxed);
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let first = r.poll_next_record(&mut cx);
        assert!(first.is_pending());
        assert!(READS.load(Ordering::Relaxed) <= utilify_avro::POLL_BUDGET);
        assert!(futures::executor::block_on(r.next_record()).is_none());

        // Cancelling next_record mid-block, then resuming, loses nothing.
        let recs: Vec<Datum> = (0..2000).map(Datum::Long).collect();
        let file = write_container(&s, &recs, &WriterOptions::new()).unwrap();
        let gate = Gate {
            bytes: file,
            pos: 0,
            step: 5,
            pend_at: Some(3000),
        };
        let mut r =
            futures::executor::block_on(atokio::ContainerReader::new(gate, DecodeOptions::SPEC))
                .unwrap();
        {
            let mut fut = Box::pin(r.next_record());
            let mut polls = 0;
            while fut.as_mut().poll(&mut cx).is_pending() {
                polls += 1;
                if polls == 3 {
                    break; // dropped while pending
                }
            }
        }
        let mut got = Vec::new();
        futures::executor::block_on(async {
            while let Some(x) = r.next_record().await {
                got.push(x.unwrap());
            }
        });
        assert_eq!(got, recs);
    }

    /// A writer that accepts one byte per call and is `Pending` every other call.
    struct Slow {
        out: Vec<u8>,
        flip: bool,
    }

    impl tokio::io::AsyncWrite for Slow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            READS.fetch_add(1, Ordering::Relaxed);
            self.flip = !self.flip;
            if self.flip {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            self.out.push(b[0]);
            Poll::Ready(Ok(1))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn async_writer_survives_cancellation() {
        let s = Schema::parse("\"long\"").unwrap();
        let recs: Vec<Datum> = (0..300).map(Datum::Long).collect();
        let mut w = atokio::ContainerWriter::new(
            Slow {
                out: Vec::new(),
                flip: false,
            },
            &s,
            &WriterOptions::new().block_size(64),
        )
        .unwrap();
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut accepted = Vec::new();
        for r in &recs {
            // Poll a few times; drop the future if it is still pending.
            let mut fut = Box::pin(w.append(r));
            for _ in 0..3 {
                if let Poll::Ready(x) = fut.as_mut().poll(&mut cx) {
                    x.unwrap();
                    accepted.push(r.clone());
                    break;
                }
            }
        }
        assert!(!accepted.is_empty() && accepted.len() < recs.len());
        let out = futures::executor::block_on(w.finish()).unwrap();
        // Exactly the records whose append completed, once each, in order.
        let c = read_container(&out.out, &DecodeOptions::SPEC).unwrap();
        assert_eq!(c.records, accepted);
    }
}

/// A reader that holds a complete input but never reports its end (an
/// open connection): a read after the data blocks forever (here: panics).
struct Live {
    bytes: Vec<u8>,
    pos: usize,
}

impl io::Read for Live {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(
            self.pos < self.bytes.len(),
            "read past the available data: would block"
        );
        let n = (self.bytes.len() - self.pos).min(buf.len());
        buf[..n].copy_from_slice(&self.bytes[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[test]
fn a_short_header_on_an_open_stream_is_read_without_waiting() {
    // Review finding: the reader waited for 4,096 bytes before parsing.
    let s = Schema::parse("\"long\"").unwrap();
    let file = write_container(&s, &[Datum::Long(5)], &WriterOptions::new()).unwrap();
    let mut r = ContainerReader::new(
        Live {
            bytes: file,
            pos: 0,
        },
        DecodeOptions::SPEC,
    )
    .unwrap();
    assert_eq!(r.next_record().unwrap().unwrap(), Datum::Long(5));
}

#[test]
fn writers_never_produce_files_readers_reject() {
    // Review finding: 1,048,577 null records made a file the default reader
    // rejects (too many values encoded in zero bytes).
    let s = Schema::parse("\"null\"").unwrap();
    let limit = DecodeOptions::SPEC;
    let mut out = Vec::new();
    let mut w = ContainerWriter::new(&mut out, &s, &WriterOptions::new()).unwrap();
    let mut accepted = 0u64;
    for _ in 0..(1u64 << 20) + 5 {
        match w.append(&Datum::Null) {
            Ok(()) => accepted += 1,
            Err(Error::LimitExceeded { .. }) => break,
            Err(e) => panic!("{e}"),
        }
    }
    w.finish().unwrap();
    assert_eq!(accepted, 1 << 20);
    assert_eq!(
        read_container(&out, &limit).unwrap().records.len() as u64,
        accepted
    );
    // Nested zero-size values count as the reader counts them.
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    let big = Datum::Array(vec![Datum::Null; 1 << 19]);
    let mut out = Vec::new();
    let mut w = ContainerWriter::new(&mut out, &s, &WriterOptions::new()).unwrap();
    w.append(&big).unwrap();
    w.append(&big).unwrap();
    assert!(matches!(
        w.append(&Datum::Array(vec![Datum::Null])),
        Err(Error::LimitExceeded { .. })
    ));
    w.finish().unwrap();
    assert_eq!(read_container(&out, &limit).unwrap().records.len(), 2);
}

#[cfg(feature = "tokio")]
#[test]
fn async_close_is_cancel_safe() {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    // Review finding: cancelling a pending `finish` lost the buffered block.
    struct Stalls {
        out: Vec<u8>,
        stall: Arc<std::sync::atomic::AtomicBool>,
    }
    impl tokio::io::AsyncWrite for Stalls {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            if self.stall.swap(false, std::sync::atomic::Ordering::Relaxed) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            self.out.extend_from_slice(b);
            Poll::Ready(Ok(b.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    let s = Schema::parse("\"long\"").unwrap();
    let stall = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut w = utilify_avro::tokio::ContainerWriter::new(
        Stalls {
            out: Vec::new(),
            stall: stall.clone(),
        },
        &s,
        &WriterOptions::new(),
    )
    .unwrap();
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    futures::executor::block_on(w.append(&Datum::Long(42))).unwrap();
    stall.store(true, std::sync::atomic::Ordering::Relaxed);
    {
        let mut fut = Box::pin(w.close());
        assert!(fut.as_mut().poll(&mut cx).is_pending());
    } // cancelled
    futures::executor::block_on(w.close()).unwrap();
    let out = w.into_inner().out;
    assert_eq!(
        read_container(&out, &DecodeOptions::SPEC).unwrap().records,
        [Datum::Long(42)]
    );
}

#[cfg(feature = "tokio")]
#[test]
fn async_short_header_does_not_stall() {
    use std::pin::Pin;
    use std::task::{Context, Poll};
    struct Open(Vec<u8>, usize);
    impl tokio::io::AsyncRead for Open {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            // Data, then pending forever (an open connection).
            if self.1 >= self.0.len() {
                return Poll::Pending;
            }
            let n = (self.0.len() - self.1).min(buf.remaining());
            let at = self.1;
            buf.put_slice(&self.0[at..at + n]);
            self.1 += n;
            Poll::Ready(Ok(()))
        }
    }
    let s = Schema::parse("\"long\"").unwrap();
    let file = write_container(&s, &[Datum::Long(7)], &WriterOptions::new()).unwrap();
    let mut r = futures::executor::block_on(utilify_avro::tokio::ContainerReader::new(
        Open(file, 0),
        DecodeOptions::SPEC,
    ))
    .unwrap();
    assert_eq!(
        futures::executor::block_on(r.next_record())
            .unwrap()
            .unwrap(),
        Datum::Long(7)
    );
}

#[test]
fn aliases_match_fullnames_exactly() {
    use utilify_avro::{Resolution, ResolveOptions};
    // Review finding: a reader alias in another namespace matched.
    for kind in [
        r#""type":"record","fields":[]"#,
        r#""type":"enum","symbols":["A"]"#,
        r#""type":"fixed","size":1"#,
    ] {
        let w = Schema::parse(&format!(r#"{{{kind},"name":"other.Old"}}"#)).unwrap();
        let wrong = Schema::parse(&format!(
            r#"{{{kind},"name":"right.New","aliases":["right.Old"]}}"#
        ))
        .unwrap();
        assert!(
            Resolution::new(&w, &wrong, &ResolveOptions::SPEC).is_err(),
            "{kind}"
        );
        let ok = Schema::parse(&format!(
            r#"{{{kind},"name":"right.New","aliases":["other.Old"]}}"#
        ))
        .unwrap();
        assert!(
            Resolution::new(&w, &ok, &ResolveOptions::SPEC).is_ok(),
            "{kind}"
        );
    }
}

#[cfg(feature = "serde")]
#[test]
fn serde_depth_is_counted_alike_both_ways() {
    use utilify_avro::serde::{from_slice, to_vec};
    // Review finding: the serializer counted fewer levels than the
    // deserializer.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Node {
        next: Option<Box<Node>>,
    }
    let schema = Schema::parse(
        r#"{"type":"record","name":"Node","fields":[{"name":"next","type":["null","Node"]}]}"#,
    )
    .unwrap();
    for n in [62usize, 63, 64, 65, 66, 100] {
        let mut v = Node { next: None };
        for _ in 1..n {
            v = Node {
                next: Some(Box::new(v)),
            };
        }
        let enc = to_vec(&v, &schema);
        match &enc {
            Ok(bytes) => assert!(from_slice::<Node>(bytes, &schema).is_ok(), "{n}"),
            Err(e) => assert!(matches!(e, Error::DepthLimitExceeded { .. }), "{n}: {e}"),
        }
        assert_eq!(enc.is_ok(), n <= 64, "{n}");
        let mut cur = v.next.take();
        while let Some(mut b) = cur {
            cur = b.next.take();
        }
    }
    // A substituted default counts from its field's level.
    #[derive(serde::Serialize)]
    struct Empty {}
    let s = Schema::parse(r#"{"type":"record","name":"Empty","fields":[{"name":"v","type":{"type":"array","items":{"type":"array","items":"int"}},"default":[[1]]}]}"#).unwrap();
    use serde::Serialize;
    let ser =
        |d| Empty {}.serialize(utilify_avro::serde::Serializer::new(&s, s.root()).max_depth(d));
    assert!(matches!(ser(2), Err(Error::DepthLimitExceeded { .. })));
    assert!(ser(3).is_ok());
    // A map key read without its value is not the end of the map.
    let m = Schema::parse(r#"{"type":"map","values":"int"}"#).unwrap();
    struct KeyOnly;
    impl<'de> serde::Deserialize<'de> for KeyOnly {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<KeyOnly, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = KeyOnly;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a map")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut a: A,
                ) -> Result<KeyOnly, A::Error> {
                    let _: Option<String> = a.next_key()?;
                    Ok(KeyOnly)
                }
            }
            d.deserialize_map(V)
        }
    }
    assert!(from_slice::<KeyOnly>(&[2, 2, b'k', 0], &m).is_err());
}

#[cfg(feature = "serde_json")]
#[test]
fn serde_json_union_names_are_charged_before_they_are_built() {
    use utilify_avro::{JsonOptions, datum_to_json_value};
    let name = "N".repeat(1_000_000);
    let s = Schema::parse(&format!(r#"[{{"type":"fixed","name":"{name}","size":1}}]"#)).unwrap();
    let d = Datum::Union(0, Box::new(Datum::Fixed(vec![1])));
    let (r, stats) = utilify_alloc_counter::measure(|| {
        datum_to_json_value(&s, s.root(), &d, &JsonOptions::COMPACT.max_output_len(32)).map(|_| ())
    });
    assert!(matches!(r, Err(Error::OutputLimitExceeded { .. })));
    assert!(stats.peak < 4096, "{stats:?}");
}

/// Records that each hold two references to the previous zero-byte record:
/// a value of the last one is 2^levels values decoded from no bytes.
#[cfg(feature = "tokio-util")]
fn doubling_schema(levels: usize) -> Schema {
    let mut text = String::from(
        r#"{"type":"record","name":"Z","fields":[{"name":"x","type":{"type":"record","name":"R0","fields":[]}}"#,
    );
    let mut prev = "R0".to_string();
    let mut defs = String::new();
    for i in 1..=levels {
        defs.push_str(&format!(
            r#",{{"name":"f{i}","type":{{"type":"record","name":"R{i}","fields":[{{"name":"a","type":"{prev}"}},{{"name":"b","type":"{prev}"}}]}}}}"#
        ));
        prev = format!("R{i}");
    }
    text.push_str(&defs);
    text.push_str(&format!(r#",{{"name":"u","type":["null","{prev}"]}}]}}"#));
    Schema::parse(&text).unwrap()
}

#[cfg(feature = "tokio-util")]
#[test]
fn single_object_scanner_charges_zero_size_records() {
    use bytes::BytesMut;
    use tokio_util::codec::Decoder;
    // Review finding: the scanner walked zero-byte records exponentially.
    let s = doubling_schema(40);
    let mut msg = utilify_avro::SINGLE_OBJECT_MARKER.to_vec();
    msg.extend(s.fingerprint64().unwrap().to_le_bytes());
    msg.push(2); // union branch 1: the 2^40-value record
    let started = std::time::Instant::now();
    let mut c = utilify_avro::codec::SingleObjectCodec::new(s.clone()).unwrap();
    let r = c.decode(&mut BytesMut::from(&msg[..]));
    assert!(matches!(r, Err(Error::LimitExceeded { .. })), "{r:?}");
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
    assert!(utilify_avro::decode_single_object(&s, &msg, &DecodeOptions::SPEC).is_err());
}

#[cfg(feature = "tokio-util")]
#[test]
fn single_object_encoder_honours_the_decoder_limits() {
    use bytes::BytesMut;
    use tokio_util::codec::Encoder;
    use utilify_avro::codec::SingleObjectCodec;
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    let mut c = SingleObjectCodec::new(s.clone())
        .unwrap()
        .decode_options(DecodeOptions::SPEC.max_zero_size_items(0));
    let mut out = BytesMut::new();
    assert!(
        c.encode(&Datum::Array(vec![Datum::Null]), &mut out)
            .is_err()
    );
    assert!(out.is_empty());
    let mut c = SingleObjectCodec::new(s).unwrap();
    assert!(
        c.encode(&Datum::Array(vec![Datum::Null; (1 << 20) + 1]), &mut out)
            .is_err()
    );
    assert!(out.is_empty());
    let deep = Schema::parse(r#"{"type":"array","items":{"type":"array","items":"int"}}"#).unwrap();
    let mut c = SingleObjectCodec::new(deep)
        .unwrap()
        .decode_options(DecodeOptions::SPEC.max_depth(1));
    assert!(
        c.encode(&Datum::Array(vec![Datum::Array(vec![])]), &mut out)
            .is_err()
    );
}

#[test]
fn raw_appends_are_charged_and_zero_size_charges_are_bounded() {
    // Review finding: raw appends of empty records bypassed the budget.
    let s = Schema::parse("\"null\"").unwrap();
    let mut out = Vec::new();
    let mut w = ContainerWriter::new(&mut out, &s, &WriterOptions::new()).unwrap();
    let mut n = 0u64;
    while w.append_encoded(&[]).is_ok() {
        n += 1;
    }
    assert_eq!(n, 1 << 20);
    w.finish().unwrap();
    assert!(read_container(&out, &DecodeOptions::SPEC).is_ok());
    // Review finding: the zero-size count visited every value first.
    let a = Schema::parse(r#"{"type":"array","items":"int"}"#).unwrap();
    let big = Datum::Array((0..1_000_000).map(Datum::Int).collect());
    let opts = WriterOptions::new().reader_limits(DecodeOptions::SPEC.max_depth(0));
    let mut w = ContainerWriter::new(Vec::new(), &a, &opts).unwrap();
    let (r, stats) = utilify_alloc_counter::measure(|| w.append(&big));
    assert!(matches!(r, Err(Error::DepthLimitExceeded { .. })), "{r:?}");
    assert!(stats.peak < 64 << 10, "{stats:?}");
}

#[test]
fn the_total_limit_is_a_limit_error_and_bad_magic_is_seen_early() {
    let s = Schema::parse("\"bytes\"").unwrap();
    let opts = WriterOptions::new().reader_limits(DecodeOptions::SPEC.max_total_size(100));
    let mut w = ContainerWriter::new(Vec::new(), &s, &opts).unwrap();
    w.append(&Datum::Bytes(vec![0; 50])).unwrap();
    assert!(matches!(
        w.append(&Datum::Bytes(vec![0; 60])),
        Err(Error::LimitExceeded { .. })
    ));
    assert!(matches!(
        w.append_encoded(&[0; 60]),
        Err(Error::LimitExceeded { .. })
    ));
    w.close().unwrap();
    let file = w.into_inner();
    let c = read_container(&file, &DecodeOptions::SPEC.max_total_size(100)).unwrap();
    assert_eq!(c.records, [Datum::Bytes(vec![0; 50])]);
    // A wrong magic on an open connection fails at once.
    assert!(matches!(
        ContainerReader::new(
            Live {
                bytes: b"nope".to_vec(),
                pos: 0
            },
            DecodeOptions::SPEC
        ),
        Err(Error::BadMagic)
    ));
}

#[test]
fn self_resolution_with_namespaced_twins() {
    use utilify_avro::{Resolution, ResolveOptions};
    let s = Schema::parse(
        r#"[{"type":"fixed","name":"a.F","size":1},{"type":"fixed","name":"b.F","size":1}]"#,
    )
    .unwrap();
    let d = Datum::Union(1, Box::new(Datum::Fixed(vec![9])));
    let bytes = utilify_avro::encode_datum(&s, &d, &utilify_avro::EncodeOptions::SPEC).unwrap();
    // The Java rule keeps the branch (same fullname first) …
    let java = Resolution::new(&s, &s, &ResolveOptions::JAVA_COMPAT).unwrap();
    assert_eq!(java.decode(&bytes, &DecodeOptions::SPEC).unwrap(), d);
    // … the specification's takes the first branch with that unqualified name.
    let spec = Resolution::new(&s, &s, &ResolveOptions::SPEC).unwrap();
    assert_eq!(
        spec.decode(&bytes, &DecodeOptions::SPEC).unwrap(),
        Datum::Union(0, Box::new(Datum::Fixed(vec![9])))
    );
}

#[cfg(feature = "serde")]
#[test]
fn tuple_variants_count_their_union() {
    #[derive(serde::Serialize)]
    enum U {
        F(u8, u8),
    }
    let s = Schema::parse(r#"[{"type":"fixed","name":"F","size":2}]"#).unwrap();
    use serde::Serialize;
    let at =
        |d| U::F(1, 2).serialize(utilify_avro::serde::Serializer::new(&s, s.root()).max_depth(d));
    assert!(matches!(at(0), Err(Error::DepthLimitExceeded { .. })));
    assert!(at(1).is_ok());
}

#[cfg(feature = "tokio")]
mod cooperative {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll};
    use utilify_avro::tokio as atokio;

    /// Polls a future to completion, counting the polls.
    fn polls<F: Future>(f: F) -> (F::Output, usize) {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut f = Box::pin(f);
        let mut n = 0;
        loop {
            n += 1;
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return (v, n);
            }
        }
    }

    #[test]
    fn decoding_a_huge_record_takes_many_polls() {
        // Review finding: a 104-byte file with a million nulls was decoded
        // in one poll.
        let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
        let d = Datum::Array(vec![Datum::Null; 1_000_000]);
        let file = write_container(&s, std::slice::from_ref(&d), &WriterOptions::new()).unwrap();
        assert!(file.len() < 200);
        let mut r = futures::executor::block_on(atokio::ContainerReader::new(
            &file[..],
            DecodeOptions::SPEC,
        ))
        .unwrap();
        let (got, n) = polls(r.next_record());
        assert_eq!(got.unwrap().unwrap(), d);
        assert!(n > 4, "{n} polls");
        // futures-io likewise.
        #[cfg(feature = "futures-io")]
        {
            let mut r =
                futures::executor::block_on(utilify_avro::futures_io::ContainerReader::new(
                    futures::io::Cursor::new(file.clone()),
                    DecodeOptions::SPEC,
                ))
                .unwrap();
            let (got, n) = polls(r.next_record());
            assert_eq!(got.unwrap().unwrap(), d);
            assert!(n > 4);
        }
        // Resolution is stepped too (a promotion of every item).
        let ints = Schema::parse(r#"{"type":"array","items":"int"}"#).unwrap();
        let longs = Schema::parse(r#"{"type":"array","items":"long"}"#).unwrap();
        let d = Datum::Array(vec![Datum::Int(1); 500_000]);
        let file = write_container(&ints, std::slice::from_ref(&d), &WriterOptions::new()).unwrap();
        let opts = utilify_avro::ReadOptions::new().reader_schema(longs);
        let mut r =
            futures::executor::block_on(atokio::ContainerReader::new(&file[..], opts)).unwrap();
        let (got, n) = polls(r.next_record());
        assert_eq!(
            got.unwrap().unwrap(),
            Datum::Array(vec![Datum::Long(1); 500_000])
        );
        assert!(n > 4, "{n}");
    }

    #[test]
    fn decompression_is_stepped() {
        let s = Schema::parse(r#""bytes""#).unwrap();
        let d = Datum::Bytes(vec![7; 32 << 20]);
        for codec in [
            utilify_avro::Codec::Deflate,
            utilify_avro::Codec::Zstandard,
            utilify_avro::Codec::Bzip2,
            utilify_avro::Codec::Xz,
        ] {
            if !codec.is_supported() {
                continue;
            }
            let file = write_container(
                &s,
                std::slice::from_ref(&d),
                &WriterOptions::new().codec(codec),
            )
            .unwrap();
            let mut r = futures::executor::block_on(atokio::ContainerReader::new(
                &file[..],
                DecodeOptions::SPEC,
            ))
            .unwrap();
            let waker = futures::task::noop_waker();
            let mut cx = Context::from_waker(&waker);
            let started = std::time::Instant::now();
            assert!(r.poll_next_record(&mut cx).is_pending(), "{codec}");
            assert!(
                started.elapsed() < std::time::Duration::from_millis(500),
                "{codec}"
            );
            let (got, _) = polls(r.next_record());
            assert_eq!(got.unwrap().unwrap(), d, "{codec}");
        }
    }

    #[test]
    fn encoding_a_huge_record_takes_many_polls_and_cancel_is_safe() {
        // Review finding: async append encoded a million items in one poll.
        let s = Schema::parse(r#"{"type":"array","items":"long"}"#).unwrap();
        let big = Datum::Array((0..1_000_000).map(Datum::Long).collect());
        let mut w = atokio::ContainerWriter::new(
            Vec::new(),
            &s,
            &WriterOptions::new().codec(utilify_avro::Codec::Deflate),
        )
        .unwrap();
        let (r, n) = polls(w.append(&big));
        r.unwrap();
        assert!(n > 4, "{n}");
        // A cancelled append is undone.
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        {
            let mut f = Box::pin(w.append(&big));
            assert!(f.as_mut().poll(&mut cx).is_pending());
        }
        let small = Datum::Array(vec![Datum::Long(5)]);
        let (r, _) = polls(w.append(&small));
        r.unwrap();
        let (r, _) = polls(w.close());
        r.unwrap();
        let out = w.into_inner();
        let c = read_container(&out, &DecodeOptions::SPEC).unwrap();
        assert_eq!(c.records, [big, small]);
    }

    #[test]
    fn errors_inside_a_huge_record_end_the_reader() {
        // A million items, then a bad union index: the partial value is
        // dropped in steps and the error is reported.
        let s = Schema::parse(r#"{"type":"array","items":["null","long"]}"#).unwrap();
        let mut data = Vec::new();
        zz(&mut data, 1_000_001);
        data.extend(std::iter::repeat_n(0u8, 1_000_000));
        data.push(9); // union index 4: out of range
        data.push(0);
        let mut file =
            write_container(&s, &[], &WriterOptions::new().sync_marker([3; 16])).unwrap();
        zz(&mut file, 1);
        zz(&mut file, data.len() as i64);
        file.extend(&data);
        file.extend([3; 16]);
        let mut r = futures::executor::block_on(atokio::ContainerReader::new(
            &file[..],
            DecodeOptions::SPEC,
        ))
        .unwrap();
        let (got, n) = polls(r.next_record());
        assert!(matches!(got, Some(Err(Error::Invalid { .. }))), "{got:?}");
        assert!(n > 1);
        let (end, _) = polls(r.next_record());
        assert!(end.is_none());
    }
}

#[test]
fn writers_validate_their_schema_and_header_first() {
    // Review finding: the embedded schema was not checked against the
    // readers' schema limits.
    let deep = r#"{"type":"array","items":{"type":"array","items":"long"}}"#;
    let s = Schema::parse(deep).unwrap();
    let limits = DecodeOptions::SPEC.schema_options(utilify_avro::SchemaOptions::SPEC.max_depth(1));
    assert!(matches!(
        ContainerWriter::new(Vec::new(), &s, &WriterOptions::new().reader_limits(limits)),
        Err(Error::Schema(_))
    ));
    let text = r#"{"type":"array","items":"#.repeat(129) + "\"long\"" + &"}".repeat(129);
    let s = Schema::parse_with(&text, &utilify_avro::SchemaOptions::SPEC.max_depth(200)).unwrap();
    assert!(ContainerWriter::new(Vec::new(), &s, &WriterOptions::new()).is_err());
    // Review finding: the header was built before its length was checked.
    let s = Schema::parse("\"long\"").unwrap();
    let opts = WriterOptions::new()
        .metadata("large", vec![0; 16 << 20])
        .reader_limits(DecodeOptions::SPEC.max_header_size(128));
    let (r, stats) =
        utilify_alloc_counter::measure(|| ContainerWriter::new(Vec::new(), &s, &opts).map(|_| ()));
    assert!(matches!(r, Err(Error::LimitExceeded { .. })));
    assert!(stats.peak < 64 << 10, "{stats:?}");
}

#[test]
fn empty_composites_are_a_nesting_level_everywhere() {
    for (text, bytes) in [
        (r#"{"type":"array","items":"long"}"#, vec![0u8]),
        (r#"{"type":"map","values":"long"}"#, vec![0u8]),
        (r#"{"type":"record","name":"E","fields":[]}"#, vec![]),
    ] {
        let s = Schema::parse(text).unwrap();
        let limits = DecodeOptions::SPEC.max_depth(0);
        assert!(
            matches!(
                utilify_avro::decode_datum_exact(&s, &bytes, &limits),
                Err(Error::DepthLimitExceeded { .. })
            ),
            "{text}"
        );
        assert!(
            utilify_avro::decode_datum_exact(&s, &bytes, &DecodeOptions::SPEC.max_depth(1)).is_ok()
        );
        let d = utilify_avro::decode_datum_exact(&s, &bytes, &DecodeOptions::SPEC).unwrap();
        assert!(
            utilify_avro::encode_datum(&s, &d, &utilify_avro::EncodeOptions::SPEC.max_depth(0))
                .is_err()
        );
        #[cfg(feature = "serde")]
        assert!(utilify_avro::serde::from_slice_with::<Datum>(&bytes, &s, &limits).is_err());
    }
    // Arrays of records ending in empty arrays: the same answer from every path.
    let s = Schema::parse(r#"{"type":"record","name":"N","fields":[{"name":"c","type":{"type":"array","items":"N"}}]}"#).unwrap();
    for (n, depth) in [(64usize, 128usize), (65, 128), (512, 1024), (513, 1024)] {
        let mut b = vec![2u8; n - 1];
        b.extend(vec![0u8; n]);
        let opts = DecodeOptions::SPEC.max_depth(depth);
        let core = utilify_avro::decode_datum_exact(&s, &b, &opts);
        // (serde recursion on the call stack: the 128-level cases only.)
        #[cfg(feature = "serde")]
        if depth <= 128 {
            assert_eq!(
                utilify_avro::serde::from_slice_with::<Datum>(&b, &s, &opts).is_ok(),
                core.is_ok(),
                "{n}"
            );
        }
        if let Ok(d) = &core {
            let plan =
                utilify_avro::Resolution::new(&s, &s, &utilify_avro::ResolveOptions::JAVA_COMPAT)
                    .unwrap();
            assert!(plan.resolve(d.clone(), &opts).is_ok(), "{n}");
            assert!(
                utilify_avro::encode_datum(
                    &s,
                    d,
                    &utilify_avro::EncodeOptions::SPEC.max_depth(depth)
                )
                .is_ok()
            );
        }
        assert_eq!(core.is_ok(), n * 2 <= depth, "{n}");
    }
}

#[cfg(feature = "tokio-util")]
#[test]
fn single_object_errors_report_message_offsets() {
    use tokio_util::codec::Decoder;
    let s = Schema::parse(r#"{"type":"array","items":"null"}"#).unwrap();
    let mut msg = utilify_avro::SINGLE_OBJECT_MARKER.to_vec();
    msg.extend(s.fingerprint64().unwrap().to_le_bytes());
    msg.extend([2, 0]);
    let o = DecodeOptions::SPEC.max_zero_size_items(0);
    let core = utilify_avro::decode_single_object(&s, &msg, &o).unwrap_err();
    let mut c = utilify_avro::codec::SingleObjectCodec::new(s)
        .unwrap()
        .decode_options(o);
    let codec = c.decode(&mut bytes::BytesMut::from(&msg[..])).unwrap_err();
    assert_eq!(codec.offset(), core.offset());
    assert!(codec.offset().unwrap() >= 10);
    #[cfg(feature = "serde")]
    {
        let s = Schema::parse("\"long\"").unwrap();
        let mut msg = utilify_avro::SINGLE_OBJECT_MARKER.to_vec();
        msg.extend(s.fingerprint64().unwrap().to_le_bytes());
        msg.extend([0xff; 11]);
        let core = utilify_avro::decode_single_object(&s, &msg, &DecodeOptions::SPEC).unwrap_err();
        let serde = utilify_avro::serde::from_single_object::<i64>(&msg, &s).unwrap_err();
        assert_eq!(core.offset(), Some(10));
        assert_eq!(serde.offset(), Some(10));
    }
}

#[cfg(feature = "snappy")]
#[test]
fn snappy_advertised_lengths_are_not_preallocated() {
    // Review finding: an 86-byte container advertising a 128 MiB snappy
    // block allocated 134 MB before failing.
    let s = Schema::parse(r#""bytes""#).unwrap();
    let opts = WriterOptions::new()
        .codec(utilify_avro::Codec::Snappy)
        .sync_marker([4; 16]);
    let mut file = write_container(&s, &[], &opts).unwrap();
    let mut body = Vec::new();
    zz_unsigned(&mut body, 128 << 20);
    body.extend([0x08, b'a', b'b', b'c']); // a 3-byte literal
    body.extend([0, 0, 0, 0]); // checksum
    zz(&mut file, 1);
    zz(&mut file, body.len() as i64);
    file.extend(&body);
    file.extend([4; 16]);
    let (r, stats) =
        utilify_alloc_counter::measure(|| read_container(&file, &DecodeOptions::SPEC).map(|_| ()));
    assert!(matches!(r, Err(Error::Codec { .. })), "{r:?}");
    assert!(stats.peak < 1 << 20, "{stats:?}");
}

/// A snappy (unsigned) varint.
#[cfg(feature = "snappy")]
fn zz_unsigned(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

#[cfg(feature = "xz")]
#[test]
fn codec_memory_is_limited() {
    // Review finding: an xz block asking for a 4 GiB dictionary decoded
    // without limit (fixture from the review, 80 bytes: one byte "a").
    let s = Schema::parse(r#""bytes""#).unwrap();
    let xz = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codec-limits/xz-4gib-dictionary.xz"
    ))
    .unwrap();
    let mut file = write_container(
        &s,
        &[],
        &WriterOptions::new()
            .codec(utilify_avro::Codec::Xz)
            .sync_marker([5; 16]),
    )
    .unwrap();
    zz(&mut file, 1);
    zz(&mut file, xz.len() as i64);
    file.extend(&xz);
    file.extend([5; 16]);
    let (r, stats) =
        utilify_alloc_counter::measure(|| read_container(&file, &DecodeOptions::SPEC).map(|_| ()));
    assert!(matches!(r, Err(Error::Codec { .. })), "{r:?}");
    assert!(stats.peak < 16 << 20, "{stats:?}");
    // Writers refuse levels their readers could not afford.
    let small = DecodeOptions::SPEC.max_codec_memory(4 << 20);
    assert!(
        ContainerWriter::new(
            Vec::new(),
            &s,
            &WriterOptions::new()
                .codec(utilify_avro::Codec::Xz)
                .reader_limits(small)
        )
        .is_err()
    );
    assert!(
        ContainerWriter::new(
            Vec::new(),
            &s,
            &WriterOptions::new()
                .codec(utilify_avro::Codec::Xz)
                .level(1)
                .reader_limits(small)
        )
        .is_ok()
    );
}

#[cfg(feature = "zstandard")]
#[test]
fn zstd_windows_are_limited() {
    let s = Schema::parse(r#""bytes""#).unwrap();
    let file = write_container(
        &s,
        &[Datum::Bytes(vec![1; 1 << 20])],
        &WriterOptions::new()
            .codec(utilify_avro::Codec::Zstandard)
            .level(9),
    )
    .unwrap();
    assert!(read_container(&file, &DecodeOptions::SPEC).is_ok());
    assert!(matches!(
        read_container(&file, &DecodeOptions::SPEC.max_codec_memory(1 << 20)),
        Err(Error::Codec { .. })
    ));
}

#[test]
fn null_blocks_are_checked_before_they_are_copied() {
    let s = Schema::parse(r#""bytes""#).unwrap();
    let file =
        write_container(&s, &[Datum::Bytes(vec![0; 8 << 20])], &WriterOptions::new()).unwrap();
    let (r, stats) = utilify_alloc_counter::measure(|| {
        read_container(&file, &DecodeOptions::SPEC.max_block_size(16)).map(|_| ())
    });
    assert!(matches!(r, Err(Error::LimitExceeded { .. })));
    assert!(stats.peak < 64 << 10, "{stats:?}");
}

#[cfg(feature = "tokio")]
mod work_units {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll};
    use utilify_avro::tokio as atokio;

    fn polls<F: Future>(f: F) -> (F::Output, usize) {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut f = Box::pin(f);
        let mut n = 0;
        loop {
            n += 1;
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return (v, n);
            }
        }
    }

    fn reader(file: &[u8], opts: utilify_avro::ReadOptions) -> atokio::ContainerReader<&[u8]> {
        futures::executor::block_on(atokio::ContainerReader::new(file, opts)).unwrap()
    }

    #[test]
    fn defaults_and_dropped_fields_are_stepped() {
        // Review finding: a million-element reader default was cloned, and
        // a writer-only subtree dropped, inside one poll.
        let w = Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"gone","type":{"type":"array","items":"int"}}]}"#).unwrap();
        let ints = vec!["1"; 1_000_000].join(",");
        // A million-value default needs a raised default-check budget.
        let roomy = utilify_avro::SchemaOptions::SPEC.max_default_checks(1 << 26);
        let r = Schema::parse_with(
            &format!(
                r#"{{"type":"record","name":"R","fields":[{{"name":"d","type":{{"type":"array","items":"int"}},"default":[{ints}]}}]}}"#
            ),
            &roomy,
        )
        .unwrap();
        let rec = Datum::Record(vec![Datum::Array(vec![Datum::Int(7); 1_000_000])]);
        let file = write_container(&w, std::slice::from_ref(&rec), &WriterOptions::new()).unwrap();
        let mut rd = reader(&file, utilify_avro::ReadOptions::new().reader_schema(r));
        let (got, n) = polls(rd.next_record());
        assert_eq!(
            got.unwrap().unwrap(),
            Datum::Record(vec![Datum::Array(vec![Datum::Int(1); 1_000_000])])
        );
        assert!(n > 8, "{n} polls");
    }

    #[test]
    fn long_payloads_are_copied_in_steps() {
        // Review finding: a 128 MiB bytes value was appended in one poll.
        let s = Schema::parse(r#""bytes""#).unwrap();
        let d = Datum::Bytes(vec![9; 32 << 20]);
        let mut w = atokio::ContainerWriter::new(
            Vec::new(),
            &s,
            &WriterOptions::new().block_size(64 << 20),
        )
        .unwrap();
        let (r, n) = polls(w.append(&d));
        r.unwrap();
        assert!(n > 2, "{n} polls to encode");
        let (r, _) = polls(w.close());
        r.unwrap();
        let file = w.into_inner();
        let mut rd = reader(&file, utilify_avro::ReadOptions::new());
        let (got, n) = polls(rd.next_record());
        assert_eq!(got.unwrap().unwrap(), d);
        assert!(n > 2, "{n} polls to decode");
        // Long strings, validated piece by piece (a character cut by a
        // piece boundary included).
        let s = Schema::parse(r#""string""#).unwrap();
        let text = "\u{1F600}é".repeat(5 << 20);
        let d = Datum::String(text);
        let file = write_container(&s, std::slice::from_ref(&d), &WriterOptions::new()).unwrap();
        let mut rd = reader(&file, utilify_avro::ReadOptions::new());
        let (got, _) = polls(rd.next_record());
        assert_eq!(got.unwrap().unwrap(), d);
        // Invalid UTF-8 deep inside is still found, at its offset.
        let mut bad = file.clone();
        let at = bad.len() - 16 - 1000;
        bad[at] = 0xff;
        let mut rd = reader(&bad, utilify_avro::ReadOptions::new());
        let (got, _) = polls(rd.next_record());
        // The same offset as a whole-value check: the first byte of the
        // invalid sequence, within a character of the damage.
        match got {
            Some(Err(Error::Invalid { offset, .. })) => {
                assert!(offset <= at && at - offset < 4, "{offset} {at}")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn compression_is_weighted_per_codec() {
        let s = Schema::parse(r#""bytes""#).unwrap();
        let mut x = 1u32;
        let data: Vec<u8> = (0..4 << 20)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                b'a' + ((x >> 16) % 16) as u8
            })
            .collect();
        let d = Datum::Bytes(data);
        let mut last = 0;
        // Costlier codec settings take more polls for the same data.
        for (codec, level) in [
            (utilify_avro::Codec::Deflate, 1),
            (utilify_avro::Codec::Deflate, 9),
        ] {
            let mut w = atokio::ContainerWriter::new(
                Vec::new(),
                &s,
                &WriterOptions::new()
                    .codec(codec)
                    .level(level)
                    .block_size(64 << 20),
            )
            .unwrap();
            let (r, _) = polls(w.append(&d));
            r.unwrap();
            let (r, n) = polls(w.close());
            r.unwrap();
            assert!(n > last, "{codec} {level}: {n}");
            last = n;
        }
    }

    #[test]
    fn errors_drop_partial_values_in_later_polls() {
        // Review finding: partial values were never dropped after an error.
        let s = Schema::parse(r#"{"type":"array","items":["null","long"]}"#).unwrap();
        let mut data = Vec::new();
        zz(&mut data, 1_000_001);
        data.extend(std::iter::repeat_n(0u8, 1_000_000));
        data.push(9);
        data.push(0);
        let mut file =
            write_container(&s, &[], &WriterOptions::new().sync_marker([3; 16])).unwrap();
        zz(&mut file, 1);
        zz(&mut file, data.len() as i64);
        file.extend(&data);
        file.extend([3; 16]);
        let mut rd = reader(&file, utilify_avro::ReadOptions::new());
        // The million partial values are dropped over several polls, then
        // the error is reported, then the end.
        let (got, n) = polls(rd.next_record());
        assert!(matches!(got, Some(Err(Error::Invalid { .. }))));
        assert!(n > 4, "{n} polls");
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        assert!(matches!(rd.poll_next_record(&mut cx), Poll::Ready(None)));
    }
}

/// Review round 6: every remaining single-step pass is bounded per poll.
#[cfg(feature = "tokio")]
mod round6 {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll};
    use utilify_avro::tokio as atokio;
    use utilify_avro::{Codec, ReadOptions, Resolution, ResolveOptions};

    fn polls<F: Future>(f: F) -> (F::Output, usize) {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut f = Box::pin(f);
        let mut n = 0;
        loop {
            n += 1;
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return (v, n);
            }
        }
    }

    fn read_one(file: &[u8], opts: ReadOptions) -> (Option<Result<Datum, Error>>, usize) {
        let mut rd = futures::executor::block_on(atokio::ContainerReader::new(file, opts)).unwrap();
        polls(rd.next_record())
    }

    /// A container of one block holding `data` as stored.
    fn container(s: &Schema, codec: Codec, data: &[u8]) -> Vec<u8> {
        let mut f = write_container(
            s,
            &[],
            &WriterOptions::new().codec(codec).sync_marker([5; 16]),
        )
        .unwrap();
        zz(&mut f, 1);
        zz(&mut f, data.len() as i64);
        f.extend(data);
        f.extend([5; 16]);
        f
    }

    fn crc32(b: &[u8]) -> u32 {
        let mut c = !0u32;
        for &x in b {
            c ^= u32::from(x);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    /// A deterministic mix of ASCII, multi-byte characters and (with
    /// `bad`) invalid bytes and cut sequences.
    fn mixed(len: usize, seed: u32, bad: bool) -> Vec<u8> {
        let mut x = seed | 1;
        let mut out = Vec::with_capacity(len + 4);
        while out.len() < len {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            match (x >> 16) % 16 {
                0 => out.extend("€".as_bytes()),
                1 => out.extend("\u{1F600}".as_bytes()),
                2 => out.extend("é".as_bytes()),
                3 if bad => out.push(0xff),
                4 if bad => out.extend(&"€".as_bytes()[..2]),
                5 if bad => out.extend(&"\u{1F600}".as_bytes()[..3]),
                _ => out.push(b'a' + ((x >> 8) % 26) as u8),
            }
        }
        out
    }

    #[test]
    fn long_snappy_literals_are_emitted_in_steps() {
        // Review finding: a 128 MiB literal was copied and CRC'd in one
        // step (250 ms in one poll).
        let s = Schema::parse(r#""bytes""#).unwrap();
        // The record (a 32 MiB bytes value) stored as one literal element
        // (4-byte length form) and a back-reference repeating 64 bytes.
        let mut data = Vec::new();
        zz(&mut data, (32 << 20) - 64);
        data.extend(&mixed(32 << 20, 9, true)[..(32 << 20) - 64]);
        let lit = data.len() - 64;
        let mut stored = Vec::new();
        zz_unsigned(&mut stored, data.len() as u64);
        stored.push(63 << 2);
        stored.extend(((lit - 1) as u32).to_le_bytes());
        stored.extend(&data[..lit]);
        // The last 64 bytes, copied from 64 bytes back (equal by
        // construction only if they repeat): make them so.
        let (head, tail) = data.split_at_mut(lit);
        tail.copy_from_slice(&head[lit - 64..]);
        stored.push((63 << 2) | 2);
        stored.extend(64u16.to_le_bytes());
        stored.extend(crc32(&data).to_be_bytes());
        let file = container(&s, Codec::Snappy, &stored);
        let (got, n) = read_one(&file, ReadOptions::new());
        let want = utilify_avro::decode_datum_exact(&s, &data, &DecodeOptions::SPEC).unwrap();
        assert_eq!(got.unwrap().unwrap(), want);
        // Against the same bytes stored uncompressed (reading and decoding
        // alone): 32 MiB at the snappy weight is about ten polls more; the
        // literal used to be one step.
        let (_, plain) = read_one(&container(&s, Codec::Null, &data), ReadOptions::new());
        assert!(n >= plain + 6, "{n} polls, {plain} uncompressed");
    }

    #[test]
    fn bytes_read_as_strings_are_validated_in_steps() {
        // Review finding: the bytes → string promotion validated the whole
        // buffer in one step (strict 38 ms, lossy 299 ms for 128 MiB).
        let w = Schema::parse(r#""bytes""#).unwrap();
        let r = Schema::parse(r#""string""#).unwrap();
        let good = mixed(32 << 20, 3, false);
        let file =
            write_container(&w, &[Datum::Bytes(good.clone())], &WriterOptions::new()).unwrap();
        let (_, plain) = read_one(&file, ReadOptions::new());
        let (got, n) = read_one(&file, ReadOptions::new().reader_schema(r.clone()));
        assert_eq!(
            got.unwrap().unwrap(),
            Datum::String(String::from_utf8(good).unwrap())
        );
        // Validation adds polls of its own (32 MiB at 1 unit per 64 bytes).
        assert!(n >= plain + 3, "{n} polls, {plain} without promotion");
        // Strict: an invalid byte near the end is still found.
        let mut bad = mixed(32 << 20, 3, false);
        let at = bad.len() - 1000;
        bad[at] = 0xff;
        let file =
            write_container(&w, &[Datum::Bytes(bad.clone())], &WriterOptions::new()).unwrap();
        let (got, _) = read_one(&file, ReadOptions::new().reader_schema(r.clone()));
        assert!(matches!(got, Some(Err(Error::Mismatch { .. }))), "{got:?}");
        // Lossy: the same text as a whole-buffer lossy conversion.
        let messy = mixed(1 << 20, 11, true);
        let res = Resolution::new(&w, &r, &ResolveOptions::SPEC).unwrap();
        let lossy = DecodeOptions::SPEC.lossy_utf8(true);
        let got = res.resolve(Datum::Bytes(messy.clone()), &lossy).unwrap();
        assert_eq!(
            got,
            Datum::String(String::from_utf8_lossy(&messy).into_owned())
        );
        let file =
            write_container(&w, &[Datum::Bytes(messy.clone())], &WriterOptions::new()).unwrap();
        let (got, _) = read_one(&file, ReadOptions::new().reader_schema(r).decode(lossy));
        assert_eq!(
            got.unwrap().unwrap(),
            Datum::String(String::from_utf8_lossy(&messy).into_owned())
        );
    }

    #[test]
    fn lossy_strings_keep_characters_cut_by_pieces() {
        // Review finding: after an invalid byte, a valid character cut by
        // the end of a 64 KiB piece became three U+FFFD.
        let s = Schema::parse(r#""string""#).unwrap();
        let lossy = DecodeOptions::SPEC.lossy_utf8(true);
        let mut text = vec![0xffu8];
        text.extend(std::iter::repeat_n(b'a', 65_535 - 1 - 2));
        text.extend("€".as_bytes());
        text.extend(std::iter::repeat_n(b'b', 70_000));
        let mut cases = vec![text];
        for seed in 0..24 {
            // Lengths around piece multiples, random content.
            let len = (64 << 10) * (1 + seed as usize % 3) + seed as usize * 37 % 9;
            cases.push(mixed(len, seed + 100, true));
        }
        for bytes in cases {
            let mut enc = Vec::new();
            zz(&mut enc, bytes.len() as i64);
            enc.extend(&bytes);
            let got = utilify_avro::decode_datum_exact(&s, &enc, &lossy).unwrap();
            assert_eq!(
                got,
                Datum::String(String::from_utf8_lossy(&bytes).into_owned())
            );
            // Strict decoding agrees on validity.
            let strict = utilify_avro::decode_datum_exact(&s, &enc, &DecodeOptions::SPEC);
            assert_eq!(strict.is_ok(), std::str::from_utf8(&bytes).is_ok());
        }
    }

    #[test]
    fn unmatched_union_branches_drop_their_value_in_steps() {
        // Review finding: the value inside an unmatched writer branch was
        // dropped inside the poll that found it (63 ms for 16M ints).
        let w = Schema::parse(r#"["null",{"type":"array","items":"string"}]"#).unwrap();
        let r = Schema::parse(r#""null""#).unwrap();
        let items = vec![Datum::String("xy".into()); 1 << 20];
        let file = write_container(
            &w,
            &[Datum::Union(1, Box::new(Datum::Array(items)))],
            &WriterOptions::new().block_size(64 << 20),
        )
        .unwrap();
        let (got, plain) = read_one(&file, ReadOptions::new());
        assert!(got.unwrap().is_ok());
        let (got, n) = read_one(&file, ReadOptions::new().reader_schema(r));
        assert!(matches!(got, Some(Err(Error::Mismatch { .. }))), "{got:?}");
        // The million strings are dropped over later polls.
        assert!(n >= plain + 4, "{n} polls, {plain} decoding alone");
    }

    #[test]
    fn record_setup_skips_and_long_defaults_are_stepped() {
        // Review finding: reader slots, default checks, runs of skipped
        // writer fields, record completion and long default payloads were
        // single passes.
        let skipped: Vec<String> = (0..2000)
            .map(|i| format!(r#"{{"name":"w{i}","type":"string"}}"#))
            .collect();
        let w = Schema::parse(&format!(
            r#"{{"type":"record","name":"R","fields":[{},{{"name":"k","type":"int"}}]}}"#,
            skipped.join(",")
        ))
        .unwrap();
        let long = "é€\u{1F600}".repeat(4 << 20);
        let defaults: Vec<String> = (0..2000)
            .map(|i| format!(r#"{{"name":"d{i}","type":"int","default":{i}}}"#))
            .collect();
        let roomy = utilify_avro::SchemaOptions::SPEC.max_default_checks(1 << 28);
        let r = Schema::parse_with(
            &format!(
                r#"{{"type":"record","name":"R","fields":[{},{{"name":"k","type":"long"}},{{"name":"big","type":"string","default":"{long}"}},{{"name":"raw","type":"bytes","default":"{}"}}]}}"#,
                defaults.join(","),
                "\\u00ff".repeat(200_000)
            ),
            &roomy,
        )
        .unwrap();
        let mut fields: Vec<Datum> = (0..2000).map(|i| Datum::String(format!("{i}"))).collect();
        fields.push(Datum::Int(42));
        let rec = Datum::Record(fields);
        let file = write_container(&w, std::slice::from_ref(&rec), &WriterOptions::new()).unwrap();
        let mut want: Vec<Datum> = (0..2000).map(Datum::Int).collect();
        want.push(Datum::Long(42));
        want.push(Datum::String(long));
        want.push(Datum::Bytes(vec![0xff; 200_000]));
        let (got, n) = read_one(&file, ReadOptions::new().reader_schema(r.clone()));
        assert_eq!(got.unwrap().unwrap(), Datum::Record(want.clone()));
        // The 36 MiB default string alone is several polls of copying.
        assert!(n >= 4, "{n} polls");
        // The same through the one-call API.
        let res = Resolution::new(&w, &r, &ResolveOptions::SPEC).unwrap();
        assert_eq!(
            res.resolve(rec, &DecodeOptions::SPEC).unwrap(),
            Datum::Record(want)
        );
    }

    #[test]
    fn async_headers_have_their_own_small_limit() {
        // Review decision: the header's schema is parsed in one step, so
        // async readers bound it by `max_async_header_size` (256 KiB).
        let nulls = vec!["null"; 100_000].join(",");
        let s = Schema::parse(&format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"x","type":{{"type":"array","items":"null"}},"default":[{nulls}]}}]}}"#
        ))
        .unwrap();
        let file = write_container(&s, &[], &WriterOptions::new()).unwrap();
        assert!(file.len() > 256 << 10);
        let r = futures::executor::block_on(atokio::ContainerReader::new(
            &file[..],
            DecodeOptions::SPEC,
        ));
        assert!(matches!(r, Err(Error::LimitExceeded { .. })));
        // Blocking readers keep `max_header_size` alone.
        assert!(read_container(&file, &DecodeOptions::SPEC).is_ok());
        assert!(ContainerReader::new(&file[..], DecodeOptions::SPEC).is_ok());
        // Raising the limit admits it.
        let opts = DecodeOptions::SPEC.max_async_header_size(1 << 20);
        let r = futures::executor::block_on(atokio::ContainerReader::new(&file[..], opts));
        assert!(r.is_ok());
        assert_eq!(utilify_avro::DEFAULT_MAX_ASYNC_HEADER_SIZE, 256 << 10);
    }
}

/// Review round 7: default retries, single-object calls, long map keys,
/// trailing-data cleanup and xz padding are bounded.
mod round7 {
    use super::*;

    #[test]
    fn union_retries_of_a_default_are_budgeted() {
        // Review finding: a 161 KB header whose default is checked against
        // 1,000 record branches (each failing after a 20,000-int array)
        // took 128 ms in one poll and was accepted.
        let branches: Vec<String> = (0..1000)
            .map(|i| format!(r#"{{"type":"record","name":"B{i}","fields":[{{"name":"x","type":{{"type":"array","items":"int"}}}},{{"name":"y","type":"null"}}]}}"#))
            .collect();
        let text = format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"v","type":[{},{{"type":"record","name":"Last","fields":[{{"name":"x","type":{{"type":"array","items":"int"}}}}]}}],"default":{{"x":[{}]}}}}]}}"#,
            branches.join(","),
            vec!["0"; 20_000].join(",")
        );
        let e = Schema::parse(&text).unwrap_err();
        assert!(
            matches!(e, utilify_avro::SchemaError::LimitExceeded { .. }),
            "{e:?}"
        );
        assert_eq!(utilify_avro::DEFAULT_MAX_DEFAULT_CHECKS, 1 << 19);
        // The same budget for container headers (sync here; async readers
        // parse with the same options).
        let mut f = b"Obj\x01".to_vec();
        zz(&mut f, 1);
        zz(&mut f, 11);
        f.extend(b"avro.schema");
        zz(&mut f, text.len() as i64);
        f.extend(text.as_bytes());
        zz(&mut f, 0);
        f.extend([5; 16]);
        assert!(matches!(
            read_container(&f, &DecodeOptions::SPEC),
            Err(Error::Schema(
                utilify_avro::SchemaError::LimitExceeded { .. }
            ))
        ));
        // A raised budget accepts it (the last branch matches).
        let roomy = utilify_avro::SchemaOptions::SPEC.max_default_checks(1 << 27);
        assert!(Schema::parse_with(&text, &roomy).is_ok());
    }

    #[cfg(feature = "tokio")]
    #[test]
    fn async_headers_share_the_default_budget() {
        let branches: Vec<String> = (0..200)
            .map(|i| format!(r#"{{"type":"record","name":"B{i}","fields":[{{"name":"x","type":{{"type":"array","items":"int"}}}},{{"name":"y","type":"null"}}]}}"#))
            .collect();
        let text = format!(
            r#"{{"type":"record","name":"R","fields":[{{"name":"v","type":[{}],"default":{{"x":[{}]}}}}]}}"#,
            branches.join(","),
            vec!["0"; 20_000].join(",")
        );
        let mut f = b"Obj\x01".to_vec();
        zz(&mut f, 1);
        zz(&mut f, 11);
        f.extend(b"avro.schema");
        zz(&mut f, text.len() as i64);
        f.extend(text.as_bytes());
        zz(&mut f, 0);
        f.extend([5; 16]);
        assert!(f.len() < 256 << 10);
        let r = futures::executor::block_on(utilify_avro::tokio::ContainerReader::new(
            &f[..],
            DecodeOptions::SPEC,
        ));
        assert!(matches!(
            r,
            Err(Error::Schema(
                utilify_avro::SchemaError::LimitExceeded { .. }
            ))
        ));
    }

    #[cfg(feature = "tokio-util")]
    #[test]
    fn single_object_calls_are_bounded_and_frames_are_offered() {
        use tokio_util::codec::{Decoder, Encoder};
        use utilify_avro::codec::{
            DEFAULT_MAX_MESSAGE_LEN, SingleObjectCodec, SingleObjectFrameCodec,
        };
        // Review finding: a 16 MB message was decoded in one 100 ms call
        // within the defaults.
        assert_eq!(DEFAULT_MAX_MESSAGE_LEN, 1 << 20);
        let s = Schema::parse(r#"{"type":"array","items":"int"}"#).unwrap();
        let message = |n: usize| {
            let mut m = vec![0xc3, 1];
            m.extend(s.fingerprint64().unwrap().to_le_bytes());
            zz(&mut m, n as i64);
            m.resize(m.len() + n, 2);
            m.push(0);
            m
        };
        let big = message(2 << 20);
        let mut c = SingleObjectCodec::new(s.clone()).unwrap();
        let mut buf = bytes::BytesMut::from(&big[..]);
        assert!(matches!(
            c.decode(&mut buf),
            Err(Error::LimitExceeded { .. })
        ));
        let mut f = SingleObjectFrameCodec::new(s.clone()).unwrap();
        let mut buf = bytes::BytesMut::from(&big[..]);
        assert!(matches!(
            f.decode(&mut buf),
            Err(Error::LimitExceeded { .. })
        ));
        // Encoding a value whose message would exceed it fails too.
        let d = Datum::Array(vec![Datum::Int(1); 2 << 20]);
        let mut out = bytes::BytesMut::new();
        assert!(c.encode(&d, &mut out).is_err());
        assert!(out.is_empty());
        // Frames: raw messages, back to back, split anywhere, decoded later.
        let (a, b) = (message(10), message(70_000));
        let mut stream = a.clone();
        stream.extend(&b);
        for cut in [1, 9, 10, 11, 5_000, stream.len() - 1] {
            let mut f = SingleObjectFrameCodec::new(s.clone()).unwrap();
            let mut buf = bytes::BytesMut::from(&stream[..cut]);
            let mut frames = Vec::new();
            while let Some(fr) = f.decode(&mut buf).unwrap() {
                frames.push(fr);
            }
            buf.extend_from_slice(&stream[cut..]);
            while let Some(fr) = f.decode_eof(&mut buf).unwrap() {
                frames.push(fr);
            }
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].message(), &a[..]);
            assert_eq!(frames[1].message(), &b[..]);
            assert_eq!(frames[1].fingerprint(), s.fingerprint64().unwrap());
            let got = utilify_avro::decode_datum_exact(&s, frames[1].body(), &DecodeOptions::SPEC)
                .unwrap();
            assert_eq!(got, Datum::Array(vec![Datum::Int(1); 70_000]));
            let mut out = bytes::BytesMut::new();
            f.encode(&frames[0], &mut out).unwrap();
            assert_eq!(&out[..], &a[..]);
        }
        // Raising the limits admits the large message.
        let mut c = SingleObjectCodec::new(s)
            .unwrap()
            .max_message_len(4 << 20)
            .max_message_work(1 << 23);
        let mut buf = bytes::BytesMut::from(&big[..]);
        assert!(c.decode(&mut buf).unwrap().is_some());
    }

    #[cfg(feature = "tokio")]
    mod polls {
        use super::*;
        use std::future::Future;
        use std::task::{Context, Poll};
        use utilify_avro::tokio as atokio;
        use utilify_avro::{Codec, ReadOptions};

        fn polls<F: Future>(f: F) -> (F::Output, usize) {
            let waker = futures::task::noop_waker();
            let mut cx = Context::from_waker(&waker);
            let mut f = Box::pin(f);
            let mut n = 0;
            loop {
                n += 1;
                if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                    return (v, n);
                }
            }
        }

        fn read_one(file: &[u8], opts: ReadOptions) -> (Option<Result<Datum, Error>>, usize) {
            let mut rd =
                futures::executor::block_on(atokio::ContainerReader::new(file, opts)).unwrap();
            polls(rd.next_record())
        }

        fn container(s: &Schema, codec: Codec, data: &[u8]) -> Vec<u8> {
            let mut f = write_container(
                s,
                &[],
                &WriterOptions::new().codec(codec).sync_marker([5; 16]),
            )
            .unwrap();
            zz(&mut f, 1);
            zz(&mut f, data.len() as i64);
            f.extend(data);
            f.extend([5; 16]);
            f
        }

        #[test]
        fn long_map_keys_are_read_in_steps() {
            // Review finding: a 128 MiB key was read whole (54–65 ms), a
            // 32 MiB invalid key lossily (77 ms).
            let lossy = DecodeOptions::SPEC.lossy_utf8(true);
            let n = 16 << 20;
            let mut key = vec![0xffu8; n];
            key[n - 3..].copy_from_slice("€".as_bytes());
            // The same bytes as a string value and as a map key: the key
            // takes as many polls of work.
            let s = Schema::parse(r#"{"type":"array","items":"string"}"#).unwrap();
            let mut data = Vec::new();
            zz(&mut data, 1);
            zz(&mut data, n as i64);
            data.extend(&key);
            zz(&mut data, 0);
            let (got, as_value) = read_one(
                &container(&s, Codec::Null, &data),
                ReadOptions::new().decode(lossy),
            );
            let want = String::from_utf8_lossy(&key).into_owned();
            assert_eq!(
                got.unwrap().unwrap(),
                Datum::Array(vec![Datum::String(want.clone())])
            );
            let m = Schema::parse(r#"{"type":"map","values":"null"}"#).unwrap();
            let file = container(&m, Codec::Null, &data);
            let (got, as_key) = read_one(&file, ReadOptions::new().decode(lossy));
            assert_eq!(got.unwrap().unwrap(), Datum::Map(vec![(want, Datum::Null)]));
            assert!(
                as_key + 1 >= as_value,
                "{as_key} polls, {as_value} as a value"
            );
            // Strict: valid long keys (second entry too) and an invalid one.
            let mut data = Vec::new();
            zz(&mut data, 2);
            zz(&mut data, 1);
            data.push(b'a');
            let long = "é".repeat(100_000);
            zz(&mut data, long.len() as i64);
            data.extend(long.as_bytes());
            zz(&mut data, 0);
            let (got, _) = read_one(&container(&m, Codec::Null, &data), ReadOptions::new());
            assert_eq!(
                got.unwrap().unwrap(),
                Datum::Map(vec![("a".into(), Datum::Null), (long, Datum::Null)])
            );
            let (got, _) = read_one(&file, ReadOptions::new());
            assert!(matches!(got, Some(Err(Error::Invalid { .. }))), "{got:?}");
        }

        #[test]
        fn a_record_before_trailing_data_is_dropped_in_steps() {
            // Review finding: the finished record was dropped inside the
            // poll that found the block's trailing data (66 ms).
            let s = Schema::parse(r#"{"type":"array","items":"string"}"#).unwrap();
            let mut data = Vec::new();
            zz(&mut data, 1 << 20);
            for _ in 0..1 << 20 {
                zz(&mut data, 2);
                data.extend(b"xy");
            }
            zz(&mut data, 0);
            let (got, ok) = read_one(&container(&s, Codec::Null, &data), ReadOptions::new());
            assert!(got.unwrap().is_ok());
            data.push(42);
            let (got, n) = read_one(&container(&s, Codec::Null, &data), ReadOptions::new());
            assert!(
                matches!(got, Some(Err(Error::TrailingData { .. }))),
                "{got:?}"
            );
            // A million strings dropped over several later polls.
            assert!(n >= ok + 4, "{n} polls, {ok} without trailing data");
        }

        #[cfg(feature = "xz")]
        #[test]
        fn xz_padding_is_checked_in_pieces() {
            // Review finding: 200 MiB of stream padding was scanned in one
            // step (27–33 ms).
            let s = Schema::parse(r#""null""#).unwrap();
            let opts = WriterOptions::new().codec(Codec::Xz).sync_marker([5; 16]);
            let f = write_container(&s, &[Datum::Null], &opts).unwrap();
            let head = write_container(&s, &[], &opts).unwrap().len();
            fn long(f: &[u8], at: &mut usize) -> usize {
                let (mut v, mut shift) = (0u64, 0);
                loop {
                    let x = f[*at];
                    *at += 1;
                    v |= u64::from(x & 127) << shift;
                    if x & 128 == 0 {
                        break;
                    }
                    shift += 7;
                }
                ((v >> 1) as i64 ^ -((v & 1) as i64)) as usize
            }
            let mut at = head;
            let _ = long(&f, &mut at);
            let n = long(&f, &mut at);
            let stream = f[at..at + n].to_vec();
            let pad = 32 << 20;
            let mut padded = stream.clone();
            padded.resize(stream.len() + pad, 0);
            let (got, n_pad) = read_one(&container(&s, Codec::Xz, &padded), ReadOptions::new());
            assert_eq!(got.unwrap().unwrap(), Datum::Null);
            // The same stored size, but not padding: rejected after one
            // piece, so the scan is what takes the polls.
            let mut bad = padded.clone();
            bad[stream.len()] = 1;
            let (got, n_bad) = read_one(&container(&s, Codec::Xz, &bad), ReadOptions::new());
            assert!(got.unwrap().is_err());
            assert!(
                n_pad >= n_bad + 8,
                "{n_pad} polls, {n_bad} rejected at once"
            );
        }
    }
}

/// Review round 8: per-message work in the single-object codecs, and
/// encode/decode parity of the zero-size budget.
mod round8 {
    use super::*;

    /// An array of `int`s each wrapped in `depth` single-field records.
    #[cfg(feature = "tokio-util")]
    fn wrapped(depth: usize) -> Schema {
        let mut item = r#""int""#.to_owned();
        for i in 0..depth {
            item = format!(
                r#"{{"type":"record","name":"R{i}","fields":[{{"name":"v","type":{item}}}]}}"#
            );
        }
        Schema::parse(&format!(r#"{{"type":"array","items":{item}}}"#)).unwrap()
    }

    #[cfg(feature = "tokio-util")]
    #[test]
    fn single_object_work_is_bounded_whatever_the_shape() {
        use tokio_util::codec::{Decoder, Encoder};
        use utilify_avro::codec::{
            DEFAULT_MAX_MESSAGE_WORK, SingleObjectCodec, SingleObjectFrameCodec,
        };
        // Review finding: 500,000 ints in 24 record wrappers (500 KB)
        // took 367 ms to decode, 287 ms to encode, 105 ms to frame.
        assert_eq!(DEFAULT_MAX_MESSAGE_WORK, 1 << 20);
        let s = wrapped(24);
        let message = |n: usize| {
            let mut m = vec![0xc3, 1];
            m.extend(s.fingerprint64().unwrap().to_le_bytes());
            zz(&mut m, n as i64);
            m.resize(m.len() + n, 2);
            m.push(0);
            m
        };
        let big = message(500_000);
        let over = |r: Result<_, Error>| matches!(r, Err(Error::LimitExceeded { .. }));
        let mut c = SingleObjectCodec::new(s.clone()).unwrap();
        assert!(over(
            c.decode(&mut bytes::BytesMut::from(&big[..])).map(|_| ())
        ));
        let mut f = SingleObjectFrameCodec::new(s.clone()).unwrap();
        assert!(over(
            f.decode(&mut bytes::BytesMut::from(&big[..])).map(|_| ())
        ));
        let mut item = Datum::Int(1);
        for _ in 0..24 {
            item = Datum::Record(vec![item]);
        }
        let d = Datum::Array(vec![item.clone(); 500_000]);
        let mut out = bytes::BytesMut::new();
        assert!(over(c.encode(&d, &mut out)));
        assert!(out.is_empty());
        // Within the budget: decoded, re-encoded identically, framed.
        let small = message(5_000);
        let got = c
            .decode(&mut bytes::BytesMut::from(&small[..]))
            .unwrap()
            .unwrap();
        assert_eq!(got, Datum::Array(vec![item; 5_000]));
        c.encode(&got, &mut out).unwrap();
        assert_eq!(&out[..], &small[..]);
        assert!(
            f.decode(&mut bytes::BytesMut::from(&small[..]))
                .unwrap()
                .is_some()
        );
        // A raised budget admits the large message.
        let mut c = SingleObjectCodec::new(s.clone())
            .unwrap()
            .max_message_work(1 << 27);
        assert!(
            c.decode(&mut bytes::BytesMut::from(&big[..]))
                .unwrap()
                .is_some()
        );
        let mut f = SingleObjectFrameCodec::new(s)
            .unwrap()
            .max_message_work(1 << 27);
        assert!(
            f.decode(&mut bytes::BytesMut::from(&big[..]))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn zero_size_counts_agree_when_encoding_and_decoding() {
        // Review finding: the encoder counted a zero-size record's parts
        // twice inside arrays, so values that decode could not be encoded.
        let s = Schema::parse(
            r#"{"type":"array","items":{"type":"record","name":"R","fields":[{"name":"v","type":"null"}]}}"#,
        )
        .unwrap();
        for n in [1usize, 3, 1000] {
            let d = Datum::Array(vec![Datum::Record(vec![Datum::Null]); n]);
            let bytes =
                utilify_avro::encode_datum(&s, &d, &utilify_avro::EncodeOptions::SPEC).unwrap();
            // Each item is two values from no bytes: the record and its
            // field. At the boundary both directions agree.
            for limit in [2 * n as u64 - 1, 2 * n as u64] {
                let opts = DecodeOptions::SPEC.max_zero_size_items(limit);
                let decoded = utilify_avro::decode_datum_exact(&s, &bytes, &opts);
                let written = write_container(
                    &s,
                    std::slice::from_ref(&d),
                    &WriterOptions::new().reader_limits(opts),
                );
                assert_eq!(decoded.is_ok(), limit == 2 * n as u64, "{n} {limit}");
                assert_eq!(written.is_ok(), decoded.is_ok(), "{n} {limit}");
                if let Ok(f) = written {
                    assert!(read_container(&f, &opts).is_ok());
                }
            }
        }
    }
}

/// Review round 9: sized blocks without shifting, chunking-independent
/// single-object work, allocating values weighted.
mod round9 {
    use super::*;
    use utilify_avro::EncodeOptions;

    #[test]
    fn sized_blocks_are_written_once_and_unchanged() {
        let sized = EncodeOptions::SPEC.block_sizes(true);
        // Hand-computed: [1, 2] is -2 (03), size 2 (04), 02 04, end 00.
        let s = Schema::parse(r#"{"type":"array","items":"int"}"#).unwrap();
        let d = Datum::Array(vec![Datum::Int(1), Datum::Int(2)]);
        assert_eq!(
            utilify_avro::encode_datum(&s, &d, &sized).unwrap(),
            [0x03, 0x04, 0x02, 0x04, 0x00]
        );
        // [[1]]: the outer size counts the inner block's header.
        let s =
            Schema::parse(r#"{"type":"array","items":{"type":"array","items":"int"}}"#).unwrap();
        let d = Datum::Array(vec![Datum::Array(vec![Datum::Int(1)])]);
        assert_eq!(
            utilify_avro::encode_datum(&s, &d, &sized).unwrap(),
            [0x01, 0x08, 0x01, 0x02, 0x02, 0x00, 0x00]
        );
        // Several blocks per array, maps, nesting: decodes back.
        let s = Schema::parse(
            r#"{"type":"record","name":"R","fields":[{"name":"c","type":{"type":"array","items":"R"}},{"name":"m","type":{"type":"map","values":"bytes"}}]}"#,
        )
        .unwrap();
        let mut d = Datum::Record(vec![
            Datum::Array(vec![]),
            Datum::Map(vec![("k".into(), Datum::Bytes(vec![7; 300]))]),
        ]);
        for i in 0..8 {
            d = Datum::Record(vec![
                Datum::Array(vec![d.clone(), d]),
                Datum::Map(vec![(format!("{i}"), Datum::Bytes(vec![i as u8; i]))]),
            ]);
        }
        for opts in [sized, sized.block_items(1), sized.block_items(3)] {
            let b = utilify_avro::encode_datum(&s, &d, &opts).unwrap();
            assert_eq!(
                utilify_avro::decode_datum_exact(&s, &b, &DecodeOptions::SPEC).unwrap(),
                d
            );
        }
    }

    #[test]
    fn deep_sized_blocks_cost_about_twice_unsized() {
        // Review finding: each block's size was inserted with a splice,
        // shifting everything after it: 500 nested arrays around a 32 MiB
        // leaf took 250 ms in one poll.
        let s = Schema::parse(
            r#"{"type":"record","name":"R","fields":[{"name":"c","type":{"type":"array","items":"R"}},{"name":"p","type":"bytes"}]}"#,
        )
        .unwrap();
        let mut d = Datum::Record(vec![Datum::Array(vec![]), Datum::Bytes(vec![42; 4 << 20])]);
        for _ in 0..200 {
            d = Datum::Record(vec![Datum::Array(vec![d]), Datum::Bytes(vec![])]);
        }
        let time = |opts: &EncodeOptions| {
            let t = std::time::Instant::now();
            let b = utilify_avro::encode_datum(&s, &d, opts).unwrap();
            (t.elapsed(), b)
        };
        let (plain, _) = time(&EncodeOptions::SPEC);
        let (sized, b) = time(&EncodeOptions::SPEC.block_sizes(true));
        // Shifting would move 4 MiB 200 times (800 MB); two passes copy it
        // once.
        assert!(
            sized < plain * 10 + std::time::Duration::from_millis(50),
            "{sized:?} sized, {plain:?} unsized"
        );
        assert_eq!(
            utilify_avro::decode_datum_exact(&s, &b, &DecodeOptions::SPEC).unwrap(),
            d
        );
    }

    #[cfg(feature = "tokio-util")]
    #[test]
    fn message_work_is_the_same_for_encoding_scanning_and_decoding() {
        use tokio_util::codec::{Decoder, Encoder};
        use utilify_avro::codec::{SingleObjectCodec, SingleObjectFrameCodec};
        // Review finding: the scanner charged incomplete attempts, so a
        // message the encoder accepted could be rejected when it arrived
        // in small pieces.
        let shapes: Vec<(&str, Datum)> = vec![
            (
                r#"{"type":"array","items":"int"}"#,
                Datum::Array(vec![Datum::Int(300); 50]),
            ),
            (
                r#"{"type":"array","items":"string"}"#,
                Datum::Array(vec![Datum::String("é".repeat(40)); 20]),
            ),
            (
                r#"{"type":"map","values":["null","long"]}"#,
                Datum::Map(
                    (0..20)
                        .map(|i| (format!("k{i}"), Datum::Union(1, Box::new(Datum::Long(i)))))
                        .collect(),
                ),
            ),
            (
                r#"{"type":"array","items":{"type":"record","name":"Z","fields":[{"name":"a","type":"null"},{"name":"f","type":{"type":"fixed","name":"F0","size":0}},{"name":"e","type":{"type":"record","name":"E","fields":[]}}]}}"#,
                Datum::Array(vec![
                    Datum::Record(vec![
                        Datum::Null,
                        Datum::Fixed(vec![]),
                        Datum::Record(vec![]),
                    ]);
                    30
                ]),
            ),
            (
                r#"{"type":"record","name":"W","fields":[{"name":"x","type":{"type":"array","items":{"type":"record","name":"V","fields":[{"name":"v","type":{"type":"array","items":"bytes"}}]}}},{"name":"y","type":{"type":"fixed","name":"F8","size":8}}]}"#,
                Datum::Record(vec![
                    Datum::Array(vec![
                        Datum::Record(vec![Datum::Array(vec![
                            Datum::Bytes(
                                vec![1; 70]
                            );
                            3
                        ])]);
                        10
                    ]),
                    Datum::Fixed(vec![9; 8]),
                ]),
            ),
        ];
        for (text, d) in shapes {
            let s = Schema::parse(text).unwrap();
            let encodes = |b: u64| {
                SingleObjectCodec::new(s.clone())
                    .unwrap()
                    .max_message_work(b)
                    .encode(&d, &mut bytes::BytesMut::new())
                    .is_ok()
            };
            // The least budget the encoder accepts.
            let (mut lo, mut hi) = (0u64, 1 << 20);
            assert!(encodes(hi));
            while lo + 1 < hi {
                let mid = (lo + hi) / 2;
                if encodes(mid) { hi = mid } else { lo = mid }
            }
            let m = utilify_avro::encode_single_object(&s, &d, &EncodeOptions::SPEC).unwrap();
            for (budget, ok) in [(hi, true), (hi - 1, false)] {
                for chunk in [1usize, 2, 3, 7, 64, m.len()] {
                    let mut c = SingleObjectCodec::new(s.clone())
                        .unwrap()
                        .max_message_work(budget);
                    let mut f = SingleObjectFrameCodec::new(s.clone())
                        .unwrap()
                        .max_message_work(budget);
                    let (mut bc, mut bf) = (bytes::BytesMut::new(), bytes::BytesMut::new());
                    let (mut got_c, mut got_f, mut err) = (None, None, false);
                    for piece in m.chunks(chunk) {
                        bc.extend_from_slice(piece);
                        bf.extend_from_slice(piece);
                        match c.decode(&mut bc) {
                            Ok(Some(v)) => got_c = Some(v),
                            Ok(None) => {}
                            Err(_) => err = true,
                        }
                        match f.decode(&mut bf) {
                            Ok(Some(v)) => got_f = Some(v),
                            Ok(None) => {}
                            Err(_) => err = true,
                        }
                        if err {
                            break;
                        }
                    }
                    assert_eq!(got_c.as_ref() == Some(&d), ok, "{text} {budget} {chunk}");
                    assert_eq!(got_f.is_some(), ok, "{text} {budget} {chunk}");
                    assert_eq!(err, !ok, "{text} {budget} {chunk}");
                }
            }
        }
    }

    #[cfg(feature = "tokio-util")]
    #[test]
    fn allocating_values_cost_more_than_scalars() {
        use tokio_util::codec::Encoder;
        use utilify_avro::codec::SingleObjectCodec;
        // Review finding: 524,000 one-character strings passed the default
        // budget and decoded in 12–13 ms, against 8 ms for a million ints.
        let least = |text: &str, d: &Datum| {
            let s = Schema::parse(text).unwrap();
            (1u64..)
                .find(|&b| {
                    SingleObjectCodec::new(s.clone())
                        .unwrap()
                        .max_message_work(b)
                        .encode(d, &mut bytes::BytesMut::new())
                        .is_ok()
                })
                .unwrap()
        };
        let ints = least(
            r#"{"type":"array","items":"int"}"#,
            &Datum::Array(vec![Datum::Int(1); 100]),
        );
        let strings = least(
            r#"{"type":"array","items":"string"}"#,
            &Datum::Array(vec![Datum::String("a".into()); 100]),
        );
        let keys = least(
            r#"{"type":"map","values":"null"}"#,
            &Datum::Map((0..100).map(|i| (format!("{i}"), Datum::Null)).collect()),
        );
        assert!(strings >= 3 * ints, "{strings} {ints}");
        assert!(keys >= 3 * ints, "{keys} {ints}");
        // At the default budget a message of one-character strings is
        // rejected well before 524,000 of them.
        let s = Schema::parse(r#"{"type":"array","items":"string"}"#).unwrap();
        let d = Datum::Array(vec![Datum::String("a".into()); 524_000]);
        assert!(
            SingleObjectCodec::new(s)
                .unwrap()
                .encode(&d, &mut bytes::BytesMut::new())
                .is_err()
        );
    }
}

/// Review round 10: explicit payload copies in async writers honour
/// `POLL_WORK`.
#[cfg(feature = "tokio")]
mod round10 {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use utilify_avro::tokio as atokio;
    use utilify_avro::{Codec, EncodeOptions};

    fn polls<F: Future>(f: F) -> (F::Output, usize) {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut f = Box::pin(f);
        let mut n = 0;
        loop {
            n += 1;
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return (v, n);
            }
        }
    }

    /// A sink that keeps only a count of the bytes it was given.
    #[derive(Default)]
    struct Counter(usize);

    impl tokio::io::AsyncWrite for Counter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.0 += b.len();
            Poll::Ready(Ok(b.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn long_map_keys_are_encoded_in_pieces() {
        // Review finding: a 240 MiB key was copied whole (in both passes
        // with sized blocks): 24 ms in one poll.
        let s = Schema::parse(r#"{"type":"map","values":"null"}"#).unwrap();
        let key = "k".repeat(32 << 20);
        let d = Datum::Map(vec![(key, Datum::Null)]);
        for sized in [false, true] {
            let opts = WriterOptions::new()
                .block_size(64 << 20)
                .encode_options(EncodeOptions::SPEC.block_sizes(sized));
            let mut w = atokio::ContainerWriter::new(Vec::new(), &s, &opts).unwrap();
            let (r, n) = polls(w.append(&d));
            r.unwrap();
            // 32 MiB at one unit per 64 bytes is four polls of work.
            assert!(n >= 4, "sized={sized}: {n} polls");
            let (r, _) = polls(w.close());
            r.unwrap();
            let file = w.into_inner();
            assert_eq!(
                read_container(&file, &DecodeOptions::SPEC).unwrap().records,
                std::slice::from_ref(&d)
            );
        }
    }

    #[test]
    fn raw_appends_are_copied_in_pieces_and_cancel_safely() {
        // Review finding: an async raw append copied the whole record in
        // one poll (240 MiB: 26 ms).
        let s = Schema::parse(r#""bytes""#).unwrap();
        let d = Datum::Bytes(vec![5; 32 << 20]);
        let raw = utilify_avro::encode_datum(&s, &d, &EncodeOptions::SPEC).unwrap();
        let opts = WriterOptions::new().block_size(256 << 20);
        let mut w = atokio::ContainerWriter::new(Vec::new(), &s, &opts).unwrap();
        let (r, n) = polls(w.append_encoded(&raw));
        r.unwrap();
        assert!(n >= 4, "{n} polls");
        // A cancelled raw append leaves nothing behind.
        {
            let waker = futures::task::noop_waker();
            let mut cx = Context::from_waker(&waker);
            let mut f = Box::pin(w.append_encoded(&raw));
            assert!(f.as_mut().poll(&mut cx).is_pending());
        }
        let small = Datum::Bytes(vec![1, 2, 3]);
        let (r, _) = polls(w.append(&small));
        r.unwrap();
        let (r, _) = polls(w.close());
        r.unwrap();
        let file = w.into_inner();
        assert_eq!(
            read_container(&file, &DecodeOptions::SPEC).unwrap().records,
            [d, small]
        );
    }

    #[test]
    fn framed_blocks_are_delivered_without_copying() {
        // Review finding: a framed block's data was copied into the
        // outstanding bytes in one step (240 MiB: 18 ms in close).
        let s = Schema::parse(r#""bytes""#).unwrap();
        let d = Datum::Bytes(vec![5; 32 << 20]);
        let opts = WriterOptions::new()
            .codec(Codec::Null)
            .block_size(256 << 20);
        let mut w = atokio::ContainerWriter::new(Counter::default(), &s, &opts).unwrap();
        let (r, _) = polls(w.append(&d));
        r.unwrap();
        let ((r, n), stats) = utilify_alloc_counter::measure(|| polls(w.close()));
        r.unwrap();
        // Nothing of the block's size is allocated or copied by framing
        // (at most a 64 KiB piece buffer), and the sink is given at most
        // 8 MiB per poll.
        assert!(
            stats.largest <= 64 << 10 && stats.total < 1 << 20,
            "{stats:?}"
        );
        assert!(n >= 4, "{n} polls");
        let total = w.into_inner().0;
        assert!(total > 32 << 20);
    }
}
