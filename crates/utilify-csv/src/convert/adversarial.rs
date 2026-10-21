//! Adversarial inputs for JSON → CSV: every probe from review rounds 1–3.
//!
//! The guarantee under test: time and extra memory are O(input size +
//! configured limits), and each limit is enforced before the allocation or
//! work it guards. Wall-clock bounds are generous (debug builds, slow CI),
//! so each test also checks two deterministic counters kept by
//! [`crate::stats`]: `work` (entries visited, code units hashed, compared
//! or measured) against the JSON text length, and the peak scratch memory
//! of each kind (walk frames, ordering scratch, the column trie, the row
//! slots, a materialised field), the output excluded. A quadratic path
//! shows up in `work` long before it shows up in time.
#![allow(clippy::unwrap_used, clippy::panic)] // test code

#[allow(unused_imports)]
use std::{boxed::Box, format, string::String, string::ToString, vec, vec::Vec};

use std::time::{Duration, Instant};

use utilify_js_json::{Array, Object, Value, stringify};

use crate::js::json_to_csv;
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
    let input = stringify(v).len();
    stats::reset();
    let start = Instant::now();
    let result = json_to_csv(v, opts);
    let elapsed = start.elapsed();
    let stats = stats::take();
    assert!(elapsed < TIME, "took {elapsed:?}");
    Run {
        result,
        stats,
        input,
    }
}

impl Run {
    /// Work at most `per_byte` × input + a constant.
    fn linear(&self, per_byte: usize) -> &Self {
        let bound = per_byte * self.input + 4096;
        assert!(
            self.stats.work <= bound,
            "work {} > {bound} (input {})",
            self.stats.work,
            self.input
        );
        self
    }

    /// Peak extra memory (output excluded) at most `bytes`.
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
            other => panic!(
                "expected {limit:?}, got {:?}",
                other.as_ref().map(String::len)
            ),
        }
    }
}

/// B0 = 1, Bn = {"": B(n-1), ".": B(n-1)}: 2^n leaves whose flattened
/// paths collapse to n + 1 distinct names.
fn branch(depth: usize) -> Value {
    if depth == 0 {
        return Value::Number(1.0);
    }
    let mut o = Object::new();
    o.insert("", branch(depth - 1));
    o.insert(".", branch(depth - 1));
    Value::Object(o)
}

fn one(key: impl Into<utilify_js_json::JsString>, v: Value) -> Value {
    let mut o = Object::new();
    o.insert(key, v);
    Value::Object(o)
}

fn cell(v: Value) -> Value {
    Value::Array(vec![Value::Array(vec![v].into())].into())
}

/// Round 3, finding 1 (HIGH): colliding paths under a 512 KiB key used to
/// re-hash the whole prefix per leaf (14 s, 16 MB for B19). Each step
/// now costs O(key length) in the trie.
#[test]
fn r3_1_collisions_under_a_long_prefix() {
    let n = 15;
    let v = one("a".repeat(512 << 10), branch(n));
    let opts = JsonToCsvOptions::RFC4180
        .header(false)
        .max_columns(n + 1)
        .max_cells(n + 1)
        .max_output_len(2 * n + 3);
    let r = run(&v, &opts);
    assert_eq!(r.result.as_ref().unwrap().len(), 2 * n + 3);
    // The trie holds one borrowed edge for the long key: no copy of it.
    r.linear(4).scratch(64 << 10);
    assert!(r.stats.peak_of(Kind::Trie) < 16 << 10);

    // With the header the names are built once each (16 × 512 KiB),
    // within the default header budget.
    let r = run(&v, &JsonToCsvOptions::RFC4180);
    let out = r.result.as_ref().unwrap();
    assert_eq!(out.lines().count(), 2);
    r.linear(40);

    // The same tree under a short key, deeper.
    let v = one("r", branch(17));
    let r = run(
        &v,
        &opts
            .clone()
            .max_columns(18)
            .max_cells(18)
            .max_output_len(64),
    );
    assert!(r.result.is_ok());
    r.linear(4).scratch(64 << 10);
}

/// Round 3, finding 2: the cell-length check queued every child (8 MB for
/// a million nulls) before failing. It now walks with one frame per open
/// container and stops at the budget.
#[test]
fn r3_2_wide_array_cell() {
    let v = cell(Value::Array(vec![Value::Null; 1_000_000].into()));
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(1));
    r.limit(Limit::OutputLen).linear(0).scratch(1024);
    assert!(r.stats.work < 16);
    // Within the limit it is written, with exact length accounting.
    let r = run(&v, &JsonToCsvOptions::RFC4180);
    // [null,…] is 5 000 001 bytes, quoted (it has commas), then CRLF.
    assert_eq!(r.result.as_ref().unwrap().len(), 5_000_001 + 2 + 2);
    r.linear(4);
}

