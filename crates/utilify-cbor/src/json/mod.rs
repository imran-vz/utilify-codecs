//! Converting between CBOR and JSON (RFC 8949 §6).
//!
//! Two JSON value types are supported, each behind a feature:
//!
//! | Feature | Functions | JSON type |
//! |---|---|---|
//! | `serde_json` | [`to_serde_json`], [`from_serde_json`] | `serde_json::Value` (integers kept exactly when they fit `i64`/`u64`) |
//! | `utilify-js-json` | [`to_js_json`], [`from_js_json`] | `utilify_js_json::Value` (ECMAScript JSON: numbers are doubles, strings UTF-16) |
//!
//! Both take the same options; the defaults follow §6.1 and §6.2.
//!
//! The conversions never recurse, so deeply nested values are safe on
//! small stacks.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::b64;
use crate::error::{Error, ErrorKind};
use crate::value::{Array, Map, TaggedValue, Value};

#[cfg(feature = "utilify-js-json")]
mod js;
#[cfg(feature = "serde_json")]
mod sj;

#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use js::{from_js_json, to_js_json};
#[cfg(feature = "serde_json")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json")))]
pub use sj::{from_serde_json, to_serde_json};

/// The ECMAScript JSON crate the `utilify-js-json` conversions use.
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
pub use utilify_js_json as js_json;

/// How map keys that do not convert to a JSON string are handled (§6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyConversion {
    /// Use the key's diagnostic notation (§8): integers become their decimal
    /// representation, as §6.1 suggests; `h'01'`, `[1, 2]` and so on for
    /// the rest.
    Diagnostic,
    /// Fail with [`ErrorKind::UnsupportedKey`].
    Reject,
}

/// What to do when two keys convert to the same JSON member name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DuplicateNames {
    /// Fail with [`ErrorKind::DuplicateJsonKey`].
    Reject,
    /// Keep the last value (in the first position), as `JSON.parse` does.
    LastWins,
}

/// An application's conversion for tags it understands (RFC 8949 §6.1
/// leaves tags other than 2, 3 and 21-23 to the converter): return
/// `Some(value)` to convert `value` (by the §6.1 rules, without applying
/// the converter again) in place of the tag, `None` for the default (which
/// converts the tag content). In a map key, a text string result is the
/// member name.
///
/// ```
/// # #[cfg(feature = "serde_json")] {
/// use utilify_cbor::json::{to_serde_json, ToJsonOptions};
/// use utilify_cbor::{decode, Map, TaggedValue, Value};
///
/// // Tag 1 (epoch seconds) as {"$epoch": n}.
/// fn epoch(t: &TaggedValue) -> Option<Value> {
///     (t.number == 1).then(|| Value::Map([("$epoch", (*t.content).clone())].into_iter().collect()))
/// }
/// let v = decode(&[0x82, 0xc1, 0x18, 0x64, 0xd8, 0x25, 0x61, 0x61])?;
/// let j = to_serde_json(&v, &ToJsonOptions::RFC8949.tag_converter(epoch))?;
/// assert_eq!(j.to_string(), r#"[{"$epoch":100},"a"]"#);
/// # }
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub type TagConverter = fn(&TaggedValue) -> Option<Value>;

/// Options for converting CBOR to JSON (§6.1).
///
/// The default follows RFC 8949 §6.1; the builder methods adjust the
/// choices §6.1 leaves to the converter.
#[derive(Clone, Debug)]
pub struct ToJsonOptions {
    keys: KeyConversion,
    duplicates: DuplicateNames,
    exact_integers: bool,
    tag_converter: Option<TagConverter>,
}

impl Default for ToJsonOptions {
    fn default() -> Self {
        ToJsonOptions::RFC8949
    }
}

impl ToJsonOptions {
    /// RFC 8949 §6.1: integers and finite floats become numbers, byte
    /// strings base64url (or the encoding a tag 21-23 asks for), bignums
    /// base64url strings (`~` first for tag 3), other tags their content,
    /// other simple values and non-finite floats `null`. Non-string keys
    /// use [`KeyConversion::Diagnostic`]; duplicate names are rejected.
    pub const RFC8949: ToJsonOptions = ToJsonOptions {
        keys: KeyConversion::Diagnostic,
        duplicates: DuplicateNames::Reject,
        exact_integers: false,
        tag_converter: None,
    };

