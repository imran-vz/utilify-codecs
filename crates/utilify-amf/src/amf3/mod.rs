//! AMF 3 (Adobe, *AMF 3 Specification*, January 2013).
//!
//! [`Value`] mirrors the AMF 3 value types of §3. Strings and traits are
//! always resolved (their reference tables only save space), while object
//! references are kept as [`Value::Reference`], because they can form
//! cycles. The encoder sends repeated strings and traits by reference
//! automatically.
//!
//! Strings from the string table (string values, member and key names,
//! class and vector type names) are [`Arc<str>`] and traits are
//! [`Arc<Traits>`]: a decoded string or traits reference shares the entry it
//! points to instead of copying it, so the decoded value takes memory
//! proportional to the input however often a long string or a large set of
//! traits is referenced.
//!
//! Dropping, cloning and comparing values never recurse, so arbitrarily deep
//! values are safe on small stacks. Comparing reads each shared string or
//! traits allocation a bounded number of times, and the encoder hashes each string allocation
//! once (traits are matched on interned names), so both take time linear in
//! the size of a decoded value.

#[cfg(feature = "tokio-util")]
mod codec;
#[cfg(feature = "serde")]
pub(crate) mod de;
pub(crate) mod decode;
pub(crate) mod encode;
#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io;
#[cfg(feature = "std")]
mod io;
#[cfg(feature = "serde")]
pub(crate) mod ser;
#[cfg(feature = "serde")]
pub(crate) mod serde_impls;
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio;

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::collections::{Map, hash_of};

#[cfg(feature = "tokio-util")]
pub use codec::{Codec, MessageCodec};
#[cfg(feature = "serde")]
pub use de::{Deserializer, from_slice, from_slice_with};
#[cfg(all(feature = "serde", feature = "std"))]
pub use de::{from_reader, from_reader_with};
#[cfg(feature = "serde")]
pub use de::{from_value, from_value_with};
pub(crate) use decode::Machine;
pub use decode::{decode, decode_prefix, decode_with};
pub(crate) use encode::{Encoder, PIECE, Task};
pub use encode::{encode, encode_into, encode_with};
#[cfg(feature = "std")]
pub use io::{read_value, write_value};
#[cfg(all(feature = "serde", feature = "std"))]
pub use ser::{Serializer, to_writer, to_writer_with};
#[cfg(feature = "serde")]
pub use ser::{to_value, to_vec, to_vec_with};
#[cfg(feature = "serde")]
pub use serde_impls::{Externalized, SerializeWith};

pub use crate::{DecodeOptions, EncodeOptions, FLEX_EXTERNALIZABLE_CLASSES};

/// An AMF 3 value (AMF 3 §3.1).
#[derive(Debug, Default)]
pub enum Value {
    /// `undefined` (§3.2).
    #[default]
    Undefined,
    /// `null` (§3.3).
    Null,
    /// `false` or `true` (§3.4, §3.5).
    Boolean(bool),
    /// A 29-bit signed integer, `-2^28 ..= 2^28 - 1` (§3.6).
    Integer(i32),
    /// A double (§3.7).
    Double(f64),
    /// A string (§3.8).
    String(Arc<str>),
    /// A legacy `flash.xml.XMLDocument`, as its string form (§3.9).
    XmlDocument(String),
    /// A date: milliseconds since 1970-01-01T00:00:00Z (§3.10).
    Date(f64),
    /// An array with dense and associative parts (§3.11).
    Array(Array),
    /// An object (§3.12).
    Object(Object),
    /// An E4X `XML` value, as its string form (§3.13).
    Xml(String),
    /// A `flash.utils.ByteArray` (§3.14).
    ByteArray(Vec<u8>),
    /// `Vector.<int>` (§3.15).
    VectorInt(Vector<i32>),
    /// `Vector.<uint>` (§3.15).
    VectorUint(Vector<u32>),
    /// `Vector.<Number>` (§3.15).
    VectorDouble(Vector<f64>),
    /// `Vector.<T>` for any other base type `T` (§3.15).
    VectorObject(ObjectVector),
    /// A `flash.utils.Dictionary` (§3.16).
    Dictionary(Dictionary),
    /// A reference to an earlier complex value: an index into the object
    /// table (§2.2), which holds objects, arrays, dates, XML documents, XML,
    /// byte arrays, vectors and dictionaries in the order they first appear.
    Reference(u32),
}