/// Round 3, finding 3: numbers were estimated at one byte, so 524 288
/// copies of a 25-byte number were stringified (27 MB) before the 1 MiB
/// limit was found; header names were converted before their check.
#[test]
fn r3_3_exact_lengths_before_materialising() {
    let n = 524_288;
    let v = cell(Value::Array(
        vec![Value::Number(-1.0000000000000002e-6); n].into(),
    ));
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(2 * n));
    r.limit(Limit::OutputLen).linear(1).scratch(4096);
    // Exactly at the boundary: the quoted JSON text plus CRLF.
    let num = utilify_js_json::number_to_string(-1.0000000000000002e-6).len();
    assert_eq!(num, 25);
    let text_len = n * num + (n - 1) + 2;
    let csv_len = text_len + 2 + 2;
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(csv_len));
    assert_eq!(r.result.as_ref().unwrap().len(), csv_len);
    assert_eq!(
        run(&v, &JsonToCsvOptions::RFC4180.max_output_len(csv_len - 1)).result,
        Err(Error::limit(Limit::OutputLen, csv_len - 1))
    );

    // A 4 MiB column name with a 10-byte output budget: refused from its
    // known length, never converted.
    let v = Value::Array(vec![one("é".repeat(2 << 20), Value::Null)].into());
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(10));
    r.limit(Limit::OutputLen).linear(2);
    assert_eq!(r.stats.peak_of(Kind::Field), 0);
}

/// Round 3, finding 4: a 16 MiB key was copied (64 MiB) before the header
/// limit. The prospective path length is now checked before the key is
/// walked.
#[test]
fn r3_4_long_key_refused_before_copying() {
    let v = one("a".repeat(16 << 20), Value::from(1));
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_header_len(1));
    r.limit(Limit::HeaderLen).scratch(1024);
    assert!(r.stats.work < 16);
    // Nested under a prefix: still refused on arrival.
    let v = one("p", v);
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_header_len(100));
    r.limit(Limit::HeaderLen).scratch(1024);
    assert!(r.stats.work < 16);
}

/// Round 3, finding 5: `Object::iter` sorted a million index keys (16 MB)
/// before the depth check. The depth and size checks now come first, and
/// the ordering scratch exists only for index keys out of order.
#[test]
fn r3_5_property_order_scratch() {
    let n = 1_000_000;
    let mut o = Object::new();
    for i in (0..n).rev() {
        o.insert(i.to_string(), 1.0);
    }
    let v = Value::Object(o);
    let r = run(
        &v,
        &JsonToCsvOptions::RFC4180.flatten(FlattenOptions::DEFAULT.depth_limit(0)),
    );
    assert_eq!(
        r.result,
        Err(Error::new(ErrorKind::DepthLimit { limit: 0 }))
    );
    r.scratch(0);
    assert_eq!(r.stats.work, 0);
    // An object with more keys than the header budget allows names.
    let r = run(
        &v,
        &JsonToCsvOptions::RFC4180
            .max_columns(0)
            .max_output_len(0)
            .max_header_len(0),
    );
    r.limit(Limit::HeaderLen).scratch(0);
    // Within the limits: 24 bytes per out-of-order index key, O(input).
    let r = run(
        &v,
        &JsonToCsvOptions::RFC4180
            .max_columns(usize::MAX)
            .max_cells(usize::MAX),
    );
    assert!(r.result.is_ok());
    r.linear(16);
    assert!(r.stats.peak_of(Kind::Order) <= 2 * 24 * n);

    // Index keys inserted in order need no scratch at all.
    let mut o = Object::new();
    for i in 0..n {
        o.insert(i.to_string(), 1.0);
    }
    o.insert("x", 1.0);
    let r = run(
        &Value::Object(o),
        &JsonToCsvOptions::RFC4180
            .max_columns(usize::MAX)
            .max_cells(usize::MAX),
    );
    assert!(r.result.unwrap().starts_with("0,1,2,"));
    assert_eq!(r.stats.peak_of(Kind::Order), 0);
}

fn sparse(n: usize) -> Value {
    let mut rows = Array::new();
    for i in 0..n {
        rows.push(one(format!("k{i}"), Value::from(1)));
    }
    Value::Array(rows)
}

