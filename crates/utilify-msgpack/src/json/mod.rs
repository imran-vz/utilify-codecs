//! Conversion between the MessagePack data model and JSON, following the
//! spec's "Profile" idea of a JSON-compatible subset: by default anything
//! JSON cannot hold exactly is an error, and options choose a
//! representation instead.
//!
//! The walkers are generic over the JSON value type ([`Target`] for
//! MessagePack → JSON, [`Source`] for JSON → MessagePack), with one
//! implementation per JSON feature (`utilify-js-json`, `serde_json`). Both are
//! iterative and share the options, errors, paths and key-text budget.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::value::{Array, Children, Extension, Integer, Map, Str, Value};

#[cfg(feature = "utilify-js-json")]
pub(crate) mod js;
#[cfg(feature = "serde_json")]
pub(crate) mod sj;

/// How integers that a double cannot hold exactly are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum IntegerRepr {
    /// Error ([`ConvertErrorKind::InexactInteger`]).
    #[default]
    Exact,
    /// The nearest double (what JavaScript does).
    Nearest,
    /// A decimal string such as `"18446744073709551615"`.
    StringIfInexact,
}

/// How NaN and infinities are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum NonFiniteRepr {
    /// Error.
    #[default]
    Error,
    /// `null` (what `JSON.stringify` does).
    Null,
}

/// How binaries are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BinaryRepr {
    /// Error.
    #[default]
    Error,
    /// A base64 string (RFC 4648 §4, padded).
    Base64,
    /// An array of byte values.
    ByteArray,
}

/// How extensions (other than timestamps) are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ExtensionRepr {
    /// Error.
    #[default]
    Error,
    /// `{"type": <type>, "data": "<base64>"}`.
    Object,
}

/// How timestamps are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TimestampRepr {
    /// Error.
    #[default]
    Error,
    /// An RFC 3339 string in UTC (years 0000–9999, else an error).
    Rfc3339,
    /// An ISO 8601 string in UTC: RFC 3339 for years 0000–9999, an
    /// expanded `±YYYYYY` year outside them ([`Timestamp::to_iso8601`]).
    ///
    /// [`Timestamp::to_iso8601`]: crate::Timestamp::to_iso8601
    Iso8601,
    /// `{"seconds": <n>, "nanoseconds": <n>}` (seconds within ±2^53).
    Object,
}

/// How map keys are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum MapKeyRepr {
    /// Only string keys; others are an error.
    #[default]
    StringsOnly,
    /// Other keys become the JSON text of their converted value
    /// (`1` → `"1"`, `[1,2]` → `"[1,2]"`, nil → `"null"`). That includes
    /// keys represented as JSON strings, which keep their quotes so they
    /// stay distinct from String keys: a binary key `[0]` becomes
    /// `"\"AA==\""` under [`BinaryRepr::Base64`], an extension the hook
    /// turns into `"x"` becomes `"\"x\""`. Only String keys are used as
    /// they are.
    Stringify,
}

/// What to do when one map has the same key twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DuplicateKeys {
    /// Error.
    #[default]
    Error,
    /// The last value wins (at the first key's position).
    LastWins,
}

/// Default for [`ToJsonOptions::max_key_text`]: 16 Mi UTF-16 code units
/// (32 MiB) of stringified map keys per conversion.
pub const DEFAULT_MAX_KEY_TEXT: usize = 16 * 1024 * 1024;

/// MessagePack → JSON settings. The default ([`ToJsonOptions::STRICT`])
/// converts only what JSON holds exactly; [`ToJsonOptions::LENIENT`] picks a
/// representation for everything.
///
/// ```
/// # #[cfg(feature = "serde_json")] {
/// use utilify_msgpack::{to_serde_json, BinaryRepr, ToJsonOptions, Value};
///
/// let v = Value::from(vec![Value::Binary(vec![1, 2, 3]), Value::Float(f64::NAN)]);
/// assert!(to_serde_json(&v, &ToJsonOptions::STRICT).is_err());
/// let j = to_serde_json(&v, &ToJsonOptions::LENIENT).unwrap();
/// assert_eq!(j.to_string(), r#"["AQID",null]"#);
/// let j = to_serde_json(&v, &ToJsonOptions::LENIENT.binary(BinaryRepr::ByteArray)).unwrap();
/// assert_eq!(j.to_string(), "[[1,2,3],null]");
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ToJsonOptions {
    integers: IntegerRepr,
    non_finite: NonFiniteRepr,
    binary: BinaryRepr,
    extension: ExtensionRepr,
    timestamp: TimestampRepr,
    map_keys: MapKeyRepr,
    duplicate_keys: DuplicateKeys,
    replace_invalid_utf8: bool,
    max_key_text: usize,
}

