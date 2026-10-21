//! Adversarial inputs for the `serde_json` backend (filled in below).
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[allow(unused_imports)]
use std::{boxed::Box, format, string::String, string::ToString, vec, vec::Vec};

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::json::{flatten, json_to_csv};
use crate::stats::{self, Kind, Stats};
use crate::{Error, ErrorKind, FlattenOptions, JsonToCsvOptions, Limit};

/// A safety net only (debug builds share the machine with the whole
/// workspace's tests); the deterministic work and scratch counters are
/// the bound under test.
const TIME: Duration = Duration::from_secs(120);

struct Run {
    result: Result<String, Error>,
    stats: Stats,
    input: usize,
}

fn run(v: &Value, opts: &JsonToCsvOptions) -> Run {
    let input = serde_json::to_string(v).unwrap().len();
    stats::reset();
    let start = Instant::now();
    let result = json_to_csv(v, opts);
    assert!(start.elapsed() < TIME, "took {:?}", start.elapsed());
    Run {
        result,
        stats: stats::take(),
        input,
    }
}

impl Run {
    fn linear(&self, per_byte: usize) -> &Self {
        let bound = per_byte * self.input + 4096;
        assert!(
            self.stats.work <= bound,
            "work {} > {bound}",
            self.stats.work
        );
        self
    }

    fn scratch(&self, bytes: usize) -> &Self {
        let peak = self.stats.peak_total();
        assert!(peak <= bytes, "scratch {peak} > {bytes}");
        self
    }

    fn limit(&self, limit: Limit) -> &Self {
        match &self.result {
            Err(e) if matches!(e.kind(), ErrorKind::LimitExceeded { limit: l, .. } if *l == limit) => {
                self
            }
            other => panic!("expected {limit:?}, got {other:?}"),
        }
    }
}

fn one(key: impl Into<String>, v: Value) -> Value {
    let mut o = Map::new();
    o.insert(key.into(), v);
    Value::Object(o)
}

/// B0 = 1, Bn = {"": B(n-1), ".": B(n-1)}: 2^n leaves, n + 1 names.
fn branch(depth: usize) -> Value {
    if depth == 0 {
        return json!(1);
    }
    let mut o = Map::new();
    o.insert(String::new(), branch(depth - 1));
    o.insert(".".into(), branch(depth - 1));
    Value::Object(o)
}

/// A 126-deep chain of 64 KiB keys with a leaf at every level: the column
/// names would total ~0.5 GB. Each path's length is checked before it is
/// extended and each name before it is stored, so the conversion stops at
/// the 16 MiB header budget after work linear in the input, holding no
/// name (the trie borrows the keys).
#[test]
fn chain_of_long_keys() {
    let key = "k".repeat(64 << 10);
    let mut v = json!(1);
    for _ in 0..126 {
        let mut o = Map::new();
        o.insert(key.clone(), v);
        o.insert("x".into(), json!(1));
        v = Value::Object(o);
    }
    let rows = Value::Array(vec![v]);
    let r = run(&rows, &JsonToCsvOptions::RFC4180);
    r.limit(Limit::HeaderLen).linear(2).scratch(64 << 10);
    // The same for flatten's key budget.
    stats::reset();
    let e = flatten(&rows, &FlattenOptions::DEFAULT).unwrap_err();
    let s = stats::take();
    assert!(matches!(
        e.kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::KeysLen,
            ..
        }
    ));
    assert!(s.work <= 2 * r.input + 4096, "work {}", s.work);
    assert!(s.peak_total() <= 64 << 10, "scratch {}", s.peak_total());
}

#[test]
fn collisions_under_a_long_prefix() {
    let n = 15;
    let v = one("a".repeat(512 << 10), branch(n));
    let opts = JsonToCsvOptions::RFC4180
        .header(false)
        .max_columns(n + 1)
        .max_cells(n + 1)
        .max_output_len(2 * n + 3);
    let r = run(&v, &opts);
    assert_eq!(r.result.as_ref().unwrap().len(), 2 * n + 3);
    r.linear(4).scratch(64 << 10);
    assert!(r.stats.peak_of(Kind::Trie) < 16 << 10);
}

#[test]
fn long_key_refused_before_walking() {
    let v = one("a".repeat(16 << 20), json!(1));
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_header_len(1));
    r.limit(Limit::HeaderLen).scratch(1024);
    assert!(r.stats.work < 16);
    let v = one("p", v);
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_header_len(100));
    r.limit(Limit::HeaderLen).scratch(1024);
    assert!(r.stats.work < 16);
}

/// A million-element cell is measured and written in pieces: the only
/// scratch is the serializer's frame stack.
#[test]
fn wide_cell_streams() {
    let v = json!([[Value::Array(vec![json!(0); 1_000_000])]]);
    let r = run(&v, &JsonToCsvOptions::RFC4180);
    let out = r.result.as_ref().unwrap();
    assert_eq!(out.len(), 2 * 1_000_000 + 1 + 2 + 2);
    r.linear(4).scratch(4096);
    // Refused up front when it cannot fit, after work bounded by the room.
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(100));
    r.limit(Limit::OutputLen);
    assert!(r.stats.work < 1000, "work {}", r.stats.work);
}
