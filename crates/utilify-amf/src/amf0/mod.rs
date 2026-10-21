//! AMF 0 (Adobe, *AMF 0 Specification*, 2006).
//!
//! [`Value`] mirrors the AMF 0 types of §2. References to complex objects
//! are kept as [`Value::Reference`]; [`Value::AvmPlus`] holds a value that
//! switches to AMF 3 (§3.1).
//!
//! Dropping, cloning and comparing values never recurse, so arbitrarily deep
//! values are safe on small stacks. Comparing shares one AMF 3 memo across
//! all AVM+ values, so AMF 3 strings and traits shared between them are
//! read a bounded number of times.

#[cfg(feature = "tokio-util")]
mod codec;
#[cfg(feature = "serde")]
mod de;
mod decode;
pub(crate) mod encode;
#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "serde")]
pub(crate) mod ser;
#[cfg(feature = "serde")]
mod serde_impls;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "tokio-util")]
pub use codec::{Codec, MessageCodec};
#[cfg(feature = "serde")]
pub use de::{Deserializer, from_slice, from_slice_with, from_value, from_value_with};
#[cfg(all(feature = "serde", feature = "std"))]
pub use de::{from_reader, from_reader_with};
pub(crate) use decode::Machine;
pub use decode::{decode, decode_prefix, decode_with};
#[cfg(feature = "std")]
pub(crate) use encode::write_value_to;
pub use encode::{encode, encode_into, encode_with};
#[cfg(feature = "std")]
pub use io::{read_value, write_value};
#[cfg(all(feature = "serde", feature = "std"))]
pub use ser::{Serializer, to_writer, to_writer_with};
#[cfg(feature = "serde")]
pub use ser::{to_value, to_vec, to_vec_with};

pub use crate::{Date, DecodeOptions, EncodeOptions};

use crate::amf3;

/// An AMF 0 value (AMF 0 §2.1).
#[derive(Debug, Default)]
pub enum Value {
    /// A number (§2.2).
    Number(f64),
    /// A boolean (§2.3). Any non-zero byte decodes as `true`.
    Boolean(bool),
    /// A string (§2.4). The encoder writes a long string (§2.14) when it
    /// needs more than 65535 bytes.
    String(String),
    /// An anonymous object (§2.5) or, with a class name, a typed object
    /// (§2.18).
    Object(Object),
    /// `null` (§2.7).
    #[default]
    Null,
    /// `undefined` (§2.8).
    Undefined,
    /// A reference to an earlier complex value (§2.9): an index into the
    /// table of objects, typed objects, strict arrays and ECMA arrays, in
    /// the order they first appear.
    Reference(u16),
    /// An ECMA (associative) array (§2.10).
    EcmaArray(EcmaArray),
    /// A strict array (§2.12).
    StrictArray(StrictArray),
    /// A date (§2.13).
    Date(Date),
    /// A long string (§2.14).
    LongString(String),
    /// The unsupported marker (§2.15).
    Unsupported,
    /// An XML document, as its string form (§2.17).
    XmlDocument(String),
    /// A value encoded in AMF 3 (§3.1, the AVM+ type marker).
    AvmPlus(Box<amf3::Value>),
}

/// An anonymous or typed object (AMF 0 §2.5, §2.18).
#[derive(Debug, Clone, Default)]
pub struct Object {
    /// The class alias of a typed object; `None` for an anonymous object.
    pub class_name: Option<String>,
    /// The properties, in encoding order.
    pub properties: Vec<(String, Value)>,
}

/// An ECMA array (AMF 0 §2.10).
#[derive(Debug, Clone, Default)]
pub struct EcmaArray {
    /// The `associative-count` header. Writers usually put the number of
    /// properties (Flash Player writes the array's length); readers do not
    /// rely on it, since the properties end with an object-end marker.
    pub count: u32,
    /// The properties, in encoding order.
    pub properties: Vec<(String, Value)>,
}

impl EcmaArray {
    /// An ECMA array whose count is its number of properties.
    pub fn new(properties: Vec<(String, Value)>) -> EcmaArray {
        EcmaArray {
            count: u32::try_from(properties.len()).unwrap_or(u32::MAX),
            properties,
        }
    }
}

/// A strict array (AMF 0 §2.12).
#[derive(Debug, Clone, Default)]
pub struct StrictArray {
    /// The elements; undefined entries of a sparse array are
    /// [`Value::Undefined`].
    pub values: Vec<Value>,
}