impl Default for ToJsonOptions {
    fn default() -> Self {
        Self::STRICT
    }
}

impl ToJsonOptions {
    /// Exact conversions only.
    pub const STRICT: ToJsonOptions = ToJsonOptions {
        integers: IntegerRepr::Exact,
        non_finite: NonFiniteRepr::Error,
        binary: BinaryRepr::Error,
        extension: ExtensionRepr::Error,
        timestamp: TimestampRepr::Error,
        map_keys: MapKeyRepr::StringsOnly,
        duplicate_keys: DuplicateKeys::Error,
        replace_invalid_utf8: false,
        max_key_text: DEFAULT_MAX_KEY_TEXT,
    };

    /// Everything converts: nearest doubles, `null` for non-finite floats,
    /// base64 binaries, extension objects, ISO 8601 timestamps, stringified
    /// keys (within [`DEFAULT_MAX_KEY_TEXT`]), last duplicate wins, U+FFFD
    /// for invalid UTF-8.
    pub const LENIENT: ToJsonOptions = ToJsonOptions {
        integers: IntegerRepr::Nearest,
        non_finite: NonFiniteRepr::Null,
        binary: BinaryRepr::Base64,
        extension: ExtensionRepr::Object,
        timestamp: TimestampRepr::Iso8601,
        map_keys: MapKeyRepr::Stringify,
        duplicate_keys: DuplicateKeys::LastWins,
        replace_invalid_utf8: true,
        max_key_text: DEFAULT_MAX_KEY_TEXT,
    };

    /// Same as [`ToJsonOptions::STRICT`].
    #[must_use]
    pub const fn new() -> Self {
        Self::STRICT
    }

    /// Integers beyond ±2^53 that a double cannot hold (utilify-js-json, whose
    /// numbers are doubles; `serde_json` numbers hold every MessagePack
    /// integer exactly, so this does not apply there).
    #[must_use]
    pub const fn integers(mut self, r: IntegerRepr) -> Self {
        self.integers = r;
        self
    }

    /// NaN and infinities.
    #[must_use]
    pub const fn non_finite(mut self, r: NonFiniteRepr) -> Self {
        self.non_finite = r;
        self
    }

    /// Binaries.
    #[must_use]
    pub const fn binary(mut self, r: BinaryRepr) -> Self {
        self.binary = r;
        self
    }

    /// Extensions.
    #[must_use]
    pub const fn extension(mut self, r: ExtensionRepr) -> Self {
        self.extension = r;
        self
    }

    /// Timestamps.
    #[must_use]
    pub const fn timestamp(mut self, r: TimestampRepr) -> Self {
        self.timestamp = r;
        self
    }

    /// Non-string map keys.
    #[must_use]
    pub const fn map_keys(mut self, r: MapKeyRepr) -> Self {
        self.map_keys = r;
        self
    }

    /// Repeated keys.
    #[must_use]
    pub const fn duplicate_keys(mut self, r: DuplicateKeys) -> Self {
        self.duplicate_keys = r;
        self
    }

    /// Replace invalid UTF-8 in strings with U+FFFD instead of failing.
    #[must_use]
    pub const fn replace_invalid_utf8(mut self, yes: bool) -> Self {
        self.replace_invalid_utf8 = yes;
        self
    }

