//! The MessagePack data model (spec "Type system"): [`Value`] and its parts.
//!
//! Drop, `Clone`, `PartialEq` and `Debug` are iterative, so values nested
//! far deeper than the decoder's depth limit are still safe on small stacks.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Deref, DerefMut};

use crate::time::Timestamp;

/// A MessagePack object (spec "Type system").
///
/// | Variant | Spec type | Formats |
/// |---|---|---|
/// | `Nil` | Nil | nil |
/// | `Bool` | Boolean | false, true |
/// | `Integer` | Integer, `-(2^63)` to `2^64 - 1` | positive/negative fixint, uint 8–64, int 8–64 |
/// | `Float` | Float (IEEE 754 double, incl. NaN and infinities) | float 32, float 64 |
/// | `String` | String (Raw) | fixstr, str 8/16/32 |
/// | `Binary` | Binary (Raw) | bin 8/16/32 |
/// | `Array` | Array | fixarray, array 16/32 |
/// | `Map` | Map (ordered key/value pairs, any key type) | fixmap, map 16/32 |
/// | `Extension` | Extension (type `-128..=127` and bytes) | fixext 1–16, ext 8/16/32 |
/// | `Timestamp` | Timestamp (extension type `-1`) | timestamp 32/64/96 |
///
/// Equality is structural; floats compare by their bit patterns, so a NaN
/// equals the same NaN and `0.0 != -0.0` (this makes `Value` [`Eq`]).
///
/// ```
/// use utilify_msgpack::{Map, Value};
///
/// let mut m = Map::new();
/// m.push(Value::from("compact"), Value::from(true));
/// m.push(Value::from("schema"), Value::from(0));
/// let v = Value::Map(m);
/// assert_eq!(
///     utilify_msgpack::encode(&v).unwrap(),
///     b"\x82\xa7compact\xc3\xa6schema\x00"
/// );
/// ```
#[derive(Default)]
pub enum Value {
    /// Nil.
    #[default]
    Nil,
    /// Boolean.
    Bool(bool),
    /// Integer.
    Integer(Integer),
    /// Floating point number (a double; float 32 values widen exactly).
    Float(f64),
    /// String: UTF-8 bytes, possibly invalid (spec "Limitation").
    String(Str),
    /// Byte array.
    Binary(Vec<u8>),
    /// Array of objects.
    Array(Array),
    /// Key/value pairs in wire order.
    Map(Map),
    /// Application or reserved extension type other than a timestamp.
    Extension(Extension),
    /// Timestamp (extension type `-1`).
    Timestamp(Timestamp),
}

/// A MessagePack Integer: any whole number from `-(2^63)` to `2^64 - 1`.
///
/// ```
/// use utilify_msgpack::Integer;
///
/// assert_eq!(Integer::from(u64::MAX).as_u64(), Some(u64::MAX));
/// assert_eq!(Integer::from(-1).as_u64(), None);
/// assert!(Integer::try_from(1i128 << 64).is_err());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Integer(i128);

/// The value was outside `-(2^63)..=2^64 - 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntegerOutOfRange;

impl fmt::Display for IntegerOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("integer outside the MessagePack range -(2^63) to 2^64-1")
    }
}

impl core::error::Error for IntegerOutOfRange {}

impl Integer {
    /// The smallest Integer, `-(2^63)`.
    pub const MIN: Integer = Integer(i64::MIN as i128);
    /// The largest Integer, `2^64 - 1`.
    pub const MAX: Integer = Integer(u64::MAX as i128);

    /// The value as an `i64`, if it fits.
    pub fn as_i64(self) -> Option<i64> {
        i64::try_from(self.0).ok()
    }

    /// The value as a `u64`, if it fits.
    pub fn as_u64(self) -> Option<u64> {
        u64::try_from(self.0).ok()
    }

    /// The value as an `i128` (always fits).
    pub fn as_i128(self) -> i128 {
        self.0
    }