/// Round 1: n objects with one distinct key each make an n × n table; the
/// cell limit stops it as columns are found, after O(limit) work.
#[test]
fn r1_sparse_objects() {
    let r = run(&sparse(2000), &JsonToCsvOptions::RFC4180);
    assert_eq!(r.result.as_ref().unwrap().len(), 4_014_891);
    let r = run(
        &sparse(200_000),
        &JsonToCsvOptions::RFC4180.max_columns(usize::MAX),
    );
    r.limit(Limit::Cells);
    // 2^24 / 200 001 = 83 columns found before the refusal.
    assert!(r.stats.work < 10_000, "work {}", r.stats.work);
    r.scratch(64 << 10);
}

/// A chain of 1023 "a" keys ending in 20 000 leaves (round 2, finding 1):
/// ~41 MB of flattened names from ~140 KB of JSON.
fn chain() -> Value {
    let mut leaf = Object::new();
    for i in 0..20_000 {
        leaf.insert(format!("k{i}"), 1.0);
    }
    let mut v = Value::Object(leaf);
    for _ in 0..1023 {
        v = one("a", v);
    }
    v
}

/// Round 2, finding 1: long shared prefixes with many leaves.
#[test]
fn r2_shared_prefix_many_leaves() {
    let v = chain();
    let rows = Value::Array(vec![v.clone()].into());
    let r = run(&rows, &JsonToCsvOptions::RFC4180.max_columns(1));
    r.limit(Limit::Columns).linear(8).scratch(1 << 20);
    let r = run(&rows, &JsonToCsvOptions::RFC4180);
    r.limit(Limit::HeaderLen).linear(8).scratch(4 << 20);
    let r = run(&rows, &JsonToCsvOptions::RFC4180.max_header_len(100));
    r.limit(Limit::HeaderLen);
    assert!(r.stats.work < 1000);
    // The top-level object form, with every limit tiny.
    let r = run(
        &v,
        &JsonToCsvOptions::RFC4180
            .max_columns(1)
            .max_cells(0)
            .max_output_len(1),
    );
    assert!(r.result.is_err());
    r.linear(8).scratch(1 << 20);
    // Without the header-length limit the walk itself stays linear even
    // though the names total 41 MB: they are never built (header off).
    let r = run(
        &rows,
        &JsonToCsvOptions::RFC4180
            .header(false)
            .max_columns(usize::MAX)
            .max_header_len(usize::MAX)
            .max_output_len(1 << 20),
    );
    assert!(r.result.is_ok());
    r.linear(8).scratch(4 << 20);
}

/// Round 2, finding 2: a 16 MiB string of quotes (32 MiB escaped) with a
/// one-byte budget is refused without being copied.
#[test]
fn r2_long_cell_refused_up_front() {
    let v = Value::Array(vec![Value::from("\"".repeat(16 << 20))].into());
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(1));
    r.limit(Limit::OutputLen).scratch(0);
    assert_eq!(r.stats.work, 0);
    // Inside a container cell too.
    let v = cell(Value::Array(
        vec![Value::from("\"".repeat(16 << 20))].into(),
    ));
    let r = run(&v, &JsonToCsvOptions::RFC4180.max_output_len(100));
    r.limit(Limit::OutputLen).scratch(1024);
    assert!(r.stats.work < 16);
}

/// Work grows linearly: doubling the input doubles the work (a quadratic
/// path would quadruple it).
#[test]
fn work_scales_linearly() {
    let family = |n: usize| -> Value {
        // A long key over a collision tree over sparse, deep rows.
        let mut rows = Array::new();
        for i in 0..n {
            let mut v = one(format!("k{}", i % 7), branch(3));
            for _ in 0..(i % 13) {
                v = one(".", v);
            }
            rows.push(one("x".repeat(n), v));
        }
        Value::Array(rows)
    };
    let opts = JsonToCsvOptions::RFC4180
        .header(false)
        .max_header_len(usize::MAX);
    let a = run(&family(500), &opts);
    let b = run(&family(1000), &opts);
    assert!(a.result.is_ok() && b.result.is_ok());
    let (wa, wb) = (a.stats.work as f64, b.stats.work as f64);
    let (ia, ib) = (a.input as f64, b.input as f64);
    assert!(
        wb / wa < 1.3 * ib / ia,
        "work {wa} -> {wb}, input {ia} -> {ib}"
    );
    a.linear(8);
    b.linear(8);
}

