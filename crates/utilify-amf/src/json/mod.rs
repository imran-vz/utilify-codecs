//! Conversion between AMF values and JSON: `serde_json::Value` (feature
//! `serde_json`) and `utilify_js_json::Value` (feature `utilify-js-json`).
//!
//! AMF is the ActionScript object model, and its natural JSON mapping is
//! what `JSON.stringify` gives for the decoded value. AMF to JSON resolves
//! references (each reference becomes a copy of the value it points to):
//!
//! | AMF | JSON |
//! |---|---|
//! | number, AMF 3 integer and double | number (`NaN` and infinities become `null`) |
//! | boolean | boolean |
//! | string, long string, XML, XML document | string |
//! | null, undefined, unsupported | `null` |
//! | anonymous and typed object, ECMA array | object (the class name is dropped) |
//! | strict array, AMF 3 array without associative part | array |
//! | AMF 3 array with an associative part | object: associative keys, then `"0"`, `"1"`, … |
//! | AMF 3 externalizable object | the JSON of its body when it is one value, else an array of its parts |
//! | date | ISO 8601 string as `Date.prototype.toISOString`, or `null` when invalid |
//! | byte array, byte part, `Vector.<int>`/`<uint>`/`<Number>` | array of numbers |
//! | `Vector.<T>` of objects | array |
//! | dictionary | object; keys are `String(key)` of the key's JSON |
//!
//! A repeated key keeps its first position with the last value, as in
//! JavaScript. `utilify_js_json` objects also follow ECMAScript property
//! order (integer-like keys first); `serde_json` maps keep insertion order
//! (with its `preserve_order` feature) or sort keys. For `serde_json`,
//! integral numbers up to 2^53 in magnitude become integers (`-0` becomes
//! `0`, as `JSON.stringify` prints it), others floats.
//!
//! JSON to AMF builds anonymous objects and dense arrays (an AMF 3 object
//! is dynamic, or sealed when it has a member with an empty name, which a
//! dynamic member cannot have). In AMF 3, numbers that are integers in
//! `-2^28 ..= 2^28 - 1` (and not `-0`) become [`amf3::Value::Integer`],
//! other numbers [`amf3::Value::Double`] (AMF 3 §3.6). AMF 0 strings longer
//! than 65535 bytes become long strings.
//!
//! All conversions are iterative, and AMF-to-JSON output is bounded by
//! [`ToJsonOptions`].

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::collections::{Map, Set};
use crate::{Error, ErrorKind, Result, TableKind, amf0, amf3};

#[cfg(feature = "serde_json")]
mod serde_json_impl;
#[cfg(feature = "utilify-js-json")]
mod utilify;

#[cfg(feature = "serde_json")]
pub use serde_json_impl::{
    amf0_from_serde_json, amf0_to_serde_json, amf0_to_serde_json_with, amf3_from_serde_json,
    amf3_to_serde_json, amf3_to_serde_json_with,
};
#[cfg(feature = "utilify-js-json")]
pub use utilify::{
    amf0_from_json, amf0_to_json, amf0_to_json_with, amf3_from_json, amf3_to_json,
    amf3_to_json_with,
};

/// Default for [`ToJsonOptions::max_values`].
pub const DEFAULT_MAX_VALUES: usize = 1 << 24;

/// Default for [`ToJsonOptions::max_string_bytes`] (128 MiB).
pub const DEFAULT_MAX_STRING_BYTES: usize = 1 << 27;

/// Default for [`ToJsonOptions::serde_json_max_depth`].
pub const DEFAULT_SERDE_JSON_MAX_DEPTH: usize = 128;

/// Options for converting AMF to JSON.
///
/// References can repeat a large value many times, so a small input can
/// expand to a huge JSON value. Two budgets bound the output, and both are
/// checked before the memory is allocated, each time a reference is
/// expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ToJsonOptions {
    pub(crate) max_values: usize,
    pub(crate) max_string_bytes: usize,
    pub(crate) serde_json_max_depth: usize,
}

