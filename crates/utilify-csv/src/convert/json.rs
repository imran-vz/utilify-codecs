//! CSV ⇄ JSON over [`serde_json::Value`].
//!
//! Strings are written as they are, numbers as `serde_json` prints them
//! (its `Display` for [`serde_json::Number`]), booleans as `true` /
//! `false`, `null` as an empty field, and containers in cells as compact
//! JSON text (what [`serde_json::to_string`] gives, produced without
//! recursion). Object keys are visited in the map's order: sorted, or
//! insertion order when `serde_json`'s `preserve_order` feature is on.
//!
//! The options and limits are shared with `js` (over `utilify_js_json::Value`,
//! JavaScript semantics, with the `utilify-js-json` feature).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};

use serde_json::{Map, Value};

use super::tree::{Kind, Maybe, Tree};
use super::{
    CsvToJsonOptions, FlattenOptions, JsonToCsvOptions, Shape, csv_records, flatten_tree,
    json_to_csv_rows, not_tabular,
};
use crate::error::Result;
use crate::stats;

impl<'a> Tree<'a> for &'a Value {
    type Unit = u8;

    fn kind(self) -> Kind {
        match self {
            Value::Object(o) => Kind::Object(o.len()),
            Value::Array(a) => Kind::Array(a.len()),
            _ => Kind::Scalar,
        }
    }

    fn entries(self) -> impl Iterator<Item = (&'a [u8], &'a Value)> + 'a {
        let o = match self {
            Value::Object(o) => Some(o.iter()),
            _ => None,
        };
        Maybe(o).map(|(k, v)| {
            stats::work(1);
            (k.as_bytes(), v)
        })
    }

    fn items(self) -> impl Iterator<Item = &'a Value> + 'a {
        match self {
            Value::Array(a) => a.as_slice(),
            _ => &[],
        }
        .iter()
    }

    fn cell_len(self, cap: usize) -> Option<usize> {
        let n = match self {
            Value::Null => 0,
            Value::Bool(b) => 4 + usize::from(!b),
            Value::Number(n) => {
                let mut c = Count(0);
                let _ = write!(c, "{n}");
                c.0
            }
            Value::String(s) => s.len(),
            Value::Array(_) | Value::Object(_) => {
                let mut out = Measure { n: 0, cap };
                return stringify(self, &mut out).then_some(out.n);
            }
        };
        (n <= cap).then_some(n)
    }

    fn emit_cell(self, f: &mut dyn FnMut(&str) -> bool) {
        match self {
            Value::Null => {}
            Value::Bool(b) => {
                f(if *b { "true" } else { "false" });
            }
            Value::Number(n) => {
                let mut out = Forward { f, stopped: false };
                let _ = write!(out, "{n}");
            }
            Value::String(s) => {
                f(s);
            }
            Value::Array(_) | Value::Object(_) => {
                stringify(self, &mut Forward { f, stopped: false });
            }
        }
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Counts the bytes written through it.
struct Count(usize);

impl fmt::Write for Count {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0 += s.len();
        Ok(())
    }
}

/// Where compact JSON text goes.
trait Out {
    /// Takes a piece; false to stop.
    fn put(&mut self, s: &str) -> bool;
    /// Whether at least `n` more bytes can be taken (false stops early).
    fn fits(&self, n: usize) -> bool;
}

/// Measures, up to a cap.
struct Measure {
    n: usize,
    cap: usize,
}

impl Out for Measure {
    fn put(&mut self, s: &str) -> bool {
        self.n = self.n.saturating_add(s.len());
        self.n <= self.cap
    }
    fn fits(&self, n: usize) -> bool {
        self.n.saturating_add(n) <= self.cap
    }
}

/// Passes pieces on.
struct Forward<'f> {
    f: &'f mut dyn FnMut(&str) -> bool,
    stopped: bool,
}

impl Out for Forward<'_> {
    fn put(&mut self, s: &str) -> bool {
        if !self.stopped && !(self.f)(s) {
            self.stopped = true;
        }
        !self.stopped
    }
    fn fits(&self, _: usize) -> bool {
        !self.stopped
    }
}

impl fmt::Write for Forward<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.put(s) { Ok(()) } else { Err(fmt::Error) }
    }
}

/// A number's text into an `Out`.
struct NumOut<'o, O: ?Sized>(&'o mut O, bool);