/// Deep nesting: one frame per level, and the depth limit is checked
/// before a frame is made.
#[test]
fn deep_nesting_frames() {
    let mut v = Value::from(1);
    for _ in 0..5000 {
        v = one("a", v);
    }
    let rows = Value::Array(vec![v].into());
    let r = run(
        &rows,
        &JsonToCsvOptions::RFC4180.flatten(FlattenOptions::DEFAULT.depth_limit(100)),
    );
    assert_eq!(
        r.result,
        Err(Error::new(ErrorKind::DepthLimit { limit: 100 }))
    );
    assert!(r.stats.peak_of(Kind::Frames) <= 2 * 100 * 64);
    let r = run(
        &rows,
        &JsonToCsvOptions::RFC4180.flatten(FlattenOptions::DEFAULT.depth_limit(usize::MAX)),
    );
    assert!(r.result.is_ok());
    r.linear(8);
}

/// Round 4, finding 1: CSV → JSON objects repeat the header's keys in
/// every record; a 64 KiB header with 2 048 empty records (70 KB of CSV)
/// would hold 128 MiB of keys. The text budget refuses it before the
/// records past the budget are built, and holds exactly at its boundary.
#[test]
fn r4_1_csv_header_repeated_per_record() {
    use crate::js::csv_to_json;
    use crate::{CsvToJsonOptions, Shape};
    let text = "a".repeat(65_536) + &"\r\n".repeat(2048);
    let start = Instant::now();
    assert_eq!(
        csv_to_json(&text, &CsvToJsonOptions::new(Shape::Objects)),
        Err(Error::limit(Limit::TextLen, 64 << 20))
    );
    assert!(start.elapsed() < TIME);
    // A small budget fails on the first record, before any object exists.
    assert_eq!(
        csv_to_json(
            &text,
            &CsvToJsonOptions::new(Shape::Objects).max_text_len(65_535)
        ),
        Err(Error::limit(Limit::TextLen, 65_535))
    );
    // Exactly at the boundary: keys + values of every record.
    let text = "id,name\r\n1,Ada\r\n22,\r\n";
    let exact = (2 + 1 + 4 + 3) + (2 + 2 + 4);
    for shape in [Shape::Objects, Shape::Arrays] {
        let need = if shape == Shape::Objects {
            exact
        } else {
            2 + 4 + 1 + 3 + 2
        };
        let opts = CsvToJsonOptions::new(shape);
        assert!(csv_to_json(text, &opts.clone().max_text_len(need)).is_ok());
        assert_eq!(
            csv_to_json(text, &opts.max_text_len(need - 1)),
            Err(Error::limit(Limit::TextLen, need - 1))
        );
    }
}

/// Round 4, finding 2: `flatten` built the full key of every leaf, even
/// overwritten ones: 2^12 colliding leaves under a 240 KiB key cost 2 GB
/// of allocation. It now interns paths in the trie and builds each
/// distinct key once.
#[test]
fn r4_2_flatten_collisions() {
    use crate::js::flatten;
    let k = 12;
    let v = one("a".repeat(240 << 10), branch(k));
    let input = stringify(&v).len();
    stats::reset();
    let start = Instant::now();
    let flat = flatten(&v, &FlattenOptions::DEFAULT).unwrap();
    assert!(start.elapsed() < TIME);
    let s = stats::take();
    assert_eq!(flat.len(), k + 1);
    assert!(
        s.work <= 4 * input + 4096,
        "work {} (input {input})",
        s.work
    );
    assert!(s.peak_of(Kind::Trie) < 64 << 10);
    // Doubling the tree doubles the work (no per-leaf key building).
    let w = |k: usize| {
        stats::reset();
        flatten(&one("a".repeat(1000), branch(k)), &FlattenOptions::DEFAULT).unwrap();
        stats::take().work
    };
    let (a, b) = (w(12), w(13));
    assert!(b < 3 * a, "work {a} -> {b}");
    // The key budget: (k + 1) keys of 240 KiB + up to 12 bytes each.
    let keys: usize = flat.keys().map(|k| k.len()).sum();
    assert!(flatten(&v, &FlattenOptions::DEFAULT.max_keys_len(keys)).is_ok());
    assert_eq!(
        flatten(&v, &FlattenOptions::DEFAULT.max_keys_len(keys - 1)),
        Err(Error::limit(Limit::KeysLen, keys - 1))
    );
    // A long key is refused before it is walked.
    stats::reset();
    let long = one("b".repeat((16 << 20) + 1), Value::Null);
    assert_eq!(
        flatten(&long, &FlattenOptions::DEFAULT),
        Err(Error::limit(Limit::KeysLen, 0x100_0000))
    );
    assert!(stats::take().work < 16);
}

