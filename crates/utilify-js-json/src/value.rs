//! [`Value`] and [`Array`], with stack-safe drop, clone and equality.

use crate::prelude::*;
use core::fmt;
use core::ops::{Deref, DerefMut};

use crate::number::write_number;
use crate::object::{Object, ObjectKey};
use crate::string::JsString;

/// A JSON value as JavaScript sees it after `JSON.parse`.
///
/// | Variant | JSON (RFC 8259) | JavaScript |
/// |---|---|---|
/// | `Null` | `null` (§3) | `null` |
/// | `Bool` | `true` / `false` (§3) | boolean |
/// | `Number` | number (§6) | IEEE 754 double (may also hold `NaN`, `±Infinity`, `-0`) |
/// | `String` | string (§7) | string, UTF-16 code units ([`JsString`]) |
/// | `Array` | array (§5) | array ([`Array`]) |
/// | `Object` | object (§4) | ordinary object ([`Object`], ECMAScript key order) |
///
/// `Display` prints the value as `JSON.stringify(value)` would (`{:#}` uses
/// two-space indentation). `Debug` prints a JavaScript-like literal that
/// also shows `NaN`, `Infinity` and `-0`.
///
/// Drop, `Clone`, `PartialEq`, `Debug` and serialisation are iterative, so
/// arbitrarily deep values are safe on small stacks.
///
/// Equality: numbers compare with `f64` `==` (so `NaN != NaN` and
/// `0 == -0`), objects compare entries pairwise in ECMAScript order.
///
/// ```
/// use utilify_js_json::{parse, Value};
///
/// let v = parse(r#"{"name": "Ada", "tags": ["x", 1.5e3, null]}"#).unwrap();
/// let obj = v.as_object().unwrap();
/// assert_eq!(obj.get("name").and_then(Value::as_js_string).unwrap(), "Ada");
/// assert_eq!(v.to_string(), r#"{"name":"Ada","tags":["x",1500,null]}"#);
/// ```
#[derive(Default)]
pub enum Value {
    /// `null`.
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number (an IEEE 754 binary64 value, like a JS number).
    Number(f64),
    /// A string of UTF-16 code units.
    String(JsString),
    /// An array.
    Array(Array),
    /// An object.
    Object(Object),
}

/// A JSON array: a `Vec<Value>` (via `Deref`/`DerefMut`) whose drop, clone
/// and comparison are stack-safe.
///
/// It exists as a newtype only so that dropping a deeply nested array does
/// not recurse; use it like a `Vec`:
///
/// ```
/// use utilify_js_json::{Array, Value};
///
/// let mut a = Array::new();
/// a.push(Value::from(1));
/// a.push(Value::from("two"));
/// assert_eq!(a.len(), 2);
/// let v: Vec<Value> = a.into_vec();
/// assert_eq!(v[1], Value::from("two"));
/// ```
#[derive(Default)]
pub struct Array {
    items: Vec<Value>,
}

impl Array {
    /// An empty array.
    pub const fn new() -> Self {
        Array { items: Vec::new() }
    }

    /// An empty array with room for `capacity` elements.
    pub fn with_capacity(capacity: usize) -> Self {
        Array {
            items: Vec::with_capacity(capacity),
        }
    }

    /// Consumes the array, returning the elements.
    pub fn into_vec(mut self) -> Vec<Value> {
        core::mem::take(&mut self.items)
    }

    /// The elements as a slice.
    pub fn as_slice(&self) -> &[Value] {
        &self.items
    }

    /// The elements as a mutable `Vec`.
    pub fn as_mut_vec(&mut self) -> &mut Vec<Value> {
        &mut self.items
    }
}

impl Deref for Array {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        &self.items
    }
}

impl DerefMut for Array {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut self.items
    }
}

impl From<Vec<Value>> for Array {
    fn from(items: Vec<Value>) -> Self {
        Array { items }
    }
}

impl From<Array> for Vec<Value> {
    fn from(a: Array) -> Self {
        a.into_vec()
    }
}

impl<V: Into<Value>> FromIterator<V> for Array {
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        Array {
            items: iter.into_iter().map(Into::into).collect(),
        }
    }
}

impl<V: Into<Value>> Extend<V> for Array {
    fn extend<I: IntoIterator<Item = V>>(&mut self, iter: I) {
        self.items.extend(iter.into_iter().map(Into::into));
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
        self.items.iter()
    }
}

impl<'a> IntoIterator for &'a mut Array {
    type Item = &'a mut Value;
    type IntoIter = core::slice::IterMut<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter_mut()
    }
}

impl Drop for Array {
    fn drop(&mut self) {
        if self.items.iter().any(Value::has_children) {
            drop_values(core::mem::take(&mut self.items));
        }
    }
}

impl Clone for Array {
    fn clone(&self) -> Self {
        match clone_value_iter(CloneRoot::Array(self)) {
            Value::Array(a) => a,
            _ => Array::new(),
        }
    }
}