/// A vector of `int`, `uint` or `Number` (AMF 3 §3.15).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vector<T> {
    /// Whether the vector has a fixed length.
    pub fixed: bool,
    /// The elements.
    pub items: Vec<T>,
}

/// An array (AMF 3 §3.11): name/value pairs and a dense part.
#[derive(Debug, Clone, Default)]
pub struct Array {
    /// The associative part, in encoding order. Keys must not be empty
    /// (the empty string ends the list on the wire).
    pub associative: Vec<(Arc<str>, Value)>,
    /// The dense part (indices `0..len`).
    pub dense: Vec<Value>,
}

/// The traits of an object (AMF 3 §3.12): its class and how it is
/// serialised.
///
/// Equality reads each shared string allocation a bounded number of times,
/// so traits whose member names repeat long strings compare in linear time.
/// `Traits` deliberately does not implement `Hash`: hashing would read a
/// shared string once per occurrence.
#[derive(Debug, Clone, Default)]
pub struct Traits {
    /// The class alias; empty for anonymous objects.
    pub class_name: Arc<str>,
    /// Names of the sealed members, in order.
    pub sealed_names: Vec<Arc<str>>,
    /// Whether dynamic members follow the sealed ones. The wire format
    /// cannot express dynamic externalizable traits (§3.12: `U29O-traits-ext`
    /// has no dynamic flag), so the encoder rejects them.
    pub dynamic: bool,
    /// Whether the class serialises itself (`flash.utils.IExternalizable`);
    /// then there are no member names (sealed or dynamic) and the body is
    /// private.
    pub externalizable: bool,
}

impl PartialEq for Traits {
    fn eq(&self, other: &Traits) -> bool {
        EqMemo::default().traits_content_eq(self, other)
    }
}

impl Eq for Traits {}

impl Traits {
    /// Traits of an anonymous, dynamic object (`{}` in ActionScript).
    pub fn anonymous() -> Traits {
        Traits {
            dynamic: true,
            ..Traits::default()
        }
    }
}

/// An object (AMF 3 §3.12).
#[derive(Debug, Clone, Default)]
pub struct Object {
    /// The traits, shared with other objects of the same traits when
    /// decoded.
    pub traits: Arc<Traits>,
    /// Values of the sealed members, one per name in
    /// [`Traits::sealed_names`].
    pub sealed: Vec<Value>,
    /// Dynamic members (only when [`Traits::dynamic`], and never on an
    /// externalizable object); names must not be empty.
    pub dynamic: Vec<(Arc<str>, Value)>,
    /// The body of an externalizable object (only when
    /// [`Traits::externalizable`]). The specification leaves its format to
    /// the class: the decoder reads it through the class's
    /// [`Externalizable`](crate::Externalizable) handler (see
    /// [`DecodeOptions::externalizable`]) as raw bytes and AMF 3 values; the
    /// Flex classes such as `flex.messaging.io.ArrayCollection` write one
    /// value.
    pub external: Option<Vec<ExternalPart>>,
}

/// A part of an externalizable object's body (AMF 3 §3.12): bytes the
/// class wrote with `IDataOutput` methods, or a value it wrote with
/// `writeObject` (which shares the message's reference tables).
#[derive(Debug, Clone, PartialEq)]
pub enum ExternalPart {
    /// Raw bytes.
    Bytes(Vec<u8>),
    /// An AMF 3 value.
    Value(Value),
}

impl ExternalPart {
    /// The value, for a value part.
    #[must_use]
    pub fn as_value(&self) -> Option<&Value> {
        match self {
            ExternalPart::Value(v) => Some(v),
            ExternalPart::Bytes(_) => None,
        }
    }
}

impl Object {
    /// An anonymous dynamic object with the given members.
    pub fn anonymous(members: Vec<(Arc<str>, Value)>) -> Object {
        Object {
            traits: Arc::new(Traits::anonymous()),
            sealed: Vec::new(),
            dynamic: members,
            external: None,
        }
    }
}

/// A `Vector.<T>` of objects (AMF 3 §3.15).
#[derive(Debug, Clone, Default)]
pub struct ObjectVector {
    /// Whether the vector has a fixed length.
    pub fixed: bool,
    /// The base type name; `"*"` for the any type.
    pub type_name: Arc<str>,
    /// The elements.
    pub items: Vec<Value>,
}

