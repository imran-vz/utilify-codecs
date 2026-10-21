//! Interoperation with [`utilify_js_json`] (feature `utilify-js-json`):
//! rendering a [`Datum`] as a [`utilify_js_json::Value`], and building a
//! [`Schema`] from one.

use utilify_js_json::{Array, JsString, Object, Value};

use crate::datum::Datum;
use crate::error::{Error, SchemaError};
use crate::json::{Budget, Ctx, JsonOptions, Key, Start};
use crate::jsontext::{JObject, JStr, Json};
use crate::prelude::*;
use crate::schema::{Schema, SchemaOptions, Type, TypeId};

/// UTF-16 code units of a key, without building it.
fn units(k: Key<'_>) -> usize {
    k.chars().map(char::len_utf16).sum()
}

fn to_js(k: Key<'_>) -> JsString {
    let units: Vec<u16> = k
        .chars()
        .flat_map(|c| {
            let mut b = [0u16; 2];
            c.encode_utf16(&mut b).to_vec()
        })
        .collect();
    JsString::from(units)
}

enum Frame<'a> {
    Array {
        items: TypeId,
        iter: core::slice::Iter<'a, Datum>,
        out: Array,
    },
    Record {
        iter: core::iter::Zip<
            core::slice::Iter<'a, crate::schema::Field>,
            core::slice::Iter<'a, Datum>,
        >,
        out: Object,
        key: Option<&'a str>,
    },
    Map {
        values: TypeId,
        iter: core::slice::Iter<'a, (String, Datum)>,
        out: Object,
        key: Option<&'a str>,
    },
    Wrap {
        key: Key<'a>,
    },
}

/// Renders a decoded value of type `ty` as a JSON [`Value`].
///
/// Longs become doubles here (exact up to 2^53); use [`to_json`](crate::to_json) for exact
/// text. A repeated map key keeps its first position and its last value. A
/// datum that does not match the schema renders as `null` where it differs.
///
/// # Cost
///
/// `options.max_output_len` (`indent` is ignored) bounds the estimated
/// storage of the result: `size_of::<Value>()` per value (a union value
/// renders as one object value, or as its `null`), plus
/// `size_of::<JsString>()` and 2 bytes per UTF-16 code unit for every
/// string value and every object key (each map entry counts, also when its
/// key repeats). Each part is counted before it is built, containers grow
/// as their charged items arrive (never reserved ahead), and going over is
/// [`Error::OutputLimitExceeded`]. Allocation is therefore within a small
/// constant factor of the charged storage; time is linear in it.
pub fn to_value(
    schema: &Schema,
    ty: TypeId,
    datum: &Datum,
    options: &JsonOptions,
) -> Result<Value, Error> {
    const VALUE: usize = core::mem::size_of::<Value>();
    const STRING: usize = core::mem::size_of::<JsString>();
    let cx = Ctx { schema };
    let mut budget = Budget {
        used: 0,
        limit: options.max_output_len,
    };
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut next: Option<(TypeId, &Datum)> = Some((ty, datum));
    loop {
        let mut done: Option<Value> = None;
        if let Some((t, d)) = next.take() {
            let string = leaf_string_units(schema, t, d).map_or(0, |u| STRING + 2 * u);
            budget.take(VALUE + string)?;
            let start = match cx.scalar(schema.get(t), d) {
                Some(v) => {
                    done = Some(v);
                    None
                }
                None => Some(cx.start(t, d)),
            };
            match start {
                None => {}
                Some(Start::Leaf) => done = Some(Value::Null),
                Some(Start::Array { items, iter }) => stack.push(Frame::Array {
                    items,
                    iter,
                    out: Array::new(),
                }),
                Some(Start::Record { iter }) => stack.push(Frame::Record {
                    iter,
                    out: Object::new(),
                    key: None,
                }),
                Some(Start::Map { values, entries }) => stack.push(Frame::Map {
                    values,
                    iter: entries.iter(),
                    out: Object::new(),
                    key: None,
                }),
                Some(Start::Wrap { key, ty, inner }) => {
                    // The union's own value (the object) was charged above.
                    budget.take(STRING + 2 * units(key))?;
                    stack.push(Frame::Wrap { key });
                    next = Some((ty, inner));
                    continue;
                }
            }
        }
        // Deliver `done` to the top frame, or ask the top frame for its next child.
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(done.unwrap_or(Value::Null));
            };
            if let Some(v) = done.take() {
                match top {
                    Frame::Array { out, .. } => out.push(v),
                    Frame::Record { out, key, .. } | Frame::Map { out, key, .. } => {
                        if let Some(k) = key.take() {
                            out.insert(k, v);
                        }
                    }
                    Frame::Wrap { key } => {
                        let mut o = Object::new();
                        o.insert(to_js(*key), v);
                        stack.pop();
                        done = Some(Value::Object(o));
                        continue;
                    }
                }
            }
            match top {
                Frame::Array { items, iter, out } => match iter.next() {
                    Some(d) => {
                        next = Some((*items, d));
                        break;
                    }
                    None => {
                        let v = Value::Array(core::mem::take(out));
                        stack.pop();
                        done = Some(v);
                    }
                },
                Frame::Record { iter, out, key } => match iter.next() {
                    Some((f, d)) => {
                        budget.take(
                            STRING
                                + 2 * Key::Str(&f.name)
                                    .chars()
                                    .map(char::len_utf16)
                                    .sum::<usize>(),
                        )?;
                        *key = Some(f.name.as_str());
                        next = Some((f.ty, d));
                        break;
                    }
                    None => {
                        let v = Value::Object(core::mem::take(out));
                        stack.pop();
                        done = Some(v);
                    }
                },
                Frame::Map {
                    values,
                    iter,
                    out,
                    key,
                } => match iter.next() {
                    Some((k, d)) => {
                        budget.take(STRING + 2 * k.encode_utf16().count())?;
                        *key = Some(k.as_str());
                        next = Some((*values, d));
                        break;
                    }
                    None => {
                        let v = Value::Object(core::mem::take(out));
                        stack.pop();
                        done = Some(v);
                    }
                },
                Frame::Wrap { .. } => break,
            }
        }
    }
}