impl From<Vec<Value>> for StrictArray {
    fn from(values: Vec<Value>) -> Self {
        StrictArray { values }
    }
}

// ---------------------------------------------------------------------------
// Conversions and accessors.

impl Value {
    /// Whether this is `undefined`.
    #[must_use]
    pub fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }

    /// Whether this is `null`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The boolean.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Boolean(b) => Some(*b),
            _ => None,
        }
    }

    /// The number.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// The text of a string or long string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) | Value::LongString(s) => Some(s),
            _ => None,
        }
    }

    /// The object.
    #[must_use]
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// The elements of a strict array.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::StrictArray(a) => Some(&a.values),
            _ => None,
        }
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Boolean(b)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Number(n)
    }
}

impl From<i32> for Value {
    fn from(n: i32) -> Self {
        Value::Number(n.into())
    }
}

impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Value::Number(n.into())
    }
}

/// A string, or a long string past 65535 bytes.
impl From<String> for Value {
    fn from(s: String) -> Self {
        if s.len() > 0xFFFF {
            Value::LongString(s)
        } else {
            Value::String(s)
        }
    }
}

/// A string, or a long string past 65535 bytes.
impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::from(String::from(s))
    }
}

/// A strict array.
impl From<Vec<Value>> for Value {
    fn from(values: Vec<Value>) -> Self {
        Value::StrictArray(StrictArray { values })
    }
}

/// A strict array.
impl FromIterator<Value> for Value {
    fn from_iter<I: IntoIterator<Item = Value>>(iter: I) -> Self {
        Value::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o)
    }
}

impl From<EcmaArray> for Value {
    fn from(a: EcmaArray) -> Self {
        Value::EcmaArray(a)
    }
}

impl From<StrictArray> for Value {
    fn from(a: StrictArray) -> Self {
        Value::StrictArray(a)
    }
}

impl From<Date> for Value {
    fn from(d: Date) -> Self {
        Value::Date(d)
    }
}

/// An AVM+ value (AMF 0 §3.1).
impl From<amf3::Value> for Value {
    fn from(v: amf3::Value) -> Self {
        Value::AvmPlus(Box::new(v))
    }
}

// ---------------------------------------------------------------------------
// Stack-safe drop, clone and equality.

impl Value {
    fn has_children(&self) -> bool {
        match self {
            Value::Object(o) => !o.properties.is_empty(),
            Value::EcmaArray(a) => !a.properties.is_empty(),
            Value::StrictArray(a) => !a.values.is_empty(),
            _ => false,
        }
    }

    pub(crate) fn for_each_child<'a>(&'a self, mut f: impl FnMut(&'a Value)) {
        match self {
            Value::Object(o) => o.properties.iter().for_each(|(_, v)| f(v)),
            Value::EcmaArray(a) => a.properties.iter().for_each(|(_, v)| f(v)),
            Value::StrictArray(a) => a.values.iter().for_each(f),
            _ => {}
        }
    }

    fn take_children(&mut self, out: &mut Vec<Value>) {
        match self {
            Value::Object(o) => out.extend(o.properties.drain(..).map(|(_, v)| v)),
            Value::EcmaArray(a) => out.extend(a.properties.drain(..).map(|(_, v)| v)),
            Value::StrictArray(a) => out.append(&mut a.values),
            _ => {}
        }
    }

    fn rebuild(&self, children: &mut alloc::vec::Drain<'_, Value>) -> Value {
        let mut next = || children.next().unwrap_or_default();
        match self {
            Value::Object(o) => Value::Object(Object {
                class_name: o.class_name.clone(),
                properties: o
                    .properties
                    .iter()
                    .map(|(k, _)| (k.clone(), next()))
                    .collect(),
            }),
            Value::EcmaArray(a) => Value::EcmaArray(EcmaArray {
                count: a.count,
                properties: a
                    .properties
                    .iter()
                    .map(|(k, _)| (k.clone(), next()))
                    .collect(),
            }),
            Value::StrictArray(a) => Value::StrictArray(StrictArray {
                values: a.values.iter().map(|_| next()).collect(),
            }),
            Value::Number(n) => Value::Number(*n),
            Value::Boolean(b) => Value::Boolean(*b),
            Value::String(s) => Value::String(s.clone()),
            Value::Null => Value::Null,
            Value::Undefined => Value::Undefined,
            Value::Reference(r) => Value::Reference(*r),
            Value::Date(d) => Value::Date(*d),
            Value::LongString(s) => Value::LongString(s.clone()),
            Value::Unsupported => Value::Unsupported,
            Value::XmlDocument(s) => Value::XmlDocument(s.clone()),
            Value::AvmPlus(v) => Value::AvmPlus(v.clone()),
        }
    }

