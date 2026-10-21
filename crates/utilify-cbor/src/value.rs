//! The CBOR data model (RFC 8949 §2).

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Deref, DerefMut};

/// A CBOR data item (RFC 8949 §2, §3).
///
/// The model is the generic data model plus the length information that a
/// decoder sees: indefinite-length strings keep their chunks and
/// indefinite-length arrays and maps are marked, so that
/// `encode(&decode(bytes)?) == bytes` for every input in preferred
/// serialization (RFC 8949 §4.1). Integer and float widths are not kept:
/// the encoder always picks the shortest form.
///
/// Dropping, cloning, comparing and printing never recurse, so values nested
/// millions of levels deep are safe on small stacks.
///
/// Equality is structural and exact: floats compare by bit pattern (so
/// `NaN == NaN` and `0.0 != -0.0`), an indefinite-length string differs from
/// the definite one with the same content, and map order matters. Use
/// [`Value::to_definite`] to compare at the level of the data model.
///
/// `Debug` and `Display` print CBOR diagnostic notation (§8):
///
/// ```
/// use utilify_cbor::{decode, Value};
///
/// let v = decode(&[0x82, 0x01, 0xf9, 0x3e, 0x00])?;
/// assert_eq!(v, Value::from(vec![Value::from(1), Value::from(1.5)]));
/// assert_eq!(v.to_string(), "[1, 1.5]");
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub enum Value {
    /// Major type 0: an unsigned integer `0..=2^64-1`.
    Unsigned(u64),
    /// Major type 1: the negative integer `-1 - n`, so `Negative(0)` is -1
    /// and `Negative(u64::MAX)` is -2^64.
    Negative(u64),
    /// Major type 2, definite length.
    Bytes(Vec<u8>),
    /// Major type 2, indefinite length: the chunks (§3.2.3).
    IndefiniteBytes(Vec<Vec<u8>>),
    /// Major type 3, definite length.
    Text(String),
    /// Major type 3, indefinite length: the chunks.
    IndefiniteText(Vec<String>),
    /// Major type 4, definite length.
    Array(Array),
    /// Major type 4, indefinite length.
    IndefiniteArray(Array),
    /// Major type 5, definite length.
    Map(Map),
    /// Major type 5, indefinite length.
    IndefiniteMap(Map),
    /// Major type 6: a tag number and its content.
    Tag(TaggedValue),
    /// Major type 7 `false` / `true` (simple values 20 and 21).
    Bool(bool),
    /// Major type 7 `null` (simple value 22).
    Null,
    /// Major type 7 `undefined` (simple value 23).
    Undefined,
    /// Major type 7, any other simple value.
    Simple(Simple),
    /// Major type 7 floating-point value (half, single or double precision;
    /// all are held exactly as `f64`, including NaN payloads).
    Float(f64),
}

/// A simple value other than `false`, `true`, `null` and `undefined`
/// (RFC 8949 §3.3): 0..=19 or 32..=255.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Simple(pub(crate) u8);

impl Simple {
    /// The simple value `n`, or `None` for 20..=23 (use [`Value::Bool`],
    /// [`Value::Null`], [`Value::Undefined`]) and 24..=31 (which have no
    /// well-formed encoding).
    pub const fn new(n: u8) -> Option<Simple> {
        match n {
            20..=31 => None,
            _ => Some(Simple(n)),
        }
    }

