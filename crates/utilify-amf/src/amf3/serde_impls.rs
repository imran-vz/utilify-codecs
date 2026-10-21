//! `Serialize` / `Deserialize` for the AMF 3 value types, and
//! [`Externalized`].

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt;

use serde::de::{self, Deserialize, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq, SerializeStruct};

use super::{Array, Dictionary, ExternalPart, INTEGER_RANGE, Object, Value};
use crate::collections::Set;
use crate::serde_common::{EXT_FIELDS, MAGIC_EXT};
use crate::write::Budget;
use crate::{
    DEFAULT_MAX_EXPANDED_BYTES, DEFAULT_MAX_EXPANDED_VALUES, DEFAULT_SERDE_MAX_DEPTH, Date, Error,
    ErrorKind, TableKind, amf0,
};

// ---------------------------------------------------------------------------
// Serialize: the serde data model, with references resolved.

/// The reference targets of a value being serialised, and the limits:
/// nesting within `max_depth`, reference expansion within
/// [`DEFAULT_MAX_EXPANDED_VALUES`] and [`DEFAULT_MAX_EXPANDED_BYTES`].
///
/// Only the values references point to are remembered (found by their
/// position in the walk), so a value without references needs no table;
/// the targets are charged to `budget` before they are stored.
pub(crate) struct Ctx<'a> {
    /// Referenced positions in the AMF 0 / AMF 3 object tables, sorted.
    wanted0: Vec<u32>,
    wanted3: Vec<u32>,
    /// Complex values met so far (their table positions).
    seen0: Cell<u32>,
    seen3: Cell<u32>,
    table0: RefCell<crate::collections::Map<u32, &'a amf0::Value>>,
    table3: RefCell<crate::collections::Map<u32, &'a Value>>,
    budget: Budget,
    charged: Cell<usize>,
    max_depth: usize,
    active: RefCell<Set<usize>>,
    depth: Cell<usize>,
    /// Nesting of reference expansions.
    expanding: Cell<usize>,
    values: Cell<usize>,
    bytes: Cell<usize>,
}

/// Bytes charged per remembered reference target.
const TARGET_ENTRY: usize = 48;

/// Whether an AMF 3 value takes an object-table entry (AMF 3 §2.2).
fn complex3(v: &Value) -> bool {
    !matches!(
        v,
        Value::Undefined
            | Value::Null
            | Value::Boolean(_)
            | Value::Integer(_)
            | Value::Double(_)
            | Value::String(_)
            | Value::Reference(_)
    )
}

/// Whether an AMF 0 value takes an object-table entry (AMF 0 §2.9).
fn complex0(v: &amf0::Value) -> bool {
    matches!(
        v,
        amf0::Value::Object(_) | amf0::Value::EcmaArray(_) | amf0::Value::StrictArray(_)
    )
}

/// Limits for serialising the value types.
#[derive(Clone)]
pub(crate) struct Limits {
    pub(crate) budget: Budget,
    pub(crate) max_depth: usize,
}

impl Limits {
    pub(crate) fn default_limits() -> Self {
        Limits {
            budget: Budget::new(crate::DEFAULT_MAX_BUFFERED_BYTES.into()),
            max_depth: DEFAULT_SERDE_MAX_DEPTH,
        }
    }

    pub(crate) fn from_options(options: &crate::EncodeOptions) -> Self {
        Limits {
            budget: Budget::new(options.max_buffered_bytes.into()),
            max_depth: options.serde_max_depth,
        }
    }
}

/// Collects referenced positions (charged), below the depth limit (deeper
/// values fail before they are serialised). Recursion is bounded by it.
struct Scan<'b> {
    wanted0: Vec<u32>,
    wanted3: Vec<u32>,
    budget: &'b Budget,
    max_depth: usize,
    error: Option<Error>,
}