    /// Budget for [`MapKeyRepr::Stringify`]: the total length of the JSON
    /// text made for non-string keys in one conversion, in code units of the
    /// target's strings (UTF-16 code units for `utilify-js-json`, UTF-8 bytes
    /// for `serde_json`; default [`DEFAULT_MAX_KEY_TEXT`]; `usize::MAX` for
    /// no limit). Beyond it the conversion fails with
    /// [`ConvertErrorKind::KeyTextLimitExceeded`]; the length is measured
    /// before the text is built.
    ///
    /// A key that is itself a map with a non-string key is stringified
    /// again, with its quotes escaped once more, so each level of such
    /// nesting roughly doubles the text: without a budget, 41 bytes of
    /// MessagePack make a 2 MiB key. Keys that are MessagePack Strings are
    /// not counted; every other key is charged its full JSON text, quotes
    /// included (a base64 binary key `[0]` costs 6 for `"AA=="`).
    ///
    /// ```
    /// # #[cfg(feature = "serde_json")] {
    /// use utilify_msgpack::{decode, to_serde_json, ConvertErrorKind, ToJsonOptions};
    ///
    /// let v = decode(b"\x82\x01\xc0\x92\x02\x03\xc0").unwrap(); // {1: nil, [2, 3]: nil}
    /// let o = ToJsonOptions::LENIENT;
    /// assert_eq!(to_serde_json(&v, &o).unwrap().to_string(), r#"{"1":null,"[2,3]":null}"#);
    /// assert!(to_serde_json(&v, &o.max_key_text(6)).is_ok()); // "1" + "[2,3]"
    /// assert_eq!(
    ///     to_serde_json(&v, &o.max_key_text(5)).unwrap_err().kind(),
    ///     &ConvertErrorKind::KeyTextLimitExceeded { limit: 5 }
    /// );
    /// # }
    /// ```
    #[must_use]
    pub const fn max_key_text(mut self, units: usize) -> Self {
        self.max_key_text = units;
        self
    }
}

/// Order in which JSON object members become map pairs. RFC 8259 §4 calls
/// objects unordered; MessagePack maps keep their pair order, so this
/// chooses which order to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum KeyOrder {
    /// The order of the JSON text (the default).
    #[default]
    Insertion,
    /// ECMAScript property order (ECMA-262 OrdinaryOwnPropertyKeys:
    /// array-index keys ascending first, then the others in text order).
    EcmaScript,
}

/// JSON → MessagePack settings.
///
/// ```
/// # #[cfg(feature = "serde_json")] {
/// use utilify_msgpack::{from_serde_json, FromJsonOptions, Value};
///
/// let j = serde_json::json!([1, 1.0, 2.5, -0.0]);
/// let v = from_serde_json(&j, &FromJsonOptions::new()).unwrap();
/// assert_eq!(v, Value::from(vec![Value::from(1), Value::from(1), Value::from(2.5), Value::from(-0.0)]));
/// let v = from_serde_json(&j, &FromJsonOptions::new().integers(false)).unwrap();
/// assert_eq!(v, Value::from(vec![Value::from(1.0), Value::from(1.0), Value::from(2.5), Value::from(-0.0)]));
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FromJsonOptions {
    integers: bool,
    replace_lone_surrogates: bool,
    key_order: KeyOrder,
}

impl Default for FromJsonOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl FromJsonOptions {
    /// Integral numbers become Integers, lone surrogates are an error,
    /// members in text order.
    #[must_use]
    pub const fn new() -> Self {
        FromJsonOptions {
            integers: true,
            replace_lone_surrogates: false,
            key_order: KeyOrder::Insertion,
        }
    }

    /// Whether integral numbers within `-(2^63)..2^64` become Integers
    /// (default `true`; `-0` always stays a Float). With `false` every
    /// number is a Float.
    #[must_use]
    pub const fn integers(mut self, yes: bool) -> Self {
        self.integers = yes;
        self
    }

    /// Replace lone surrogates with U+FFFD instead of failing (UTF-8 cannot
    /// encode them).
    #[must_use]
    pub const fn replace_lone_surrogates(mut self, yes: bool) -> Self {
        self.replace_lone_surrogates = yes;
        self
    }

    /// Member order.
    #[must_use]
    pub const fn key_order(mut self, order: KeyOrder) -> Self {
        self.key_order = order;
        self
    }
}