    /// The number.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The items of an array: a `Vec<Value>` (through `Deref`) whose drop is
/// stack-safe.
#[derive(Default, PartialEq)]
pub struct Array(Vec<Value>);

/// The entries of a map, in encoded order: a `Vec<(key, value)>` (through
/// `Deref`) whose drop is stack-safe. Keys may be any data item.
#[derive(Default, PartialEq)]
pub struct Map(Vec<(Value, Value)>);

/// A tag: tag number and content (RFC 8949 §3.4).
#[derive(PartialEq)]
pub struct TaggedValue {
    /// The tag number.
    pub number: u64,
    /// The tag content.
    pub content: Box<Value>,
}

impl Array {
    /// An empty array.
    pub const fn new() -> Self {
        Array(Vec::new())
    }
    /// An empty array with room for `n` items.
    pub fn with_capacity(n: usize) -> Self {
        Array(Vec::with_capacity(n))
    }
    /// The items as a `Vec`.
    pub fn into_vec(mut self) -> Vec<Value> {
        core::mem::take(&mut self.0)
    }
}

impl Map {
    /// An empty map.
    pub const fn new() -> Self {
        Map(Vec::new())
    }
    /// An empty map with room for `n` entries.
    pub fn with_capacity(n: usize) -> Self {
        Map(Vec::with_capacity(n))
    }
    /// The entries as a `Vec`.
    pub fn into_vec(mut self) -> Vec<(Value, Value)> {
        core::mem::take(&mut self.0)
    }
    /// The value of the first entry whose key equals `key` (exact equality,
    /// see [`Value`]).
    pub fn get(&self, key: &Value) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// The value of the first entry whose key is the definite-length text
    /// string `key`.
    pub fn get_str(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(k, _)| matches!(k, Value::Text(t) if t == key))
            .map(|(_, v)| v)
    }
    /// Appends an entry (keeping any existing entry with an equal key).
    pub fn push(&mut self, key: impl Into<Value>, value: impl Into<Value>) {
        self.0.push((key.into(), value.into()));
    }
}

impl TaggedValue {
    /// A tag.
    pub fn new(number: u64, content: impl Into<Value>) -> Self {
        TaggedValue {
            number,
            content: Box::new(content.into()),
        }
    }
    /// The content, consuming the tag.
    pub fn into_content(mut self) -> Value {
        core::mem::replace(&mut *self.content, Value::Null)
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
impl Deref for Map {
    type Target = Vec<(Value, Value)>;
    fn deref(&self) -> &Vec<(Value, Value)> {
        &self.0
    }
}
impl DerefMut for Map {
    fn deref_mut(&mut self) -> &mut Vec<(Value, Value)> {
        &mut self.0
    }
}

impl From<Vec<Value>> for Array {
    fn from(v: Vec<Value>) -> Self {
        Array(v)
    }
}
impl From<Vec<(Value, Value)>> for Map {
    fn from(v: Vec<(Value, Value)>) -> Self {
        Map(v)
    }
}
impl<V: Into<Value>> FromIterator<V> for Array {
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        Array(iter.into_iter().map(Into::into).collect())
    }
}
impl<K: Into<Value>, V: Into<Value>> FromIterator<(K, V)> for Map {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Map(iter
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect())
    }
}

// ------------------------------------------------------------------ drop

/// Moves the children of `v` (if any) onto `stack`, leaving `v` childless so
/// that dropping it does not recurse.
fn take_children(v: &mut Value, stack: &mut Vec<Value>) {
    match v {
        Value::Array(a) | Value::IndefiniteArray(a) => stack.append(&mut a.0),
        Value::Map(m) | Value::IndefiniteMap(m) => {
            for (k, v) in m.0.drain(..) {
                stack.push(k);
                stack.push(v);
            }
        }
        Value::Tag(t) => stack.push(core::mem::replace(&mut *t.content, Value::Null)),
        _ => {}
    }
}

fn has_children(v: &Value) -> bool {
    match v {
        Value::Array(a) | Value::IndefiniteArray(a) => !a.0.is_empty(),
        Value::Map(m) | Value::IndefiniteMap(m) => !m.0.is_empty(),
        Value::Tag(_) => true,
        _ => false,
    }
}

fn drop_iteratively(mut stack: Vec<Value>) {
    while let Some(mut v) = stack.pop() {
        take_children(&mut v, &mut stack);
    }
}