    /// The nearest `f64` (round half to even).
    pub fn as_f64(self) -> f64 {
        match self.as_i64() {
            Some(i) => i as f64,
            None => self.0 as u64 as f64,
        }
    }

    /// `true` if [`as_f64`](Self::as_f64) is exact.
    pub fn is_exact_f64(self) -> bool {
        let f = self.as_f64();
        // Every candidate is within (-2^64, 2^64], so the cast back is exact
        // except for 2^64 itself, which i128 holds fine.
        f as i128 == self.0 && f != 18_446_744_073_709_551_616.0
    }
}

impl fmt::Debug for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

macro_rules! integer_from {
    ($($t:ty),*) => {$(
        impl From<$t> for Integer {
            fn from(n: $t) -> Self {
                Integer(n as i128)
            }
        }
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Value::Integer(Integer::from(n))
            }
        }
    )*};
}
integer_from!(u8, u16, u32, u64, i8, i16, i32, i64);

impl TryFrom<i128> for Integer {
    type Error = IntegerOutOfRange;
    fn try_from(n: i128) -> Result<Self, IntegerOutOfRange> {
        if (Integer::MIN.0..=Integer::MAX.0).contains(&n) {
            Ok(Integer(n))
        } else {
            Err(IntegerOutOfRange)
        }
    }
}

impl From<Integer> for i128 {
    fn from(n: Integer) -> i128 {
        n.0
    }
}

/// A MessagePack String: the raw bytes of the str format.
///
/// The spec allows invalid UTF-8 here and asks deserializers to give access
/// to the original bytes, so `Str` keeps bytes. The strict decoder only
/// produces valid UTF-8 unless [`DecodeOptions::allow_invalid_utf8`] is set.
///
/// [`DecodeOptions::allow_invalid_utf8`]: crate::DecodeOptions::allow_invalid_utf8
///
/// ```
/// use utilify_msgpack::Str;
///
/// assert_eq!(Str::from("héllo").as_str(), Some("héllo"));
/// let raw = Str::from_bytes(vec![0x61, 0xff]);
/// assert_eq!(raw.as_str(), None);
/// assert_eq!(raw.to_string_lossy(), "a\u{fffd}");
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Str {
    bytes: Vec<u8>,
}

impl Str {
    /// Wraps raw bytes (not checked for UTF-8).
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Str { bytes }
    }

    /// The bytes as written on the wire.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The bytes, consuming the string.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// The text, if the bytes are valid UTF-8.
    pub fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(&self.bytes).ok()
    }

    /// The text with invalid sequences replaced by U+FFFD (maximal subparts,
    /// as in the WHATWG UTF-8 decoder).
    pub fn to_string_lossy(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// `true` if the bytes are valid UTF-8.
    pub fn is_valid_utf8(&self) -> bool {
        core::str::from_utf8(&self.bytes).is_ok()
    }

    /// Byte length.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// `true` for the empty string.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl From<&str> for Str {
    fn from(s: &str) -> Self {
        Str {
            bytes: s.as_bytes().to_vec(),
        }
    }
}

impl From<String> for Str {
    fn from(s: String) -> Self {
        Str {
            bytes: s.into_bytes(),
        }
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.as_str() {
            Some(s) => fmt::Debug::fmt(s, f),
            None => write!(f, "Str(invalid UTF-8: {})", Hex(&self.bytes)),
        }
    }
}

/// An extension object other than a timestamp: a type and opaque bytes
/// (spec "Extension types"; `0..=127` application, `-128..=-1` reserved).
///
/// ```
/// use utilify_msgpack::{encode, Extension, Value};
///
/// let v = Value::Extension(Extension { type_id: 7, data: vec![1, 2] });
/// assert_eq!(encode(&v).unwrap(), [0xd5, 7, 1, 2]);
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Extension {
    /// The extension type.
    pub type_id: i8,
    /// The payload.
    pub data: Vec<u8>,
}