    /// Equal ignoring AMF 0 children (which the caller compares); AVM+
    /// values are compared in full, sharing `memo` so that AMF 3 strings
    /// and traits shared across AVM+ values are compared once.
    fn shallow_eq(&self, other: &Value, memo: &mut amf3::EqMemo) -> bool {
        match (self, other) {
            (Value::Object(a), Value::Object(b)) => a.shallow_eq(b),
            (Value::EcmaArray(a), Value::EcmaArray(b)) => a.shallow_eq(b),
            (Value::StrictArray(a), Value::StrictArray(b)) => a.shallow_eq(b),
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Boolean(a), Value::Boolean(b)) => a == b,
            (Value::String(a), Value::String(b))
            | (Value::LongString(a), Value::LongString(b))
            | (Value::XmlDocument(a), Value::XmlDocument(b)) => a == b,
            (Value::Null, Value::Null)
            | (Value::Undefined, Value::Undefined)
            | (Value::Unsupported, Value::Unsupported) => true,
            (Value::Reference(a), Value::Reference(b)) => a == b,
            (Value::Date(a), Value::Date(b)) => a == b,
            (Value::AvmPlus(a), Value::AvmPlus(b)) => amf3::deep_eq(vec![(&**a, &**b)], memo),
            _ => false,
        }
    }
}

fn drop_iteratively(mut stack: Vec<Value>) {
    while let Some(mut v) = stack.pop() {
        if v.has_children() {
            v.take_children(&mut stack);
        }
    }
}

fn deep(props: &[(String, Value)]) -> bool {
    props.iter().any(|(_, v)| v.has_children())
}

impl Drop for Object {
    fn drop(&mut self) {
        if deep(&self.properties) {
            drop_iteratively(self.properties.drain(..).map(|(_, v)| v).collect());
        }
    }
}

impl Drop for EcmaArray {
    fn drop(&mut self) {
        if deep(&self.properties) {
            drop_iteratively(self.properties.drain(..).map(|(_, v)| v).collect());
        }
    }
}

impl Drop for StrictArray {
    fn drop(&mut self) {
        if self.values.iter().any(Value::has_children) {
            drop_iteratively(core::mem::take(&mut self.values));
        }
    }
}

impl Clone for Value {
    fn clone(&self) -> Value {
        enum Work<'a> {
            Visit(&'a Value),
            Build(&'a Value, usize),
        }
        let mut work = vec![Work::Visit(self)];
        let mut out: Vec<Value> = Vec::new();
        let mut kids: Vec<&Value> = Vec::new();
        while let Some(w) = work.pop() {
            match w {
                Work::Visit(v) if v.has_children() => {
                    v.for_each_child(|c| kids.push(c));
                    work.push(Work::Build(v, kids.len()));
                    work.extend(kids.drain(..).rev().map(Work::Visit));
                }
                Work::Visit(v) => out.push(v.rebuild(&mut Vec::new().drain(..))),
                Work::Build(v, n) => {
                    let start = out.len() - n;
                    let built = v.rebuild(&mut out.drain(start..));
                    out.push(built);
                }
            }
        }
        out.pop().unwrap_or_default()
    }
}

fn keys_eq(a: &[(String, Value)], b: &[(String, Value)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0)
}

impl Object {
    fn shallow_eq(&self, other: &Object) -> bool {
        self.class_name == other.class_name && keys_eq(&self.properties, &other.properties)
    }
}

impl EcmaArray {
    fn shallow_eq(&self, other: &EcmaArray) -> bool {
        self.count == other.count && keys_eq(&self.properties, &other.properties)
    }
}

impl StrictArray {
    fn shallow_eq(&self, other: &StrictArray) -> bool {
        self.values.len() == other.values.len()
    }
}

/// Compares the pairs on `stack` and all their descendants iteratively,
/// with one AMF 3 memo for every AVM+ value inside.
fn deep_eq<'a>(mut stack: Vec<(&'a Value, &'a Value)>) -> bool {
    let mut memo = amf3::EqMemo::default();
    let mut a_kids = Vec::new();
    let mut b_kids = Vec::new();
    while let Some((a, b)) = stack.pop() {
        if !a.shallow_eq(b, &mut memo) {
            return false;
        }
        a.for_each_child(|c| a_kids.push(c));
        b.for_each_child(|c| b_kids.push(c));
        stack.extend(a_kids.drain(..).zip(b_kids.drain(..)));
    }
    true
}

