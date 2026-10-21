//! [`Object`]: a JSON object with JavaScript property-order semantics.

use core::fmt;

use alloc::collections::{BTreeMap, btree_map};

use crate::index::Index;
use crate::number::array_index;
use crate::prelude::*;
use crate::string::JsString;
use crate::value::Value;

/// A key that can be looked up in an [`Object`] without allocating:
/// implemented for `str`, `String`, [`JsString`], `[u16]` and references to
/// them. Keys compare by UTF-16 code units.
pub trait ObjectKey {
    /// The key's UTF-16 code units.
    fn key_units(&self) -> impl Iterator<Item = u16> + '_;
}

impl ObjectKey for str {
    fn key_units(&self) -> impl Iterator<Item = u16> + '_ {
        self.encode_utf16()
    }
}

impl ObjectKey for String {
    fn key_units(&self) -> impl Iterator<Item = u16> + '_ {
        self.encode_utf16()
    }
}

impl ObjectKey for JsString {
    fn key_units(&self) -> impl Iterator<Item = u16> + '_ {
        self.as_code_units().iter().copied()
    }
}

impl ObjectKey for [u16] {
    fn key_units(&self) -> impl Iterator<Item = u16> + '_ {
        self.iter().copied()
    }
}

impl<T: ObjectKey + ?Sized> ObjectKey for &T {
    fn key_units(&self) -> impl Iterator<Item = u16> + '_ {
        (**self).key_units()
    }
}

/// A JSON object: string keys mapped to [`Value`]s, with the property-order
/// rules of an ordinary ECMAScript object.
///
/// * **Storage** keeps *insertion order* ([`Object::iter_insertion_order`]).
/// * **Iteration and serialisation** use ECMAScript property order
///   (ECMA-262 §10.1.11.1 OrdinaryOwnPropertyKeys, which `JSON.stringify`
///   and `Object.keys` follow): keys that are array indices (canonical
///   decimal integers `0..=4294967294`, see [`array_index`](crate::array_index))
///   first in ascending numeric order, then all other keys in insertion order.
/// * **Duplicate keys**: [`Object::insert`] on an existing key replaces the
///   value and keeps the key's original position, which is what
///   `JSON.parse` does with `{"a":1,"b":2,"a":3}` (result `{"a":3,"b":2}`).
///
/// Lookups are O(1) on average (a hash index is built for objects with more
/// than 8 entries; hashing is randomly seeded, so adversarial keys cannot
/// cause quadratic behaviour; without `std` the index is a B-tree, O(log n)).
/// Inserting a new key is amortised O(1) (O(log n) for an array-index key,
/// which also goes into an ordered index so that iterating in ECMAScript
/// order, [`Object::iter`], allocates nothing). [`Object::remove`] is O(n)
/// with `std` and O(n log n) without: the later entries shift and the key
/// index is rebuilt.
///
/// Equality (`==`) compares entries pairwise in ECMAScript order, so two
/// objects are equal exactly when they serialise to the same JSON (with
/// numbers compared as `f64`).
///
/// Dropping, cloning and comparing never recurse on the call stack, however
/// deeply values are nested.
///
/// ```
/// use utilify_js_json::{Object, Value};
///
/// let mut o = Object::new();
/// o.insert("b", 1);
/// o.insert("2", 2);
/// o.insert("a", 3);
/// o.insert("1", 4);
/// o.insert("b", 5); // replaces, keeps position
/// let keys: Vec<String> = o.keys().map(|k| k.to_string()).collect();
/// assert_eq!(keys, ["1", "2", "b", "a"]);
/// assert_eq!(o.get("b"), Some(&Value::from(5)));
/// assert_eq!(Value::from(o).to_string(), r#"{"1":4,"2":2,"b":5,"a":3}"#);
/// ```
pub struct Object {
    entries: Vec<(JsString, Value)>,
    /// Key index into `entries` (inactive while small).
    index: Index<u16>,
    /// The keys that are array indices, by numeric value, to their position
    /// in `entries`. Kept up to date on every change, so iteration in
    /// ECMAScript order borrows it instead of sorting.
    indexed: BTreeMap<u32, usize>,
}

impl Default for Object {
    fn default() -> Self {
        Object::new()
    }
}

impl Object {
    /// An empty object.
    pub const fn new() -> Self {
        Object {
            entries: Vec::new(),
            index: Index::new(),
            indexed: BTreeMap::new(),
        }
    }