impl Drop for Array {
    fn drop(&mut self) {
        if self.0.iter().any(has_children) {
            drop_iteratively(core::mem::take(&mut self.0));
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        if self
            .0
            .iter()
            .any(|(k, v)| has_children(k) || has_children(v))
        {
            let mut stack = Vec::with_capacity(self.0.len() * 2);
            for (k, v) in self.0.drain(..) {
                stack.push(k);
                stack.push(v);
            }
            drop_iteratively(stack);
        }
    }
}

impl Drop for TaggedValue {
    fn drop(&mut self) {
        if has_children(&self.content) {
            drop_iteratively(vec![core::mem::replace(&mut *self.content, Value::Null)]);
        }
    }
}

// ------------------------------------------------------------ clone / eq

impl Clone for Value {
    /// Stack-safe: clones by encoding and decoding (lossless).
    fn clone(&self) -> Self {
        match self {
            Value::Unsigned(n) => Value::Unsigned(*n),
            Value::Negative(n) => Value::Negative(*n),
            Value::Bytes(b) => Value::Bytes(b.clone()),
            Value::Text(t) => Value::Text(t.clone()),
            Value::Bool(b) => Value::Bool(*b),
            Value::Null => Value::Null,
            Value::Undefined => Value::Undefined,
            Value::Simple(s) => Value::Simple(*s),
            Value::Float(f) => Value::Float(*f),
            Value::IndefiniteBytes(c) => Value::IndefiniteBytes(c.clone()),
            Value::IndefiniteText(c) => Value::IndefiniteText(c.clone()),
            _ => crate::decode::clone_via_encoding(self),
        }
    }
}

impl Clone for Array {
    fn clone(&self) -> Self {
        let mut out = Array::with_capacity(self.len());
        for v in self.iter() {
            out.push(v.clone());
        }
        out
    }
}

impl Clone for Map {
    fn clone(&self) -> Self {
        let mut out = Map::with_capacity(self.len());
        for (k, v) in self.iter() {
            out.0.push((k.clone(), v.clone()));
        }
        out
    }
}

impl Clone for TaggedValue {
    fn clone(&self) -> Self {
        TaggedValue {
            number: self.number,
            content: Box::new((*self.content).clone()),
        }
    }
}

impl PartialEq for Value {
    /// Stack-safe exact structural equality (floats by bit pattern).
    fn eq(&self, other: &Value) -> bool {
        let mut stack: Vec<(&Value, &Value)> = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Value::Unsigned(x), Value::Unsigned(y))
                | (Value::Negative(x), Value::Negative(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::Bytes(x), Value::Bytes(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::IndefiniteBytes(x), Value::IndefiniteBytes(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::Text(x), Value::Text(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::IndefiniteText(x), Value::IndefiniteText(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::Array(x), Value::Array(y))
                | (Value::IndefiniteArray(x), Value::IndefiniteArray(y)) => {
                    if x.len() != y.len() {
                        return false;
                    }
                    stack.extend(x.iter().zip(y.iter()));
                }
                (Value::Map(x), Value::Map(y))
                | (Value::IndefiniteMap(x), Value::IndefiniteMap(y)) => {
                    if x.len() != y.len() {
                        return false;
                    }
                    for ((k1, v1), (k2, v2)) in x.iter().zip(y.iter()) {
                        stack.push((k1, k2));
                        stack.push((v1, v2));
                    }
                }
                (Value::Tag(x), Value::Tag(y)) => {
                    if x.number != y.number {
                        return false;
                    }
                    stack.push((&x.content, &y.content));
                }
                (Value::Bool(x), Value::Bool(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => {}
                (Value::Simple(x), Value::Simple(y)) => {
                    if x != y {
                        return false;
                    }
                }
                (Value::Float(x), Value::Float(y)) => {
                    if x.to_bits() != y.to_bits() {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for Value {}

impl Hash for Value {
    /// Stack-safe, consistent with the exact equality (floats by bit
    /// pattern, length encodings and map order significant).
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut stack: Vec<&Value> = vec![self];
        while let Some(v) = stack.pop() {
            core::mem::discriminant(v).hash(state);
            match v {
                Value::Unsigned(n) | Value::Negative(n) => n.hash(state),
                Value::Bytes(b) => b.hash(state),
                Value::IndefiniteBytes(c) => c.hash(state),
                Value::Text(t) => t.hash(state),
                Value::IndefiniteText(c) => c.hash(state),
                Value::Array(a) | Value::IndefiniteArray(a) => {
                    a.len().hash(state);
                    stack.extend(a.iter().rev());
                }
                Value::Map(m) | Value::IndefiniteMap(m) => {
                    m.len().hash(state);
                    for (k, v) in m.iter().rev() {
                        stack.push(v);
                        stack.push(k);
                    }
                }
                Value::Tag(t) => {
                    t.number.hash(state);
                    stack.push(&t.content);
                }
                Value::Bool(b) => b.hash(state),
                Value::Null | Value::Undefined => {}
                Value::Simple(s) => s.hash(state),
                Value::Float(f) => f.to_bits().hash(state),
            }
        }
    }
}

impl Hash for Array {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.len().hash(state);
        for v in self.iter() {
            v.hash(state);
        }
    }
}

impl Hash for Map {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.len().hash(state);
        for (k, v) in self.iter() {
            k.hash(state);
            v.hash(state);
        }
    }
}

impl Hash for TaggedValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.number.hash(state);
        self.content.hash(state);
    }
}

impl Eq for Array {}
impl Eq for Map {}
impl Eq for TaggedValue {}

impl Default for Value {
    /// `null`.
    fn default() -> Self {
        Value::Null
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::diag::diagnostic(self))
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::diag::diagnostic(self))
    }
}

impl fmt::Debug for Array {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = Value::Array(self.clone());
        fmt::Debug::fmt(&v, f)
    }
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = Value::Map(self.clone());
        fmt::Debug::fmt(&v, f)
    }
}

impl fmt::Debug for TaggedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = Value::Tag(self.clone());
        fmt::Debug::fmt(&v, f)
    }
}