impl PartialEq for Array {
    fn eq(&self, other: &Array) -> bool {
        values_equal(Pair::Arrays(self, other))
    }
}

impl fmt::Debug for Array {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::stringify::debug_array(self, f)
    }
}

/// Drops values without recursion: children of containers are moved onto an
/// explicit heap stack before their (now empty) parents are dropped.
pub(crate) fn drop_values(mut stack: Vec<Value>) {
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(mut a) => stack.append(&mut a.items),
            Value::Object(mut o) => stack.extend(o.take_values()),
            _ => {}
        }
    }
}

enum CloneRoot<'a> {
    Array(&'a Array),
    Object(&'a Object),
    Value(&'a Value),
}

enum CloneTask<'a> {
    Visit(&'a Value),
    FinishArray(usize),
    FinishObject(&'a Object),
}

fn clone_value_iter(root: CloneRoot<'_>) -> Value {
    let mut tasks: Vec<CloneTask<'_>> = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    fn schedule<'a>(tasks: &mut Vec<CloneTask<'a>>, v: &'a Value) {
        tasks.push(CloneTask::Visit(v));
    }
    fn open_array<'a>(tasks: &mut Vec<CloneTask<'a>>, a: &'a Array) {
        tasks.push(CloneTask::FinishArray(a.len()));
        for v in a.items.iter().rev() {
            schedule(tasks, v);
        }
    }
    fn open_object<'a>(tasks: &mut Vec<CloneTask<'a>>, o: &'a Object) {
        tasks.push(CloneTask::FinishObject(o));
        for (_, v) in o.raw_entries().iter().rev() {
            schedule(tasks, v);
        }
    }
    match root {
        CloneRoot::Array(a) => open_array(&mut tasks, a),
        CloneRoot::Object(o) => open_object(&mut tasks, o),
        CloneRoot::Value(v) => schedule(&mut tasks, v),
    }
    while let Some(task) = tasks.pop() {
        match task {
            CloneTask::Visit(v) => match v {
                Value::Null => out.push(Value::Null),
                Value::Bool(b) => out.push(Value::Bool(*b)),
                Value::Number(n) => out.push(Value::Number(*n)),
                Value::String(s) => out.push(Value::String(s.clone())),
                Value::Array(a) => open_array(&mut tasks, a),
                Value::Object(o) => open_object(&mut tasks, o),
            },
            CloneTask::FinishArray(n) => {
                let items = out.split_off(out.len() - n);
                out.push(Value::Array(Array { items }));
            }
            CloneTask::FinishObject(o) => {
                let values = out.split_off(out.len() - o.len());
                out.push(Value::Object(Object::from_clone_parts(o, values)));
            }
        }
    }
    out.pop().unwrap_or(Value::Null)
}

pub(crate) fn clone_object(o: &Object) -> Object {
    match clone_value_iter(CloneRoot::Object(o)) {
        Value::Object(o) => o,
        _ => Object::new(),
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        clone_value_iter(CloneRoot::Value(self))
    }
}

enum Pair<'a> {
    Values(&'a Value, &'a Value),
    Arrays(&'a Array, &'a Array),
    Objects(&'a Object, &'a Object),
}

fn values_equal(root: Pair<'_>) -> bool {
    let mut stack: Vec<(&Value, &Value)> = Vec::new();
    fn push_arrays<'a>(
        stack: &mut Vec<(&'a Value, &'a Value)>,
        a: &'a Array,
        b: &'a Array,
    ) -> bool {
        if a.len() != b.len() {
            return false;
        }
        stack.extend(a.items.iter().zip(b.items.iter()));
        true
    }
    fn push_objects<'a>(
        stack: &mut Vec<(&'a Value, &'a Value)>,
        a: &'a Object,
        b: &'a Object,
    ) -> bool {
        if a.len() != b.len() {
            return false;
        }
        for ((ka, va), (kb, vb)) in a.iter().zip(b.iter()) {
            if ka != kb {
                return false;
            }
            stack.push((va, vb));
        }
        true
    }
    let ok = match root {
        Pair::Values(a, b) => {
            stack.push((a, b));
            true
        }
        Pair::Arrays(a, b) => push_arrays(&mut stack, a, b),
        Pair::Objects(a, b) => push_objects(&mut stack, a, b),
    };
    if !ok {
        return false;
    }
    while let Some((a, b)) = stack.pop() {
        let ok = match (a, b) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Number(x), Value::Number(y)) => x == y,
            (Value::String(x), Value::String(y)) => x == y,
            (Value::Array(x), Value::Array(y)) => push_arrays(&mut stack, x, y),
            (Value::Object(x), Value::Object(y)) => push_objects(&mut stack, x, y),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

pub(crate) fn objects_equal(a: &Object, b: &Object) -> bool {
    values_equal(Pair::Objects(a, b))
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        values_equal(Pair::Values(self, other))
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::stringify::debug_value(self, f)
    }
}

