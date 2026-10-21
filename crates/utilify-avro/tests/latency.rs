//! Worst single-poll latency of the async writer and reader per codec and
//! level (run in an optimised build: `cargo test --release --all-features
//! --test latency -- --ignored --nocapture`). Prints a table; asserts
//! nothing about wall-clock time (it is a measurement, not a test of it).
#![cfg(feature = "tokio")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use utilify_avro::tokio::{ContainerReader, ContainerWriter};
use utilify_avro::{Codec, Datum, DecodeOptions, Schema, WriterOptions};

fn worst<F: Future>(f: F) -> (F::Output, Duration, usize) {
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    let mut f = Box::pin(f);
    let (mut worst, mut n) = (Duration::ZERO, 0);
    loop {
        n += 1;
        let t = Instant::now();
        let p = f.as_mut().poll(&mut cx);
        let e = t.elapsed();
        if e > worst {
            worst = e;
            if std::env::var_os("LATENCY_TRACE").is_some() {
                eprintln!("  poll {n}: {e:?}");
            }
        }
        if let Poll::Ready(v) = p {
            return (v, worst, n);
        }
    }
}

/// 16 MiB of text-like, moderately compressible bytes.
fn data() -> Vec<u8> {
    let mut x: u32 = 1;
    (0..16 << 20)
        .map(|i| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            if i % 7 == 0 {
                b' '
            } else {
                b'a' + ((x >> 16) % 20) as u8
            }
        })
        .collect()
}