/// A dictionary (AMF 3 §3.16).
#[derive(Debug, Clone, Default)]
pub struct Dictionary {
    /// Whether keys are weakly referenced.
    pub weak_keys: bool,
    /// The entries, in encoding order.
    pub entries: Vec<(Value, Value)>,
}

// ---------------------------------------------------------------------------
// Conversions and accessors.

/// Smallest and largest [`Value::Integer`] (AMF 3 §3.6: 29-bit signed).
pub const INTEGER_RANGE: core::ops::RangeInclusive<i32> = -(1 << 28)..=(1 << 28) - 1;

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

    /// The number of an integer or double.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Integer(i) => Some(f64::from(*i)),
            Value::Double(d) => Some(*d),
            _ => None,
        }
    }

    /// The integer.
    #[must_use]
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Integer(i) => Some(*i),
            _ => None,
        }
    }

    /// The text of a string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The bytes of a byte array.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::ByteArray(b) => Some(b),
            _ => None,
        }
    }

    /// The array.
    #[must_use]
    pub fn as_array(&self) -> Option<&Array> {
        match self {
            Value::Array(a) => Some(a),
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
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Boolean(b)
    }
}

/// An integer, or a double outside [`INTEGER_RANGE`].
impl From<i32> for Value {
    fn from(i: i32) -> Self {
        if INTEGER_RANGE.contains(&i) {
            Value::Integer(i)
        } else {
            Value::Double(i.into())
        }
    }
}

/// An integer, or a double outside [`INTEGER_RANGE`].
impl From<u32> for Value {
    fn from(i: u32) -> Self {
        match i32::try_from(i) {
            Ok(i) => i.into(),
            Err(_) => Value::Double(i.into()),
        }
    }
}

impl From<f64> for Value {
    fn from(d: f64) -> Self {
        Value::Double(d)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s.into())
    }
}

impl From<Arc<str>> for Value {
    fn from(s: Arc<str>) -> Self {
        Value::String(s)
    }
}

/// A byte array.
impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Self {
        Value::ByteArray(b)
    }
}

/// A dense array.
impl From<Vec<Value>> for Value {
    fn from(dense: Vec<Value>) -> Self {
        Value::Array(Array {
            associative: Vec::new(),
            dense,
        })
    }
}

/// A dense array.
impl FromIterator<Value> for Value {
    fn from_iter<I: IntoIterator<Item = Value>>(iter: I) -> Self {
        Value::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl From<Array> for Value {
    fn from(a: Array) -> Self {
        Value::Array(a)
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o)
    }
}

impl From<Dictionary> for Value {
    fn from(d: Dictionary) -> Self {
        Value::Dictionary(d)
    }
}

impl From<ObjectVector> for Value {
    fn from(v: ObjectVector) -> Self {
        Value::VectorObject(v)
    }
}

// ---------------------------------------------------------------------------
// Stack-safe drop, clone and equality.

impl Value {
    /// Whether this value holds other values.
    fn has_children(&self) -> bool {
        match self {
            Value::Array(a) => !a.associative.is_empty() || !a.dense.is_empty(),
            Value::Object(o) => {
                !o.sealed.is_empty()
                    || !o.dynamic.is_empty()
                    || o.external_values().next().is_some()
            }
            Value::VectorObject(v) => !v.items.is_empty(),
            Value::Dictionary(d) => !d.entries.is_empty(),
            _ => false,
        }
    }

    /// Calls `f` on each child in encoding order.
    pub(crate) fn for_each_child<'a>(&'a self, f: impl FnMut(&'a Value)) {
        match self {
            Value::Array(a) => a.for_each_child(f),
            Value::Object(o) => o.for_each_child(f),
            Value::VectorObject(v) => v.items.iter().for_each(f),
            Value::Dictionary(d) => d.for_each_child(f),
            _ => {}
        }
    }

