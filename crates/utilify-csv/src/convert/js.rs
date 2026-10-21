//! CSV ⇄ JSON over [`utilify_js_json::Value`], with JavaScript semantics:
//! strings are UTF-16 (a lone surrogate becomes U+FFFD in CSV), numbers
//! are written as JavaScript prints them (ECMA-262 §7.1.17 ToString),
//! containers in cells as `JSON.stringify` text (ECMA-262 §25.5.2), and
//! object keys are visited in ECMAScript property order (ECMA-262
//! §10.1.11.1: array-index keys ascending, then the others in insertion
//! order).
//!
//! The functions mirror `json` (over `serde_json::Value`, with the
//! `serde_json` feature); the options and limits are shared.

use alloc::string::String;
use alloc::vec::Vec;

use utilify_js_json::{Array, JsString, Object, Value, array_index};

use super::tree::{Kind, Maybe, Tree};
use super::{
    CsvToJsonOptions, FlattenOptions, JsonToCsvOptions, Shape, csv_records, flatten_tree,
    json_to_csv_rows, not_tabular,
};
use crate::error::Result;
use crate::stats;

/// An object's entries in ECMAScript property order (ECMA-262 §10.1.11.1:
/// array-index keys ascending, then the other keys in insertion order),
/// like [`Object::iter`] but with scratch only for array-index keys that
/// are not already in ascending insertion order (none for the common
/// cases: no index keys, or index keys inserted in order).
pub(crate) struct Entries<'a, I> {
    indexed: Indexed<'a, I>,
    named: I,
    #[cfg(test)]
    scratch: usize,
}

enum Indexed<'a, I> {
    /// Yield the index keys of this insertion-order pass (they ascend).
    InPlace(I),
    Sorted(alloc::vec::IntoIter<(u32, &'a JsString, &'a Value)>),
    Done,
}

fn is_index(k: &JsString) -> bool {
    array_index(k.as_code_units()).is_some()
}

impl<'a, I: Iterator<Item = (&'a JsString, &'a Value)>> Iterator for Entries<'a, I> {
    type Item = (&'a JsString, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        stats::work(1);
        loop {
            match &mut self.indexed {
                Indexed::InPlace(it) => match it.next() {
                    Some((k, v)) if is_index(k) => return Some((k, v)),
                    Some(_) => {}
                    None => self.indexed = Indexed::Done,
                },
                Indexed::Sorted(it) => match it.next() {
                    Some((_, k, v)) => return Some((k, v)),
                    None => self.indexed = Indexed::Done,
                },
                Indexed::Done => break,
            }
        }
        self.named.by_ref().find(|(k, _)| !is_index(k))
    }
}

#[cfg(test)]
impl<I> Drop for Entries<'_, I> {
    fn drop(&mut self) {
        stats::release(stats::Kind::Order, self.scratch);
    }
}

/// [`Entries`] of `o`. Time O(len); scratch 24 bytes per array-index key
/// only when those keys were inserted out of order. Callers bound `len`
/// first (`Paths::enter_object`).
pub(crate) fn entries<'a>(
    o: &'a Object,
) -> Entries<'a, impl Iterator<Item = (&'a JsString, &'a Value)> + 'a> {
    let mut count = 0usize;
    let mut ascending = true;
    let mut last: Option<u32> = None;
    for (k, _) in o.iter_insertion_order() {
        if let Some(i) = array_index(k.as_code_units()) {
            count += 1;
            ascending &= last.is_none_or(|l| l < i);
            last = Some(i);
        }
    }
    stats::work(o.len());
    let (indexed, scratch) = if count == 0 {
        (Indexed::Done, 0)
    } else if ascending {
        (Indexed::InPlace(o.iter_insertion_order()), 0)
    } else {
        let mut keys: Vec<(u32, &JsString, &Value)> = Vec::with_capacity(count);
        keys.extend(
            o.iter_insertion_order()
                .filter_map(|(k, v)| array_index(k.as_code_units()).map(|i| (i, k, v))),
        );
        keys.sort_unstable_by_key(|&(i, _, _)| i);
        let scratch = keys.capacity() * core::mem::size_of::<(u32, &JsString, &Value)>();
        stats::acquire(stats::Kind::Order, scratch);
        stats::work(count);
        (Indexed::Sorted(keys.into_iter()), scratch)
    };
    #[cfg(not(test))]
    let _ = scratch;
    Entries {
        indexed,
        named: o.iter_insertion_order(),
        #[cfg(test)]
        scratch,
    }
}