impl<O: Out + ?Sized> fmt::Write for NumOut<'_, O> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.0.put(s) {
            Ok(())
        } else {
            self.1 = false;
            Err(fmt::Error)
        }
    }
}

/// A string as JSON text, escaped as `serde_json` escapes it: `"`, `\`,
/// the short escapes `\b \f \n \r \t`, and `\u00XX` for other controls.
/// False if `out` stopped.
fn quoted<O: Out + ?Sized>(s: &str, out: &mut O) -> bool {
    // The escaped string is at least its length plus the quotes.
    if !out.fits(s.len().saturating_add(2)) {
        return false;
    }
    stats::work(s.len());
    if !out.put("\"") {
        return false;
    }
    let bytes = s.as_bytes();
    let mut run = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc: &str = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x08 => "\\b",
            0x0C => "\\f",
            0..0x20 => "",
            _ => continue,
        };
        if run < i && !out.put(&s[run..i]) {
            return false;
        }
        run = i + 1;
        let ok = if esc.is_empty() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let u = [
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[usize::from(b >> 4)],
                HEX[usize::from(b & 0xF)],
            ];
            out.put(core::str::from_utf8(&u).unwrap_or("\\u0000"))
        } else {
            out.put(esc)
        };
        if !ok {
            return false;
        }
    }
    if run < bytes.len() && !out.put(&s[run..]) {
        return false;
    }
    out.put("\"")
}

/// Compact JSON text of `v`, with one frame per open container. False if
/// `out` stopped. Time O(min(text, where `out` stops)).
fn stringify<O: Out + ?Sized>(v: &Value, out: &mut O) -> bool {
    enum Frame<'a> {
        Array(core::slice::Iter<'a, Value>, bool),
        Object(serde_json::map::Iter<'a>, bool),
    }
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            stats::work(1);
            let ok = match v {
                Value::Null => out.put("null"),
                Value::Bool(true) => out.put("true"),
                Value::Bool(false) => out.put("false"),
                Value::Number(n) => {
                    let mut w = NumOut(out, true);
                    let _ = write!(w, "{n}");
                    w.1
                }
                Value::String(s) => quoted(s, out),
                Value::Array(a) if a.is_empty() => out.put("[]"),
                Value::Object(o) if o.is_empty() => out.put("{}"),
                Value::Array(a) => {
                    stack.push(Frame::Array(a.iter(), true));
                    out.put("[")
                }
                Value::Object(o) => {
                    stack.push(Frame::Object(o.iter(), true));
                    out.put("{")
                }
            };
            if !ok {
                return false;
            }
            stats::peak(
                stats::Kind::Field,
                stack.capacity() * core::mem::size_of::<Frame<'_>>(),
            );
        }
        let Some(top) = stack.last_mut() else {
            return true;
        };
        let (item, first, close) = match top {
            Frame::Array(it, first) => (it.next().map(|v| (None, v)), first, "]"),
            Frame::Object(it, first) => (it.next().map(|(k, v)| (Some(k), v)), first, "}"),
        };
        match item {
            Some((key, v)) => {
                if !*first && !out.put(",") {
                    return false;
                }
                *first = false;
                if let Some(k) = key {
                    if !quoted(k, out) || !out.put(":") {
                        return false;
                    }
                }
                next = Some(v);
            }
            None => {
                stack.pop();
                if !out.put(close) {
                    return false;
                }
            }
        }
    }
}