    /// An empty object with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> Self {
        Object {
            entries: Vec::with_capacity(capacity),
            index: Index::new(),
            indexed: BTreeMap::new(),
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` if there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn find<K: ObjectKey + ?Sized>(&self, key: &K) -> Option<usize> {
        let entries = &self.entries;
        self.index.find(
            || key.key_units(),
            entries.len(),
            |i| entries[i].0.as_code_units(),
        )
    }

    fn rebuild_index(&mut self) {
        let entries = &self.entries;
        self.index
            .rebuild(entries.len(), |i| entries[i].0.as_code_units());
    }

    /// Looks up a key.
    pub fn get<K: ObjectKey + ?Sized>(&self, key: &K) -> Option<&Value> {
        self.find(key).map(|i| &self.entries[i].1)
    }

    /// Looks up a key for modification.
    pub fn get_mut<K: ObjectKey + ?Sized>(&mut self, key: &K) -> Option<&mut Value> {
        self.find(key).map(move |i| &mut self.entries[i].1)
    }

    /// Looks up a key, returning the stored key too.
    pub fn get_key_value<K: ObjectKey + ?Sized>(&self, key: &K) -> Option<(&JsString, &Value)> {
        self.find(key).map(|i| {
            let (k, v) = &self.entries[i];
            (k, v)
        })
    }

    /// `true` if the key is present.
    pub fn contains_key<K: ObjectKey + ?Sized>(&self, key: &K) -> bool {
        self.find(key).is_some()
    }

    /// Sets `key` to `value`. If the key already exists its value is replaced
    /// (the key keeps its position) and the old value is returned.
    pub fn insert(&mut self, key: impl Into<JsString>, value: impl Into<Value>) -> Option<Value> {
        let key = key.into();
        let value = value.into();
        if let Some(i) = self.find(&key) {
            return Some(core::mem::replace(&mut self.entries[i].1, value));
        }
        if let Some(n) = array_index(key.as_code_units()) {
            self.indexed.insert(n, self.entries.len());
        }
        self.entries.push((key, value));
        let entries = &self.entries;
        self.index
            .pushed(entries.len(), |i| entries[i].0.as_code_units());
        None
    }

    /// Returns the value for `key`, inserting `default()` first if absent.
    pub fn get_or_insert_with(
        &mut self,
        key: impl Into<JsString>,
        default: impl FnOnce() -> Value,
    ) -> &mut Value {
        let key = key.into();
        let i = match self.find(&key) {
            Some(i) => i,
            None => {
                self.insert(key, default());
                self.entries.len() - 1
            }
        };
        &mut self.entries[i].1
    }

    /// Removes a key, returning its value. The other entries keep their
    /// order. O(n) with `std`, O(n log n) without (the entries shift and the
    /// key index is rebuilt).
    pub fn remove<K: ObjectKey + ?Sized>(&mut self, key: &K) -> Option<Value> {
        let i = self.find(key)?;
        let (k, v) = self.entries.remove(i);
        if let Some(n) = array_index(k.as_code_units()) {
            self.indexed.remove(&n);
        }
        for pos in self.indexed.values_mut() {
            if *pos > i {
                *pos -= 1;
            }
        }
        self.rebuild_index();
        Some(v)
    }

    /// Removes all entries.
    pub fn clear(&mut self) {
        // Route through the iterative drop of the values.
        let values: Vec<Value> = core::mem::take(&mut self.entries)
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        crate::value::drop_values(values);
        self.index.clear();
        self.indexed.clear();
    }

    /// Positions (into `entries`) in ECMAScript property order, or `None`
    /// when insertion order already is that order. Used by the consuming and
    /// mutable iterators; [`Object::iter`] needs no such vector.
    fn es_order(&self) -> Option<Vec<usize>> {
        if self.indexed.is_empty() {
            return None;
        }
        let mut order: Vec<usize> = Vec::with_capacity(self.entries.len());
        order.extend(self.indexed.values().copied());
        order.extend(
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, (k, _))| array_index(k.as_code_units()).is_none())
                .map(|(i, _)| i),
        );
        Some(order)
    }

    /// Iterates entries in ECMAScript property order (what `Object.keys`
    /// and `JSON.stringify` produce). Allocation-free: array-index keys come
    /// from an ordered index the object maintains, the other keys from
    /// insertion order.
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            entries: &self.entries,
            indexed: self.indexed.values(),
            skip_indexed: !self.indexed.is_empty(),
            next: 0,
            named_left: self.entries.len() - self.indexed.len(),
        }
    }

    /// Iterates entries in ECMAScript property order, with mutable values.
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        let order = self.es_order();
        let items: Vec<(&JsString, &mut Value)> = match order {
            None => self.entries.iter_mut().map(|(k, v)| (&*k, v)).collect(),
            Some(order) => {
                let mut slots: Vec<Option<(&JsString, &mut Value)>> = self
                    .entries
                    .iter_mut()
                    .map(|(k, v)| Some((&*k, v)))
                    .collect();
                order.into_iter().filter_map(|i| slots[i].take()).collect()
            }
        };
        IterMut {
            inner: items.into_iter(),
        }
    }

    /// Iterates entries in insertion order (first insertion of each key).
    pub fn iter_insertion_order(&self) -> impl ExactSizeIterator<Item = (&JsString, &Value)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    /// Keys in ECMAScript property order.
    pub fn keys(&self) -> impl Iterator<Item = &JsString> {
        self.iter().map(|(k, _)| k)
    }

    /// Values in ECMAScript property order.
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.iter().map(|(_, v)| v)
    }

    /// Mutable values in ECMAScript property order.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.iter_mut().map(|(_, v)| v)
    }

    /// Consumes the object, returning its entries in insertion order.
    pub fn into_insertion_order(mut self) -> Vec<(JsString, Value)> {
        core::mem::take(&mut self.entries)
    }

    /// Moves all values out (used by the iterative drop).
    pub(crate) fn take_values(&mut self) -> impl Iterator<Item = Value> {
        self.index.clear();
        self.indexed.clear();
        core::mem::take(&mut self.entries)
            .into_iter()
            .map(|(_, v)| v)
    }

    /// `true` if any value is a non-empty array or object.
    pub(crate) fn has_nested(&self) -> bool {
        self.entries.iter().any(|(_, v)| v.has_children())
    }

    /// Insertion-ordered entries (crate-internal, for clone/eq).
    pub(crate) fn raw_entries(&self) -> &[(JsString, Value)] {
        &self.entries
    }

    /// Builds an object from insertion-ordered keys and already-cloned values,
    /// copying `template`'s index so the clone needs no rehashing.
    pub(crate) fn from_clone_parts(template: &Object, values: Vec<Value>) -> Object {
        Object {
            entries: template
                .entries
                .iter()
                .map(|(k, _)| k.clone())
                .zip(values)
                .collect(),
            index: template.index.clone(),
            indexed: template.indexed.clone(),
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        if self.has_nested() {
            let values: Vec<Value> = self.take_values().collect();
            crate::value::drop_values(values);
        }
    }
}

impl Clone for Object {
    fn clone(&self) -> Self {
        crate::value::clone_object(self)
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Object) -> bool {
        crate::value::objects_equal(self, other)
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::stringify::debug_object(self, f)
    }
}

/// Iterator over `(&key, &value)` in ECMAScript property order.
pub struct Iter<'a> {
    entries: &'a [(JsString, Value)],
    /// Positions of the array-index keys, in numeric order.
    indexed: btree_map::Values<'a, u32, usize>,
    /// Whether the insertion-order phase must skip array-index keys.
    skip_indexed: bool,
    /// Next position for the insertion-order phase.
    next: usize,
    /// Non-index entries not yet yielded.
    named_left: usize,
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a JsString, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(&i) = self.indexed.next() {
            return self.entries.get(i).map(|(k, v)| (k, v));
        }
        while let Some((k, v)) = self.entries.get(self.next) {
            self.next += 1;
            if self.skip_indexed && array_index(k.as_code_units()).is_some() {
                continue;
            }
            self.named_left = self.named_left.saturating_sub(1);
            return Some((k, v));
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.indexed.len() + self.named_left;
        (n, Some(n))
    }
}

impl ExactSizeIterator for Iter<'_> {}

/// Iterator over `(&key, &mut value)` in ECMAScript property order.
pub struct IterMut<'a> {
    inner: alloc::vec::IntoIter<(&'a JsString, &'a mut Value)>,
}

impl<'a> Iterator for IterMut<'a> {
    type Item = (&'a JsString, &'a mut Value);

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl ExactSizeIterator for IterMut<'_> {}

impl<'a> IntoIterator for &'a Object {
    type Item = (&'a JsString, &'a Value);
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Object {
    type Item = (&'a JsString, &'a mut Value);
    type IntoIter = IterMut<'a>;
    fn into_iter(self) -> IterMut<'a> {
        self.iter_mut()
    }
}

/// Consumes the object, yielding entries in ECMAScript property order.
impl IntoIterator for Object {
    type Item = (JsString, Value);
    type IntoIter = alloc::vec::IntoIter<(JsString, Value)>;
    fn into_iter(mut self) -> Self::IntoIter {
        let order = self.es_order();
        let entries = core::mem::take(&mut self.entries);
        match order {
            None => entries.into_iter(),
            Some(order) => {
                let mut slots: Vec<Option<(JsString, Value)>> =
                    entries.into_iter().map(Some).collect();
                order
                    .into_iter()
                    .filter_map(|i| slots[i].take())
                    .collect::<Vec<_>>()
                    .into_iter()
            }
        }
    }
}

impl<K: Into<JsString>, V: Into<Value>> FromIterator<(K, V)> for Object {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut o = Object::new();
        o.extend(iter);
        o
    }
}

impl<K: Into<JsString>, V: Into<Value>> Extend<(K, V)> for Object {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}