    /// A copy of a container with new children (in encoding order), or a
    /// clone of a leaf.
    fn rebuild(&self, children: &mut alloc::vec::Drain<'_, Value>) -> Value {
        let mut next = || children.next().unwrap_or_default();
        match self {
            Value::Array(a) => Value::Array(Array {
                associative: a
                    .associative
                    .iter()
                    .map(|(k, _)| (k.clone(), next()))
                    .collect(),
                dense: a.dense.iter().map(|_| next()).collect(),
            }),
            Value::Object(o) => Value::Object(Object {
                traits: o.traits.clone(),
                sealed: o.sealed.iter().map(|_| next()).collect(),
                dynamic: o.dynamic.iter().map(|(k, _)| (k.clone(), next())).collect(),
                external: o.external.as_ref().map(|parts| {
                    parts
                        .iter()
                        .map(|p| match p {
                            ExternalPart::Bytes(b) => ExternalPart::Bytes(b.clone()),
                            ExternalPart::Value(_) => ExternalPart::Value(next()),
                        })
                        .collect()
                }),
            }),
            Value::VectorObject(v) => Value::VectorObject(ObjectVector {
                fixed: v.fixed,
                type_name: v.type_name.clone(),
                items: v.items.iter().map(|_| next()).collect(),
            }),
            Value::Dictionary(d) => Value::Dictionary(Dictionary {
                weak_keys: d.weak_keys,
                entries: d.entries.iter().map(|_| (next(), next())).collect(),
            }),
            Value::Undefined => Value::Undefined,
            Value::Null => Value::Null,
            Value::Boolean(b) => Value::Boolean(*b),
            Value::Integer(i) => Value::Integer(*i),
            Value::Double(d) => Value::Double(*d),
            Value::String(s) => Value::String(s.clone()),
            Value::XmlDocument(s) => Value::XmlDocument(s.clone()),
            Value::Date(d) => Value::Date(*d),
            Value::Xml(s) => Value::Xml(s.clone()),
            Value::ByteArray(b) => Value::ByteArray(b.clone()),
            Value::VectorInt(v) => Value::VectorInt(v.clone()),
            Value::VectorUint(v) => Value::VectorUint(v.clone()),
            Value::VectorDouble(v) => Value::VectorDouble(v.clone()),
            Value::Reference(r) => Value::Reference(*r),
        }
    }

    /// Equal ignoring children (which the caller compares).
    fn shallow_eq(&self, other: &Value, memo: &mut EqMemo) -> bool {
        match (self, other) {
            (Value::Array(a), Value::Array(b)) => a.shallow_eq(b, memo),
            (Value::Object(a), Value::Object(b)) => a.shallow_eq(b, memo),
            (Value::VectorObject(a), Value::VectorObject(b)) => a.shallow_eq(b, memo),
            (Value::Dictionary(a), Value::Dictionary(b)) => a.shallow_eq(b),
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Boolean(a), Value::Boolean(b)) => a == b,
            (Value::Integer(a), Value::Integer(b)) => a == b,
            (Value::Double(a), Value::Double(b)) | (Value::Date(a), Value::Date(b)) => a == b,
            (Value::String(a), Value::String(b)) => memo.str_eq(a, b),
            (Value::XmlDocument(a), Value::XmlDocument(b)) | (Value::Xml(a), Value::Xml(b)) => {
                a == b
            }
            (Value::ByteArray(a), Value::ByteArray(b)) => a == b,
            (Value::VectorInt(a), Value::VectorInt(b)) => a == b,
            (Value::VectorUint(a), Value::VectorUint(b)) => a == b,
            (Value::VectorDouble(a), Value::VectorDouble(b)) => a == b,
            (Value::Reference(a), Value::Reference(b)) => a == b,
            _ => false,
        }
    }

    /// Moves the children out (leaving empty containers).
    fn take_children(&mut self, out: &mut Vec<Value>) {
        match self {
            Value::Array(a) => {
                out.extend(a.associative.drain(..).map(|(_, v)| v));
                out.append(&mut a.dense);
            }
            Value::Object(o) => {
                out.append(&mut o.sealed);
                out.extend(o.dynamic.drain(..).map(|(_, v)| v));
                o.take_external(out);
            }
            Value::VectorObject(v) => out.append(&mut v.items),
            Value::Dictionary(d) => {
                for (k, v) in d.entries.drain(..) {
                    out.push(k);
                    out.push(v);
                }
            }
            _ => {}
        }
    }
}

/// Drops `stack` and everything below it without recursion.
pub(crate) fn drop_iteratively(mut stack: Vec<Value>) {
    while let Some(mut v) = stack.pop() {
        if v.has_children() {
            v.take_children(&mut stack);
        }
    }
}