#[test]
#[ignore]
fn worst_poll_per_codec() {
    let s = Schema::parse(r#""bytes""#).unwrap();
    let d = Datum::Bytes(data());
    let mut cases = vec![
        (Codec::Null, None),
        (Codec::Deflate, None),
        (Codec::Deflate, Some(9)),
    ];
    for (c, levels) in [
        (Codec::Snappy, vec![None]),
        (Codec::Zstandard, vec![None, Some(9), Some(19), Some(22)]),
        (Codec::Bzip2, vec![None, Some(1)]),
        (Codec::Xz, vec![None, Some(9)]),
    ] {
        if c.is_supported() {
            cases.extend(levels.into_iter().map(|l| (c, l)));
        }
    }
    println!("| codec | level | write worst poll | read worst poll | polls (w/r) |");
    println!("|---|---|---|---|---|");
    for (codec, level) in cases {
        let mut opts = WriterOptions::new().codec(codec).block_size(16 << 20);
        if let Some(l) = level {
            opts = opts.level(l);
        }
        let mut w = ContainerWriter::new(Vec::new(), &s, &opts).unwrap();
        let (r, w1, n1) = worst(w.append(&d));
        r.unwrap();
        let (r, w2, n2) = worst(w.close());
        r.unwrap();
        let file = w.into_inner();
        let mut r =
            futures::executor::block_on(ContainerReader::new(&file[..], DecodeOptions::SPEC))
                .unwrap();
        let (got, rw, rn) = worst(r.next_record());
        assert_eq!(got.unwrap().unwrap(), d);
        println!(
            "| {codec} | {} | {:.1} ms | {:.1} ms | {}/{} |",
            level.map_or("default".to_string(), |l| l.to_string()),
            w1.max(w2).as_secs_f64() * 1e3,
            rw.as_secs_f64() * 1e3,
            n1 + n2,
            rn
        );
    }
}

fn zigzag(v: &mut Vec<u8>, n: i64) {
    let mut u = ((n << 1) ^ (n >> 63)) as u64;
    while u >= 128 {
        v.push(u as u8 | 128);
        u >>= 7;
    }
    v.push(u as u8);
}

/// A container header holding `schema` and `extra` metadata entries.
fn header(schema: &str, extra: usize) -> Vec<u8> {
    let mut f = b"Obj\x01".to_vec();
    zigzag(&mut f, 1 + extra as i64);
    zigzag(&mut f, 11);
    f.extend(b"avro.schema");
    zigzag(&mut f, schema.len() as i64);
    f.extend(schema.as_bytes());
    for i in 0..extra {
        let k = format!("k{i}");
        zigzag(&mut f, k.len() as i64);
        f.extend(k.as_bytes());
        zigzag(&mut f, 1);
        f.push(b'v');
    }
    zigzag(&mut f, 0);
    f.extend([5; 16]);
    f
}

/// Schemas of about `size` bytes in the shapes that cost most to parse
/// and validate per byte.
fn header_cases(size: usize) -> Vec<(&'static str, Vec<u8>)> {
    let rep = |unit: &str, n: usize| {
        let mut s = unit.repeat(n);
        s.pop();
        s
    };
    let nulls = rep("null,", size / 5);
    let fields = (0..size / 32)
        .map(|i| format!(r#"{{"name":"f{i:07}","type":"int"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let symbols = (0..size / 10)
        .map(|i| format!(r#""S{i:07}""#))
        .collect::<Vec<_>>()
        .join(",");
    let entries = (0..size / 12)
        .map(|i| format!(r#""k{i:07}":1"#))
        .collect::<Vec<_>>()
        .join(",");
    let nested = format!("{}1{}", "[".repeat(100), "]".repeat(100));
    let nested = rep(&format!("{nested},"), size / nested.len().max(1));
    let named = (0..size / 40)
        .map(|i| format!(r#"{{"type":"fixed","name":"F{i:07}","size":1}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let escapes = "\\u00e9".repeat(size / 6);
    // A default retried against many union branches, each failing late
    // (bounded by the default-check budget, not by the size).
    let branches = (0..1000)
        .map(|i| format!(r#"{{"type":"record","name":"B{i}","fields":[{{"name":"x","type":{{"type":"array","items":"int"}}}},{{"name":"y","type":"null"}}]}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let zeros = rep("0,", (size / 2).saturating_sub(branches.len() / 2).max(1));
    vec![
        (
            "union retries of a default",
            header(
                &format!(
                    r#"{{"type":"record","name":"R","fields":[{{"name":"v","type":[{branches},{{"type":"record","name":"Last","fields":[{{"name":"x","type":{{"type":"array","items":"int"}}}}]}}],"default":{{"x":[{zeros}]}}}}]}}"#
                ),
                0,
            ),
        ),
        (
            "array-of-null default",
            header(
                &format!(
                    r#"{{"type":"record","name":"R","fields":[{{"name":"x","type":{{"type":"array","items":"null"}},"default":[{nulls}]}}]}}"#
                ),
                0,
            ),
        ),
        (
            "record fields",
            header(
                &format!(r#"{{"type":"record","name":"R","fields":[{fields}]}}"#),
                0,
            ),
        ),
        (
            "enum symbols",
            header(
                &format!(r#"{{"type":"enum","name":"E","symbols":[{symbols}]}}"#),
                0,
            ),
        ),
        (
            "map default",
            header(
                &format!(
                    r#"{{"type":"record","name":"R","fields":[{{"name":"x","type":{{"type":"map","values":"int"}},"default":{{{entries}}}}}]}}"#
                ),
                0,
            ),
        ),
        (
            "nested arrays in an attribute",
            header(&format!(r#"{{"type":"int","x":[{nested}]}}"#), 0),
        ),
        ("union of fixed", header(&format!("[{named}]"), 0)),
        (
            "escaped string default",
            header(
                &format!(
                    r#"{{"type":"record","name":"R","fields":[{{"name":"x","type":"string","default":"{escapes}"}}]}}"#
                ),
                0,
            ),
        ),
        (
            "metadata entries",
            header(r#""int""#, (size / 8).min(65_000)),
        ),
    ]
}

#[test]
#[ignore]
fn worst_header_poll() {
    println!("| header shape | size | worst poll |");
    println!("|---|---|---|");
    for size in [256 << 10, 512 << 10, 1 << 20, 4 << 20] {
        for (name, file) in header_cases(size) {
            let opts = DecodeOptions::SPEC
                .max_header_size(64 << 20)
                .max_async_header_size(64 << 20);
            let (r, w, _) = worst(ContainerReader::new(&file[..], opts));
            if r.is_err() {
                println!(
                    "| {name} | {} KiB | {:.1} ms (rejected: default-check budget) |",
                    file.len() >> 10,
                    w.as_secs_f64() * 1e3
                );
                continue;
            }
            println!(
                "| {name} | {} KiB | {:.1} ms |",
                file.len() >> 10,
                w.as_secs_f64() * 1e3
            );
        }
    }
}

#[cfg(feature = "tokio-util")]
#[test]
#[ignore]
fn worst_single_object_call() {
    use tokio_util::codec::Decoder;
    use utilify_avro::codec::SingleObjectCodec;
    println!("| message | bytes | decode call |");
    println!("|---|---|---|");
    for (name, schema, items, item) in [
        (
            "1M ints",
            r#"{"type":"array","items":"int"}"#,
            (1 << 20) - 16,
            2u8,
        ),
        ("1M nulls", r#"{"type":"array","items":"null"}"#, 1 << 20, 0),
    ] {
        let s = Schema::parse(schema).unwrap();
        let mut m = vec![0xc3, 1];
        m.extend(s.fingerprint64().unwrap().to_le_bytes());
        zigzag(&mut m, items as i64);
        if schema.contains("int") {
            m.resize(m.len() + items, item);
        }
        m.push(0);
        let mut worst = Duration::ZERO;
        for _ in 0..5 {
            let mut c = SingleObjectCodec::new(s.clone()).unwrap();
            let mut buf = bytes::BytesMut::from(&m[..]);
            let t = Instant::now();
            let d = c.decode(&mut buf).unwrap();
            worst = worst.max(t.elapsed());
            assert!(d.is_some());
        }
        println!(
            "| {name} | {} | {:.1} ms |",
            m.len(),
            worst.as_secs_f64() * 1e3
        );
    }
}
