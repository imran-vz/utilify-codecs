//! The text of a JSON value in a CSV cell, measured and produced in pieces.
//!
//! A cell holds strings as they are (a lone surrogate becomes U+FFFD),
//! numbers as JavaScript prints them, booleans as `true`/`false`, `null` as
//! nothing, and containers as their `JSON.stringify` text (ECMA-262
//! §25.5.2). [`cell_len`] gives the exact length without building anything
//! and stops at a cap; [`emit_cell`] produces the text in small pieces, so
//! the writer can check, measure and write a field without holding a copy
//! of it.

use alloc::vec::Vec;

use utilify_js_json::{JsString, Object, Value, number_to_string};

use super::js::entries;
use super::tree::Unit;
use crate::stats;

/// The exact length in bytes of the cell text of `v`, or `None` if it is
/// more than `cap`. Time O(min(length, cap)) and memory O(nesting depth),
/// at most `cap + 1` frames: every open container has already counted its
/// opening bracket. Key order does not change the length, so objects are
/// read in insertion order, with no ordering scratch.
pub(crate) fn cell_len(v: &Value, cap: usize) -> Option<usize> {
    let n = match v {
        Value::Null => 0,
        Value::Bool(b) => 4 + usize::from(!b),
        Value::Number(n) => number_to_string(*n).len(),
        Value::String(s) => {
            let units = s.as_code_units();
            // Every code unit is at least one byte.
            if units.len() > cap {
                return None;
            }
            stats::work(units.len());
            <u16 as Unit>::utf8_extend(None, units)
        }
        Value::Array(_) | Value::Object(_) => return json_len(v, cap),
    };
    (n <= cap).then_some(n)
}

/// The length of `JSON.stringify` of a JavaScript string: quotes, short
/// escapes, `\uXXXX` for other controls and lone surrogates (ECMA-262
/// §25.5.2.3 QuoteJSONString), or `None` if more than `cap`.
fn quoted_len(units: &[u16], cap: usize) -> Option<usize> {
    if units.len().saturating_add(2) > cap {
        return None;
    }
    stats::work(units.len());
    let mut n = 2usize;
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        n += match u {
            0x08 | 0x09 | 0x0A | 0x0C | 0x0D | 0x22 | 0x5C => 2,
            0..0x20 => 6,
            0x20..0x80 => 1,
            0x80..0x800 => 2,
            0xD800..0xDC00
                if units
                    .get(i + 1)
                    .is_some_and(|n| (0xDC00..0xE000).contains(n)) =>
            {
                i += 1;
                4
            }
            0xD800..0xE000 => 6,
            _ => 3,
        };
        i += 1;
    }
    (n <= cap).then_some(n)
}

/// The length of `stringify(v)` for a container, or `None` if more than
/// `cap`.
fn json_len(v: &Value, cap: usize) -> Option<usize> {
    enum Frame<'a, I> {
        Array(core::slice::Iter<'a, Value>, bool),
        Object(I, bool),
    }
    fn object_frame<'a>(
        o: &'a Object,
    ) -> Frame<'a, impl Iterator<Item = (&'a JsString, &'a Value)> + 'a> {
        Frame::Object(o.iter_insertion_order(), true)
    }
    let mut n = 0usize;
    let mut stack = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            stats::work(1);
            let len = match v {
                Value::Null => 4,
                Value::Bool(b) => 4 + usize::from(!b),
                // JSON.stringify writes non-finite numbers as null.
                Value::Number(x) if !x.is_finite() => 4,
                Value::Number(x) => number_to_string(*x).len(),
                Value::String(s) => quoted_len(s.as_code_units(), cap - n)?,
                Value::Array(a) if a.is_empty() => 2,
                Value::Object(o) if o.is_empty() => 2,
                Value::Array(a) => {
                    stack.push(Frame::Array(a.iter(), true));
                    1
                }
                Value::Object(o) => {
                    stack.push(object_frame(o));
                    1
                }
            };
            n = n.saturating_add(len);
            if n > cap {
                return None;
            }
            stats::peak(
                stats::Kind::Field,
                stack.capacity() * core::mem::size_of::<Frame<'_, ()>>().max(48),
            );
        }
        let Some(top) = stack.last_mut() else {
            return Some(n);
        };
        let (item, first) = match top {
            Frame::Array(it, first) => (it.next().map(|v| (None, v)), first),
            Frame::Object(it, first) => (it.next().map(|(k, v)| (Some(k), v)), first),
        };
        match item {
            Some((key, v)) => {
                let mut len = usize::from(!*first);
                *first = false;
                if let Some(k) = key {
                    len += quoted_len(k.as_code_units(), cap - n)? + 1;
                }
                n = n.saturating_add(len);
                if n > cap {
                    return None;
                }
                next = Some(v);
            }
            None => {
                stack.pop();
                n += 1;
                if n > cap {
                    return None;
                }
            }
        }
    }
}

/// Collects small pieces into a stack buffer and passes them on, so `f`
/// is called about once per 256 bytes.
struct Pieces<'f> {
    buf: [u8; 256],
    len: usize,
    f: &'f mut dyn FnMut(&str) -> bool,
    stopped: bool,
}