impl Scan<'_> {
    fn want(&mut self, amf0: bool, i: u32) {
        if self.error.is_some() {
            return;
        }
        if let Err(e) = crate::write::take(self.budget, core::mem::size_of::<u32>() * 2) {
            self.error = Some(e);
            return;
        }
        if amf0 {
            self.wanted0.push(i);
        } else {
            self.wanted3.push(i);
        }
    }

    fn amf3(&mut self, v: &Value, depth: usize) {
        if let Value::Reference(i) = v {
            self.want(false, *i);
        }
        if depth > self.max_depth || self.error.is_some() {
            return;
        }
        v.for_each_child(|c| self.amf3(c, depth + 1));
    }

    fn amf0(&mut self, v: &amf0::Value, depth: usize) {
        match v {
            amf0::Value::Reference(i) => self.want(true, u32::from(*i)),
            amf0::Value::AvmPlus(inner) => self.amf3(inner, depth + 1),
            _ => {}
        }
        if depth > self.max_depth || self.error.is_some() {
            return;
        }
        v.for_each_child(|c| self.amf0(c, depth + 1));
    }
}

impl<'a> Ctx<'a> {
    fn new(scan: Scan<'_>, limits: &Limits) -> Result<Self, Error> {
        if let Some(e) = scan.error {
            return Err(e);
        }
        let charged = (scan.wanted0.len() + scan.wanted3.len()) * core::mem::size_of::<u32>() * 2;
        let (mut wanted0, mut wanted3) = (scan.wanted0, scan.wanted3);
        wanted0.sort_unstable();
        wanted0.dedup();
        wanted3.sort_unstable();
        wanted3.dedup();
        Ok(Ctx {
            wanted0,
            wanted3,
            seen0: Cell::new(0),
            seen3: Cell::new(0),
            table0: RefCell::new(crate::collections::Map::new()),
            table3: RefCell::new(crate::collections::Map::new()),
            budget: limits.budget.clone(),
            charged: Cell::new(charged),
            max_depth: limits.max_depth,
            active: RefCell::new(Set::new()),
            depth: Cell::new(0),
            expanding: Cell::new(0),
            values: Cell::new(0),
            bytes: Cell::new(0),
        })
    }