// Each container drains its children onto a heap stack when any child is
// itself a non-empty container, so dropping never recurses more than once.
impl Drop for Array {
    fn drop(&mut self) {
        if self.associative.iter().any(|(_, v)| v.has_children())
            || self.dense.iter().any(Value::has_children)
        {
            let mut stack = Vec::new();
            stack.extend(self.associative.drain(..).map(|(_, v)| v));
            stack.append(&mut self.dense);
            drop_iteratively(stack);
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        let deep = self.sealed.iter().any(Value::has_children)
            || self.dynamic.iter().any(|(_, v)| v.has_children())
            || self.external_values().any(Value::has_children);
        if deep {
            let mut stack = Vec::new();
            stack.append(&mut self.sealed);
            stack.extend(self.dynamic.drain(..).map(|(_, v)| v));
            self.take_external(&mut stack);
            drop_iteratively(stack);
        }
    }
}

impl Drop for ObjectVector {
    fn drop(&mut self) {
        if self.items.iter().any(Value::has_children) {
            drop_iteratively(core::mem::take(&mut self.items));
        }
    }
}

impl Drop for Dictionary {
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
            drop_iteratively(stack);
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
                    kids.clear();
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

impl Array {
    fn for_each_child<'a>(&'a self, mut f: impl FnMut(&'a Value)) {
        self.associative.iter().for_each(|(_, v)| f(v));
        self.dense.iter().for_each(f);
    }

    fn shallow_eq(&self, other: &Array, memo: &mut EqMemo) -> bool {
        self.dense.len() == other.dense.len()
            && self.associative.len() == other.associative.len()
            && self
                .associative
                .iter()
                .zip(&other.associative)
                .all(|(x, y)| memo.str_eq(&x.0, &y.0))
    }
}

impl Object {
    fn for_each_child<'a>(&'a self, mut f: impl FnMut(&'a Value)) {
        self.sealed.iter().for_each(&mut f);
        self.dynamic.iter().for_each(|(_, v)| f(v));
        self.external_values().for_each(f);
    }

    /// The value parts of the external body.
    pub(crate) fn external_values(&self) -> impl Iterator<Item = &Value> {
        self.external
            .iter()
            .flatten()
            .filter_map(ExternalPart::as_value)
    }

    /// Moves the value parts of the external body out (bytes stay).
    fn take_external(&mut self, out: &mut Vec<Value>) {
        for part in self.external.iter_mut().flatten() {
            if let ExternalPart::Value(v) = part {
                out.push(core::mem::take(v));
            }
        }
    }

    fn shallow_eq(&self, other: &Object, memo: &mut EqMemo) -> bool {
        self.sealed.len() == other.sealed.len()
            && self.dynamic.len() == other.dynamic.len()
            && external_shape_eq(self.external.as_deref(), other.external.as_deref())
            && memo.traits_eq(&self.traits, &other.traits)
            && self
                .dynamic
                .iter()
                .zip(&other.dynamic)
                .all(|(x, y)| memo.str_eq(&x.0, &y.0))
    }
}

/// Equal parts kinds and bytes (values are compared as children).
fn external_shape_eq(a: Option<&[ExternalPart]>, b: Option<&[ExternalPart]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| match (x, y) {
                    (ExternalPart::Bytes(x), ExternalPart::Bytes(y)) => x == y,
                    (ExternalPart::Value(_), ExternalPart::Value(_)) => true,
                    _ => false,
                })
        }
        _ => false,
    }
}

impl ObjectVector {
    fn shallow_eq(&self, other: &ObjectVector, memo: &mut EqMemo) -> bool {
        self.fixed == other.fixed
            && self.items.len() == other.items.len()
            && memo.str_eq(&self.type_name, &other.type_name)
    }
}

impl Dictionary {
    fn for_each_child<'a>(&'a self, mut f: impl FnMut(&'a Value)) {
        self.entries.iter().for_each(|(k, v)| {
            f(k);
            f(v);
        });
    }

    fn shallow_eq(&self, other: &Dictionary) -> bool {
        self.weak_keys == other.weak_keys && self.entries.len() == other.entries.len()
    }
}

/// Strings shorter than this are compared directly rather than memoized.
const MEMO_MIN_LEN: usize = 32;

/// Allocations (strings or traits, keyed by address) partitioned into
/// classes known to have equal content, with a content hash per
/// allocation (union-find).
#[derive(Default)]
struct Classes {
    index: Map<usize, usize>,
    parent: Vec<usize>,
    hash: Vec<u64>,
}

