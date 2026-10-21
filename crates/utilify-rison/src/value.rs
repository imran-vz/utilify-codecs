//! The Rison value type. Clone, equality and drop are iterative, so values
//! of any depth are safe on small stacks.

use alloc::borrow::Cow;
use alloc::collections::btree_map::{self, BTreeMap};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::ops::{Deref, DerefMut, Index};

use crate::Number;

/// A Rison value: the JSON data model, which is the specification's.
///
/// `Display` writes Rison (keys sorted, as the specification asks) and
/// `FromStr` decodes strict Rison. `Debug` prints the same Rison text.
/// Cloning, comparing, printing and dropping never recurse per nesting
/// level.
///
/// ```
/// use utilify_rison::Value;
///
/// let v: Value = "(a:!(1,'x y'),b:!n)".parse()?;
/// assert_eq!(v["a"][1], Value::from("x y"));
/// assert!(v["b"].is_null());
/// assert!(v["missing"].is_null());
/// assert_eq!(v.to_string(), "(a:!(1,'x y'),b:!n)");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[derive(Default)]
pub enum Value {
    /// `!n`
    #[default]
    Null,
    /// `!t` or `!f`
    Bool(bool),
    /// A number.
    Number(Number),
    /// An id or a quoted string.
    String(String),
    /// `!(…)`
    Array(Array),
    /// `(…)`
    Object(Map),
}

/// The elements of a Rison array. Derefs to `Vec<Value>`.
#[derive(Default)]
pub struct Array(Vec<Value>);

/// The members of a Rison object, sorted by key. Derefs to
/// `BTreeMap<String, Value>`.
///
/// When an object is decoded with a key more than once, the last value
/// wins (the specification does not say; this is `JSON.parse`'s rule).
#[derive(Default)]
pub struct Map(BTreeMap<String, Value>);

static NULL: Value = Value::Null;

impl Value {
    /// Whether this is `!n`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The boolean, if this is one.
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The number, if this is one.
    #[must_use]
    pub const fn as_number(&self) -> Option<&Number> {
        match self {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    /// The number as `u64`, if it is a non-negative integer.
    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        self.as_number().and_then(Number::as_u64)
    }

    /// The number as `i64`, if it is an integer that fits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        self.as_number().and_then(Number::as_i64)
    }

    /// The number as `f64`, if this is a number.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        self.as_number().map(Number::as_f64)
    }

    /// The string, if this is one.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The array, if this is one.
    #[must_use]
    pub const fn as_array(&self) -> Option<&Array> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// The array, mutably, if this is one.
    pub fn as_array_mut(&mut self) -> Option<&mut Array> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// The object, if this is one.
    #[must_use]
    pub const fn as_object(&self) -> Option<&Map> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The object, mutably, if this is one.
    pub fn as_object_mut(&mut self) -> Option<&mut Map> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The member `key` of an object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object().and_then(|o| o.0.get(key))
    }

    /// Replaces the value with `!n` and returns it.
    pub fn take(&mut self) -> Value {
        core::mem::take(self)
    }

    /// The name of the value's type: `"null"`, `"boolean"`, `"number"`,
    /// `"string"`, `"array"` or `"object"`.
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }

    /// Whether this is an array or object with at least one element.
    fn is_deep(&self) -> bool {
        match self {
            Value::Array(a) => !a.0.is_empty(),
            Value::Object(o) => !o.0.is_empty(),
            _ => false,
        }
    }

    fn shallow_clone(&self) -> Value {
        match self {
            Value::Null => Value::Null,
            Value::Bool(b) => Value::Bool(*b),
            Value::Number(n) => Value::Number(*n),
            Value::String(s) => Value::String(s.clone()),
            Value::Array(_) => Value::Array(Array::new()),
            Value::Object(_) => Value::Object(Map::new()),
        }
    }
}

// ---------------------------------------------------------------------------
// Iterative clone, equality and drop.

enum CloneFrame<'a> {
    Array(core::slice::Iter<'a, Value>, Vec<Value>),
    Object(
        btree_map::Iter<'a, String, Value>,
        BTreeMap<String, Value>,
        Option<String>,
    ),
}

impl<'a> CloneFrame<'a> {
    fn open(v: &'a Value) -> Option<CloneFrame<'a>> {
        match v {
            Value::Array(a) => Some(CloneFrame::Array(a.0.iter(), Vec::with_capacity(a.0.len()))),
            Value::Object(o) => Some(CloneFrame::Object(o.0.iter(), BTreeMap::new(), None)),
            _ => None,
        }
    }

    fn next(&mut self) -> Option<&'a Value> {
        match self {
            CloneFrame::Array(it, _) => it.next(),
            CloneFrame::Object(it, _, key) => it.next().map(|(k, v)| {
                *key = Some(k.clone());
                v
            }),
        }
    }