// ---------------------------------------------------------------- access

impl Value {
    /// The integer `n` if it is in CBOR's basic integer range
    /// `-2^64..=2^64-1`.
    pub fn integer(n: i128) -> Option<Value> {
        if n >= 0 {
            u64::try_from(n).ok().map(Value::Unsigned)
        } else {
            u64::try_from(-1 - n).ok().map(Value::Negative)
        }
    }

    /// The integer `sign * magnitude` in preferred serialization: a basic
    /// integer when it fits, otherwise a bignum (tag 2 or 3, §3.4.3) with
    /// leading zero bytes removed. `magnitude` is big-endian.
    ///
    /// ```
    /// use utilify_cbor::{encode, Value};
    ///
    /// let big = Value::from_big_integer(false, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
    /// assert_eq!(encode(&big), [0xc2, 0x49, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    /// assert_eq!(Value::from_big_integer(true, &[0, 5]), Value::from(-5));
    /// ```
    pub fn from_big_integer(negative: bool, magnitude: &[u8]) -> Value {
        let start = magnitude
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(magnitude.len());
        let mag = &magnitude[start..];
        if mag.is_empty() {
            return Value::Unsigned(0);
        }
        if !negative {
            if mag.len() <= 8 {
                return Value::Unsigned(be_u64(mag));
            }
            return Value::Tag(TaggedValue::new(2, Value::Bytes(mag.to_vec())));
        }
        // -magnitude = -1 - (magnitude - 1)
        let mut m = mag.to_vec();
        for b in m.iter_mut().rev() {
            if *b == 0 {
                *b = 0xff;
            } else {
                *b -= 1;
                break;
            }
        }
        let start = m.iter().position(|&b| b != 0).unwrap_or(m.len());
        let m = &m[start..];
        if m.len() <= 8 {
            return Value::Negative(be_u64(m));
        }
        Value::Tag(TaggedValue::new(3, Value::Bytes(m.to_vec())))
    }

    /// The value of an integer (major types 0 and 1).
    pub fn as_integer(&self) -> Option<i128> {
        match *self {
            Value::Unsigned(n) => Some(n as i128),
            Value::Negative(n) => Some(-1 - n as i128),
            _ => None,
        }
    }