impl ToJsonOptions {
    /// At most [`DEFAULT_MAX_VALUES`] JSON values and
    /// [`DEFAULT_MAX_STRING_BYTES`] bytes of strings.
    pub const DEFAULT: ToJsonOptions = ToJsonOptions {
        max_values: DEFAULT_MAX_VALUES,
        max_string_bytes: DEFAULT_MAX_STRING_BYTES,
        serde_json_max_depth: DEFAULT_SERDE_JSON_MAX_DEPTH,
    };

    /// The maximum number of JSON values to produce: every array, object,
    /// string, number, boolean and `null`, including each element of the
    /// arrays made from byte arrays and numeric vectors. Past this limit
    /// conversion fails with [`ErrorKind::ExpansionLimitExceeded`].
    #[must_use]
    pub const fn max_values(mut self, n: usize) -> Self {
        self.max_values = n;
        self
    }

    /// The maximum total length, in UTF-8 bytes, of the strings and object
    /// keys to produce, including keys made from dictionary keys
    /// (`String(key)`) and from the dense indices of arrays with an
    /// associative part. Past this limit conversion fails with
    /// [`ErrorKind::StringExpansionLimitExceeded`].
    #[must_use]
    pub const fn max_string_bytes(mut self, n: usize) -> Self {
        self.max_string_bytes = n;
        self
    }
}

impl ToJsonOptions {
    /// The deepest `serde_json::Value` to build (past it conversion fails
    /// with [`ErrorKind::DepthLimitExceeded`]). `serde_json` values drop
    /// and print recursively, so a deeper tree could overflow the stack of
    /// whoever drops it; 128 matches `serde_json`'s own parsing limit.
    /// `utilify_js_json` values are dismantled iteratively and have no such
    /// limit.
    #[must_use]
    pub const fn serde_json_max_depth(mut self, depth: usize) -> Self {
        self.serde_json_max_depth = depth;
        self
    }
}

impl Default for ToJsonOptions {
    fn default() -> Self {
        ToJsonOptions::DEFAULT
    }
}

// ---------------------------------------------------------------------------
// The JSON side, abstracted.

/// Builds values of one JSON library.
pub(crate) trait Build {
    type V;
    type Obj;
    fn null() -> Self::V;
    fn boolean(b: bool) -> Self::V;
    fn number(n: f64) -> Self::V;
    fn string(s: &str) -> Self::V;
    fn array(items: Vec<Self::V>) -> Self::V;
    fn object(capacity: usize) -> Self::Obj;
    fn insert(o: &mut Self::Obj, key: &str, v: Self::V);
    fn finish(o: Self::Obj) -> Self::V;
    /// UTF-8 length of `String(v)` (JavaScript `ToString`), computed
    /// without building it.
    fn js_string_len(v: &Self::V) -> usize;
    /// `String(v)`.
    fn js_string(v: &Self::V) -> String;
    /// The deepest value to build.
    fn max_depth(options: &ToJsonOptions) -> usize;
    /// Drops values without recursing.
    fn dismantle(values: Vec<Self::V>) {
        drop(values);
    }
}

#[derive(Clone, Copy)]
enum Node<'a> {
    A0(&'a amf0::Value),
    A3(&'a amf3::Value),
    /// A byte part of an externalizable body.
    Bytes(&'a [u8]),
}

impl<'a> Node<'a> {
    fn addr(self) -> usize {
        match self {
            Node::A0(v) => core::ptr::from_ref(v) as usize,
            Node::A3(v) => core::ptr::from_ref(v) as usize,
            Node::Bytes(b) => b.as_ptr() as usize,
        }
    }

    /// Children in encoding order (`AvmPlus` has its AMF 3 value as child,
    /// an externalizable object its parts).
    fn children(self, out: &mut Vec<Node<'a>>) {
        match self {
            Node::A0(amf0::Value::AvmPlus(v)) => out.push(Node::A3(v)),
            Node::A0(v) => v.for_each_child(|c| out.push(Node::A0(c))),
            Node::A3(amf3::Value::Object(o)) if o.external.is_some() => {
                for part in o.external.iter().flatten() {
                    out.push(match part {
                        amf3::ExternalPart::Bytes(b) => Node::Bytes(b),
                        amf3::ExternalPart::Value(v) => Node::A3(v),
                    });
                }
            }
            Node::A3(v) => v.for_each_child(|c| out.push(Node::A3(c))),
            Node::Bytes(_) => {}
        }
    }

    fn is_container(self) -> bool {
        matches!(
            self,
            Node::A0(
                amf0::Value::Object(_)
                    | amf0::Value::EcmaArray(_)
                    | amf0::Value::StrictArray(_)
                    | amf0::Value::AvmPlus(_)
            ) | Node::A3(
                amf3::Value::Array(_)
                    | amf3::Value::Object(_)
                    | amf3::Value::VectorObject(_)
                    | amf3::Value::Dictionary(_)
            )
        )
    }
}

/// A reference's target, with its table and index.
type Resolved<'a> = (Node<'a>, (TableKind, u32));

struct Converter<'a> {
    amf0_table: Vec<&'a amf0::Value>,
    amf3_table: Vec<&'a amf3::Value>,
    options: ToJsonOptions,
    values: usize,
    string_bytes: usize,
}