impl Pieces<'_> {
    fn flush(&mut self) {
        if self.len > 0 && !self.stopped {
            // Only whole characters are ever buffered.
            let s = core::str::from_utf8(&self.buf[..self.len]).unwrap_or("");
            self.stopped = !(self.f)(s);
        }
        self.len = 0;
    }

    fn push_str(&mut self, s: &str) {
        if s.len() > self.buf.len() - self.len {
            self.flush();
            if s.len() > self.buf.len() {
                if !self.stopped {
                    self.stopped = !(self.f)(s);
                }
                return;
            }
        }
        self.buf[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
    }

    fn push(&mut self, c: char) {
        let mut b = [0u8; 4];
        self.push_str(c.encode_utf8(&mut b));
    }

    fn number(&mut self, n: f64) {
        self.push_str(&number_to_string(n));
    }

    /// Code units with lone surrogates as U+FFFD.
    fn lossy(&mut self, units: &[u16]) {
        for c in char::decode_utf16(units.iter().copied()) {
            if self.stopped {
                return;
            }
            self.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }

    /// QuoteJSONString (ECMA-262 §25.5.2.3).
    fn quoted(&mut self, units: &[u16]) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        self.push('"');
        let mut i = 0;
        while i < units.len() && !self.stopped {
            let u = units[i];
            match u {
                0x08 => self.push_str("\\b"),
                0x09 => self.push_str("\\t"),
                0x0A => self.push_str("\\n"),
                0x0C => self.push_str("\\f"),
                0x0D => self.push_str("\\r"),
                0x22 => self.push_str("\\\""),
                0x5C => self.push_str("\\\\"),
                0xD800..0xDC00
                    if units
                        .get(i + 1)
                        .is_some_and(|n| (0xDC00..0xE000).contains(n)) =>
                {
                    let c = char::decode_utf16([u, units[i + 1]])
                        .next()
                        .and_then(Result::ok)
                        .unwrap_or(char::REPLACEMENT_CHARACTER);
                    self.push(c);
                    i += 1;
                }
                0..0x20 | 0xD800..0xE000 => {
                    let b = [
                        b'\\',
                        b'u',
                        HEX[usize::from(u >> 12)],
                        HEX[usize::from((u >> 8) & 0xF)],
                        HEX[usize::from((u >> 4) & 0xF)],
                        HEX[usize::from(u & 0xF)],
                    ];
                    self.push_str(core::str::from_utf8(&b).unwrap_or("\\ufffd"));
                }
                _ => self.push(char::from_u32(u32::from(u)).unwrap_or(char::REPLACEMENT_CHARACTER)),
            }
            i += 1;
        }
        self.push('"');
    }

    fn scalar_json(&mut self, v: &Value) {
        match v {
            Value::Null => self.push_str("null"),
            Value::Bool(true) => self.push_str("true"),
            Value::Bool(false) => self.push_str("false"),
            // JSON.stringify writes non-finite numbers as null.
            Value::Number(n) if !n.is_finite() => self.push_str("null"),
            Value::Number(n) => self.number(*n),
            Value::String(s) => self.quoted(s.as_code_units()),
            Value::Array(_) => self.push_str("[]"),
            Value::Object(_) => self.push_str("{}"),
        }
    }
}

/// Calls `f` with the cell text of `v` in pieces, stopping as soon as `f`
/// returns false. Objects are written in ECMAScript property order
/// ([`entries`]); memory is one frame per open container plus that
/// order's scratch. Callers measure the text with [`cell_len`] first.
pub(crate) fn emit_cell(v: &Value, f: &mut dyn FnMut(&str) -> bool) {
    let mut p = Pieces {
        buf: [0; 256],
        len: 0,
        f,
        stopped: false,
    };
    match v {
        Value::Null => {}
        Value::Bool(b) => p.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => p.number(*n),
        Value::String(s) => p.lossy(s.as_code_units()),
        Value::Array(_) | Value::Object(_) => emit_json(v, &mut p),
    }
    p.flush();
}

fn emit_json(v: &Value, p: &mut Pieces<'_>) {
    enum Frame<'a, I> {
        Array(core::slice::Iter<'a, Value>, bool),
        Object(super::js::Entries<'a, I>, bool),
    }
    fn object_frame<'a>(
        o: &'a Object,
    ) -> Frame<'a, impl Iterator<Item = (&'a JsString, &'a Value)> + 'a> {
        Frame::Object(entries(o), true)
    }
    let mut stack = Vec::new();
    let mut next = Some(v);
    while !p.stopped {
        if let Some(v) = next.take() {
            match v {
                Value::Array(a) if !a.is_empty() => {
                    p.push('[');
                    stack.push(Frame::Array(a.iter(), true));
                }
                Value::Object(o) if !o.is_empty() => {
                    p.push('{');
                    stack.push(object_frame(o));
                }
                scalar => p.scalar_json(scalar),
            }
        }
        let Some(top) = stack.last_mut() else {
            return;
        };
        let (item, first, close) = match top {
            Frame::Array(it, first) => (it.next().map(|v| (None, v)), first, ']'),
            Frame::Object(it, first) => (it.next().map(|(k, v)| (Some(k), v)), first, '}'),
        };
        match item {
            Some((key, v)) => {
                if !*first {
                    p.push(',');
                }
                *first = false;
                if let Some(k) = key {
                    p.quoted(k.as_code_units());
                    p.push(':');
                }
                next = Some(v);
            }
            None => {
                stack.pop();
                p.push(close);
            }
        }
    }
}