    fn scan<'b>(limits: &'b Limits) -> Scan<'b> {
        Scan {
            wanted0: Vec::new(),
            wanted3: Vec::new(),
            budget: &limits.budget,
            max_depth: limits.max_depth,
            error: None,
        }
    }

    pub(crate) fn for_amf0(root: &'a amf0::Value, limits: &Limits) -> Result<Self, Error> {
        let mut scan = Ctx::scan(limits);
        scan.amf0(root, 0);
        Ctx::new(scan, limits)
    }

    fn for_amf3(root: &'a Value, limits: &Limits) -> Result<Self, Error> {
        let mut scan = Ctx::scan(limits);
        scan.amf3(root, 0);
        Ctx::new(scan, limits)
    }

    /// Notes `v`'s table position (pre-order, outside expansions) and keeps
    /// it if a reference points there.
    fn register3(&self, v: &'a Value) -> Result<(), Error> {
        if self.expanding.get() == 0 && complex3(v) {
            let i = self.seen3.get();
            self.seen3.set(i.saturating_add(1));
            if self.wanted3.binary_search(&i).is_ok() {
                self.take(TARGET_ENTRY)?;
                self.table3.borrow_mut().insert(i, v);
            }
        }
        Ok(())
    }

    pub(crate) fn register0(&self, v: &'a amf0::Value) -> Result<(), Error> {
        if self.expanding.get() == 0 && complex0(v) {
            let i = self.seen0.get();
            self.seen0.set(i.saturating_add(1));
            if self.wanted0.binary_search(&i).is_ok() {
                self.take(TARGET_ENTRY)?;
                self.table0.borrow_mut().insert(i, v);
            }
        }
        Ok(())
    }

    fn take(&self, n: usize) -> Result<(), Error> {
        crate::write::take(&self.budget, n)?;
        self.charged.set(self.charged.get() + n);
        Ok(())
    }

    fn amf3_target(&self, index: u32) -> Option<&'a Value> {
        self.table3.borrow().get(&index).copied()
    }

    /// Enters a value: depth, and the budgets inside an expansion.
    pub(crate) fn enter(&self, bytes: usize) -> Result<Guard<'_, 'a>, Error> {
        if self.depth.get() >= self.max_depth {
            return Err(Error::new(ErrorKind::DepthLimitExceeded {
                limit: self.max_depth,
            }));
        }
        self.charge(1, bytes)?;
        self.depth.set(self.depth.get() + 1);
        Ok(Guard { ctx: self })
    }

    /// Charges `values` values and `bytes` bytes when inside a reference
    /// expansion, before they are handed to the serialiser.
    pub(crate) fn charge(&self, values: usize, bytes: usize) -> Result<(), Error> {
        if self.expanding.get() == 0 {
            return Ok(());
        }
        self.values.set(self.values.get().saturating_add(values));
        if self.values.get() > DEFAULT_MAX_EXPANDED_VALUES {
            return Err(Error::new(ErrorKind::ExpansionLimitExceeded {
                limit: DEFAULT_MAX_EXPANDED_VALUES,
            }));
        }
        self.bytes.set(self.bytes.get().saturating_add(bytes));
        if self.bytes.get() > DEFAULT_MAX_EXPANDED_BYTES {
            return Err(Error::new(ErrorKind::StringExpansionLimitExceeded {
                limit: DEFAULT_MAX_EXPANDED_BYTES,
            }));
        }
        Ok(())
    }

    /// Serialises the target of a reference to `addr`'s container.
    pub(crate) fn expand<S: ser::Serializer>(
        &self,
        table: TableKind,
        index: u32,
        addr: usize,
        f: impl FnOnce() -> Result<S::Ok, S::Error>,
    ) -> Result<S::Ok, S::Error> {
        if !self.active.borrow_mut().insert(addr) {
            return Err(ser::Error::custom(Error::new(ErrorKind::CyclicReference {
                table,
                index,
            })));
        }
        self.expanding.set(self.expanding.get() + 1);
        let r = f();
        self.expanding.set(self.expanding.get() - 1);
        self.active.borrow_mut().remove(&addr);
        r
    }

    pub(crate) fn amf0_target(&self, index: u16) -> Option<&'a amf0::Value> {
        self.table0.borrow().get(&u32::from(index)).copied()
    }

    /// Marks a container as being serialised (so a reference back to it is
    /// a cycle).
    pub(crate) fn open(&self, addr: usize) {
        self.active.borrow_mut().insert(addr);
    }

    pub(crate) fn close(&self, addr: usize) {
        self.active.borrow_mut().remove(&addr);
    }
}

impl Drop for Ctx<'_> {
    fn drop(&mut self) {
        crate::write::refund(&self.budget, self.charged.get());
    }
}

pub(crate) struct Guard<'c, 'a> {
    ctx: &'c Ctx<'a>,
}

impl Drop for Guard<'_, '_> {
    fn drop(&mut self) {
        self.ctx.depth.set(self.ctx.depth.get() - 1);
    }
}

/// An AMF 3 value with its serialisation context.
pub(crate) struct S3<'c, 'a> {
    pub(crate) v: &'a Value,
    pub(crate) ctx: &'c Ctx<'a>,
}

/// Digits of `i` in decimal (the key it stands for).
fn decimal_len(mut i: usize) -> usize {
    let mut n = 1;
    while i >= 10 {
        i /= 10;
        n += 1;
    }
    n
}

struct Bytes<'a>(&'a [u8]);

impl Serialize for Bytes<'_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

fn leaf_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.len(),
        Value::XmlDocument(s) | Value::Xml(s) => s.len(),
        Value::ByteArray(b) => b.len(),
        _ => 0,
    }
}