pub(crate) fn amf0_to<B: Build>(value: &amf0::Value, options: &ToJsonOptions) -> Result<B::V> {
    Converter::new(Node::A0(value), *options).run::<B>(Node::A0(value))
}

pub(crate) fn amf3_to<B: Build>(value: &amf3::Value, options: &ToJsonOptions) -> Result<B::V> {
    Converter::new(Node::A3(value), *options).run::<B>(Node::A3(value))
}

impl<'a> Converter<'a> {
    /// Builds the reference tables: complex values in the order a decoder
    /// registers them (pre-order).
    fn new(root: Node<'a>, options: ToJsonOptions) -> Self {
        let mut amf0_table = Vec::new();
        let mut amf3_table = Vec::new();
        let mut stack = vec![root];
        let mut kids = Vec::new();
        while let Some(n) = stack.pop() {
            match n {
                Node::A0(
                    v @ (amf0::Value::Object(_)
                    | amf0::Value::EcmaArray(_)
                    | amf0::Value::StrictArray(_)),
                ) => {
                    amf0_table.push(v);
                }
                Node::A3(
                    v @ (amf3::Value::XmlDocument(_)
                    | amf3::Value::Date(_)
                    | amf3::Value::Array(_)
                    | amf3::Value::Object(_)
                    | amf3::Value::Xml(_)
                    | amf3::Value::ByteArray(_)
                    | amf3::Value::VectorInt(_)
                    | amf3::Value::VectorUint(_)
                    | amf3::Value::VectorDouble(_)
                    | amf3::Value::VectorObject(_)
                    | amf3::Value::Dictionary(_)),
                ) => amf3_table.push(v),
                _ => {}
            }
            n.children(&mut kids);
            stack.extend(kids.drain(..).rev());
        }
        Converter {
            amf0_table,
            amf3_table,
            options,
            values: 0,
            string_bytes: 0,
        }
    }

