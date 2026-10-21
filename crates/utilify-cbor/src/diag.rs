//! Diagnostic notation (RFC 8949 §8, §8.1): printing and parsing.
//!
//! [`Value`]'s `Display` (and [`Value::to_diagnostic`]) prints it, with
//! floats in the JavaScript number syntax of RFC 8949 Appendix A
//! (`1.0e+300`), byte strings in `h''` form, and the `_` marker of
//! indefinite-length items. [`parse`] (and `Value::from_str`) reads it back.
//!
//! ```
//! use utilify_cbor::{diag, Value};
//!
//! let v = diag::parse("[1, -2.5, h'ff', {\"a\": 1(0)}, simple(16)]")?;
//! assert_eq!(v.to_string(), "[1, -2.5, h'ff', {\"a\": 1(0)}, simple(16)]");
//! # Ok::<(), utilify_cbor::Error>(())
//! ```

use alloc::string::String;
use alloc::vec;
use core::fmt::Write;

use crate::value::Value;

pub use crate::diag_parse::{ParseOptions, parse, parse_sequence, parse_with};

enum Task<'a> {
    Item(&'a Value),
    Lit(&'static str),
}

/// Formats a float as in RFC 8949 Appendix A: JavaScript number syntax with
/// a `.0` for integral values (`1.0`, `1.0e+300`), and `NaN`, `Infinity`,
/// `-Infinity`.
pub(crate) fn float_diag(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let mut s = String::new();
    crate::numfmt::push_js_number(&mut s, f64::from_bits(f.to_bits() & !(1 << 63)));
    if !s.contains('.') {
        match s.find('e') {
            Some(i) => s.insert_str(i, ".0"),
            None => s.push_str(".0"),
        }
    }
    if f.is_sign_negative() {
        s.insert(0, '-');
    }
    s
}

pub(crate) fn write_text(out: &mut String, t: &str) {
    out.push('"');
    for c in t.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_hex(out: &mut String, b: &[u8]) {
    out.push_str("h'");
    for x in b {
        let _ = write!(out, "{x:02x}");
    }
    out.push('\'');
}

pub(crate) fn diagnostic(v: &Value) -> String {
    let mut out = String::new();
    let mut tasks = vec![Task::Item(v)];
    while let Some(t) = tasks.pop() {
        let v = match t {
            Task::Lit(s) => {
                out.push_str(s);
                continue;
            }
            Task::Item(v) => v,
        };
        match v {
            Value::Unsigned(n) => {
                let _ = write!(out, "{n}");
            }
            Value::Negative(n) => {
                let _ = write!(out, "-{}", *n as u128 + 1);
            }
            Value::Bytes(b) => write_hex(&mut out, b),
            Value::Text(t) => write_text(&mut out, t),
            Value::IndefiniteBytes(chunks) => {
                if chunks.is_empty() {
                    out.push_str("''_");
                } else {
                    out.push_str("(_ ");
                    for (i, c) in chunks.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        write_hex(&mut out, c);
                    }
                    out.push(')');
                }
            }
            Value::IndefiniteText(chunks) => {
                if chunks.is_empty() {
                    out.push_str("\"\"_");
                } else {
                    out.push_str("(_ ");
                    for (i, c) in chunks.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        write_text(&mut out, c);
                    }
                    out.push(')');
                }
            }
            Value::Array(a) | Value::IndefiniteArray(a) => {
                out.push_str(if matches!(v, Value::IndefiniteArray(_)) {
                    "[_ "
                } else {
                    "["
                });
                tasks.push(Task::Lit("]"));
                for (i, item) in a.iter().enumerate().rev() {
                    tasks.push(Task::Item(item));
                    if i > 0 {
                        tasks.push(Task::Lit(", "));
                    }
                }
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                out.push_str(if matches!(v, Value::IndefiniteMap(_)) {
                    "{_ "
                } else {
                    "{"
                });
                tasks.push(Task::Lit("}"));
                for (i, (k, val)) in m.iter().enumerate().rev() {
                    tasks.push(Task::Item(val));
                    tasks.push(Task::Lit(": "));
                    tasks.push(Task::Item(k));
                    if i > 0 {
                        tasks.push(Task::Lit(", "));
                    }
                }
            }
            Value::Tag(t) => {
                let _ = write!(out, "{}(", t.number);
                tasks.push(Task::Lit(")"));
                tasks.push(Task::Item(&t.content));
            }
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Null => out.push_str("null"),
            Value::Undefined => out.push_str("undefined"),
            Value::Simple(s) => {
                let _ = write!(out, "simple({})", s.get());
            }
            Value::Float(f) => out.push_str(&float_diag(*f)),
        }
    }
    out
}