// ----------------------------------------------------------------- errors

/// Why a value could not be converted to or from JSON.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ConvertErrorKind {
    /// An integer that a JSON number (a double) cannot hold exactly.
    InexactInteger(i128),
    /// NaN or an infinity.
    NonFiniteFloat,
    /// A binary (no representation chosen).
    Binary,
    /// An extension (no representation chosen).
    Extension(i8),
    /// A timestamp (no representation chosen).
    Timestamp,
    /// A timestamp outside what the chosen representation can express.
    TimestampOutOfRange,
    /// A map key that is not a string.
    NonStringKey(&'static str),
    /// The same key twice in one map.
    DuplicateKey(String),
    /// A string that is not valid UTF-8.
    InvalidUtf8,
    /// A JSON string with an unpaired surrogate (not encodable as UTF-8).
    LoneSurrogate(u16),
    /// The result would nest deeper than the target allows
    /// ([`SERDE_JSON_MAX_DEPTH`](crate::SERDE_JSON_MAX_DEPTH) for
    /// `serde_json`, whose values drop and print recursively).
    DepthLimitExceeded {
        /// The limit.
        limit: usize,
    },
    /// Stringified map keys exceed [`ToJsonOptions::max_key_text`].
    KeyTextLimitExceeded {
        /// The configured budget.
        limit: usize,
    },
}

/// A conversion error with the JSON Pointer (RFC 6901) of the value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ConvertError {
    kind: ConvertErrorKind,
    path: String,
}

impl ConvertError {
    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> &ConvertErrorKind {
        &self.kind
    }

    /// Where: a JSON Pointer such as `/items/0` (`""` is the root).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ConvertErrorKind::InexactInteger(n) => {
                write!(
                    f,
                    "integer {n} is not exactly representable as a JSON number"
                )
            }
            ConvertErrorKind::NonFiniteFloat => f.write_str("NaN or infinity has no JSON form"),
            ConvertErrorKind::Binary => {
                f.write_str("binary has no JSON form (choose a BinaryRepr)")
            }
            ConvertErrorKind::Extension(t) => {
                write!(
                    f,
                    "extension type {t} has no JSON form (choose an ExtensionRepr)"
                )
            }
            ConvertErrorKind::Timestamp => {
                f.write_str("timestamp has no JSON form (choose a TimestampRepr)")
            }
            ConvertErrorKind::TimestampOutOfRange => {
                f.write_str("timestamp outside the range of the chosen representation")
            }
            ConvertErrorKind::NonStringKey(t) => write!(f, "map key of type {t} is not a string"),
            ConvertErrorKind::DuplicateKey(k) => write!(f, "duplicate map key {k:?}"),
            ConvertErrorKind::InvalidUtf8 => f.write_str("string is not valid UTF-8"),
            ConvertErrorKind::LoneSurrogate(u) => {
                write!(f, "string contains a lone surrogate \\u{u:04x}")
            }
            ConvertErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "nesting deeper than {limit} levels")
            }
            ConvertErrorKind::KeyTextLimitExceeded { limit } => {
                write!(f, "stringified map keys exceed {limit} code units")
            }
        }?;
        if !self.path.is_empty() {
            write!(f, " at {}", self.path)?;
        }
        Ok(())
    }
}

impl core::error::Error for ConvertError {}

/// RFC 6901 escaping of one reference token.
fn push_token(path: &mut String, name: &str) {
    path.push('/');
    for c in name.chars() {
        match c {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            c => path.push(c),
        }
    }
}

// --------------------------------------------------------- msgpack → JSON

/// A JSON value type to convert MessagePack into.
pub(crate) trait Target {
    /// Deepest array/object nesting the target can drop and print safely.
    const MAX_DEPTH: usize;

    type Value;
    type Object;
    type Key;

