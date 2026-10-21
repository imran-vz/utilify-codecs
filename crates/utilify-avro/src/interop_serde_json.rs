//! Interoperation with [`serde_json`] (feature `serde_json`), through the
//! specification's JSON encoding (§ JSON Encoding).
//!
//! `serde_json::Value` drops, clones and prints recursively, so the values
//! this module builds nest at most [`SERDE_JSON_MAX_DEPTH`] levels, and the
//! values it reads are walked with an explicit stack (any depth).

use serde_json::{Map as JsonMap, Number, Value};

use crate::datum::Datum;
use crate::error::{Error, SchemaError};
use crate::json::{Budget, Ctx, JsonOptions, Start, double_shortest, float_shortest};
use crate::json_read::{JsonReadOptions, from_json_tree};
use crate::jsontext::{JObject, JStr, Json};
use crate::prelude::*;
use crate::schema::{Schema, SchemaOptions, Type, TypeId};

/// The deepest `serde_json::Value` [`datum_to_json_value`] builds (arrays
/// and objects; a union value is an object): 128 levels, `serde_json`'s
/// own parsing limit, since its values drop recursively.
pub const SERDE_JSON_MAX_DEPTH: usize = 128;

const VALUE: usize = core::mem::size_of::<Value>();
const STRING: usize = core::mem::size_of::<String>();

enum Frame<'a> {
    Array {
        items: TypeId,
        iter: core::slice::Iter<'a, Datum>,
        out: Vec<Value>,
    },
    Record {
        iter: core::iter::Zip<
            core::slice::Iter<'a, crate::schema::Field>,
            core::slice::Iter<'a, Datum>,
        >,
        out: JsonMap<String, Value>,
        key: Option<&'a str>,
    },
    Map {
        values: TypeId,
        iter: core::slice::Iter<'a, (String, Datum)>,
        out: JsonMap<String, Value>,
        key: Option<&'a str>,
    },
    Wrap {
        key: String,
    },
}

fn bytes_text(b: &[u8]) -> String {
    b.iter().map(|&x| char::from(x)).collect()
}

/// A scalar of its type, with the bytes of its string payload.
fn scalar(t: &Type, d: &Datum) -> Option<(Value, usize)> {
    Some(match (t, d) {
        (Type::Null, Datum::Null) => (Value::Null, 0),
        (Type::Boolean, Datum::Boolean(b)) => (Value::Bool(*b), 0),
        (Type::Int, Datum::Int(n)) => (Value::from(*n), 0),
        (Type::Long, Datum::Long(n)) => (Value::from(*n), 0),
        (Type::Float, Datum::Float(f)) => (
            float_shortest(*f)
                .and_then(|s| s.parse::<f64>().ok())
                .and_then(Number::from_f64)
                .map_or(Value::Null, Value::Number),
            0,
        ),
        (Type::Double, Datum::Double(f)) => (
            double_shortest(*f)
                .and_then(|_| Number::from_f64(*f))
                .map_or(Value::Null, Value::Number),
            0,
        ),
        (Type::Bytes, Datum::Bytes(b)) => {
            let s = bytes_text(b);
            let n = s.len();
            (Value::String(s), n)
        }
        (Type::Fixed(f), Datum::Fixed(b)) if b.len() == f.size => {
            let s = bytes_text(b);
            let n = s.len();
            (Value::String(s), n)
        }
        (Type::String, Datum::String(s)) => (Value::String(s.clone()), s.len()),
        (Type::Enum(e), Datum::Enum(i)) => match e.symbols.get(*i as usize) {
            Some(s) => (Value::String(s.clone()), s.len()),
            None => (Value::Null, 0),
        },
        _ => return None,
    })
}

/// The bytes of a string payload `d` renders as, charged before it is built.
fn payload_len(t: &Type, d: &Datum) -> usize {
    match (t, d) {
        (Type::Bytes, Datum::Bytes(b)) | (Type::Fixed(_), Datum::Fixed(b)) => {
            b.iter().map(|&x| char::from(x).len_utf8()).sum()
        }
        (Type::String, Datum::String(s)) => s.len(),
        (Type::Enum(e), Datum::Enum(i)) => e.symbols.get(*i as usize).map_or(0, String::len),
        _ => 0,
    }
}