impl Classes {
    fn get(&self, addr: usize) -> Option<usize> {
        self.index.get(&addr).copied()
    }

    fn insert(&mut self, addr: usize, hash: u64) -> usize {
        let i = self.parent.len();
        self.parent.push(i);
        self.hash.push(hash);
        self.index.insert(addr, i);
        i
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.parent[a] = b;
    }
}

/// What one comparison has learnt about shared strings and traits.
///
/// Decoded strings and traits are shared ([`Arc`]) by every value that
/// refers to them, so a comparison meets the same allocations many times,
/// in many pairings. Allocations found equal are merged into one class
/// (union-find over both operands), and each allocation's content is
/// hashed once, so allocations with different hashes are known to differ
/// without reading them again. Each byte comparison that succeeds merges
/// two classes, and one that fails ends the comparison, so equality reads
/// every allocation a bounded number of times: it is linear in the size of
/// the values, not in their expanded size or the number of pairings.
#[derive(Default)]
pub(crate) struct EqMemo {
    strings: Classes,
    traits: Classes,
}

#[cfg(test)]
std::thread_local! {
    /// String bytes hashed or compared by [`EqMemo`] on this thread.
    pub(crate) static COMPARED_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_bytes(n: usize) {
    COMPARED_BYTES.with(|c| c.set(c.get() + n));
}

#[cfg(not(test))]
fn count_bytes(_: usize) {}

impl EqMemo {
    /// The class of a long string, hashing it the first time it is seen.
    fn string_class(&mut self, s: &Arc<str>) -> usize {
        let addr = s.as_ptr() as usize;
        match self.strings.get(addr) {
            Some(i) => i,
            None => {
                count_bytes(s.len());
                self.strings.insert(addr, hash_of(&**s))
            }
        }
    }

    /// The content hash of a string (cached for long ones).
    fn string_hash(&mut self, s: &Arc<str>) -> u64 {
        if s.len() < MEMO_MIN_LEN {
            count_bytes(s.len());
            hash_of(&**s)
        } else {
            let i = self.string_class(s);
            self.strings.hash[i]
        }
    }

    fn str_eq(&mut self, a: &Arc<str>, b: &Arc<str>) -> bool {
        if Arc::ptr_eq(a, b) {
            return true;
        }
        if a.len() != b.len() {
            return false;
        }
        if a.len() < MEMO_MIN_LEN {
            count_bytes(a.len());
            return a.as_bytes() == b.as_bytes();
        }
        let (x, y) = (self.string_class(a), self.string_class(b));
        let (x, y) = (self.strings.find(x), self.strings.find(y));
        if x == y {
            return true;
        }
        if self.strings.hash[x] != self.strings.hash[y] {
            return false;
        }
        count_bytes(a.len());
        let eq = a.as_bytes() == b.as_bytes();
        if eq {
            self.strings.union(x, y);
        }
        eq
    }

    fn traits_content_eq(&mut self, a: &Traits, b: &Traits) -> bool {
        a.dynamic == b.dynamic
            && a.externalizable == b.externalizable
            && a.sealed_names.len() == b.sealed_names.len()
            && self.str_eq(&a.class_name, &b.class_name)
            && a.sealed_names
                .iter()
                .zip(&b.sealed_names)
                .all(|(x, y)| self.str_eq(x, y))
    }

    /// The class of a traits allocation, hashing its content (through the
    /// cached string hashes) the first time it is seen.
    fn traits_class(&mut self, t: &Arc<Traits>) -> usize {
        let addr = Arc::as_ptr(t) as usize;
        if let Some(i) = self.traits.get(addr) {
            return i;
        }
        let mut hashes = Vec::with_capacity(t.sealed_names.len() + 1);
        hashes.push(self.string_hash(&t.class_name));
        for name in &t.sealed_names {
            hashes.push(self.string_hash(name));
        }
        let hash = hash_of((t.dynamic, t.externalizable, hashes));
        self.traits.insert(addr, hash)
    }

    fn traits_eq(&mut self, a: &Arc<Traits>, b: &Arc<Traits>) -> bool {
        if Arc::ptr_eq(a, b) {
            return true;
        }
        let (x, y) = (self.traits_class(a), self.traits_class(b));
        let (x, y) = (self.traits.find(x), self.traits.find(y));
        if x == y {
            return true;
        }
        if self.traits.hash[x] != self.traits.hash[y] {
            return false;
        }
        let eq = self.traits_content_eq(a, b);
        if eq {
            self.traits.union(x, y);
        }
        eq
    }
}

/// Compares the pairs on `stack` and all their descendants, iteratively.
pub(crate) fn deep_eq<'a>(mut stack: Vec<(&'a Value, &'a Value)>, memo: &mut EqMemo) -> bool {
    let mut a_kids = Vec::new();
    let mut b_kids = Vec::new();
    while let Some((a, b)) = stack.pop() {
        if !a.shallow_eq(b, memo) {
            return false;
        }
        a.for_each_child(|c| a_kids.push(c));
        b.for_each_child(|c| b_kids.push(c));
        stack.extend(a_kids.drain(..).zip(b_kids.drain(..)));
    }
    true
}