impl Serialize for S3<'_, '_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let ctx = self.ctx;
        let _guard = ctx.enter(leaf_bytes(self.v)).map_err(ser::Error::custom)?;
        ctx.register3(self.v).map_err(ser::Error::custom)?;
        let addr = core::ptr::from_ref(self.v) as usize;
        match self.v {
            Value::Undefined | Value::Null => s.serialize_unit(),
            Value::Boolean(b) => s.serialize_bool(*b),
            Value::Integer(i) => s.serialize_i32(*i),
            Value::Double(d) => s.serialize_f64(*d),
            Value::String(t) => s.serialize_str(t),
            Value::XmlDocument(t) | Value::Xml(t) => s.serialize_str(t),
            Value::Date(ms) => Date::from_millis(*ms).serialize(s),
            Value::ByteArray(b) => s.serialize_bytes(b),
            Value::VectorInt(v) => {
                ctx.charge(v.items.len(), 0).map_err(ser::Error::custom)?;
                s.collect_seq(&v.items)
            }
            Value::VectorUint(v) => {
                ctx.charge(v.items.len(), 0).map_err(ser::Error::custom)?;
                s.collect_seq(&v.items)
            }
            Value::VectorDouble(v) => {
                ctx.charge(v.items.len(), 0).map_err(ser::Error::custom)?;
                s.collect_seq(&v.items)
            }
            Value::Reference(index) => {
                let Some(target) = ctx.amf3_target(*index) else {
                    return Err(ser::Error::custom(Error::new(
                        ErrorKind::InvalidReference {
                            table: TableKind::Amf3Object,
                            index: *index,
                        },
                    )));
                };
                let target_addr = core::ptr::from_ref(target) as usize;
                ctx.expand::<S>(TableKind::Amf3Object, *index, target_addr, || {
                    S3 { v: target, ctx }.serialize(s)
                })
            }
            container => {
                ctx.open(addr);
                let r = serialize_container(container, ctx, s);
                ctx.close(addr);
                r
            }
        }
    }
}

fn serialize_container<'a, S: ser::Serializer>(
    v: &'a Value,
    ctx: &Ctx<'a>,
    s: S,
) -> Result<S::Ok, S::Error> {
    let kid = |v: &'a Value| S3 { v, ctx };
    match v {
        Value::Array(a) if a.associative.is_empty() => {
            let mut seq = s.serialize_seq(Some(a.dense.len()))?;
            for x in &a.dense {
                seq.serialize_element(&kid(x))?;
            }
            seq.end()
        }
        Value::Array(a) => {
            let mut map = s.serialize_map(Some(a.associative.len() + a.dense.len()))?;
            for (k, x) in &a.associative {
                ctx.charge(0, k.len()).map_err(ser::Error::custom)?;
                map.serialize_entry(&**k, &kid(x))?;
            }
            for (i, x) in a.dense.iter().enumerate() {
                ctx.charge(0, decimal_len(i)).map_err(ser::Error::custom)?;
                map.serialize_entry(&(i as u64), &kid(x))?;
            }
            map.end()
        }
        Value::Object(o) => match &o.external {
            Some(parts) => match parts.as_slice() {
                [ExternalPart::Value(body)] => kid(body).serialize(s),
                parts => {
                    let mut seq = s.serialize_seq(Some(parts.len()))?;
                    for p in parts {
                        match p {
                            ExternalPart::Bytes(b) => {
                                ctx.charge(1, b.len()).map_err(ser::Error::custom)?;
                                seq.serialize_element(&Bytes(b))?;
                            }
                            ExternalPart::Value(x) => seq.serialize_element(&kid(x))?,
                        }
                    }
                    seq.end()
                }
            },
            None => {
                let mut map = s.serialize_map(Some(o.sealed.len() + o.dynamic.len()))?;
                for (k, x) in o.traits.sealed_names.iter().zip(&o.sealed) {
                    ctx.charge(0, k.len()).map_err(ser::Error::custom)?;
                    map.serialize_entry(&**k, &kid(x))?;
                }
                for (k, x) in &o.dynamic {
                    ctx.charge(0, k.len()).map_err(ser::Error::custom)?;
                    map.serialize_entry(&**k, &kid(x))?;
                }
                map.end()
            }
        },
        Value::VectorObject(v) => {
            let mut seq = s.serialize_seq(Some(v.items.len()))?;
            for x in &v.items {
                seq.serialize_element(&kid(x))?;
            }
            seq.end()
        }
        Value::Dictionary(d) => {
            let mut map = s.serialize_map(Some(d.entries.len()))?;
            for (k, x) in &d.entries {
                map.serialize_entry(&kid(k), &kid(x))?;
            }
            map.end()
        }
        _ => s.serialize_unit(),
    }
}