/// `JSON.stringify(value)`; with `{:#}`, `JSON.stringify(value, null, 2)`.
/// Strings are always well-formed here (lone surrogates are escaped).
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = if f.alternate() {
            crate::stringify::stringify_pretty(self, 2)
        } else {
            crate::stringify::stringify(self)
        };
        f.write_str(&s)
    }
}

impl Value {
    /// `true` for a non-empty array or object (used to skip the iterative
    /// drop when it is not needed).
    pub(crate) fn has_children(&self) -> bool {
        match self {
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => false,
        }
    }

    /// The JSON type name: `"null"`, `"boolean"`, `"number"`, `"string"`,
    /// `"array"` or `"object"`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }

    /// `true` for `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The boolean, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The number, if this is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// The string, if this is one.
    pub fn as_js_string(&self) -> Option<&JsString> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The array, if this is one.
    pub fn as_array(&self) -> Option<&Array> {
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
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The object, mutably, if this is one.
    pub fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// For an object, the value of `key`.
    pub fn get<K: ObjectKey + ?Sized>(&self, key: &K) -> Option<&Value> {
        self.as_object().and_then(|o| o.get(key))
    }

    /// For an array, the element at `index`.
    pub fn get_index(&self, index: usize) -> Option<&Value> {
        self.as_array().and_then(|a| a.get(index))
    }

    /// Replaces the value with `Null`, returning the old value.
    pub fn take(&mut self) -> Value {
        core::mem::take(self)
    }

    /// JavaScript `ToString(value)` (ECMA-262 §7.1.17), the conversion used
    /// when a value becomes an object key or is concatenated to a string:
    ///
    /// * `null` → `"null"`, booleans → `"true"`/`"false"`;
    /// * numbers → [`number_to_string`](crate::number_to_string);
    /// * strings → themselves;
    /// * arrays → `Array.prototype.join(",")`: elements converted with
    ///   `ToString`, except `null` becomes `""` (nested arrays flatten);
    /// * objects → `"[object Object]"`.
    ///
    /// ```
    /// use utilify_js_json::{parse, Value};
    ///
    /// assert_eq!(Value::from(1e21).to_js_string(), "1e+21");
    /// assert_eq!(parse("[1,[2,null,[3]],null,{}]").unwrap().to_js_string(), "1,2,,3,,[object Object]");
    /// ```
    pub fn to_js_string(&self) -> JsString {
        let mut out = JsString::new();
        scalar_to_js_string(self, &mut out, &mut Vec::new());
        out
    }
}

fn scalar_to_js_string<'a>(
    v: &'a Value,
    out: &mut JsString,
    stack: &mut Vec<core::slice::Iter<'a, Value>>,
) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            let mut s = String::new();
            write_number(&mut s, *n);
            out.push_str(&s);
        }
        Value::String(s) => out.push_js_str(s),
        Value::Object(_) => out.push_str("[object Object]"),
        Value::Array(a) => {
            // Array.prototype.join(","): iterative over nested arrays.
            let base = stack.len();
            stack.push(a.items.iter());
            let mut first = vec![true];
            while stack.len() > base {
                let top = stack.len() - 1;
                let Some(item) = stack[top].next() else {
                    stack.pop();
                    first.pop();
                    continue;
                };
                let fi = first.len() - 1;
                if first[fi] {
                    first[fi] = false;
                } else {
                    out.push_str(",");
                }
                match item {
                    Value::Null => {}
                    Value::Array(inner) => {
                        stack.push(inner.items.iter());
                        first.push(true);
                    }
                    other => scalar_to_js_string(other, out, stack),
                }
            }
        }
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

macro_rules! from_number {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            /// Converts to a JS number (`f64`); integers beyond 2^53 round.
            fn from(n: $t) -> Self {
                Value::Number(n as f64)
            }
        }
    )*};
}
from_number!(f64, f32, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(JsString::from(s))
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(JsString::from(s))
    }
}

impl From<JsString> for Value {
    fn from(s: JsString) -> Self {
        Value::String(s)
    }
}

impl From<Array> for Value {
    fn from(a: Array) -> Self {
        Value::Array(a)
    }
}

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Array(Array::from(v))
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    /// `None` becomes `null`.
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Null, Into::into)
    }
}

impl<V: Into<Value>> FromIterator<V> for Value {
    /// Collects into an array.
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        Value::Array(iter.into_iter().collect())
    }
}

static NULL: Value = Value::Null;

/// `value["key"]`: the member of an object, or `null` if absent or not an
/// object (like `serde_json`, and like JavaScript's `undefined` → `null`).
impl<K: ObjectKey + ?Sized> core::ops::Index<&K> for Value {
    type Output = Value;
    fn index(&self, key: &K) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

/// `value[i]`: the element of an array, or `null` if out of range or not an
/// array.
impl core::ops::Index<usize> for Value {
    type Output = Value;
    fn index(&self, index: usize) -> &Value {
        self.get_index(index).unwrap_or(&NULL)
    }
}