    fn null() -> Self::Value;
    fn bool(b: bool) -> Self::Value;
    /// A finite double.
    fn float(f: f64) -> Self::Value;
    /// An integer under the chosen representation.
    fn integer(n: Integer, repr: IntegerRepr) -> Result<Self::Value, ConvertErrorKind>;
    fn string(s: &str) -> Self::Value;
    fn array(items: Vec<Self::Value>) -> Self::Value;
    fn new_object(capacity: usize) -> Self::Object;
    fn object(o: Self::Object) -> Self::Value;
    fn key(s: &str) -> Self::Key;
    /// Inserts a member; `true` if the key was already there (the value is
    /// replaced, at the first key's position where the type keeps order).
    fn insert(o: &mut Self::Object, k: Self::Key, v: Self::Value) -> bool;
    /// The string of a string value.
    fn into_string_key(v: Self::Value) -> Result<Self::Key, Self::Value>;
    /// Length of the compact JSON text of `v` in key units, or `None` as
    /// soon as it exceeds `budget` (work bounded by `v` plus `budget`).
    fn text_len(v: &Self::Value, budget: usize) -> Option<usize>;
    /// The compact JSON text of `v` as a key.
    fn stringify(v: &Self::Value) -> Self::Key;
    /// The key as text (for error paths and messages).
    fn key_name(k: &Self::Key) -> String;
    /// Whether `v` nests containers more than `limit` deep (iteratively).
    fn depth_exceeds(v: &Self::Value, limit: usize) -> bool;
    /// Drops `v` without recursion.
    fn dismantle(v: Self::Value);
}

enum Built<T: Target> {
    Array(Vec<T::Value>),
    Object(T::Object, Option<T::Key>),
}

struct ToFrame<'a, T: Target> {
    children: Children<'a>,
    built: Built<T>,
    index: usize,
    /// Whether the map key being converted was a MessagePack String (only
    /// those become member names as they are).
    key_was_string: bool,
}

/// The generic MessagePack → JSON walk (iterative).
pub(crate) fn to_target<T: Target>(
    value: &Value,
    opts: &ToJsonOptions,
    extension: &mut dyn FnMut(&Extension) -> Option<T::Value>,
) -> Result<T::Value, ConvertError> {
    let mut stack: Vec<ToFrame<'_, T>> = Vec::new();
    let mut current = value;
    let mut key_text_left = opts.max_key_text;
    loop {
        let mut done = match Children::of(current) {
            Some(children) => {
                if stack.len() >= T::MAX_DEPTH {
                    return Err(error_at(
                        &stack,
                        ConvertErrorKind::DepthLimitExceeded {
                            limit: T::MAX_DEPTH,
                        },
                    ));
                }
                let built = match current {
                    Value::Map(m) => Built::Object(T::new_object(m.len()), None),
                    _ => Built::Array(Vec::new()),
                };
                stack.push(ToFrame {
                    children,
                    built,
                    index: 0,
                    key_was_string: false,
                });
                None
            }
            None => {
                let hooked = match current {
                    Value::Extension(e) => extension(e),
                    _ => None,
                };
                let v = match hooked {
                    Some(v) => v,
                    None => {
                        leaf_to_target::<T>(current, opts).map_err(|kind| error_at(&stack, kind))?
                    }
                };
                // Leaves can be containers too (byte arrays, extension and
                // timestamp objects, hook results): the output's actual
                // nesting must fit.
                if T::MAX_DEPTH != usize::MAX
                    && T::depth_exceeds(&v, T::MAX_DEPTH.saturating_sub(stack.len()))
                {
                    T::dismantle(v);
                    return Err(error_at(
                        &stack,
                        ConvertErrorKind::DepthLimitExceeded {
                            limit: T::MAX_DEPTH,
                        },
                    ));
                }
                Some(v)
            }
        };
        loop {
            if let Some(v) = done.take() {
                let Some(top) = stack.last_mut() else {
                    return Ok(v);
                };
                match &mut top.built {
                    Built::Array(items) => items.push(v),
                    Built::Object(obj, key) => match key.take() {
                        None => match key_of::<T>(v, top.key_was_string, &mut key_text_left) {
                            Some(k) => *key = Some(k),
                            None => {
                                return Err(error_at(
                                    &stack,
                                    ConvertErrorKind::KeyTextLimitExceeded {
                                        limit: opts.max_key_text,
                                    },
                                ));
                            }
                        },
                        Some(k) => {
                            let dup = opts.duplicate_keys == DuplicateKeys::Error;
                            let name = if dup { Some(T::key_name(&k)) } else { None };
                            if T::insert(obj, k, v) {
                                if let Some(name) = name {
                                    let mut e = error_at(
                                        &stack,
                                        ConvertErrorKind::DuplicateKey(name.clone()),
                                    );
                                    push_token(&mut e.path, &name);
                                    return Err(e);
                                }
                            }
                        }
                    },
                }
                top.index += 1;
            }
            // `done` is only `None` right after a frame was pushed.
            let top = stack.last_mut().expect("frame");
            match top.children.next() {
                Some(child) => {
                    if matches!(top.built, Built::Object(..)) && top.index % 2 == 0 {
                        top.key_was_string = matches!(child, Value::String(_));
                        if opts.map_keys == MapKeyRepr::StringsOnly && !top.key_was_string {
                            return Err(error_at(
                                &stack,
                                ConvertErrorKind::NonStringKey(child.type_name()),
                            ));
                        }
                    }
                    current = child;
                    break;
                }
                None => {
                    let f = stack.pop().expect("frame");
                    done = Some(match f.built {
                        Built::Array(items) => T::array(items),
                        Built::Object(obj, _) => T::object(obj),
                    });
                }
            }
        }
    }
}