/// The serde data model of the value, with references resolved (each
/// becomes a copy of its target; a cycle is an error). Lossy: typed
/// objects lose their class names, `undefined` becomes unit, dates are
/// [`Date`]s. Use [`encode`](super::encode) to write the exact AMF.
///
/// Nesting is limited to [`DEFAULT_SERDE_MAX_DEPTH`] (serde recursion uses
/// the stack), reference expansion to [`DEFAULT_MAX_EXPANDED_VALUES`] and
/// [`DEFAULT_MAX_EXPANDED_BYTES`], and the memory for reference targets to
/// [`DEFAULT_MAX_BUFFERED_BYTES`](crate::DEFAULT_MAX_BUFFERED_BYTES) (only
/// referenced values are remembered); use
/// [`serialize_with`](Value::serialize_with) for other limits.
impl Serialize for Value {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize3(self, &Limits::default_limits(), s)
    }
}

fn serialize3<S: ser::Serializer>(v: &Value, limits: &Limits, s: S) -> Result<S::Ok, S::Error> {
    let ctx = Ctx::for_amf3(v, limits).map_err(ser::Error::custom)?;
    S3 { v, ctx: &ctx }.serialize(s)
}

/// A [`Value`] to serialise with the limits of some [`EncodeOptions`](crate::EncodeOptions)
/// (see [`Value::serialize_with`]).
#[derive(Debug, Clone, Copy)]
pub struct SerializeWith<'a> {
    value: &'a Value,
    options: &'a crate::EncodeOptions,
}

impl Value {
    /// The value, serialised with `options`' `serde_max_depth` and
    /// `max_buffered_bytes` instead of the defaults the plain `Serialize`
    /// uses (serde gives a `Serialize` no way to read its serialiser's
    /// options).
    #[must_use]
    pub fn serialize_with<'a>(&'a self, options: &'a crate::EncodeOptions) -> SerializeWith<'a> {
        SerializeWith {
            value: self,
            options,
        }
    }
}

impl Serialize for SerializeWith<'_> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize3(self.value, &Limits::from_options(self.options), s)
    }
}

// ---------------------------------------------------------------------------
// Deserialize: from the serde data model.

/// Builds a value from any serde data: booleans, numbers (integers in the
/// 29-bit range become [`Value::Integer`], others [`Value::Double`]),
/// strings, bytes ([`Value::ByteArray`]), sequences (dense arrays), maps
/// (anonymous objects when every key is a non-empty string, else
/// dictionaries), unit and none (`null`).
///
/// From this crate's deserialisers the result is the serde view of the
/// AMF (references expanded, class names dropped); use
/// [`decode`](super::decode) for the exact value.
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