/// Pairs up the children of two containers of the same shape.
fn child_pairs<'a, T>(
    a: &'a T,
    b: &'a T,
    for_each: impl Fn(&'a T, &mut dyn FnMut(&'a Value)),
) -> Vec<(&'a Value, &'a Value)> {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for_each(a, &mut |c| xs.push(c));
    for_each(b, &mut |c| ys.push(c));
    xs.into_iter().zip(ys).collect()
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        deep_eq(vec![(self, other)], &mut EqMemo::default())
    }
}

impl PartialEq for Array {
    fn eq(&self, other: &Array) -> bool {
        let mut memo = EqMemo::default();
        self.shallow_eq(other, &mut memo)
            && deep_eq(
                child_pairs(self, other, |x, f| x.for_each_child(f)),
                &mut memo,
            )
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Object) -> bool {
        let mut memo = EqMemo::default();
        self.shallow_eq(other, &mut memo)
            && deep_eq(
                child_pairs(self, other, |x, f| x.for_each_child(f)),
                &mut memo,
            )
    }
}

impl PartialEq for ObjectVector {
    fn eq(&self, other: &ObjectVector) -> bool {
        let mut memo = EqMemo::default();
        self.shallow_eq(other, &mut memo)
            && deep_eq(self.items.iter().zip(&other.items).collect(), &mut memo)
    }
}