/// A converted map key as a member name. A key that was a MessagePack
/// String is used as it is; any other key becomes the JSON text of its
/// converted value (even when that value is a JSON string, such as a base64
/// binary), charged to `budget` before it is built. `None` if the budget is
/// too small.
fn key_of<T: Target>(v: T::Value, was_string: bool, budget: &mut usize) -> Option<T::Key> {
    let v = if was_string {
        match T::into_string_key(v) {
            Ok(k) => return Some(k),
            Err(v) => v,
        }
    } else {
        v
    };
    let len = T::text_len(&v, *budget)?;
    *budget -= len;
    Some(T::stringify(&v))
}

/// JSON Pointer (RFC 6901) of the child being converted.
fn error_at<T: Target>(stack: &[ToFrame<'_, T>], kind: ConvertErrorKind) -> ConvertError {
    let mut path = String::new();
    for f in stack {
        match &f.built {
            Built::Array(_) => push_token(&mut path, &f.index.to_string()),
            Built::Object(_, Some(k)) => push_token(&mut path, &T::key_name(k)),
            // At a key: point at the map itself.
            Built::Object(_, None) => {}
        }
    }
    ConvertError { kind, path }
}

fn leaf_to_target<T: Target>(
    v: &Value,
    opts: &ToJsonOptions,
) -> Result<T::Value, ConvertErrorKind> {
    Ok(match v {
        Value::Nil => T::null(),
        Value::Bool(b) => T::bool(*b),
        Value::Integer(n) => T::integer(*n, opts.integers)?,
        Value::Float(f) if f.is_finite() => T::float(*f),
        Value::Float(_) => match opts.non_finite {
            NonFiniteRepr::Null => T::null(),
            NonFiniteRepr::Error => return Err(ConvertErrorKind::NonFiniteFloat),
        },
        Value::String(s) => match s.as_str() {
            Some(t) => T::string(t),
            None if opts.replace_invalid_utf8 => T::string(&s.to_string_lossy()),
            None => return Err(ConvertErrorKind::InvalidUtf8),
        },
        Value::Binary(b) => match opts.binary {
            BinaryRepr::Base64 => T::string(&base64(b)),
            BinaryRepr::ByteArray => T::array(
                b.iter()
                    .map(|&x| T::integer(Integer::from(x), IntegerRepr::Exact))
                    .collect::<Result<_, _>>()?,
            ),
            BinaryRepr::Error => return Err(ConvertErrorKind::Binary),
        },
        Value::Extension(e) => match opts.extension {
            ExtensionRepr::Object => {
                let mut o = T::new_object(2);
                T::insert(
                    &mut o,
                    T::key("type"),
                    T::integer(Integer::from(e.type_id), IntegerRepr::Exact)?,
                );
                T::insert(&mut o, T::key("data"), T::string(&base64(&e.data)));
                T::object(o)
            }
            ExtensionRepr::Error => return Err(ConvertErrorKind::Extension(e.type_id)),
        },
        Value::Timestamp(t) => match opts.timestamp {
            TimestampRepr::Iso8601 => T::string(&t.to_iso8601()),
            TimestampRepr::Rfc3339 => T::string(
                &t.to_rfc3339()
                    .ok_or(ConvertErrorKind::TimestampOutOfRange)?,
            ),
            TimestampRepr::Object => {
                if t.seconds().unsigned_abs() > 1 << 53 {
                    return Err(ConvertErrorKind::TimestampOutOfRange);
                }
                let mut o = T::new_object(2);
                T::insert(
                    &mut o,
                    T::key("seconds"),
                    T::integer(Integer::from(t.seconds()), IntegerRepr::Exact)?,
                );
                T::insert(
                    &mut o,
                    T::key("nanoseconds"),
                    T::integer(Integer::from(t.nanoseconds()), IntegerRepr::Exact)?,
                );
                T::object(o)
            }
            TimestampRepr::Error => return Err(ConvertErrorKind::Timestamp),
        },
        // Empty containers (non-empty ones are handled by the caller).
        Value::Array(_) => T::array(Vec::new()),
        Value::Map(_) => T::object(T::new_object(0)),
    })
}

/// RFC 4648 §4 base64 with padding.
pub(crate) fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16
            | u32::from(c.get(1).copied().unwrap_or(0)) << 8
            | u32::from(c.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// --------------------------------------------------------- JSON → msgpack

/// A JSON number as the source holds it.
pub(crate) enum Number {
    /// An exact integer (serde_json `u64` / `i64`).
    #[cfg_attr(not(feature = "serde_json"), allow(dead_code))]
    Integer(Integer),
    /// A double.
    Float(f64),
}

/// One JSON value, seen by the generic walk.
pub(crate) enum Node<'a, S: Source + ?Sized> {
    Null,
    Bool(bool),
    Number(Number),
    String(&'a S::Key),
    Array(&'a [S::Value]),
    Object(Vec<(&'a S::Key, &'a S::Value)>),
}

/// A JSON value type to convert into MessagePack. Strings and member names
/// share the `Key` type.
pub(crate) trait Source {
    type Value;
    type Key;

    /// The node, with object members in `order`.
    fn node(v: &Self::Value, order: KeyOrder) -> Node<'_, Self>;
    /// The string as UTF-8.
    fn text(s: &Self::Key, replace_lone_surrogates: bool) -> Result<Str, ConvertErrorKind>;
    /// The string as text, lossily (for error paths).
    fn name(s: &Self::Key) -> String;
}

enum FromChildren<'a, S: Source> {
    Array(core::slice::Iter<'a, S::Value>),
    Object(Vec<(&'a S::Key, &'a S::Value)>, usize),
}

struct FromFrame<'a, S: Source> {
    children: FromChildren<'a, S>,
    is_map: bool,
    items: Vec<Value>,
    index: usize,
}

/// The generic JSON → MessagePack walk (iterative).
pub(crate) fn from_source<S: Source>(
    value: &S::Value,
    opts: &FromJsonOptions,
) -> Result<Value, ConvertError> {
    let mut stack: Vec<FromFrame<'_, S>> = Vec::new();
    let mut current = value;
    loop {
        let mut done = match S::node(current, opts.key_order) {
            Node::Array(a) if !a.is_empty() => {
                stack.push(FromFrame {
                    children: FromChildren::Array(a.iter()),
                    is_map: false,
                    items: Vec::with_capacity(a.len()),
                    index: 0,
                });
                None
            }
            Node::Object(members) if !members.is_empty() => {
                let n = members.len();
                stack.push(FromFrame {
                    children: FromChildren::Object(members, 0),
                    is_map: true,
                    items: Vec::with_capacity(n * 2),
                    index: 0,
                });
                None
            }
            leaf => Some(source_leaf::<S>(leaf, opts).map_err(|kind| from_error_at(&stack, kind))?),
        };
        loop {
            if let Some(v) = done.take() {
                let Some(top) = stack.last_mut() else {
                    return Ok(v);
                };
                top.items.push(v);
                top.index += 1;
            }
            let top = stack.last_mut().expect("frame");
            let next: Option<(Option<&S::Key>, &S::Value)> = match &mut top.children {
                FromChildren::Array(it) => it.next().map(|v| (None, v)),
                FromChildren::Object(members, i) => members.get(*i).map(|&(k, v)| {
                    *i += 1;
                    (Some(k), v)
                }),
            };
            if let Some((Some(k), _)) = next {
                let key = S::text(k, opts.replace_lone_surrogates)
                    .map_err(|kind| from_error_at(&stack, kind))?;
                stack
                    .last_mut()
                    .expect("frame")
                    .items
                    .push(Value::String(key));
            }
            match next {
                Some((_, child)) => {
                    current = child;
                    break;
                }
                None => {
                    let f = stack.pop().expect("frame");
                    done = Some(if f.is_map {
                        crate::value::finish_container(&Value::Map(Map::new()), f.items)
                    } else {
                        Value::Array(Array::from(f.items))
                    });
                }
            }
        }
    }
}

fn from_error_at<S: Source>(stack: &[FromFrame<'_, S>], kind: ConvertErrorKind) -> ConvertError {
    let mut path = String::new();
    for f in stack {
        match &f.children {
            FromChildren::Array(_) => push_token(&mut path, &f.index.to_string()),
            FromChildren::Object(members, i) => {
                if let Some((k, _)) = i.checked_sub(1).and_then(|j| members.get(j)) {
                    push_token(&mut path, &S::name(k));
                }
            }
        }
    }
    ConvertError { kind, path }
}

fn source_leaf<S: Source>(
    n: Node<'_, S>,
    opts: &FromJsonOptions,
) -> Result<Value, ConvertErrorKind> {
    Ok(match n {
        Node::Null => Value::Nil,
        Node::Bool(b) => Value::Bool(b),
        Node::Number(Number::Integer(i)) if opts.integers => Value::Integer(i),
        Node::Number(Number::Integer(i)) => Value::Float(i.as_f64()),
        Node::Number(Number::Float(f)) => number_to_value(f, opts.integers),
        Node::String(s) => Value::String(S::text(s, opts.replace_lone_surrogates)?),
        Node::Array(_) => Value::Array(Array::new()),
        Node::Object(_) => Value::Map(Map::new()),
    })
}

/// A double as an Integer when integral, in `-(2^63)..2^64`, not `-0`, and
/// `integers` is set; else a Float.
fn number_to_value(n: f64, integers: bool) -> Value {
    const TWO_63: f64 = 9_223_372_036_854_775_808.0;
    const TWO_64: f64 = 18_446_744_073_709_551_616.0;
    if !integers || !(-TWO_63..TWO_64).contains(&n) || (n == 0.0 && n.is_sign_negative()) {
        return Value::Float(n);
    }
    // In range, so the casts are exact for integral values.
    if n < 0.0 {
        let i = n as i64;
        if i as f64 == n {
            return Value::from(i);
        }
    } else {
        let u = n as u64;
        if u as f64 == n {
            return Value::from(u);
        }
    }
    Value::Float(n)
}

/// ECMAScript property order (ECMA-262 OrdinaryOwnPropertyKeys): keys that
/// are array indexes (canonical decimal integers below 2^32 - 1) ascending,
/// then the others in their current order.
#[cfg(feature = "serde_json")]
pub(crate) fn ecmascript_order<K, V>(members: &mut Vec<(&K, V)>, name: impl Fn(&K) -> &str) {
    fn index(s: &str) -> Option<u32> {
        if s.is_empty()
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        s.parse::<u32>().ok().filter(|&i| i != u32::MAX)
    }
    // Stable sort: indexes first by value, the rest keep their order.
    members.sort_by_key(|(k, _)| match index(name(k)) {
        Some(i) => (0u8, i),
        None => (1u8, 0),
    });
}