    /// The default, [`RFC8949`](Self::RFC8949).
    pub const fn new() -> Self {
        ToJsonOptions::RFC8949
    }

    /// Non-string key handling.
    pub const fn keys(mut self, keys: KeyConversion) -> Self {
        self.keys = keys;
        self
    }

    /// Duplicate member name handling.
    pub const fn duplicate_names(mut self, d: DuplicateNames) -> Self {
        self.duplicates = d;
        self
    }

    /// Converts tags with `convert` first, in values and in map keys (see
    /// [`TagConverter`]).
    pub const fn tag_converter(mut self, convert: TagConverter) -> Self {
        self.tag_converter = Some(convert);
        self
    }

    /// Fail with [`ErrorKind::InexactInteger`] for integers the JSON number
    /// type cannot hold exactly, instead of rounding (I-JSON, RFC 7493
    /// §2.2). For `utilify-js-json` that is beyond ±2^53; for `serde_json`,
    /// below `i64::MIN`.
    pub const fn exact_integers(mut self, yes: bool) -> Self {
        self.exact_integers = yes;
        self
    }
}

/// Which JSON numbers without a fractional part become CBOR integers
/// (§6.2); the rest become floats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IntegerRange {
    /// `-2^53+1..=2^53-1`, the RFC's default.
    Safe,
    /// `-2^31..=2^31-1`.
    I32,
    /// `-2^32..=2^32-1`.
    U32,
    /// `-2^63..=2^63-1`.
    I64,
    /// `-2^64..=2^64-1`, all of CBOR's basic integers.
    U64,
    /// No integers: every number is a float.
    None,
}

/// What to do with unpaired surrogates in JSON strings (only ECMAScript
/// JSON strings, `utilify-js-json`, can hold them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoneSurrogates {
    /// Fail with [`ErrorKind::LoneSurrogate`].
    Reject,
    /// Replace each with U+FFFD, as `TextEncoder` does. Two member names
    /// of one object that become equal this way (`"\ud800"` and
    /// `"\ud801"`) fail with [`ErrorKind::DuplicateJsonKey`], since a CBOR
    /// map with duplicate keys is invalid (RFC 8949 §5.6).
    Replace,
}

/// Options for converting JSON to CBOR (§6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FromJsonOptions {
    integers: IntegerRange,
    lone_surrogates: LoneSurrogates,
}

impl Default for FromJsonOptions {
    fn default() -> Self {
        FromJsonOptions::RFC8949
    }
}

impl FromJsonOptions {
    /// §6.2 with its default integer range ([`IntegerRange::Safe`]); `-0`
    /// stays a float; lone surrogates are an error. Object members keep
    /// their order.
    pub const RFC8949: FromJsonOptions = FromJsonOptions {
        integers: IntegerRange::Safe,
        lone_surrogates: LoneSurrogates::Reject,
    };

    /// The default, [`RFC8949`](Self::RFC8949).
    pub const fn new() -> Self {
        FromJsonOptions::RFC8949
    }

    /// The integer range.
    pub const fn integers(mut self, range: IntegerRange) -> Self {
        self.integers = range;
        self
    }

    /// Lone surrogate handling.
    pub const fn lone_surrogates(mut self, l: LoneSurrogates) -> Self {
        self.lone_surrogates = l;
        self
    }
}

// ------------------------------------------------------------ CBOR → JSON