    /// The value of an integer or a bignum (tags 2 and 3, §3.4.3) that fits
    /// an `i128`.
    ///
    /// ```
    /// use utilify_cbor::Value;
    ///
    /// let big = Value::from(-(1i128 << 100));
    /// assert_eq!(big.as_tag().map(|t| t.number), Some(3));
    /// assert_eq!(big.to_i128(), Some(-(1i128 << 100)));
    /// ```
    pub fn to_i128(&self) -> Option<i128> {
        if let Some(n) = self.as_integer() {
            return Some(n);
        }
        let (negative, magnitude) = self.as_bignum()?;
        let mag = crate::value::bignum_u128(&magnitude)?;
        if negative {
            // -1 - mag
            if mag > i128::MAX as u128 {
                return None;
            }
            Some(-1 - mag as i128)
        } else {
            i128::try_from(mag).ok()
        }
    }

    /// The value of a non-negative integer or a bignum (tag 2) that fits a
    /// `u128`.
    pub fn to_u128(&self) -> Option<u128> {
        match self {
            Value::Unsigned(n) => Some(*n as u128),
            Value::Tag(_) => match self.as_bignum()? {
                (false, m) => crate::value::bignum_u128(&m),
                _ => None,
            },
            _ => None,
        }
    }

    /// For a bignum (tag 2 or 3 on a byte string, §3.4.3): whether it is
    /// negative, and the big-endian bytes `n` of its argument (the value is
    /// `n`, or `-1 - n` when negative).
    pub fn as_bignum(&self) -> Option<(bool, Cow<'_, [u8]>)> {
        match self {
            Value::Tag(t) if t.number == 2 || t.number == 3 => {
                Some((t.number == 3, t.content.byte_string()?))
            }
            _ => None,
        }
    }

    /// The value of a float.
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::Float(f) => Some(f),
            _ => None,
        }
    }

    /// The value of a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// The bytes of a definite-length byte string.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// The text of a definite-length text string.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The items of an array (either length encoding).
    pub fn as_array(&self) -> Option<&Array> {
        match self {
            Value::Array(a) | Value::IndefiniteArray(a) => Some(a),
            _ => None,
        }
    }

    /// The entries of a map (either length encoding).
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) | Value::IndefiniteMap(m) => Some(m),
            _ => None,
        }
    }

    /// The tag, if this is one.
    pub fn as_tag(&self) -> Option<&TaggedValue> {
        match self {
            Value::Tag(t) => Some(t),
            _ => None,
        }
    }

    /// The bytes of a byte string of either length encoding (chunks
    /// concatenated).
    pub fn byte_string(&self) -> Option<Cow<'_, [u8]>> {
        match self {
            Value::Bytes(b) => Some(Cow::Borrowed(b)),
            Value::IndefiniteBytes(c) => Some(Cow::Owned(c.concat())),
            _ => None,
        }
    }

    /// The text of a text string of either length encoding (chunks
    /// concatenated).
    pub fn text_string(&self) -> Option<Cow<'_, str>> {
        match self {
            Value::Text(t) => Some(Cow::Borrowed(t)),
            Value::IndefiniteText(c) => Some(Cow::Owned(c.concat())),
            _ => None,
        }
    }

    /// Whether this is an integer, float, or bignum-free number item.
    pub fn is_number(&self) -> bool {
        matches!(
            self,
            Value::Unsigned(_) | Value::Negative(_) | Value::Float(_)
        )
    }

    /// A copy with every indefinite-length item made definite (strings
    /// concatenated), as §6.1 and §4.2.1 do. Nothing else changes: map
    /// order, keys and bignums (tags 2 and 3) are kept as they are, so the
    /// copy has the same basic generic data model (§5.6.1) as `self`.
    ///
    /// Two values are equal in the generic data model (ignoring map order
    /// and float/integer width) when their deterministic encodings are
    /// equal; see
    /// [`EncodeOptions::DETERMINISTIC`](crate::EncodeOptions::DETERMINISTIC).
    pub fn to_definite(&self) -> Value {
        let bytes = crate::EncodeOptions::LOSSLESS
            .definite_lengths(true)
            .encode(self);
        crate::decode::decode_lossless(&bytes)
    }

    /// CBOR diagnostic notation (RFC 8949 §8), with the `_` indicator for
    /// indefinite-length items (§8.1).
    pub fn to_diagnostic(&self) -> String {
        crate::diag::diagnostic(self)
    }

    /// A short name for the kind of item.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Unsigned(_) => "unsigned integer",
            Value::Negative(_) => "negative integer",
            Value::Bytes(_) | Value::IndefiniteBytes(_) => "byte string",
            Value::Text(_) | Value::IndefiniteText(_) => "text string",
            Value::Array(_) | Value::IndefiniteArray(_) => "array",
            Value::Map(_) | Value::IndefiniteMap(_) => "map",
            Value::Tag(_) => "tag",
            Value::Bool(_) => "boolean",
            Value::Null => "null",
            Value::Undefined => "undefined",
            Value::Simple(_) => "simple value",
            Value::Float(_) => "float",
        }
    }
}