impl<'a> Tree<'a> for &'a Value {
    type Unit = u16;

    fn kind(self) -> Kind {
        match self {
            Value::Object(o) => Kind::Object(o.len()),
            Value::Array(a) => Kind::Array(a.len()),
            _ => Kind::Scalar,
        }
    }

    fn entries(self) -> impl Iterator<Item = (&'a [u16], &'a Value)> + 'a {
        let o = match self {
            Value::Object(o) => Some(entries(o)),
            _ => None,
        };
        Maybe(o).map(|(k, v)| (k.as_code_units(), v))
    }

    fn items(self) -> impl Iterator<Item = &'a Value> + 'a {
        match self {
            Value::Array(a) => a.as_slice(),
            _ => &[],
        }
        .iter()
    }

    fn cell_len(self, cap: usize) -> Option<usize> {
        super::js_cell::cell_len(self, cap)
    }

    fn emit_cell(self, f: &mut dyn FnMut(&str) -> bool) {
        super::js_cell::emit_cell(self, f);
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

/// Converts CSV text to JSON: an array of arrays of strings, or (with
/// [`Shape::Objects`]) an array of objects keyed by the header record.
///
/// With [`Shape::Objects`] and a flexible reader, a record shorter than the
/// header leaves out the missing keys, and fields beyond the header are
/// dropped. Object keys follow ECMAScript order (integer-like keys first).
///
/// # Cost
///
/// Time O(n + d log d + T) for `n` bytes of CSV and `d` reader delimiters
/// (prepared once, with O(d) scratch). `T` is the text charged to the
/// budget: every string value plus, with [`Shape::Objects`], the key it is
/// stored under, *including* the fields of a repeated header (with
/// [`duplicate_headers`](CsvToJsonOptions::duplicate_headers)) that a later
/// column overwrites; it is at most
/// [`max_text_len`](CsvToJsonOptions::max_text_len). Every record copies
/// the header's keys, so `T` can be far larger than `n` (35 KB of CSV can
/// ask for 32 MiB of keys), and the budget is what bounds it. Memory: the
/// result, plus one record buffer (bounded by
/// [`ReadOptions::max_record_len`](crate::ReadOptions::max_record_len)).
/// Records become JSON as they are read, and the result's text is at most
/// `max_text_len` bytes of UTF-8, checked before each record's JSON is
/// built; it is stored as UTF-16 (2 bytes per code unit, so up to twice
/// the budget). Besides the text, each field costs one [`Value`] (80
/// bytes) and each record an array or object, and every field takes at
/// least one byte of CSV, so the result is O(n + `max_text_len`).
///
/// ```
/// use utilify_csv::{CsvToJsonOptions, Shape, js::csv_to_json};
///
/// let v = csv_to_json("a,b\r\n1,2\r\n", &CsvToJsonOptions::new(Shape::Arrays))?;
/// assert_eq!(v.to_string(), r#"[["a","b"],["1","2"]]"#);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
pub fn csv_to_json(text: &str, opts: &CsvToJsonOptions) -> Result<Value> {
    let mut out = Array::new();
    let mut keys: Vec<JsString> = Vec::new();
    csv_records(text, opts, |is_header, record| {
        if is_header {
            keys = record.iter().map(JsString::from).collect();
            return Ok(());
        }
        out.push(match opts.shape {
            Shape::Arrays => Value::Array(record.iter().map(Value::from).collect()),
            Shape::Objects => {
                let mut obj = Object::with_capacity(keys.len().min(record.len()));
                for (key, field) in keys.iter().zip(record.iter()) {
                    obj.insert(key.clone(), field);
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
///   a key it lacks empty.
/// * An object: one header and one record.
/// * An array of arrays and scalars: each array is a record (nested
///   containers are written as JSON text), each scalar a one-field record.
///
/// Cells hold strings as they are, numbers as JavaScript prints them,
/// booleans as `true`/`false`, `null` as an empty field, and containers as
/// their `JSON.stringify` text. Anything else (a scalar at the top, or
/// objects mixed with other rows) is
/// [`ErrorKind::NotTabular`](crate::ErrorKind::NotTabular). A control
/// character in a cell with the strict writer is
/// [`ErrorKind::InvalidOutputCharacter`](crate::ErrorKind::InvalidOutputCharacter).
///
/// # Cost
///
/// Time and extra memory are O(input size + configured limits). With `N`
/// the length of the value's JSON text, `D` the flattening delimiter's
/// length and `H` = `max_header_len`:
///
/// * **Time** O(N·(1 + min(D, H)) + output), the output being at most
///   `max_output_len` bytes.
/// * **Memory**, besides the input and the output (at most
///   `max_output_len` bytes, whose capacity may reach twice that): the
///   column trie, O(min(N, H)) nodes of about 64 bytes; the delimiter,
///   copied once (2 bytes per code unit) when a path first needs it and
///   only if such a path fits `H`; one value slot (8 bytes) per column, at
///   most `max_columns`; one walk frame per open container, at most the
///   depth limit; and, for an object whose array-index keys were inserted
///   out of order, 24 bytes per such key while it is iterated (O(N) at
///   worst). No field is held anywhere but in the output: each cell and
///   header field is checked, measured and written in pieces.
///
/// Each limit is enforced before the work or allocation it guards: the
/// depth limit before a container is entered; an object with more keys
/// than `max_header_len + 1` before its keys are ordered; a path's length
/// against `max_header_len` before each key extends it (column names are
/// interned in a trie whose edges borrow the object keys, so extending a
/// path costs O(key length) and no path is ever built as a string); a new
/// column against `max_columns`, `max_cells` and `max_header_len` before
/// it is stored; and every cell's exact length against the room left in
/// `max_output_len` before it is written.
///
/// ```
/// use utilify_csv::{JsonToCsvOptions, js::json_to_csv};
/// use utilify_js_json::parse;
///
/// let v = parse(r#"[{"a": 1, "b": {"c": "x,y"}}, {"a": 2, "d": null}]"#)?;
/// assert_eq!(json_to_csv(&v, &JsonToCsvOptions::RFC4180)?, "a,b.c,d\r\n1,\"x,y\",\r\n2,,\r\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn json_to_csv(value: &Value, opts: &JsonToCsvOptions) -> Result<String> {
    match value {
        Value::Object(_) => json_to_csv_rows(core::slice::from_ref(value), true, opts),
        Value::Array(rows) if rows.iter().any(|r| matches!(r, Value::Object(_))) => {
            if let Some(i) = rows.iter().position(|r| !matches!(r, Value::Object(_))) {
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

/// Flattens nested objects and arrays into one object whose keys are the
/// paths joined with the delimiter. The top level is always flattened (an
/// empty object or array gives an empty object); a value that is not an
/// object or array gives one entry with the key `""`.
///
/// # Cost
///
/// Time and extra memory are O(input size + configured limits). Paths are
/// interned in the same trie as [`json_to_csv`]'s columns: extending a
/// path costs O(key length) however long the prefix it shares, and a path
/// that occurs several times is one entry. Each distinct key is then built
/// once, and only its winning value is cloned. With `N` the length of the
/// value's JSON text, `D` the delimiter's length and `K` = `max_keys_len`,
/// time is O(N·(1 + min(D, K)) + result) and the memory is the trie
/// (O(min(N, K)) nodes), one walk frame per open container, the ordering
/// scratch described for [`json_to_csv`], and the result: keys of at most
/// [`max_keys_len`](FlattenOptions::max_keys_len) bytes and values
/// totalling at most the input.
///
/// ```
/// use utilify_csv::{FlattenOptions, js::flatten};
/// use utilify_js_json::{parse, stringify, Value};
///
/// let v = parse(r#"{"a": {"b": 1, "c": [true, {}]}, "": {"x": null}}"#)?;
/// let flat = flatten(&v, &FlattenOptions::DEFAULT)?;
/// assert_eq!(stringify(&Value::Object(flat)), r#"{"a.b":1,"a.c.0":true,"a.c.1":{},".x":null}"#);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn flatten(value: &Value, opts: &FlattenOptions) -> Result<Object> {
    let flat = flatten_tree(value, opts)?;
    let mut out = Object::with_capacity(flat.len());
    for (key, v) in flat {
        out.insert(JsString::from(key), v.clone());
    }
    Ok(out)
}