/// A JSON value type being built.
pub(crate) trait Sink {
    type Json;
    type Object;
    fn null() -> Self::Json;
    fn bool(b: bool) -> Self::Json;
    /// An integer in `-2^64..=2^64-1`.
    fn integer(v: i128, exact: bool) -> Result<Self::Json, Error>;
    /// A finite float.
    fn float(f: f64) -> Self::Json;
    fn string(s: String) -> Self::Json;
    fn array(items: Vec<Self::Json>) -> Self::Json;
    fn object(capacity: usize) -> Self::Object;
    fn contains(o: &Self::Object, key: &str) -> bool;
    /// Inserts, returning a replaced value.
    fn insert(o: &mut Self::Object, key: String, v: Self::Json) -> Option<Self::Json>;
    fn finish_object(o: Self::Object) -> Self::Json;
    /// The JSON text of a value (a converted non-string key), without
    /// recursion and independent of the JSON crate's map order options.
    fn to_text(j: &Self::Json) -> String;
    /// Drops a value without recursion (for JSON types whose `Drop`
    /// recurses).
    fn dismantle(j: Self::Json) {
        drop(j);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hint {
    Base64Url,
    Base64,
    Base16,
}

enum Frame<'a, S: Sink> {
    Array {
        items: core::slice::Iter<'a, Value>,
        out: Vec<S::Json>,
    },
    Map {
        entries: core::slice::Iter<'a, (Value, Value)>,
        out: S::Object,
        key: Option<String>,
    },
    /// Restores the encoding hint when a tag 21-23 ends.
    Hint(Hint),
}

fn bytes_to_string(b: &[u8], hint: Hint) -> String {
    match hint {
        Hint::Base64Url => b64::encode(b, true, false),
        Hint::Base64 => b64::encode(b, false, true),
        Hint::Base16 => b64::encode_hex_upper(b),
    }
}

/// Converts a CBOR value to JSON (§6.1). `convert` says whether the tag
/// converter applies (not to its own output).
pub(crate) fn to_json<S: Sink>(
    value: &Value,
    opts: &ToJsonOptions,
    convert: bool,
) -> Result<S::Json, Error> {
    let mut stack: Vec<Frame<'_, S>> = Vec::new();
    let r = to_json_inner::<S>(value, opts, convert, &mut stack);
    // Partial results (on error) are taken apart without recursion.
    for f in stack.drain(..) {
        match f {
            Frame::Array { out, .. } => S::dismantle(S::array(out)),
            Frame::Map { out, .. } => S::dismantle(S::finish_object(out)),
            Frame::Hint(_) => {}
        }
    }
    r
}

fn to_json_inner<'a, S: Sink>(
    value: &'a Value,
    opts: &ToJsonOptions,
    convert: bool,
    stack: &mut Vec<Frame<'a, S>>,
) -> Result<S::Json, Error> {
    let mut hint = Hint::Base64Url;
    let mut next: Option<&Value> = Some(value);
    loop {
        let v = match next.take() {
            Some(v) => v,
            None => {
                let Some(top) = stack.last_mut() else {
                    return Ok(S::null());
                };
                match top {
                    Frame::Array { items, .. } => match items.next() {
                        Some(v) => v,
                        None => {
                            let Some(Frame::Array { out, .. }) = stack.pop() else {
                                return Ok(S::null());
                            };
                            match finish::<S>(stack, S::array(out), opts, &mut hint)? {
                                Some(root) => return Ok(root),
                                None => continue,
                            }
                        }
                    },
                    Frame::Map { entries, key, .. } => match entries.next() {
                        Some((k, v)) => {
                            *key = Some(key_name::<S>(k, opts, convert)?);
                            v
                        }
                        None => {
                            let Some(Frame::Map { out, .. }) = stack.pop() else {
                                return Ok(S::null());
                            };
                            let obj = S::finish_object(out);
                            match finish::<S>(stack, obj, opts, &mut hint)? {
                                Some(root) => return Ok(root),
                                None => continue,
                            }
                        }
                    },
                    // Never on top when a child is needed.
                    Frame::Hint(_) => return Ok(S::null()),
                }
            }
        };
        let leaf = match v {
            Value::Unsigned(n) => S::integer(*n as i128, opts.exact_integers)?,
            Value::Negative(n) => S::integer(-1 - *n as i128, opts.exact_integers)?,
            Value::Bytes(b) => S::string(bytes_to_string(b, hint)),
            Value::IndefiniteBytes(c) => S::string(bytes_to_string(&c.concat(), hint)),
            Value::Text(t) => S::string(t.clone()),
            Value::IndefiniteText(c) => S::string(c.concat()),
            Value::Array(a) | Value::IndefiniteArray(a) => {
                stack.push(Frame::Array {
                    items: a.iter(),
                    out: Vec::with_capacity(a.len()),
                });
                continue;
            }
            Value::Map(m) | Value::IndefiniteMap(m) => {
                stack.push(Frame::Map {
                    entries: m.iter(),
                    out: S::object(m.len()),
                    key: None,
                });
                continue;
            }
            Value::Tag(t) => match (
                converted(t, opts, convert),
                t.number,
                t.content.byte_string(),
            ) {
                (Some(c), _, _) => to_json::<S>(&c, opts, false)?,
                (None, 2, Some(b)) => S::string(b64::encode(&b, true, false)),
                (None, 3, Some(b)) => {
                    let mut s = String::from("~");
                    s.push_str(&b64::encode(&b, true, false));
                    S::string(s)
                }
                (None, 21..=23, _) => {
                    stack.push(Frame::Hint(hint));
                    hint = match t.number {
                        21 => Hint::Base64Url,
                        22 => Hint::Base64,
                        _ => Hint::Base16,
                    };
                    next = Some(&t.content);
                    continue;
                }
                (None, _, _) => {
                    next = Some(&t.content);
                    continue;
                }
            },
            Value::Bool(b) => S::bool(*b),
            Value::Float(f) if f.is_finite() => S::float(*f),
            Value::Null | Value::Undefined | Value::Simple(_) | Value::Float(_) => S::null(),
        };
        if let Some(root) = finish::<S>(stack, leaf, opts, &mut hint)? {
            return Ok(root);
        }
    }
}