/// A big-endian magnitude as `u128`, if it fits (leading zeros ignored).
pub(crate) fn bignum_u128(b: &[u8]) -> Option<u128> {
    let start = b.iter().position(|&x| x != 0).unwrap_or(b.len());
    let m = &b[start..];
    if m.len() > 16 {
        return None;
    }
    Some(m.iter().fold(0u128, |a, &x| (a << 8) | x as u128))
}

fn be_u64(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |acc, &x| (acc << 8) | x as u64)
}

// ------------------------------------------------------------ From impls

macro_rules! from_unsigned {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Value { Value::Unsigned(n as u64) }
        }
    )*};
}
macro_rules! from_signed {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Value {
                if n >= 0 { Value::Unsigned(n as u64) } else { Value::Negative(!(n as i64) as u64) }
            }
        }
    )*};
}
from_unsigned!(u8, u16, u32, u64, usize);
from_signed!(i8, i16, i32, i64, isize);

impl From<f64> for Value {
    fn from(f: f64) -> Value {
        Value::Float(f)
    }
}
impl From<f32> for Value {
    fn from(f: f32) -> Value {
        Value::Float(crate::float::f32_to_f64(f.to_bits()))
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Text(String::from(s))
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Text(s)
    }
}
impl From<&[u8]> for Value {
    fn from(b: &[u8]) -> Value {
        Value::Bytes(b.to_vec())
    }
}
impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Value {
        Value::Bytes(b)
    }
}
impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Value {
        Value::Array(Array(v))
    }
}
impl From<Array> for Value {
    fn from(a: Array) -> Value {
        Value::Array(a)
    }
}
impl From<Map> for Value {
    fn from(m: Map) -> Value {
        Value::Map(m)
    }
}
impl From<TaggedValue> for Value {
    fn from(t: TaggedValue) -> Value {
        Value::Tag(t)
    }
}
impl From<Simple> for Value {
    fn from(s: Simple) -> Value {
        Value::Simple(s)
    }
}
impl From<i128> for Value {
    /// A basic integer when it fits, otherwise a bignum (tags 2 and 3) in
    /// preferred serialization (§3.4.3).
    fn from(n: i128) -> Value {
        if let Some(v) = Value::integer(n) {
            return v;
        }
        let negative = n < 0;
        let magnitude = n.unsigned_abs();
        Value::from_big_integer(negative, &magnitude.to_be_bytes())
    }
}
impl From<u128> for Value {
    /// A basic integer when it fits, otherwise a bignum (tag 2).
    fn from(n: u128) -> Value {
        Value::from_big_integer(false, &n.to_be_bytes())
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    /// `None` becomes `null`.
    fn from(o: Option<T>) -> Value {
        o.map_or(Value::Null, Into::into)
    }
}