    fn push(&mut self, v: Value) {
        match self {
            CloneFrame::Array(_, out) => out.push(v),
            CloneFrame::Object(_, out, key) => {
                out.insert(key.take().unwrap_or_default(), v);
            }
        }
    }

    fn finish(self) -> Value {
        match self {
            CloneFrame::Array(_, out) => Value::Array(Array(out)),
            CloneFrame::Object(_, out, _) => Value::Object(Map(out)),
        }
    }
}

fn clone_value(v: &Value) -> Value {
    if !v.is_deep() {
        return v.shallow_clone();
    }
    let mut stack: Vec<CloneFrame<'_>> = Vec::new();
    stack.extend(CloneFrame::open(v));
    loop {
        let Some(top) = stack.last_mut() else {
            return Value::Null;
        };
        match top.next() {
            Some(child) if child.is_deep() => stack.extend(CloneFrame::open(child)),
            Some(child) => top.push(child.shallow_clone()),
            None => {
                let done = match stack.pop() {
                    Some(frame) => frame.finish(),
                    None => return Value::Null,
                };
                match stack.last_mut() {
                    Some(parent) => parent.push(done),
                    None => return done,
                }
            }
        }
    }
}

fn value_eq<'a>(a: &'a Value, b: &'a Value) -> bool {
    let mut stack: Vec<(&'a Value, &'a Value)> = Vec::new();
    stack.push((a, b));
    while let Some((a, b)) = stack.pop() {
        match (a, b) {
            (Value::Null, Value::Null) => {}
            (Value::Bool(x), Value::Bool(y)) if x == y => {}
            (Value::Number(x), Value::Number(y)) if x == y => {}
            (Value::String(x), Value::String(y)) if x == y => {}
            (Value::Array(x), Value::Array(y)) if x.0.len() == y.0.len() => {
                stack.extend(x.0.iter().zip(y.0.iter()));
            }
            (Value::Object(x), Value::Object(y)) if x.0.len() == y.0.len() => {
                for ((kx, vx), (ky, vy)) in x.0.iter().zip(y.0.iter()) {
                    if kx != ky {
                        return false;
                    }
                    stack.push((vx, vy));
                }
            }
            _ => return false,
        }
    }
    true
}

/// Drops `items` without recursing: nested containers are emptied onto a
/// heap stack first.
fn drop_deep(stack: &mut Vec<Value>) {
    while let Some(mut v) = stack.pop() {
        match &mut v {
            Value::Array(a) => stack.append(&mut a.0),
            Value::Object(o) => stack.extend(core::mem::take(&mut o.0).into_values()),
            _ => {}
        }
        // `v` is now shallow and drops here without recursion.
    }
}

impl Drop for Array {
    fn drop(&mut self) {
        if self.0.iter().any(Value::is_deep) {
            let mut stack = core::mem::take(&mut self.0);
            drop_deep(&mut stack);
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        if self.0.values().any(Value::is_deep) {
            let mut stack: Vec<Value> = core::mem::take(&mut self.0).into_values().collect();
            drop_deep(&mut stack);
        }
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        clone_value(self)
    }
}

impl Clone for Array {
    fn clone(&self) -> Self {
        Array(self.0.iter().map(clone_value).collect())
    }
}

impl Clone for Map {
    fn clone(&self) -> Self {
        Map(self
            .0
            .iter()
            .map(|(k, v)| (k.clone(), clone_value(v)))
            .collect())
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        value_eq(self, other)
    }
}

/// `Number` equality is an equivalence (no NaN), so `Value` is `Eq`.
impl Eq for Value {}

impl PartialEq for Array {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| value_eq(a, b))
    }
}

impl Eq for Array {}

impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(&other.0)
                .all(|((ka, a), (kb, b))| ka == kb && value_eq(a, b))
    }
}

impl Eq for Map {}

// ---------------------------------------------------------------------------
// Array and Map.

impl Array {
    /// An empty array.
    #[must_use]
    pub const fn new() -> Self {
        Array(Vec::new())
    }

    /// An empty array with room for `capacity` elements.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Array(Vec::with_capacity(capacity))
    }

    /// The elements as a `Vec`.
    #[must_use]
    pub fn into_vec(mut self) -> Vec<Value> {
        core::mem::take(&mut self.0)
    }
}

impl Deref for Array {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        &self.0
    }
}

impl DerefMut for Array {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut self.0
    }
}

impl From<Vec<Value>> for Array {
    fn from(v: Vec<Value>) -> Self {
        Array(v)
    }
}

impl From<Array> for Vec<Value> {
    fn from(a: Array) -> Self {
        a.into_vec()
    }
}