/// The UTF-16 code units of the string `d` renders as, when it is a
/// string scalar of its type (union null branches included).
fn leaf_string_units(schema: &Schema, ty: TypeId, d: &Datum) -> Option<usize> {
    let mut t = schema.get(ty);
    let mut d = d;
    // A union whose null branch renders as the plain value.
    if let (Type::Union(branches), Datum::Union(i, inner)) = (t, d) {
        let bt = schema.get(*branches.get(*i as usize)?);
        if !matches!(bt, Type::Null) {
            return None;
        }
        t = bt;
        d = inner;
    }
    match (t, d) {
        (Type::String, Datum::String(s)) => Some(s.encode_utf16().count()),
        (Type::Bytes, Datum::Bytes(b)) => Some(b.len()),
        (Type::Fixed(f), Datum::Fixed(b)) if b.len() == f.size => Some(b.len()),
        (Type::Enum(e), Datum::Enum(i)) => e.symbols.get(*i as usize).map(|s| s.len()),
        _ => None,
    }
}

impl Schema {
    /// Builds a schema from an already parsed [`utilify_js_json::Value`]
    /// (feature `utilify-js-json`). The value may be nested arbitrarily deep:
    /// it is converted and checked without recursion. Numbers are the
    /// value's `f64`s (written as their shortest ECMAScript text, so
    /// integers beyond 2^53 are already rounded); [`Schema::parse`] reads
    /// the exact number text instead. Strings with lone surrogates are not
    /// valid names, symbols or `string` defaults.
    ///
    /// # Cost
    ///
    /// The conversion is linear in the value; then as
    /// [`Schema::parse_with`].
    pub fn from_value(json: &Value, options: &SchemaOptions) -> Result<Schema, SchemaError> {
        let tree = from_utilify(json);
        Schema::build(&tree, None, options)
    }
}

fn jstr(s: &JsString) -> JStr {
    match s.to_rust_string() {
        Ok(s) => JStr { s, lossy: false },
        Err(_) => JStr {
            s: s.to_string_lossy(),
            lossy: true,
        },
    }
}

fn number(n: f64) -> Json {
    if n.is_finite() {
        Json::Number(utilify_js_json::number_to_string(n).into())
    } else {
        Json::Null
    }
}

/// Converts a `utilify_js_json::Value` to the crate's JSON tree (iterative).
pub(crate) fn from_utilify(v: &Value) -> Json {
    enum F<'a> {
        Arr(core::slice::Iter<'a, Value>, Vec<Json>),
        Obj(utilify_js_json::Iter<'a>, JObject, Option<JStr>),
    }
    let mut stack: Vec<F<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        let mut done = None;
        if let Some(v) = next.take() {
            match v {
                Value::Null => done = Some(Json::Null),
                Value::Bool(b) => done = Some(Json::Bool(*b)),
                Value::Number(n) => done = Some(number(*n)),
                Value::String(s) => done = Some(Json::String(jstr(s))),
                Value::Array(a) => stack.push(F::Arr(a.iter(), Vec::new())),
                Value::Object(o) => stack.push(F::Obj(o.iter(), JObject::default(), None)),
            }
        }
        loop {
            let Some(top) = stack.last_mut() else {
                return done.unwrap_or_default();
            };
            if let Some(d) = done.take() {
                match top {
                    F::Arr(_, out) => out.push(d),
                    F::Obj(_, out, key) => {
                        if let Some(k) = key.take() {
                            out.insert(k, d, (0, 0));
                        }
                    }
                }
            }
            match top {
                F::Arr(it, out) => match it.next() {
                    Some(x) => {
                        next = Some(x);
                        break;
                    }
                    None => {
                        done = Some(Json::Array(core::mem::take(out)));
                        stack.pop();
                    }
                },
                F::Obj(it, out, key) => match it.next() {
                    Some((k, x)) => {
                        *key = Some(jstr(k));
                        next = Some(x);
                        break;
                    }
                    None => {
                        done = Some(Json::Object(core::mem::take(out)));
                        stack.pop();
                    }
                },
            }
        }
    }
}