/// Converts CSV text to JSON: an array of arrays of strings, or (with
/// [`Shape::Objects`]) an array of objects keyed by the header record.
///
/// With [`Shape::Objects`] and a flexible reader, a record shorter than the
/// header leaves out the missing keys, and fields beyond the header are
/// dropped; a repeated header (with
/// [`duplicate_headers`](CsvToJsonOptions::duplicate_headers)) keeps the
/// last column's value.
///
/// # Cost
///
/// Time O(n + d log d + T) for `n` bytes of CSV and `d` reader delimiters.
/// `T` is the text charged to the budget: every string value plus, with
/// [`Shape::Objects`], the key it is stored under (overwritten duplicate
/// columns included), at most
/// [`max_text_len`](CsvToJsonOptions::max_text_len) and checked before each
/// record's JSON is built. Memory: the result, plus one record buffer
/// (bounded by [`ReadOptions::max_record_len`](crate::ReadOptions::max_record_len)).
/// Besides its text, each field costs one [`Value`] (32 bytes, more with
/// `preserve_order`) and a map entry, so the result is
/// O(n + `max_text_len`).
///
/// ```
/// use utilify_csv::{CsvToJsonOptions, Shape, json::csv_to_json};
///
/// let v = csv_to_json("id,name\r\n1,Ada\r\n", &CsvToJsonOptions::new(Shape::Objects))?;
/// assert_eq!(v, serde_json::json!([{"id": "1", "name": "Ada"}]));
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn csv_to_json(text: &str, opts: &CsvToJsonOptions) -> Result<Value> {
    let mut out = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    csv_records(text, opts, |is_header, record| {
        if is_header {
            keys = record.iter().map(String::from).collect();
            return Ok(());
        }
        out.push(match opts.shape {
            Shape::Arrays => Value::Array(record.iter().map(Value::from).collect()),
            Shape::Objects => {
                let mut obj = Map::new();
                for (key, field) in keys.iter().zip(record.iter()) {
                    obj.insert(key.clone(), Value::from(field));
                }
                Value::Object(obj)
            }
        });
        Ok(())
    })?;
    Ok(Value::Array(out))
}

/// Converts JSON to CSV text.
///
/// * An array of objects: each object is flattened into dotted keys; the
///   header is every key in order of first appearance, and a record leaves
///   a key it lacks empty. Each object's keys are visited in
///   `serde_json::Map` order: sorted by default, insertion order with
///   serde_json's `preserve_order` feature (which Cargo unifies across the
///   build, so another dependency may enable it).
/// * An object: one header and one record.
/// * An array of arrays and scalars: each array is a record (nested
///   containers are written as compact JSON text), each scalar a one-field
///   record.
///
/// Anything else (a scalar at the top, or objects mixed with other rows)
/// is [`ErrorKind::NotTabular`](crate::ErrorKind::NotTabular). A control
/// character in a cell with the strict writer is
/// [`ErrorKind::InvalidOutputCharacter`](crate::ErrorKind::InvalidOutputCharacter).
///
/// # Cost
///
/// As for `js::json_to_csv`: time O(N·(1 + min(D, H)) + output) and
/// extra memory O(min(N, H)) trie nodes, one 8-byte slot per column and
/// one frame per open container, with `N` the JSON text length, `D` the
/// flattening delimiter's length and `H` = `max_header_len`. Every limit
/// is checked before the work or memory it guards: the depth before a
/// container is entered, a path's length before each key extends it, a
/// new column before it is stored, and each cell's exact length (counted
/// only up to the room left) before it is written. No path and no cell is
/// built outside the output.
///
/// ```
/// use utilify_csv::{JsonToCsvOptions, json::json_to_csv};
///
/// let v = serde_json::json!([{"a": 1, "b": {"c": "x,y"}}, {"a": 2, "d": null}]);
/// assert_eq!(json_to_csv(&v, &JsonToCsvOptions::RFC4180)?, "a,b.c,d\r\n1,\"x,y\",\r\n2,,\r\n");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn json_to_csv(value: &Value, opts: &JsonToCsvOptions) -> Result<String> {
    match value {
        Value::Object(_) => json_to_csv_rows(core::slice::from_ref(value), true, opts),
        Value::Array(rows) if rows.iter().any(Value::is_object) => {
            if let Some(i) = rows.iter().position(|r| !r.is_object()) {
                return Err(not_tabular(
                    alloc::format!("/{i}"),
                    "an object, like the other rows",
                    type_name(&rows[i]),
                ));
            }
            json_to_csv_rows(rows.as_slice(), true, opts)
        }
        Value::Array(rows) => json_to_csv_rows(rows.as_slice(), false, opts),
        other => Err(not_tabular(
            String::new(),
            "an array or an object",
            type_name(other),
        )),
    }
}