impl fmt::Debug for Extension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ext({}, {})", self.type_id, Hex(&self.data))
    }
}

pub(crate) struct Hex<'a>(pub(crate) &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// A MessagePack array: a `Vec<Value>` (through `Deref`) with stack-safe
/// drop, clone and comparison.
#[derive(Default)]
pub struct Array {
    items: Vec<Value>,
}

/// A MessagePack map: key/value pairs in wire order (keys of any type,
/// duplicates kept), as a `Vec<(Value, Value)>` through `Deref`, with
/// stack-safe drop, clone and comparison.
#[derive(Default)]
pub struct Map {
    entries: Vec<(Value, Value)>,
}

impl Array {
    /// An empty array.
    pub const fn new() -> Self {
        Array { items: Vec::new() }
    }

    /// An empty array with room for `n` items.
    pub fn with_capacity(n: usize) -> Self {
        Array {
            items: Vec::with_capacity(n),
        }
    }

    /// The items, consuming the array.
    pub fn into_vec(mut self) -> Vec<Value> {
        core::mem::take(&mut self.items)
    }
}

impl Map {
    /// An empty map.
    pub const fn new() -> Self {
        Map {
            entries: Vec::new(),
        }
    }

    /// An empty map with room for `n` pairs.
    pub fn with_capacity(n: usize) -> Self {
        Map {
            entries: Vec::with_capacity(n),
        }
    }

    /// Appends a pair (duplicates are allowed, as on the wire).
    pub fn push(&mut self, key: Value, value: Value) {
        self.entries.push((key, value));
    }