fn converted(t: &TaggedValue, opts: &ToJsonOptions, convert: bool) -> Option<Value> {
    if !convert {
        return None;
    }
    opts.tag_converter.and_then(|f| f(t))
}

/// Stores a completed JSON value in its parent. Returns it if it is the
/// root.
fn finish<S: Sink>(
    stack: &mut Vec<Frame<'_, S>>,
    v: S::Json,
    opts: &ToJsonOptions,
    hint: &mut Hint,
) -> Result<Option<S::Json>, Error> {
    loop {
        match stack.last_mut() {
            None => return Ok(Some(v)),
            Some(Frame::Hint(h)) => {
                *hint = *h;
                stack.pop();
            }
            Some(Frame::Array { out, .. }) => {
                out.push(v);
                return Ok(None);
            }
            Some(Frame::Map { out, key, .. }) => {
                let k = key.take().unwrap_or_default();
                if opts.duplicates == DuplicateNames::Reject && S::contains(out, &k) {
                    S::dismantle(v);
                    return Err(Error::without_offset(ErrorKind::DuplicateJsonKey).with_message(k));
                }
                if let Some(old) = S::insert(out, k, v) {
                    S::dismantle(old);
                }
                return Ok(None);
            }
        }
    }
}

/// The JSON member name for a CBOR key: text (through any tags other than
/// bignums), else per `opts.keys`. Tags go through the [`TagConverter`]
/// first, as values do: a converted text string is the name; any other
/// converted value is a non-string key, named by its JSON text under
/// [`KeyConversion::Diagnostic`].
fn key_name<S: Sink>(k: &Value, opts: &ToJsonOptions, convert: bool) -> Result<String, Error> {
    let mut cur = k;
    loop {
        match cur {
            Value::Text(t) => return Ok(t.clone()),
            Value::IndefiniteText(c) => return Ok(c.concat()),
            Value::Tag(t) => {
                if let Some(c) = converted(t, opts, convert) {
                    if let Some(s) = c.text_string() {
                        return Ok(s.into_owned());
                    }
                    return match opts.keys {
                        KeyConversion::Reject => {
                            Err(Error::without_offset(ErrorKind::UnsupportedKey))
                        }
                        KeyConversion::Diagnostic => {
                            let j = to_json::<S>(&c, opts, false)?;
                            let text = S::to_text(&j);
                            S::dismantle(j);
                            Ok(text)
                        }
                    };
                }
                if matches!(t.number, 2 | 3) && t.content.byte_string().is_some() {
                    break;
                }
                cur = &t.content;
            }
            _ => break,
        }
    }
    match opts.keys {
        KeyConversion::Reject => Err(Error::without_offset(ErrorKind::UnsupportedKey)),
        KeyConversion::Diagnostic => Ok(k.to_diagnostic()),
    }
}