fn property_pairs<'a>(
    a: &'a [(String, Value)],
    b: &'a [(String, Value)],
) -> Vec<(&'a Value, &'a Value)> {
    a.iter().zip(b).map(|(x, y)| (&x.1, &y.1)).collect()
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        deep_eq(vec![(self, other)])
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Object) -> bool {
        self.shallow_eq(other) && deep_eq(property_pairs(&self.properties, &other.properties))
    }
}

impl PartialEq for EcmaArray {
    fn eq(&self, other: &EcmaArray) -> bool {
        self.shallow_eq(other) && deep_eq(property_pairs(&self.properties, &other.properties))
    }
}

impl PartialEq for StrictArray {
    fn eq(&self, other: &StrictArray) -> bool {
        self.shallow_eq(other) && deep_eq(self.values.iter().zip(&other.values).collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use alloc::sync::Arc;

    use super::*;
    use crate::amf3::COMPARED_BYTES;

    fn compared_bytes(f: impl FnOnce()) -> usize {
        COMPARED_BYTES.with(|c| c.set(0));
        f();
        COMPARED_BYTES.with(core::cell::Cell::get)
    }

    #[test]
    fn avm_plus_values_share_one_memo() {
        // A strict array of n + 1 AVM+ values: an n-byte AMF 3 string, then
        // n AMF 3 string references to it (one AMF 3 context per AMF 0
        // decode, so they share one Arc).
        let n = 4096;
        let s: Arc<str> = "x".repeat(n).into();
        let v = Value::StrictArray(StrictArray {
            values: (0..=n)
                .map(|_| Value::AvmPlus(Box::new(amf3::Value::String(s.clone()))))
                .collect(),
        });
        let bytes = encode(&v).unwrap();
        let (a, b) = (decode(&bytes).unwrap(), decode(&bytes).unwrap());
        // Each side's string hashed once, then compared once.
        assert_eq!(compared_bytes(|| assert_eq!(a, b)), 3 * n);
        let (Value::StrictArray(x), Value::StrictArray(y)) = (&a, &b) else {
            unreachable!()
        };
        assert_eq!(compared_bytes(|| assert_eq!(x, y)), 3 * n);
    }

    #[test]
    fn avm_plus_differences_are_found() {
        let long = |c: &str| -> Arc<str> { c.repeat(64).into() };
        let avm = |s: &Arc<str>| Value::AvmPlus(Box::new(amf3::Value::String(s.clone())));
        let (x, y) = (long("a"), long("a"));
        let a = Value::StrictArray(vec![avm(&x), avm(&x)].into());
        let b = Value::StrictArray(vec![avm(&y), avm(&long("b"))].into());
        assert_ne!(a, b);
        let c = Value::StrictArray(vec![avm(&y), avm(&y)].into());
        assert_eq!(a, c);
    }

    #[test]
    fn avm_plus_cross_pairings_are_linear() {
        // Each side holds k equal strings in separate allocations, laid out
        // so that the comparison meets all k^2 allocation pairs.
        let (k, len) = (64, 1024);
        let side = |outer: bool| {
            let strings: Vec<Arc<str>> = (0..k).map(|_| "s".repeat(len).into()).collect();
            let values = (0..k * k)
                .map(|i| {
                    let s = &strings[if outer { i / k } else { i % k }];
                    Value::AvmPlus(Box::new(amf3::Value::String(s.clone())))
                })
                .collect::<Vec<_>>();
            Value::StrictArray(values.into())
        };
        let (a, b) = (side(true), side(false));
        let bytes = compared_bytes(|| assert_eq!(a, b));
        // 2k hashes and at most 2k - 1 successful comparisons.
        assert!(bytes <= 4 * k * len, "{bytes}");
    }
}