impl<V: Into<Value>> FromIterator<V> for Array {
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        Array(iter.into_iter().map(Into::into).collect())
    }
}

impl<V: Into<Value>> Extend<V> for Array {
    fn extend<I: IntoIterator<Item = V>>(&mut self, iter: I) {
        self.0.extend(iter.into_iter().map(Into::into));
    }
}

impl IntoIterator for Array {
    type Item = Value;
    type IntoIter = alloc::vec::IntoIter<Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a> IntoIterator for &'a Array {
    type Item = &'a Value;
    type IntoIter = core::slice::Iter<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Map {
    /// An empty object.
    #[must_use]
    pub const fn new() -> Self {
        Map(BTreeMap::new())
    }

    /// The members as a `BTreeMap`.
    #[must_use]
    pub fn into_inner(mut self) -> BTreeMap<String, Value> {
        core::mem::take(&mut self.0)
    }
}

impl Deref for Map {
    type Target = BTreeMap<String, Value>;
    fn deref(&self) -> &BTreeMap<String, Value> {
        &self.0
    }
}

impl DerefMut for Map {
    fn deref_mut(&mut self) -> &mut BTreeMap<String, Value> {
        &mut self.0
    }
}

impl From<BTreeMap<String, Value>> for Map {
    fn from(m: BTreeMap<String, Value>) -> Self {
        Map(m)
    }
}

impl From<Map> for BTreeMap<String, Value> {
    fn from(m: Map) -> Self {
        m.into_inner()
    }
}

impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Map {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Map(iter
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect())
    }
}

impl<K: Into<String>, V: Into<Value>> Extend<(K, V)> for Map {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        self.0
            .extend(iter.into_iter().map(|(k, v)| (k.into(), v.into())));
    }
}

impl IntoIterator for Map {
    type Item = (String, Value);
    type IntoIter = btree_map::IntoIter<String, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_inner().into_iter()
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a String, &'a Value);
    type IntoIter = btree_map::Iter<'a, String, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

// ---------------------------------------------------------------------------
// Conversions.

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<Number> for Value {
    fn from(n: Number) -> Self {
        Value::Number(n)
    }
}

macro_rules! from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Value::Number(Number::from(n))
            }
        }
    )*};
}
from_int!(
    u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize
);

impl From<f64> for Value {
    /// A finite float becomes a number; NaN and ±Infinity become `!n`
    /// (Rison cannot express them).
    fn from(f: f64) -> Self {
        Number::from_f64(f).map_or(Value::Null, Value::Number)
    }
}

impl From<f32> for Value {
    /// As `From<f64>`, using the float's shortest decimal digits (`1.1f32`
    /// is `1.1`).
    fn from(f: f32) -> Self {
        Value::from(crate::number::f32_to_f64(f))
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(String::from(s))
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s)
    }
}

impl From<Cow<'_, str>> for Value {
    fn from(s: Cow<'_, str>) -> Self {
        Value::String(s.into_owned())
    }
}

impl From<char> for Value {
    fn from(c: char) -> Self {
        Value::String(String::from(c))
    }
}

impl From<()> for Value {
    fn from((): ()) -> Self {
        Value::Null
    }
}

impl From<Array> for Value {
    fn from(a: Array) -> Self {
        Value::Array(a)
    }
}

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Array(Array(v))
    }
}

impl From<Map> for Value {
    fn from(m: Map) -> Self {
        Value::Object(m)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(o: Option<T>) -> Self {
        o.map_or(Value::Null, Into::into)
    }
}

impl<V: Into<Value>> FromIterator<V> for Value {
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        Value::Array(iter.into_iter().collect())
    }
}

// ---------------------------------------------------------------------------
// Indexing, formatting, parsing.

impl Index<&str> for Value {
    type Output = Value;
    /// The member `key` of an object; `!n` when there is none or this is
    /// not an object.
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl Index<usize> for Value {
    type Output = Value;
    /// Element `i` of an array; `!n` when there is none or this is not an
    /// array.
    fn index(&self, i: usize) -> &Value {
        self.as_array().and_then(|a| a.0.get(i)).unwrap_or(&NULL)
    }
}

impl fmt::Display for Value {
    /// Rison, keys sorted.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::encode::write_value(f, self, true)
    }
}

impl fmt::Debug for Value {
    /// The Rison text (stack-safe, unlike a derived `Debug`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::encode::write_value(f, self, true)
    }
}

impl fmt::Debug for Array {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::encode::write_array(f, self, true, true)
    }
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::encode::write_map(f, self, true, true)
    }
}

impl core::str::FromStr for Value {
    type Err = crate::Error;
    /// Strict Rison ([`decode`](crate::decode)).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        crate::decode(s)
    }
}