// ------------------------------------------------------------ JSON → CBOR

/// A JSON number as the source holds it.
#[derive(Clone, Copy)]
pub(crate) enum Number {
    Float(f64),
    Unsigned(u64),
    Signed(i64),
    /// A number the source holds but cannot give as one of the above
    /// (out of the binary64 range).
    Unsupported,
}

/// A JSON string: its text, or (with a lone surrogate) the text with
/// U+FFFD replacements and the first unpaired code unit.
pub(crate) type JsonStr = Result<String, (String, u16)>;

/// One JSON value, as seen by the converter.
pub(crate) enum View<'a, J> {
    Null,
    Bool(bool),
    Number(Number),
    String(JsonStr),
    Array(Vec<&'a J>),
    Object(Vec<(JsonStr, &'a J)>),
}

/// A JSON value type being read.
pub(crate) trait Source: Sized {
    fn view(&self) -> View<'_, Self>;
}

fn number_from_f64(x: f64, range: IntegerRange) -> Value {
    // `fract` and `abs` are not in `core`: an integral float is one that
    // survives a round trip through i128 (|x| < 2^64 here).
    const P53: f64 = 9007199254740992.0;
    const P64: f64 = 18446744073709551616.0;
    let negative_zero = x == 0.0 && x.is_sign_negative();
    if x.is_finite() && !negative_zero && x > -P64 * 2.0 && x < P64 * 2.0 && (x as i128) as f64 == x
    {
        let (lo, hi) = match range {
            IntegerRange::Safe => (-(P53 - 1.0), P53 - 1.0),
            IntegerRange::I32 => (-2147483648.0, 2147483647.0),
            IntegerRange::U32 => (-4294967296.0, 4294967295.0),
            IntegerRange::I64 => (-9223372036854775808.0, 9223372036854775807.0),
            IntegerRange::U64 => (-P64, P64),
            IntegerRange::None => (1.0, 0.0),
        };
        // Upper bounds of I64 and U64 round up to a power of two in f64;
        // compare strictly there.
        let in_range = x >= lo
            && match range {
                IntegerRange::I64 | IntegerRange::U64 => x < hi,
                _ => x <= hi,
            };
        if in_range {
            if x >= 0.0 {
                return Value::Unsigned(x as u64);
            }
            let m = (-x) as u128; // exact: |x| <= 2^64
            return Value::Negative((m - 1) as u64);
        }
    }
    Value::Float(x)
}

fn in_range(v: i128, range: IntegerRange) -> bool {
    const P53: i128 = 1 << 53;
    let (lo, hi): (i128, i128) = match range {
        IntegerRange::Safe => (-(P53 - 1), P53 - 1),
        IntegerRange::I32 => (i32::MIN as i128, i32::MAX as i128),
        IntegerRange::U32 => (-(1 << 32), u32::MAX as i128),
        IntegerRange::I64 => (i64::MIN as i128, i64::MAX as i128),
        IntegerRange::U64 => (-(1 << 64), u64::MAX as i128),
        IntegerRange::None => return false,
    };
    lo <= v && v <= hi
}

fn number_from_json(n: Number, range: IntegerRange) -> Result<Value, Error> {
    let exact = match n {
        Number::Float(x) => return Ok(number_from_f64(x, range)),
        Number::Unsigned(u) => u as i128,
        Number::Signed(i) => i as i128,
        Number::Unsupported => {
            return Err(Error::without_offset(ErrorKind::Unsupported {
                reason: "JSON number outside the binary64 range",
            }));
        }
    };
    Ok(if in_range(exact, range) {
        Value::integer(exact).unwrap_or(Value::Null)
    } else {
        Value::Float(exact as f64)
    })
}

fn string_from_json(s: JsonStr, opts: &FromJsonOptions) -> Result<(String, bool), Error> {
    match s {
        Ok(t) => Ok((t, false)),
        Err((lossy, code_unit)) => match opts.lone_surrogates {
            LoneSurrogates::Reject => Err(Error::without_offset(ErrorKind::LoneSurrogate {
                code_unit,
            })),
            LoneSurrogates::Replace => Ok((lossy, true)),
        },
    }
}

enum JFrame<'a, J> {
    Array {
        items: alloc::vec::IntoIter<&'a J>,
        out: Vec<Value>,
    },
    Object {
        entries: alloc::vec::IntoIter<(JsonStr, &'a J)>,
        out: Vec<(Value, Value)>,
        key: Option<Value>,
        /// Keys produced so far, kept once a key needed replacement (only
        /// replaced keys can collide: JSON member names are unique).
        names: Option<BTreeSet<String>>,
    },
}

/// Converts JSON to CBOR (§6.2).
pub(crate) fn from_json<J: Source>(json: &J, opts: &FromJsonOptions) -> Result<Value, Error> {
    let mut stack: Vec<JFrame<'_, J>> = Vec::new();
    let mut next = Some(json);
    loop {
        let j = match next.take() {
            Some(j) => j,
            None => {
                let Some(top) = stack.last_mut() else {
                    return Ok(Value::Null);
                };
                match top {
                    JFrame::Array { items, .. } => match items.next() {
                        Some(j) => j,
                        None => {
                            let Some(JFrame::Array { out, .. }) = stack.pop() else {
                                return Ok(Value::Null);
                            };
                            match jfinish(&mut stack, Value::Array(Array::from(out))) {
                                Some(root) => return Ok(root),
                                None => continue,
                            }
                        }
                    },
                    JFrame::Object {
                        entries,
                        key,
                        out,
                        names,
                    } => match entries.next() {
                        Some((k, j)) => {
                            let (name, replaced) = string_from_json(k, opts)?;
                            if replaced && names.is_none() {
                                *names = Some(
                                    out.iter()
                                        .filter_map(|(k, _)| k.as_text().map(String::from))
                                        .collect(),
                                );
                            }
                            if let Some(seen) = names {
                                if !seen.insert(name.clone()) {
                                    return Err(Error::without_offset(ErrorKind::DuplicateJsonKey)
                                        .with_message(name));
                                }
                            }
                            *key = Some(Value::Text(name));
                            j
                        }
                        None => {
                            let Some(JFrame::Object { out, .. }) = stack.pop() else {
                                return Ok(Value::Null);
                            };
                            match jfinish(&mut stack, Value::Map(Map::from(out))) {
                                Some(root) => return Ok(root),
                                None => continue,
                            }
                        }
                    },
                }
            }
        };
        let leaf = match j.view() {
            View::Null => Value::Null,
            View::Bool(b) => Value::Bool(b),
            View::Number(n) => number_from_json(n, opts.integers)?,
            View::String(s) => Value::Text(string_from_json(s, opts)?.0),
            View::Array(items) => {
                stack.push(JFrame::Array {
                    out: Vec::with_capacity(items.len()),
                    items: items.into_iter(),
                });
                continue;
            }
            View::Object(entries) => {
                stack.push(JFrame::Object {
                    out: Vec::with_capacity(entries.len()),
                    entries: entries.into_iter(),
                    key: None,
                    names: None,
                });
                continue;
            }
        };
        if let Some(root) = jfinish(&mut stack, leaf) {
            return Ok(root);
        }
    }
}

fn jfinish<J>(stack: &mut [JFrame<'_, J>], v: Value) -> Option<Value> {
    match stack.last_mut() {
        None => Some(v),
        Some(JFrame::Array { out, .. }) => {
            out.push(v);
            None
        }
        Some(JFrame::Object { out, key, .. }) => {
            out.push((key.take().unwrap_or(Value::Null), v));
            None
        }
    }
}