    /// The value of the first pair whose key equals `key`.
    pub fn get(&self, key: &Value) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The value of the first pair whose key is the string `key`.
    pub fn get_str(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| matches!(k, Value::String(s) if s.as_bytes() == key.as_bytes()))
            .map(|(_, v)| v)
    }

    /// The pairs, consuming the map.
    pub fn into_vec(mut self) -> Vec<(Value, Value)> {
        core::mem::take(&mut self.entries)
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

impl Deref for Map {
    type Target = Vec<(Value, Value)>;
    fn deref(&self) -> &Vec<(Value, Value)> {
        &self.entries
    }
}

impl DerefMut for Map {
    fn deref_mut(&mut self) -> &mut Vec<(Value, Value)> {
        &mut self.entries
    }
}

impl From<Vec<Value>> for Array {
    fn from(items: Vec<Value>) -> Self {
        Array { items }
    }
}

impl From<Vec<(Value, Value)>> for Map {
    fn from(entries: Vec<(Value, Value)>) -> Self {
        Map { entries }
    }
}

impl FromIterator<Value> for Array {
    fn from_iter<I: IntoIterator<Item = Value>>(iter: I) -> Self {
        Array {
            items: iter.into_iter().collect(),
        }
    }
}

impl FromIterator<(Value, Value)> for Map {
    fn from_iter<I: IntoIterator<Item = (Value, Value)>>(iter: I) -> Self {
        Map {
            entries: iter.into_iter().collect(),
        }
    }
}

impl IntoIterator for Array {
    type Item = Value;
    type IntoIter = alloc::vec::IntoIter<Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl IntoIterator for Map {
    type Item = (Value, Value);
    type IntoIter = alloc::vec::IntoIter<(Value, Value)>;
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

impl<'a> IntoIterator for &'a Map {
    type Item = &'a (Value, Value);
    type IntoIter = core::slice::Iter<'a, (Value, Value)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

// ------------------------------------------------------------ conversions

impl From<()> for Value {
    fn from((): ()) -> Self {
        Value::Nil
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(f)
    }
}

impl From<f32> for Value {
    fn from(f: f32) -> Self {
        Value::Float(f64::from(f))
    }
}

impl From<Integer> for Value {
    fn from(n: Integer) -> Self {
        Value::Integer(n)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(Str::from(s))
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(Str::from(s))
    }
}

impl From<Str> for Value {
    fn from(s: Str) -> Self {
        Value::String(s)
    }
}

impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Self {
        Value::Binary(b)
    }
}

impl From<&[u8]> for Value {
    fn from(b: &[u8]) -> Self {
        Value::Binary(b.to_vec())
    }
}

impl From<Array> for Value {
    fn from(a: Array) -> Self {
        Value::Array(a)
    }
}

impl From<Vec<Value>> for Value {
    fn from(a: Vec<Value>) -> Self {
        Value::Array(Array::from(a))
    }
}

impl From<Map> for Value {
    fn from(m: Map) -> Self {
        Value::Map(m)
    }
}

impl From<Extension> for Value {
    fn from(e: Extension) -> Self {
        Value::Extension(e)
    }
}

impl From<Timestamp> for Value {
    fn from(t: Timestamp) -> Self {
        Value::Timestamp(t)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(o: Option<T>) -> Self {
        o.map_or(Value::Nil, Into::into)
    }
}

// --------------------------------------------------------------- accessors

impl Value {
    /// The spec type name: `"nil"`, `"boolean"`, `"integer"`, `"float"`,
    /// `"string"`, `"binary"`, `"array"`, `"map"`, `"extension"` or
    /// `"timestamp"`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Integer(_) => "integer",
            Value::Float(_) => "float",
            Value::String(_) => "string",
            Value::Binary(_) => "binary",
            Value::Array(_) => "array",
            Value::Map(_) => "map",
            Value::Extension(_) => "extension",
            Value::Timestamp(_) => "timestamp",
        }
    }

    /// `true` for nil.
    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    /// The boolean, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The integer, if this is one.
    pub fn as_integer(&self) -> Option<Integer> {
        match self {
            Value::Integer(n) => Some(*n),
            _ => None,
        }
    }

    /// The float, if this is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// The string, if this is a valid UTF-8 string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => s.as_str(),
            _ => None,
        }
    }

    /// The bytes, if this is a binary.
    pub fn as_binary(&self) -> Option<&[u8]> {
        match self {
            Value::Binary(b) => Some(b),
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

    /// The map, if this is one.
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    /// The extension, if this is one.
    pub fn as_extension(&self) -> Option<&Extension> {
        match self {
            Value::Extension(e) => Some(e),
            _ => None,
        }
    }

    /// The timestamp, if this is one.
    pub fn as_timestamp(&self) -> Option<Timestamp> {
        match self {
            Value::Timestamp(t) => Some(*t),
            _ => None,
        }
    }

    fn has_children(&self) -> bool {
        match self {
            Value::Array(a) => !a.items.is_empty(),
            Value::Map(m) => !m.entries.is_empty(),
            _ => false,
        }
    }

    /// A leaf copy (containers become empty containers).
    fn shallow_clone(&self) -> Value {
        match self {
            Value::Nil => Value::Nil,
            Value::Bool(b) => Value::Bool(*b),
            Value::Integer(n) => Value::Integer(*n),
            Value::Float(f) => Value::Float(*f),
            Value::String(s) => Value::String(s.clone()),
            Value::Binary(b) => Value::Binary(b.clone()),
            Value::Array(a) => Value::Array(Array::with_capacity(a.len())),
            Value::Map(m) => Value::Map(Map::with_capacity(m.len())),
            Value::Extension(e) => Value::Extension(e.clone()),
            Value::Timestamp(t) => Value::Timestamp(*t),
        }
    }

    /// Leaf equality (containers compare by kind and length only).
    fn shallow_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Integer(a), Value::Integer(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Binary(a), Value::Binary(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => a.len() == b.len(),
            (Value::Map(a), Value::Map(b)) => a.len() == b.len(),
            (Value::Extension(a), Value::Extension(b)) => a == b,
            (Value::Timestamp(a), Value::Timestamp(b)) => a == b,
            _ => false,
        }
    }
}

// ------------------------------------------------------ iterative traversal

/// The children of a container in wire order (map keys and values
/// interleaved).
pub(crate) enum Children<'a> {
    Array(core::slice::Iter<'a, Value>),
    Map(core::slice::Iter<'a, (Value, Value)>, Option<&'a Value>),
}

impl<'a> Children<'a> {
    pub(crate) fn of(v: &'a Value) -> Option<Children<'a>> {
        match v {
            Value::Array(a) => Some(Children::Array(a.items.iter())),
            Value::Map(m) => Some(Children::Map(m.entries.iter(), None)),
            _ => None,
        }
    }
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Value;
    fn next(&mut self) -> Option<&'a Value> {
        match self {
            Children::Array(it) => it.next(),
            Children::Map(it, pending) => {
                if let Some(v) = pending.take() {
                    return Some(v);
                }
                let (k, v) = it.next()?;
                *pending = Some(v);
                Some(k)
            }
        }
    }
}

/// Collected children of a container under construction.
pub(crate) fn finish_container(kind: &Value, mut items: Vec<Value>) -> Value {
    match kind {
        Value::Map(_) => {
            let mut entries = Vec::with_capacity(items.len() / 2);
            let mut it = items.drain(..);
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                entries.push((k, v));
            }
            Value::Map(Map { entries })
        }
        _ => Value::Array(Array { items }),
    }
}

fn drop_children(stack: &mut Vec<Value>) {
    while let Some(mut v) = stack.pop() {
        match &mut v {
            Value::Array(a) => stack.append(&mut a.items),
            Value::Map(m) => {
                for (k, val) in m.entries.drain(..) {
                    stack.push(k);
                    stack.push(val);
                }
            }
            _ => {}
        }
    }
}

impl Drop for Array {
    fn drop(&mut self) {
        if self.items.iter().any(Value::has_children) {
            let mut stack = core::mem::take(&mut self.items);
            drop_children(&mut stack);
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        if self
            .entries
            .iter()
            .any(|(k, v)| k.has_children() || v.has_children())
        {
            let mut stack = Vec::with_capacity(self.entries.len() * 2);
            for (k, v) in self.entries.drain(..) {
                stack.push(k);
                stack.push(v);
            }
            drop_children(&mut stack);
        }
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        let Some(children) = Children::of(self) else {
            return self.shallow_clone();
        };
        let mut stack: Vec<(&Value, Children<'_>, Vec<Value>)> = vec![(self, children, Vec::new())];
        loop {
            let top = stack.last_mut().expect("non-empty stack");
            match top.1.next() {
                Some(child) => match Children::of(child) {
                    Some(c) => stack.push((child, c, Vec::new())),
                    None => top.2.push(child.shallow_clone()),
                },
                None => {
                    let (kind, _, items) = stack.pop().expect("non-empty stack");
                    let done = finish_container(kind, items);
                    match stack.last_mut() {
                        Some(parent) => parent.2.push(done),
                        None => return done,
                    }
                }
            }
        }
    }
}

impl Clone for Array {
    fn clone(&self) -> Self {
        // Each item clones iteratively, so this does not recurse.
        Array {
            items: self.items.iter().map(Value::clone).collect(),
        }
    }
}

impl Clone for Map {
    fn clone(&self) -> Self {
        Map {
            entries: self
                .entries
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        if !self.shallow_eq(other) {
            return false;
        }
        let (Some(a), Some(b)) = (Children::of(self), Children::of(other)) else {
            return true;
        };
        let mut stack = vec![(a, b)];
        while let Some((a, b)) = stack.last_mut() {
            match (a.next(), b.next()) {
                (Some(x), Some(y)) => {
                    if !x.shallow_eq(y) {
                        return false;
                    }
                    if let (Some(ca), Some(cb)) = (Children::of(x), Children::of(y)) {
                        stack.push((ca, cb));
                    }
                }
                (None, None) => {
                    stack.pop();
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for Value {}

/// Consistent with `==`: floats hash by their bits. Iterative.
impl Hash for Value {
    fn hash<H: Hasher>(&self, state: &mut H) {
        fn leaf<H: Hasher>(v: &Value, state: &mut H) {
            core::mem::discriminant(v).hash(state);
            match v {
                Value::Nil => {}
                Value::Bool(b) => b.hash(state),
                Value::Integer(n) => n.hash(state),
                Value::Float(f) => f.to_bits().hash(state),
                Value::String(s) => s.hash(state),
                Value::Binary(b) => b.hash(state),
                Value::Array(a) => a.items.len().hash(state),
                Value::Map(m) => m.entries.len().hash(state),
                Value::Extension(e) => e.hash(state),
                Value::Timestamp(t) => t.hash(state),
            }
        }
        leaf(self, state);
        let Some(children) = Children::of(self) else {
            return;
        };
        let mut stack = vec![children];
        while let Some(top) = stack.last_mut() {
            match top.next() {
                Some(child) => {
                    leaf(child, state);
                    if let Some(c) = Children::of(child) {
                        stack.push(c);
                    }
                }
                None => {
                    stack.pop();
                }
            }
        }
    }
}

impl Hash for Array {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.items.len().hash(state);
        for v in &self.items {
            v.hash(state);
        }
    }
}

impl Hash for Map {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.entries.len().hash(state);
        for (k, v) in &self.entries {
            k.hash(state);
            v.hash(state);
        }
    }
}

impl PartialEq for Array {
    fn eq(&self, other: &Array) -> bool {
        self.items.len() == other.items.len()
            && self.items.iter().zip(&other.items).all(|(a, b)| a == b)
    }
}

impl Eq for Array {}

impl PartialEq for Map {
    fn eq(&self, other: &Map) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|(a, b)| a.0 == b.0 && a.1 == b.1)
    }
}

impl Eq for Map {}

/// `Debug` prints a compact literal: `nil`, `true`, `1`, `1.5f`, `"text"`,
/// `bin(0102)`, `[..]`, `{k: v, ..}`, `ext(5, 01)`, `timestamp(s, ns)`.
impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn leaf(v: &Value, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match v {
                Value::Nil => f.write_str("nil"),
                Value::Bool(b) => write!(f, "{b}"),
                Value::Integer(n) => write!(f, "{n}"),
                Value::Float(x) => write!(f, "{x:?}f"),
                Value::String(s) => write!(f, "{s:?}"),
                Value::Binary(b) => write!(f, "bin({})", Hex(b)),
                Value::Extension(e) => write!(f, "{e:?}"),
                Value::Timestamp(t) => write!(f, "{t:?}"),
                Value::Array(_) => f.write_str("[]"),
                Value::Map(_) => f.write_str("{}"),
            }
        }
        let Some(children) = Children::of(self).filter(|_| self.has_children()) else {
            return leaf(self, f);
        };
        // (children, is_map, index)
        let mut stack = vec![(children, matches!(self, Value::Map(_)), 0usize)];
        f.write_str(if matches!(self, Value::Map(_)) {
            "{"
        } else {
            "["
        })?;
        while let Some((it, is_map, i)) = stack.last_mut() {
            match it.next() {
                Some(child) => {
                    if *i > 0 {
                        f.write_str(if *is_map && *i % 2 == 1 { ": " } else { ", " })?;
                    }
                    *i += 1;
                    match Children::of(child).filter(|_| child.has_children()) {
                        Some(c) => {
                            let m = matches!(child, Value::Map(_));
                            f.write_str(if m { "{" } else { "[" })?;
                            stack.push((c, m, 0));
                        }
                        None => leaf(child, f)?,
                    }
                }
                None => {
                    f.write_str(if *is_map { "}" } else { "]" })?;
                    stack.pop();
                }
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Array {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, v) in self.items.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{v:?}")?;
        }
        f.write_str("]")
    }
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (k, v)) in self.entries.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{k:?}: {v:?}")?;
        }
        f.write_str("}")
    }
}