/// Flattens nested objects and arrays into one map whose keys are the
/// paths joined with the delimiter. The top level is always flattened (an
/// empty object or array gives an empty map); a value that is not an
/// object or array gives one entry with the key `""`. A path that occurs
/// twice keeps the later value.
///
/// # Cost
///
/// As for `js::flatten`: time O(N·(1 + min(D, K)) + result), memory the
/// path trie (O(min(N, K)) nodes, borrowing the keys) and one frame per
/// open container, with `K` = [`max_keys_len`](FlattenOptions::max_keys_len),
/// checked before each key is built. Values kept whole are cloned without
/// recursion, and refused ([`ErrorKind::DepthLimit`](crate::ErrorKind::DepthLimit))
/// if nested deeper than [`max_value_depth`](FlattenOptions::max_value_depth)
/// (128 by default), all checked before any is copied, since
/// `serde_json::Value` drops recursively.
///
/// ```
/// use utilify_csv::{FlattenOptions, json::flatten};
///
/// let v = serde_json::json!({"a": {"b": 1, "c": [true, {}]}});
/// let flat = flatten(&v, &FlattenOptions::DEFAULT)?;
/// assert_eq!(serde_json::Value::Object(flat), serde_json::json!({"a.b": 1, "a.c.0": true, "a.c.1": {}}));
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn flatten(value: &Value, opts: &FlattenOptions) -> Result<Map<String, Value>> {
    let flat = flatten_tree(value, opts)?;
    // Every kept value is checked before any is copied, so a refusal
    // never drops a deep copy. Kept values are at most `max_value_depth`
    // deep, which the result's (recursive) drop handles on a small stack.
    for (_, v) in &flat {
        if depth(v, opts.max_value_depth) > opts.max_value_depth {
            return Err(crate::Error::new(crate::ErrorKind::DepthLimit {
                limit: opts.max_value_depth,
            }));
        }
    }
    let mut out = Map::new();
    for (key, v) in flat {
        let key = match String::from_utf8(key) {
            Ok(k) => k,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        };
        // Keys are distinct, so nothing is replaced.
        out.insert(key, clone_value(v));
    }
    Ok(out)
}

/// The nesting depth of `v` (a scalar is 0), without recursion, or a
/// value above `cap` once it is known to exceed it. Time O(size of `v`).
fn depth(v: &Value, cap: usize) -> usize {
    let mut max = 0;
    let mut stack = alloc::vec![(v, 0usize)];
    while let Some((v, d)) = stack.pop() {
        if d > cap {
            return d;
        }
        match v {
            Value::Array(a) => stack.extend(a.iter().map(|c| (c, d + 1))),
            Value::Object(o) => stack.extend(o.values().map(|c| (c, d + 1))),
            _ => {}
        }
        max = max.max(match v {
            Value::Array(_) | Value::Object(_) => d + 1,
            _ => d,
        });
    }
    max
}

/// Clones a value with an explicit stack: `serde_json::Value::clone`
/// recurses, and a value kept whole (`keep_arrays`, `max_levels`) may be
/// nested arbitrarily deep. Memory: one frame per open container.
fn clone_value(v: &Value) -> Value {
    enum Frame<'a> {
        Array(core::slice::Iter<'a, Value>, Vec<Value>),
        Object(
            serde_json::map::Iter<'a>,
            Map<String, Value>,
            Option<String>,
        ),
    }
    fn open(v: &Value) -> Result<Frame<'_>, Value> {
        match v {
            Value::Array(a) => Ok(Frame::Array(
                a.iter(),
                Vec::with_capacity(a.len().min(1024)),
            )),
            Value::Object(o) => Ok(Frame::Object(o.iter(), Map::new(), None)),
            scalar => Err(scalar.clone()),
        }
    }
    let mut stack = match open(v) {
        Ok(frame) => alloc::vec![frame],
        Err(scalar) => return scalar,
    };
    loop {
        let Some(top) = stack.last_mut() else {
            return Value::Null;
        };
        let next = match top {
            Frame::Array(it, _) => it.next(),
            Frame::Object(it, _, key) => it.next().map(|(k, v)| {
                *key = Some(k.clone());
                v
            }),
        };
        let done = match next {
            Some(child) => match open(child) {
                Ok(frame) => {
                    stack.push(frame);
                    continue;
                }
                Err(scalar) => scalar,
            },
            None => match stack.pop() {
                Some(Frame::Array(_, items)) => Value::Array(items),
                Some(Frame::Object(_, map, _)) => Value::Object(map),
                None => return Value::Null,
            },
        };
        // `done` is a finished child of the frame now on top (or the root).
        match stack.last_mut() {
            None => return done,
            Some(Frame::Array(_, items)) => items.push(done),
            Some(Frame::Object(_, map, key)) => {
                if let Some(k) = key.take() {
                    map.insert(k, done);
                }
            }
        }
    }
}