    /// The target of a reference, with its table and index.
    fn resolve(&self, node: Node<'a>) -> Result<Option<Resolved<'a>>> {
        let (table, index) = match node {
            Node::A0(amf0::Value::Reference(i)) => (TableKind::Amf0Object, u32::from(*i)),
            Node::A3(amf3::Value::Reference(i)) => (TableKind::Amf3Object, *i),
            _ => return Ok(None),
        };
        let target = match table {
            TableKind::Amf0Object => self.amf0_table.get(index as usize).map(|v| Node::A0(v)),
            _ => self.amf3_table.get(index as usize).map(|v| Node::A3(v)),
        };
        match target {
            Some(t) => Ok(Some((t, (table, index)))),
            None => Err(Error::new(ErrorKind::InvalidReference { table, index })),
        }
    }

    /// Charges `values` JSON values and `bytes` string bytes against the
    /// budgets, before they are allocated.
    fn charge(&mut self, values: usize, bytes: usize) -> Result<()> {
        self.values = self.values.saturating_add(values);
        if self.values > self.options.max_values {
            return Err(Error::new(ErrorKind::ExpansionLimitExceeded {
                limit: self.options.max_values,
            }));
        }
        self.string_bytes = self.string_bytes.saturating_add(bytes);
        if self.string_bytes > self.options.max_string_bytes {
            return Err(Error::new(ErrorKind::StringExpansionLimitExceeded {
                limit: self.options.max_string_bytes,
            }));
        }
        Ok(())
    }

    fn run<B: Build>(self, root: Node<'a>) -> Result<B::V> {
        let mut out = Vec::new();
        let max_depth = B::max_depth(&self.options);
        match self.convert::<B>(root, &mut out, max_depth) {
            Ok(v) => {
                B::dismantle(out);
                Ok(v)
            }
            Err(e) => {
                // Partial results of a failed conversion drop iteratively.
                B::dismantle(out);
                Err(e)
            }
        }
    }

    fn convert<B: Build>(
        mut self,
        root: Node<'a>,
        out: &mut Vec<B::V>,
        max_depth: usize,
    ) -> Result<B::V> {
        enum Work<'a> {
            Visit(Node<'a>, Option<(TableKind, u32)>),
            Build(Node<'a>, usize),
            StringKey(Node<'a>),
        }
        let mut work = vec![Work::Visit(root, None)];
        let mut active: Set<usize> = Set::new();
        let mut kids = Vec::new();
        while let Some(w) = work.pop() {
            match w {
                Work::Visit(node, via) => {
                    if let Some((target, index)) = self.resolve(node)? {
                        work.push(Work::Visit(target, Some(index)));
                        continue;
                    }
                    if node.is_container() {
                        if !active.insert(node.addr()) {
                            let (table, index) = via.unwrap_or((TableKind::Amf0Object, 0));
                            return Err(Error::new(ErrorKind::CyclicReference { table, index }));
                        }
                        if active.len() > max_depth {
                            return Err(Error::new(ErrorKind::DepthLimitExceeded {
                                limit: max_depth,
                            }));
                        }
                        node.children(&mut kids);
                        work.push(Work::Build(node, kids.len()));
                        let dictionary = matches!(node, Node::A3(amf3::Value::Dictionary(_)));
                        work.extend(kids.drain(..).enumerate().rev().map(|(i, k)| match k {
                            // A string dictionary key becomes the key text
                            // itself: `build` takes it from the
                            // dictionary, so it is charged here as the
                            // string value it stands for, but not copied.
                            Node::A3(amf3::Value::String(_)) if dictionary && i % 2 == 0 => {
                                Work::StringKey(k)
                            }
                            k => Work::Visit(k, None),
                        }));
                    } else {
                        let (values, bytes) = leaf_cost(node);
                        self.charge(values, bytes)?;
                        out.push(leaf::<B>(node));
                    }
                }
                Work::StringKey(node) => {
                    let (values, bytes) = leaf_cost(node);
                    self.charge(values, bytes)?;
                    out.push(B::null());
                }
                Work::Build(node, n) => {
                    active.remove(&node.addr());
                    let start = out.len() - n;
                    self.charge(1, key_bytes::<B>(node, &out[start..]))?;
                    let built = build::<B>(node, out.drain(start..));
                    out.push(built);
                }
            }
        }
        Ok(out.pop().unwrap_or_else(B::null))
    }
}

/// The JSON values and string bytes [`leaf`] produces for `node`.
fn leaf_cost(node: Node<'_>) -> (usize, usize) {
    match node {
        Node::A0(
            amf0::Value::String(s) | amf0::Value::LongString(s) | amf0::Value::XmlDocument(s),
        ) => (1, s.len()),
        Node::A3(amf3::Value::String(s)) => (1, s.len()),
        Node::A3(amf3::Value::XmlDocument(s) | amf3::Value::Xml(s)) => (1, s.len()),
        Node::A3(amf3::Value::ByteArray(b)) => (b.len().saturating_add(1), 0),
        Node::Bytes(b) => (b.len().saturating_add(1), 0),
        Node::A3(amf3::Value::VectorInt(v)) => (v.items.len().saturating_add(1), 0),
        Node::A3(amf3::Value::VectorUint(v)) => (v.items.len().saturating_add(1), 0),
        Node::A3(amf3::Value::VectorDouble(v)) => (v.items.len().saturating_add(1), 0),
        Node::A0(amf0::Value::Date(d)) => (1, date_json_bytes(d.millis)),
        Node::A3(amf3::Value::Date(ms)) => (1, date_json_bytes(*ms)),
        _ => (1, 0),
    }
}

/// The string bytes of the keys [`build`] gives `node`, whose converted
/// children are `kids`: member names, the indices of an AMF 3 array's dense
/// part when it has an associative part, and `String(key)` of each
/// dictionary key (a new string, whatever the key's own cost was).
fn key_bytes<B: Build>(node: Node<'_>, kids: &[B::V]) -> usize {
    fn sum<'a, K: AsRef<str> + 'a, V: 'a>(p: impl IntoIterator<Item = &'a (K, V)>) -> usize {
        p.into_iter()
            .fold(0usize, |n, (k, _)| n.saturating_add(k.as_ref().len()))
    }
    match node {
        Node::A0(amf0::Value::Object(o)) => sum(&o.properties),
        Node::A0(amf0::Value::EcmaArray(a)) => sum(&a.properties),
        Node::A3(amf3::Value::Array(a)) if a.associative.is_empty() => 0,
        Node::A3(amf3::Value::Array(a)) => {
            sum(&a.associative).saturating_add(index_key_bytes(a.dense.len()))
        }
        Node::A3(amf3::Value::Object(o)) if o.external.is_none() => o
            .traits
            .sealed_names
            .iter()
            .fold(sum(&o.dynamic), |n, k| n.saturating_add(k.len())),
        Node::A3(amf3::Value::Dictionary(d)) => {
            d.entries
                .iter()
                .zip(kids.iter().step_by(2))
                .fold(0usize, |n, ((key, _), k)| {
                    n.saturating_add(match key {
                        amf3::Value::String(s) => s.len(),
                        _ => B::js_string_len(k),
                    })
                })
        }
        _ => 0,
    }
}

/// Total length of the decimal strings `"0"`, `"1"`, …, of `n` indices.
fn index_key_bytes(n: usize) -> usize {
    let mut total = 0usize;
    let mut digits = 1;
    let mut start = 0usize;
    while start < n {
        let end = start.saturating_mul(10).max(10).min(n);
        total = total.saturating_add((end - start).saturating_mul(digits));
        start = end;
        digits += 1;
    }
    total
}

fn numbers<B: Build, T: Copy + Into<f64>>(items: &[T]) -> B::V {
    B::array(items.iter().map(|&x| B::number(x.into())).collect())
}

fn leaf<B: Build>(node: Node<'_>) -> B::V {
    match node {
        Node::A0(v) => match v {
            amf0::Value::Number(n) => B::number(*n),
            amf0::Value::Boolean(b) => B::boolean(*b),
            amf0::Value::String(s) | amf0::Value::LongString(s) | amf0::Value::XmlDocument(s) => {
                B::string(s)
            }
            amf0::Value::Date(d) => date_json::<B>(d.millis),
            _ => B::null(),
        },
        Node::A3(v) => match v {
            amf3::Value::Boolean(b) => B::boolean(*b),
            amf3::Value::Integer(i) => B::number((*i).into()),
            amf3::Value::Double(d) => B::number(*d),
            amf3::Value::String(s) => B::string(s),
            amf3::Value::XmlDocument(s) | amf3::Value::Xml(s) => B::string(s),
            amf3::Value::Date(ms) => date_json::<B>(*ms),
            amf3::Value::ByteArray(b) => numbers::<B, u8>(b),
            amf3::Value::VectorInt(v) => numbers::<B, i32>(&v.items),
            amf3::Value::VectorUint(v) => numbers::<B, u32>(&v.items),
            amf3::Value::VectorDouble(v) => numbers::<B, f64>(&v.items),
            _ => B::null(),
        },
        Node::Bytes(b) => numbers::<B, u8>(b),
    }
}

#[cfg(test)]
std::thread_local! {
    /// Bytes of key text hashed or copied by [`Keys`] on this thread.
    static KEY_TEXT_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_key_text(n: usize) {
    KEY_TEXT_BYTES.with(|c| c.set(c.get() + n));
}

#[cfg(not(test))]
fn count_key_text(_: usize) {}

/// The members of one JSON object under construction, with JavaScript
/// semantics for repeated keys (first position, last value).
///
/// Decoded AMF 3 member names are shared strings, so an object can repeat
/// one long name many times. Repeats are recognised by the address of the
/// key's bytes before its text is looked at, so each distinct key
/// allocation is hashed once per object and only distinct keys are copied
/// into the JSON object.
struct Keys<'k, V> {
    by_addr: Map<(usize, usize), usize>,
    by_text: Map<Cow<'k, str>, usize>,
    slots: Vec<(Cow<'k, str>, Option<V>)>,
}

impl<'k, V> Keys<'k, V> {
    fn new() -> Self {
        Keys {
            by_addr: Map::new(),
            by_text: Map::new(),
            slots: Vec::new(),
        }
    }

    fn slot(&mut self, key: Cow<'k, str>) -> usize {
        count_key_text(key.len());
        let next = self.slots.len();
        let slot = *self.by_text.entry(key.clone()).or_insert(next);
        if slot == next {
            self.slots.push((key, None));
        }
        slot
    }

    /// Sets a member whose key is borrowed from the AMF value.
    fn set(&mut self, key: &'k str, value: V) {
        let addr = (key.as_ptr() as usize, key.len());
        let slot = match self.by_addr.get(&addr) {
            Some(&slot) => slot,
            None => {
                let slot = self.slot(Cow::Borrowed(key));
                self.by_addr.insert(addr, slot);
                slot
            }
        };
        self.slots[slot].1 = Some(value);
    }

    /// Sets a member whose key text was computed (`String(key)`).
    fn set_owned(&mut self, key: String, value: V) {
        let slot = self.slot(Cow::Owned(key));
        self.slots[slot].1 = Some(value);
    }

    fn into_object<B: Build<V = V>>(self) -> B::Obj {
        let mut o = B::object(self.slots.len());
        for (k, v) in self.slots {
            count_key_text(k.len());
            B::insert(&mut o, &k, v.unwrap_or_else(B::null));
        }
        o
    }
}

/// Decimal text of an array index (`ToString` of a small integer).
fn index_text(i: usize) -> String {
    format!("{i}")
}

fn build<'a, B: Build>(node: Node<'a>, mut kids: impl Iterator<Item = B::V>) -> B::V {
    let mut next = || kids.next().unwrap_or_else(B::null);
    match node {
        Node::A0(amf0::Value::Object(amf0::Object { properties: p, .. }))
        | Node::A0(amf0::Value::EcmaArray(amf0::EcmaArray { properties: p, .. })) => {
            let mut keys = Keys::new();
            for (k, _) in p {
                keys.set(k, next());
            }
            B::finish(keys.into_object::<B>())
        }
        Node::A0(amf0::Value::StrictArray(_)) => B::array(kids.collect()),
        Node::A0(amf0::Value::AvmPlus(_)) => next(),
        Node::A3(amf3::Value::Array(a)) => {
            if a.associative.is_empty() {
                B::array(kids.collect())
            } else {
                let mut keys = Keys::new();
                for (k, _) in &a.associative {
                    keys.set(k, next());
                }
                for (i, v) in kids.enumerate() {
                    keys.set_owned(index_text(i), v);
                }
                B::finish(keys.into_object::<B>())
            }
        }
        Node::A3(amf3::Value::Object(o)) => {
            if let Some(parts) = &o.external {
                return match parts.as_slice() {
                    [amf3::ExternalPart::Value(_)] => next(),
                    _ => B::array(kids.collect()),
                };
            }
            let mut keys = Keys::new();
            for k in &o.traits.sealed_names {
                keys.set(k, next());
            }
            for (k, _) in &o.dynamic {
                keys.set(k, next());
            }
            B::finish(keys.into_object::<B>())
        }
        Node::A3(amf3::Value::VectorObject(_)) => B::array(kids.collect()),
        Node::A3(amf3::Value::Dictionary(d)) => {
            let mut keys = Keys::new();
            for (key, _) in &d.entries {
                let k = next();
                let v = next();
                match key {
                    amf3::Value::String(s) => keys.set(s, v),
                    _ => keys.set_owned(B::js_string(&k), v),
                }
            }
            B::finish(keys.into_object::<B>())
        }
        _ => B::null(),
    }
}

/// Bytes of the string [`date_json`] produces: none for an invalid date
/// (`null`), 24 for years 0 to 9999, 27 for extended years (`±YYYYYY`).
fn date_json_bytes(ms: f64) -> usize {
    match date_time(ms) {
        None => 0,
        Some(t) => {
            let (y, _, _) = civil_from_days(t.div_euclid(86_400_000));
            if (0..=9999).contains(&y) { 24 } else { 27 }
        }
    }
}

/// The clipped time value of a valid date (ECMA-262 §21.4.1.31
/// `TimeClip`), or `None`.
fn date_time(ms: f64) -> Option<i64> {
    if !(-8.64e15..=8.64e15).contains(&ms) {
        return None;
    }
    // In range, `as` truncates toward zero, as `ToIntegerOrInfinity` does.
    Some(ms as i64)
}

/// `JSON.stringify` of a JavaScript `Date` with this time value
/// (ECMA-262 §21.4.4.37 `toJSON`, §21.4.4.36 `toISOString`, §21.4.1.31
/// `TimeClip`).
fn date_json<B: Build>(ms: f64) -> B::V {
    match date_time(ms) {
        None => B::null(),
        Some(t) => B::string(&iso_date(t)),
    }
}

fn iso_date(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s, milli) = (
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000,
    );
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// Proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

// ---------------------------------------------------------------------------
// JSON to AMF.

/// A JSON value being read, abstracted.
pub(crate) enum SourceKind<'a, S> {
    Null,
    Bool(bool),
    Number(f64),
    String(Result<String>),
    Array(Vec<&'a S>),
    Object(Vec<(Result<String>, &'a S)>),
}

/// Reads values of one JSON library.
pub(crate) trait Source: Sized {
    fn kind(&self) -> SourceKind<'_, Self>;
}

/// Post-order construction from a JSON value; `leaf` converts scalars,
/// `array` and `object` assemble containers from converted children.
fn from_json_with<'a, S: Source, T>(
    root: &'a S,
    leaf: impl Fn(SourceKind<'a, S>) -> Result<T>,
    array: impl Fn(Vec<T>) -> T,
    object: impl Fn(Vec<(String, T)>) -> T,
) -> Result<T> {
    enum Work<'a, S> {
        Visit(&'a S),
        Array(usize),
        Object(Vec<Result<String>>),
    }
    let mut work = vec![Work::Visit(root)];
    let mut out: Vec<T> = Vec::new();
    while let Some(w) = work.pop() {
        match w {
            Work::Visit(v) => match v.kind() {
                SourceKind::Array(items) => {
                    work.push(Work::Array(items.len()));
                    work.extend(items.into_iter().rev().map(Work::Visit));
                }
                SourceKind::Object(members) => {
                    let (keys, values): (Vec<_>, Vec<_>) = members.into_iter().unzip();
                    work.push(Work::Object(keys));
                    work.extend(values.into_iter().rev().map(Work::Visit));
                }
                scalar => out.push(leaf(scalar)?),
            },
            Work::Array(n) => {
                let start = out.len() - n;
                let kids: Vec<T> = out.drain(start..).collect();
                out.push(array(kids));
            }
            Work::Object(keys) => {
                let start = out.len() - keys.len();
                let kids: Vec<T> = out.drain(start..).collect();
                let mut props = Vec::with_capacity(keys.len());
                for (k, val) in keys.into_iter().zip(kids) {
                    props.push((k?, val));
                }
                out.push(object(props));
            }
        }
    }
    out.pop().ok_or_else(|| Error::unencodable("empty"))
}

pub(crate) fn to_amf0<S: Source>(value: &S) -> Result<amf0::Value> {
    from_json_with(
        value,
        |v| {
            Ok(match v {
                SourceKind::Bool(b) => amf0::Value::Boolean(b),
                SourceKind::Number(n) => amf0::Value::Number(n),
                SourceKind::String(s) => amf0::Value::from(s?),
                _ => amf0::Value::Null,
            })
        },
        |values| amf0::Value::StrictArray(amf0::StrictArray { values }),
        |properties| {
            amf0::Value::Object(amf0::Object {
                class_name: None,
                properties,
            })
        },
    )
}

/// The AMF 3 number for a JSON number: an integer when integral, in range
/// and not `-0` (AMF 3 §3.6), else a double.
pub(crate) fn amf3_number(n: f64) -> amf3::Value {
    let integral = (-268_435_456.0..=268_435_455.0).contains(&n) && (n as i32) as f64 == n;
    if integral && !(n == 0.0 && n.is_sign_negative()) {
        amf3::Value::Integer(n as i32)
    } else {
        amf3::Value::Double(n)
    }
}

pub(crate) fn to_amf3<S: Source>(value: &S) -> Result<amf3::Value> {
    from_json_with(
        value,
        |v| {
            Ok(match v {
                SourceKind::Bool(b) => amf3::Value::Boolean(b),
                SourceKind::Number(n) => amf3_number(n),
                SourceKind::String(s) => amf3::Value::String(s?.into()),
                _ => amf3::Value::Null,
            })
        },
        |dense| {
            amf3::Value::Array(amf3::Array {
                associative: Vec::new(),
                dense,
            })
        },
        |members| {
            let members: Vec<(alloc::sync::Arc<str>, amf3::Value)> =
                members.into_iter().map(|(k, v)| (k.into(), v)).collect();
            if members.iter().any(|(k, _)| k.is_empty()) {
                // A dynamic member cannot have an empty name (it ends the
                // list), so such objects list every member as sealed.
                let (sealed_names, sealed) = members.into_iter().unzip();
                amf3::Value::Object(amf3::Object {
                    traits: amf3::Traits {
                        class_name: "".into(),
                        sealed_names,
                        dynamic: false,
                        externalizable: false,
                    }
                    .into(),
                    sealed,
                    dynamic: Vec::new(),
                    external: None,
                })
            } else {
                amf3::Value::Object(amf3::Object::anonymous(members))
            }
        },
    )
}

/// ECMAScript `Number::toString` (ECMA-262 §6.1.6.1.20), from the
/// shortest round-trip digits.
#[cfg_attr(not(feature = "serde_json"), allow(dead_code))]
pub(crate) fn js_number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest digits that round-trip: d[.ddd]e<exp>.
    let sci = format!("{:e}", if x < 0.0 { -x } else { x });
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i64;
    let n = exp.parse::<i64>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        let mut s = digits;
        s.extend(core::iter::repeat_n('0', (n - k) as usize));
        s
    } else if 0 < n && n <= 21 {
        let (a, b) = digits.split_at(n as usize);
        format!("{a}.{b}")
    } else if -6 < n && n <= 0 {
        let zeros: String = core::iter::repeat_n('0', (-n) as usize).collect();
        format!("0.{zeros}{digits}")
    } else {
        let e = n - 1;
        let e = if e >= 0 {
            format!("+{e}")
        } else {
            format!("{e}")
        };
        let (a, b) = digits.split_at(1);
        if b.is_empty() {
            format!("{a}e{e}")
        } else {
            format!("{a}.{b}e{e}")
        }
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn index_key_bytes_counts_decimal_digits() {
        for n in [0, 1, 9, 10, 11, 99, 100, 101, 1000, 12_345] {
            let expected: usize = (0..n).map(|i: usize| index_text(i).len()).sum();
            assert_eq!(index_key_bytes(n), expected, "{n}");
        }
    }

    #[test]
    fn js_numbers() {
        for (x, s) in [
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (-0.0, "0"),
            (f64::NAN, "NaN"),
            (f64::NEG_INFINITY, "-Infinity"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ] {
            assert_eq!(js_number_to_string(x), s, "{x}");
        }
    }

    #[test]
    fn date_bytes_match_the_iso_string() {
        for ms in [
            0.0,
            -1.0,
            0.5,
            253_402_300_799_999.0,
            253_402_300_800_000.0,
            -62_167_219_200_000.0,
            -62_167_219_200_001.0,
            8.64e15,
            -8.64e15,
        ] {
            let t = date_time(ms).unwrap();
            assert_eq!(date_json_bytes(ms), iso_date(t).len(), "{ms}");
        }
        for ms in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 8.64e15 + 1.0] {
            assert_eq!(date_time(ms), None);
            assert_eq!(date_json_bytes(ms), 0);
        }
    }
}
