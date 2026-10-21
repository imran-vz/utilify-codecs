//! Writing [`utilify_js_json::Value`] (the JSON data model with UTF-16
//! strings and ordered objects) through the [`Emitter`].
//!
//! The walk is iterative, so values nested far beyond the depth limit
//! (with `max_depth(usize::MAX)`) never grow the call stack.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use utilify_js_json::{JsString, Object, Value};

use crate::emitter::Emitter;
use crate::error::Result;
use crate::event::{Collection, Event, Scalar, ScalarValue};
use crate::options::{KeyOrder, Options};

type Entries<'a> = alloc::vec::IntoIter<(&'a JsString, &'a Value)>;

enum Walk<'a> {
    Seq(core::slice::Iter<'a, Value>),
    Map(Entries<'a>, Option<&'a Value>),
}

fn entries<'a>(o: &'a Object, order: KeyOrder) -> Entries<'a> {
    let v: Vec<_> = match order {
        KeyOrder::EcmaScript => o.iter().collect(),
        _ => o.iter_insertion_order().collect(),
    };
    v.into_iter()
}

fn visit<'a, W: fmt::Write>(
    e: &mut Emitter<W>,
    v: &'a Value,
    stack: &mut Vec<Walk<'a>>,
) -> Result<()> {
    match v {
        Value::Null => e.emit(Scalar::null()),
        Value::Bool(b) => e.emit(Scalar::bool(*b)),
        Value::Number(n) => e.emit(Scalar::new(ScalarValue::Number(*n))),
        Value::String(s) => e.emit(Scalar::new(ScalarValue::Utf16(s.as_code_units()))),
        Value::Array(a) => {
            e.emit(Event::SequenceStart(Collection::new()))?;
            stack.push(Walk::Seq(a.iter()));
            Ok(())
        }
        Value::Object(o) => {
            e.emit(Event::MappingStart(Collection::new()))?;
            let order = e.options().key_order;
            stack.push(Walk::Map(entries(o, order), None));
            Ok(())
        }
    }
}

/// Emits `value` as the next node of `e`.
pub(crate) fn emit_value<W: fmt::Write>(e: &mut Emitter<W>, value: &Value) -> Result<()> {
    let mut stack = Vec::new();
    visit(e, value, &mut stack)?;
    while let Some(top) = stack.last_mut() {
        match top {
            Walk::Seq(items) => match items.next() {
                Some(v) => visit(e, v, &mut stack)?,
                None => {
                    stack.pop();
                    e.emit(Event::SequenceEnd)?;
                }
            },
            Walk::Map(members, pending) => {
                if let Some(v) = pending.take() {
                    visit(e, v, &mut stack)?;
                } else if let Some((k, v)) = members.next() {
                    *pending = Some(v);
                    e.emit(Scalar::new(ScalarValue::Utf16(k.as_code_units())))?;
                } else {
                    stack.pop();
                    e.emit(Event::MappingEnd)?;
                }
            }
        }
    }
    Ok(())
}

/// Writes `value` as a YAML document with the default options
/// ([`Options::YAML_1_2`]). The result ends with a line break.
///
/// ```
/// use utilify_js_json::parse;
/// use utilify_yaml_emit::to_yaml;
///
/// let v = parse(r#"{"name": "x", "on": "yes", "list": [1, "2"]}"#).unwrap();
/// assert_eq!(to_yaml(&v).unwrap(), "name: x\non: yes\nlist:\n  - 1\n  - '2'\n");
/// ```
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub fn to_yaml(value: &Value) -> Result<String> {
    to_yaml_with(value, &Options::YAML_1_2)
}

/// Writes `value` as a YAML document with the given options.
///
/// ```
/// use utilify_js_json::parse;
/// use utilify_yaml_emit::{to_yaml_with, Options};
///
/// let v = parse(r#"{"on": "yes"}"#).unwrap();
/// assert_eq!(to_yaml_with(&v, &Options::YAML_1_1_SAFE).unwrap(), "'on': 'yes'\n");
/// ```
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub fn to_yaml_with(value: &Value, options: &Options) -> Result<String> {
    let mut out = String::new();
    to_yaml_into(&mut out, value, options)?;
    Ok(out)
}

/// Appends `value` as a YAML document to `out`. On error `out` is left as it
/// was.
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub fn to_yaml_into(out: &mut String, value: &Value, options: &Options) -> Result<()> {
    let start = out.len();
    let r = {
        // Object keys are unique strings already: no need to keep them.
        let mut e = Emitter::with_options(&mut *out, options.unique_keys(false));
        emit_value(&mut e, value).and_then(|()| e.finish().map(drop))
    };
    if r.is_err() {
        out.truncate(start);
    }
    r
}