/// Renders a [`Datum`] of type `ty` as a [`serde_json::Value`] in the JSON
/// encoding (unions as `{"branch": value}`, bytes as code points, longs
/// exact; NaN and infinities as `null`; a datum that does not match the
/// schema renders as `null` where it differs).
///
/// # Cost
///
/// `options.max_output_len` (`indent` is ignored) bounds the estimated
/// storage, charged before each part is built:
/// `size_of::<serde_json::Value>()` per value (a union value renders as one
/// object, or as its `null`), the bytes of every string, and
/// `size_of::<String>() + size_of::<Value>()` plus the key's bytes for
/// every object member (each map entry counts, also when its key repeats).
/// Going over is [`Error::OutputLimitExceeded`]. Values nested deeper than
/// [`SERDE_JSON_MAX_DEPTH`] are [`Error::DepthLimitExceeded`]. No
/// recursion; time linear in the charged storage.
pub fn datum_to_json_value(
    schema: &Schema,
    ty: TypeId,
    datum: &Datum,
    options: &JsonOptions,
) -> Result<Value, Error> {
    let cx = Ctx { schema };
    let mut budget = Budget {
        used: 0,
        limit: options.max_output_len,
    };
    let member = |k: &str| STRING + VALUE + k.len();
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut next: Option<(TypeId, &Datum)> = Some((ty, datum));
    loop {
        let mut done: Option<Value> = None;
        if let Some((t, d)) = next.take() {
            let tt = schema.get(t);
            budget.take(VALUE + payload_len(tt, d))?;
            let start = match scalar(tt, d) {
                Some((v, _)) => {
                    done = Some(v);
                    None
                }
                None => Some(cx.start(t, d)),
            };
            let frame = match start {
                None => None,
                Some(Start::Leaf) => {
                    done = Some(Value::Null);
                    None
                }
                Some(Start::Array { items, iter }) => Some(Frame::Array {
                    items,
                    iter,
                    out: Vec::new(),
                }),
                Some(Start::Record { iter }) => Some(Frame::Record {
                    iter,
                    out: JsonMap::new(),
                    key: None,
                }),
                Some(Start::Map { values, entries }) => Some(Frame::Map {
                    values,
                    iter: entries.iter(),
                    out: JsonMap::new(),
                    key: None,
                }),
                Some(Start::Wrap { key, ty, inner }) => {
                    // Measured and charged before the name is built.
                    let n: usize = key.chars().map(char::len_utf8).sum();
                    budget.take(STRING + VALUE + n)?;
                    let k: String = key.chars().collect();
                    next = Some((ty, inner));
                    Some(Frame::Wrap { key: k })
                }
            };
            if let Some(f) = frame {
                if stack.len() >= SERDE_JSON_MAX_DEPTH {
                    return Err(Error::DepthLimitExceeded {
                        offset: 0,
                        block: None,
                    });
                }
                stack.push(f);
            }
            if next.is_some() {
                continue;
            }
        }
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(done.unwrap_or(Value::Null));
            };
            if let Some(v) = done.take() {
                match top {
                    Frame::Array { out, .. } => out.push(v),
                    Frame::Record { out, key, .. } | Frame::Map { out, key, .. } => {
                        if let Some(k) = key.take() {
                            out.insert(k.to_owned(), v);
                        }
                    }
                    Frame::Wrap { key } => {
                        let mut o = JsonMap::new();
                        o.insert(core::mem::take(key), v);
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
                        done = Some(Value::Array(core::mem::take(out)));
                        stack.pop();
                    }
                },
                Frame::Record { iter, out, key } => match iter.next() {
                    Some((f, d)) => {
                        budget.take(member(&f.name))?;
                        *key = Some(f.name.as_str());
                        next = Some((f.ty, d));
                        break;
                    }
                    None => {
                        done = Some(Value::Object(core::mem::take(out)));
                        stack.pop();
                    }
                },
                Frame::Map {
                    values,
                    iter,
                    out,
                    key,
                } => match iter.next() {
                    Some((k, d)) => {
                        budget.take(member(k))?;
                        *key = Some(k.as_str());
                        next = Some((*values, d));
                        break;
                    }
                    None => {
                        done = Some(Value::Object(core::mem::take(out)));
                        stack.pop();
                    }
                },
                Frame::Wrap { .. } => break,
            }
        }
    }
}

/// The crate's JSON tree of a `serde_json::Value`, built with an explicit
/// stack (the value is only borrowed).
fn tree(v: &Value) -> Json {
    enum F<'a> {
        Arr(core::slice::Iter<'a, Value>, Vec<Json>),
        Obj(serde_json::map::Iter<'a>, JObject, Option<JStr>),
    }
    let mut stack: Vec<F<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        let mut done = None;
        if let Some(v) = next.take() {
            match v {
                Value::Null => done = Some(Json::Null),
                Value::Bool(b) => done = Some(Json::Bool(*b)),
                Value::Number(n) => done = Some(Json::Number(n.to_string().into())),
                Value::String(s) => {
                    done = Some(Json::String(JStr {
                        s: s.clone(),
                        lossy: false,
                    }))
                }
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
                        *key = Some(JStr {
                            s: k.clone(),
                            lossy: false,
                        });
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

/// Reads a [`Datum`] of type `ty` from a [`serde_json::Value`] in the JSON
/// encoding (see [`from_json_with`](crate::from_json_with) for the rules
/// and options).
///
/// # Cost
///
/// The value is walked with an explicit stack into the crate's JSON tree
/// (linear in it, any depth), then converted as in
/// [`from_json_with`](crate::from_json_with), within `options.max_depth`.
/// Error positions are 0 (there is no text).
pub fn datum_from_json_value(
    schema: &Schema,
    ty: TypeId,
    value: &Value,
    options: &JsonReadOptions,
) -> Result<Datum, Error> {
    from_json_tree(schema, ty, &tree(value), options)
}

impl Schema {
    /// Builds a schema from a [`serde_json::Value`] (feature `serde_json`).
    /// Its compact text becomes [`Schema::text`].
    ///
    /// # Cost
    ///
    /// The value is walked with an explicit stack (any depth; the schema
    /// depth limit applies to the result), then as
    /// [`Schema::parse_with`].
    pub fn from_serde_json(value: &Value, options: &SchemaOptions) -> Result<Schema, SchemaError> {
        Schema::build(&tree(value), None, options)
    }
}