fn integer(i: i128) -> Value {
    match i32::try_from(i) {
        Ok(i) if INTEGER_RANGE.contains(&i) => Value::Integer(i),
        _ => Value::Double(i as f64),
    }
}

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an AMF 3 value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Boolean(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(integer(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(integer(v.into()))
    }

    fn visit_i128<E>(self, v: i128) -> Result<Value, E> {
        Ok(integer(v))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Double(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.into()))
    }

    fn visit_bytes<E>(self, v: &[u8]) -> Result<Value, E> {
        Ok(Value::ByteArray(v.into()))
    }

    fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Value, E> {
        Ok(Value::ByteArray(v))
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }

    fn visit_newtype_struct<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut dense =
            Vec::with_capacity(crate::read::initial_capacity(seq.size_hint().unwrap_or(0)));
        while let Some(v) = seq.next_element()? {
            dense.push(v);
        }
        Ok(Value::Array(Array {
            associative: Vec::new(),
            dense,
        }))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut entries: Vec<(Value, Value)> = Vec::new();
        while let Some((k, v)) = map.next_entry()? {
            entries.push((k, v));
        }
        if entries
            .iter()
            .all(|(k, _)| k.as_str().is_some_and(|s| !s.is_empty()))
        {
            let members = entries
                .into_iter()
                .map(|(k, v)| match k {
                    Value::String(s) => (s, v),
                    _ => (Arc::from(""), v),
                })
                .collect();
            return Ok(Value::Object(Object::anonymous(members)));
        }
        Ok(Value::Dictionary(Dictionary {
            weak_keys: false,
            entries,
        }))
    }
}

// ---------------------------------------------------------------------------
// Externalized.

/// An externalizable object (AMF 3 §3.12) whose body is one value, for
/// serde: the AMF serialisers write `body` as the externalizable body of
/// class `class_name` (AMF 0 through the AVM+ marker), and the AMF
/// deserialisers read objects whose class is registered as
/// [`SingleValue`](crate::SingleValue) (see
/// [`DecodeOptions::externalizable`](crate::DecodeOptions::externalizable)).
/// Other formats see a struct `{class_name, body}`.
///
/// ```
/// use utilify_amf::{amf3, DecodeOptions};
/// use utilify_amf::amf3::Externalized;
///
/// let list = Externalized {
///     class_name: "flex.messaging.io.ArrayCollection".to_string(),
///     body: vec![1, 2],
/// };
/// let bytes = amf3::to_vec(&list)?;
/// let back: Externalized<Vec<i32>> = amf3::from_slice_with(&bytes, &DecodeOptions::FLEX)?;
/// assert_eq!(back, list);
/// // Or straight into the body:
/// let body: Vec<i32> = amf3::from_slice_with(&bytes, &DecodeOptions::FLEX)?;
/// assert_eq!(body, [1, 2]);
/// # Ok::<(), utilify_amf::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Externalized<T> {
    /// The class name.
    pub class_name: String,
    /// The body.
    pub body: T,
}

/// The ordinary representation of [`Externalized`]: a struct
/// `{class_name, body}`, the payload of the reserved newtype.
struct ExtPayload<'a, T>(&'a Externalized<T>);

impl<T: Serialize> Serialize for ExtPayload<'_, T> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("Externalized", 2)?;
        st.serialize_field(EXT_FIELDS[0], &self.0.class_name)?;
        st.serialize_field(EXT_FIELDS[1], &self.0.body)?;
        st.end()
    }
}

/// Serialised as the reserved newtype `$utilify_amf::Externalized` around
/// the struct `{class_name, body}` (which other formats see).
impl<T: Serialize> Serialize for Externalized<T> {
    fn serialize<S: ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(MAGIC_EXT, &ExtPayload(self))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Externalized<T> {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Payload<T>(core::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Payload<T> {
            type Value = Externalized<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an externalizable object")
            }

            fn visit_newtype_struct<D: de::Deserializer<'de>>(
                self,
                d: D,
            ) -> Result<Self::Value, D::Error> {
                d.deserialize_struct(
                    "Externalized",
                    EXT_FIELDS,
                    Fields(core::marker::PhantomData),
                )
            }
        }

        struct Fields<T>(core::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = Externalized<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an externalizable object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut class_name = None;
                let mut body = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "class_name" => class_name = Some(map.next_value()?),
                        "body" => body = Some(map.next_value()?),
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Externalized {
                    class_name: class_name.ok_or_else(|| de::Error::missing_field("class_name"))?,
                    body: body.ok_or_else(|| de::Error::missing_field("body"))?,
                })
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let class_name = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let body = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                Ok(Externalized { class_name, body })
            }
        }

        d.deserialize_newtype_struct(MAGIC_EXT, Payload(core::marker::PhantomData))
    }
}