/// Round 4, finding 3: the delimiter was copied (16 MiB → 44 MB) even when
/// no path uses it or every budget is zero; it is now copied once, on first
/// use, after checking that a path holding it fits. A large container cell
/// is streamed into the output, never copied.
#[test]
fn r4_3_delimiter_and_cell_scratch() {
    let huge = FlattenOptions::DEFAULT.delimiter("x".repeat(16 << 20));
    let opts = JsonToCsvOptions::RFC4180
        .header(false)
        .max_columns(0)
        .max_cells(0)
        .max_header_len(0)
        .max_output_len(0)
        .flatten(huge.clone());
    let r = run(&Value::Object(Object::new()), &opts);
    assert!(r.result.is_err());
    r.scratch(1024);
    // Needed but too long for the header budget: refused before copying.
    let nested = Value::Array(vec![one("a", one("b", Value::from(1)))].into());
    let r = run(
        &nested,
        &JsonToCsvOptions::RFC4180
            .flatten(huge.clone())
            .max_header_len(1 << 20),
    );
    r.limit(Limit::HeaderLen).scratch(4096);
    // Within the budget it is copied once (2 bytes per code unit).
    let r = run(
        &nested,
        &JsonToCsvOptions::RFC4180
            .flatten(huge)
            .max_header_len(17 << 20)
            .max_output_len(64 << 20),
    );
    assert!(r.result.is_ok());
    assert!(r.stats.peak_of(Kind::Trie) <= 2 * (16 << 20) + 4096);

    // A 1 000 000-key object cell (13.9 MB of JSON text) with every
    // name budget at zero: written straight into the output, so the only
    // scratch besides the output is the serializer's frame stack.
    let mut o = Object::new();
    for i in 0..1_000_000 {
        o.insert(format!("k{i}"), 0);
    }
    let v = cell(Value::Object(o));
    let r = run(
        &v,
        &JsonToCsvOptions::RFC4180
            .max_header_len(0)
            .max_columns(1)
            .max_cells(1),
    );
    let out = r.result.as_ref().unwrap();
    assert_eq!(out.len(), 13_888_895);
    r.scratch(4096);
    assert!(r.stats.peak_of(Kind::Output) < 2 * out.len());
}

/// Round 5, finding 1: every character was compared with the whole
/// delimiter list (Θ(n·d): 2.7 s for 262 144 copies of one delimiter over
/// as many bytes). The list is prepared once; each test is O(1) for ASCII
/// and O(log d) otherwise.
#[test]
fn r5_1_long_delimiter_lists() {
    use crate::ReadOptions;
    let measure = |delims: &[char], text: &str| {
        stats::reset();
        let start = Instant::now();
        let records = ReadOptions::RFC4180
            .delimiters(delims)
            .flexible(true)
            .read(text)
            .unwrap();
        assert!(start.elapsed() < TIME);
        (records, stats::take().work)
    };
    for n in [65_536, 131_072, 262_144] {
        // Repeats of one ASCII delimiter over ASCII text.
        let (r, work) = measure(&vec![';'; n], &"a".repeat(n));
        assert_eq!(r, [["a".repeat(n)]]);
        assert!(work <= 3 * n, "n {n}: work {work}");
        // n distinct non-ASCII delimiters over non-ASCII text.
        let delims: Vec<char> = (0..n as u32)
            .filter_map(|i| char::from_u32(0x1_0000 + i))
            .collect();
        let text: String = std::iter::repeat_n('é', n).collect();
        let (r, work) = measure(&delims, &text);
        assert_eq!(r.len(), 1);
        assert!(work <= n * 22 + n, "n {n}: work {work}");
        // And they still split.
        let (r, _) = measure(&delims, "x\u{10000}y\u{10005}z");
        assert_eq!(r, [["x", "y", "z"]]);
    }
}

/// Assessment finding: a 126-deep chain of 64 KiB keys with a leaf at
/// every level asks for ~0.5 GB of column names. Each path's length is
/// checked against the header budget before it is extended, and each new
/// name before it is stored, so this stops at 16 MiB of names after work
/// linear in the input, with no name ever built.
#[test]
fn chain_of_long_keys() {
    let key = "k".repeat(64 << 10);
    let mut v = Value::from(1);
    for _ in 0..126 {
        let mut o = Object::new();
        o.insert(key.as_str(), v);
        o.insert("x", 1);
        v = Value::Object(o);
    }
    let rows = Value::Array(vec![v].into());
    let r = run(&rows, &JsonToCsvOptions::RFC4180);
    r.limit(Limit::HeaderLen).linear(2).scratch(64 << 10);
    stats::reset();
    let e = crate::js::flatten(&rows, &FlattenOptions::DEFAULT).unwrap_err();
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