impl PartialEq for Dictionary {
    fn eq(&self, other: &Dictionary) -> bool {
        self.shallow_eq(other)
            && deep_eq(
                child_pairs(self, other, |x, f| x.for_each_child(f)),
                &mut EqMemo::default(),
            )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn compared_bytes(f: impl FnOnce()) -> usize {
        COMPARED_BYTES.with(|c| c.set(0));
        f();
        COMPARED_BYTES.with(core::cell::Cell::get)
    }

    #[test]
    fn independent_decodes_compare_shared_strings_once() {
        let n = 4096;
        let s: Arc<str> = "x".repeat(n).into();
        let v = Value::Array(Array {
            associative: vec![(s.clone(), Value::Null)],
            dense: (0..n).map(|_| Value::String(s.clone())).collect(),
        });
        let bytes = encode(&v).unwrap();
        let (a, b) = (decode(&bytes).unwrap(), decode(&bytes).unwrap());
        // The key and all n strings share one allocation per decode.
        // Each side's string hashed once, then compared once.
        assert_eq!(compared_bytes(|| assert_eq!(a, b)), 3 * n);
        let (Value::Array(x), Value::Array(y)) = (&a, &b) else {
            unreachable!()
        };
        assert_eq!(compared_bytes(|| assert_eq!(x, y)), 3 * n);
    }

    #[test]
    fn independent_decodes_compare_shared_traits_once() {
        let n = 2048;
        let traits = Arc::new(Traits {
            class_name: "c".repeat(n).into(),
            sealed_names: vec!["s".repeat(n).into()],
            dynamic: false,
            externalizable: false,
        });
        let v = Value::Array(Array {
            associative: Vec::new(),
            dense: (0..n)
                .map(|_| {
                    Value::Object(Object {
                        traits: traits.clone(),
                        sealed: vec![Value::Null],
                        dynamic: Vec::new(),
                        external: None,
                    })
                })
                .collect(),
        });
        let bytes = encode(&v).unwrap();
        let (a, b) = (decode(&bytes).unwrap(), decode(&bytes).unwrap());
        assert_eq!(compared_bytes(|| assert_eq!(a, b)), 3 * 2 * n);
    }

    #[test]
    fn memo_does_not_hide_differences() {
        let long = |c: &str| -> Arc<str> { c.repeat(64).into() };
        let (x, y) = (long("a"), long("a"));
        let a = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![Value::String(x.clone()), Value::String(x)],
        });
        let b = Value::Array(Array {
            associative: Vec::new(),
            dense: vec![Value::String(y.clone()), Value::String(long("b"))],
        });
        assert_ne!(a, b);
        assert_ne!(b, a);
    }

    #[test]
    fn traits_equality_compares_shared_names_once() {
        let n = 4096;
        let name = |c: &str| -> Arc<str> { c.repeat(n).into() };
        let (x, y) = (name("x"), name("x"));
        let traits = |s: &Arc<str>| Traits {
            class_name: "C".into(),
            sealed_names: vec![s.clone(); n],
            dynamic: false,
            externalizable: false,
        };
        let (a, b) = (traits(&x), traits(&y));
        assert_eq!(compared_bytes(|| assert_eq!(a, b)), 3 * n + 1);
        let mut c = traits(&y);
        c.sealed_names[n - 1] = name("z");
        assert_ne!(a, c);
    }

    const K: usize = 64;
    const LEN: usize = 1024;

    /// `K` equal strings of `LEN` bytes, each in its own allocation.
    fn equal_strings(c: &str) -> Vec<Arc<str>> {
        (0..K).map(|_| c.repeat(LEN).into()).collect()
    }

    /// Index of the allocation used at position `i` of `K * K`: one side
    /// varies slowly and the other fast, so position by position the
    /// comparison meets every allocation pair.
    fn pick(i: usize, outer: bool) -> usize {
        if outer { i / K } else { i % K }
    }

    /// Bound for 2K hashes and 2K - 1 successful comparisons of `LEN`-byte
    /// strings (a pair memo would read K^2 * LEN bytes).
    const LINEAR: usize = 4 * K * LEN;

    #[test]
    fn value_cross_pairings_are_linear() {
        let side = |outer: bool| {
            let strings = equal_strings("v");
            Value::Array(Array {
                associative: Vec::new(),
                dense: (0..K * K)
                    .map(|i| Value::String(strings[pick(i, outer)].clone()))
                    .collect(),
            })
        };
        let (a, b) = (side(true), side(false));
        let bytes = compared_bytes(|| assert_eq!(a, b));
        assert!(bytes <= LINEAR, "{bytes}");
        // Still exact: one differing allocation makes them unequal.
        let mut c = side(false);
        if let Value::Array(arr) = &mut c {
            arr.dense[K * K - 1] = Value::String("w".repeat(LEN).into());
        }
        assert_ne!(a, c);
    }

    #[test]
    fn direct_traits_cross_pairings_are_linear() {
        let side = |outer: bool| {
            let strings = equal_strings("t");
            Traits {
                class_name: "C".into(),
                sealed_names: (0..K * K)
                    .map(|i| strings[pick(i, outer)].clone())
                    .collect(),
                dynamic: false,
                externalizable: false,
            }
        };
        let (a, b) = (side(true), side(false));
        let bytes = compared_bytes(|| assert_eq!(a, b));
        assert!(bytes <= LINEAR + 1, "{bytes}");
    }

    #[test]
    fn traits_allocation_cross_pairings_are_linear() {
        // K equal traits per side (each with its own long class name and
        // a few sealed names), used by K * K objects in crossing order.
        let side = |outer: bool| {
            let names = equal_strings("n");
            let traits: Vec<Arc<Traits>> = (0..K)
                .map(|i| {
                    Arc::new(Traits {
                        class_name: names[i].clone(),
                        sealed_names: vec!["a".into(), "b".into()],
                        dynamic: false,
                        externalizable: false,
                    })
                })
                .collect();
            Value::Array(Array {
                associative: Vec::new(),
                dense: (0..K * K)
                    .map(|i| {
                        Value::Object(Object {
                            traits: traits[pick(i, outer)].clone(),
                            sealed: vec![Value::Null, Value::Null],
                            dynamic: Vec::new(),
                            external: None,
                        })
                    })
                    .collect(),
            })
        };
        let (a, b) = (side(true), side(false));
        let bytes = compared_bytes(|| assert_eq!(a, b));
        // Plus the short sealed names: hashed once per traits allocation,
        // compared once per successful traits comparison.
        assert!(bytes <= LINEAR + 8 * K, "{bytes}");
    }
}
