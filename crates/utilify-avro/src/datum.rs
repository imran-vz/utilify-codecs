//! [`Datum`]: a decoded Avro value, with stack-safe drop, clone, equality
//! and `Debug`.

use core::fmt;

use crate::prelude::*;

/// A decoded Avro value. It does not carry its schema: field names, enum
/// symbols and union branch names come from the [`Schema`](crate::Schema)
/// it was decoded with (see [`to_value`](crate::to_value) and
/// [`to_json`](crate::to_json)).
///
/// Drop, `Clone`, `PartialEq` and `Debug` do not recurse, so values nested
/// to any depth are safe on small stacks.
#[derive(Default)]
pub enum Datum {
    /// `null`.
    #[default]
    Null,
    /// `boolean`.
    Boolean(bool),
    /// `int`.
    Int(i32),
    /// `long`.
    Long(i64),
    /// `float`.
    Float(f32),
    /// `double`.
    Double(f64),
    /// `bytes`.
    Bytes(Vec<u8>),
    /// `string`.
    String(String),
    /// `fixed`.
    Fixed(Vec<u8>),
    /// `enum`: the symbol index.
    Enum(u32),
    /// `array`.
    Array(Vec<Datum>),
    /// `map`: entries in encoding order (duplicate keys are kept here).
    Map(Vec<(String, Datum)>),
    /// `record`: field values in field order.
    Record(Vec<Datum>),
    /// A union value: the branch index and the value.
    Union(u32, Box<Datum>),
}

impl Datum {
    /// The items of an `Array` (an owned `Datum` cannot be destructured by
    /// move, because it implements `Drop`).
    /// Cost: O(1) when `self` is that variant (nothing is copied);
    /// otherwise `self` is dropped, which is linear in its size.
    pub fn into_array(mut self) -> Option<Vec<Datum>> {
        match &mut self {
            Datum::Array(v) => Some(core::mem::take(v)),
            _ => None,
        }
    }

    /// The field values of a `Record`.
    /// Cost: O(1) when `self` is that variant (nothing is copied);
    /// otherwise `self` is dropped, which is linear in its size.
    pub fn into_record(mut self) -> Option<Vec<Datum>> {
        match &mut self {
            Datum::Record(v) => Some(core::mem::take(v)),
            _ => None,
        }
    }

    /// The entries of a `Map`.
    /// Cost: O(1) when `self` is that variant (nothing is copied);
    /// otherwise `self` is dropped, which is linear in its size.
    pub fn into_map(mut self) -> Option<Vec<(String, Datum)>> {
        match &mut self {
            Datum::Map(v) => Some(core::mem::take(v)),
            _ => None,
        }
    }

    /// The branch index and value of a `Union`.
    /// Cost: O(1) when `self` is that variant (nothing is copied);
    /// otherwise `self` is dropped, which is linear in its size.
    pub fn into_union(mut self) -> Option<(u32, Datum)> {
        match &mut self {
            Datum::Union(i, b) => Some((*i, core::mem::take(&mut **b))),
            _ => None,
        }
    }

    /// The value inside a `Union`, or the value itself otherwise.
    /// Cost: O(1).
    pub fn unwrap_union(&self) -> &Datum {
        match self {
            Datum::Union(_, b) => b,
            d => d,
        }
    }

    fn has_children(&self) -> bool {
        match self {
            Datum::Array(v) | Datum::Record(v) => !v.is_empty(),
            Datum::Map(v) => !v.is_empty(),
            Datum::Union(_, b) => b.has_children_shallow(),
            _ => false,
        }
    }

    fn has_children_shallow(&self) -> bool {
        matches!(
            self,
            Datum::Array(_) | Datum::Record(_) | Datum::Map(_) | Datum::Union(..)
        )
    }

    fn take_children(&mut self, out: &mut Vec<Datum>) {
        match self {
            Datum::Array(v) | Datum::Record(v) => out.append(v),
            Datum::Map(v) => out.extend(v.drain(..).map(|(_, d)| d)),
            Datum::Union(_, b) => out.push(core::mem::take(&mut **b)),
            _ => {}
        }
    }

    /// The children of a container value, in order (none for scalars).
    fn children(&self) -> Children<'_> {
        match self {
            Datum::Array(v) | Datum::Record(v) => Children::Slice(v.iter()),
            Datum::Map(v) => Children::Map(v.iter()),
            Datum::Union(_, b) => Children::One(Some(b)),
            _ => Children::One(None),
        }
    }

    /// A shallow copy: scalars are copied, containers are created empty.
    fn shell(&self) -> Datum {
        match self {
            Datum::Null => Datum::Null,
            Datum::Boolean(b) => Datum::Boolean(*b),
            Datum::Int(n) => Datum::Int(*n),
            Datum::Long(n) => Datum::Long(*n),
            Datum::Float(n) => Datum::Float(*n),
            Datum::Double(n) => Datum::Double(*n),
            Datum::Bytes(b) => Datum::Bytes(b.clone()),
            Datum::String(s) => Datum::String(s.clone()),
            Datum::Fixed(b) => Datum::Fixed(b.clone()),
            Datum::Enum(i) => Datum::Enum(*i),
            Datum::Array(v) => Datum::Array(Vec::with_capacity(v.len())),
            Datum::Map(v) => Datum::Map(Vec::with_capacity(v.len())),
            Datum::Record(v) => Datum::Record(Vec::with_capacity(v.len())),
            Datum::Union(i, _) => Datum::Union(*i, Box::new(Datum::Null)),
        }
    }

    /// Scalar equality, and for containers equal kind, length (and key /
    /// branch); children are compared separately.
    fn shallow_eq(&self, other: &Datum) -> bool {
        match (self, other) {
            (Datum::Null, Datum::Null) => true,
            (Datum::Boolean(a), Datum::Boolean(b)) => a == b,
            (Datum::Int(a), Datum::Int(b)) => a == b,
            (Datum::Long(a), Datum::Long(b)) => a == b,
            (Datum::Float(a), Datum::Float(b)) => a.to_bits() == b.to_bits() || a == b,
            (Datum::Double(a), Datum::Double(b)) => a.to_bits() == b.to_bits() || a == b,
            (Datum::Bytes(a), Datum::Bytes(b)) | (Datum::Fixed(a), Datum::Fixed(b)) => a == b,
            (Datum::String(a), Datum::String(b)) => a == b,
            (Datum::Enum(a), Datum::Enum(b)) => a == b,
            (Datum::Array(a), Datum::Array(b)) | (Datum::Record(a), Datum::Record(b)) => {
                a.len() == b.len()
            }
            (Datum::Map(a), Datum::Map(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|((x, _), (y, _))| x == y)
            }
            (Datum::Union(a, _), Datum::Union(b, _)) => a == b,
            _ => false,
        }
    }
}

enum Children<'a> {
    Slice(core::slice::Iter<'a, Datum>),
    Map(core::slice::Iter<'a, (String, Datum)>),
    One(Option<&'a Datum>),
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Datum;
    fn next(&mut self) -> Option<&'a Datum> {
        match self {
            Children::Slice(i) => i.next(),
            Children::Map(i) => i.next().map(|(_, d)| d),
            Children::One(o) => o.take(),
        }
    }
}

impl Drop for Datum {
    fn drop(&mut self) {
        if !self.has_children() {
            return;
        }
        let mut stack = Vec::new();
        self.take_children(&mut stack);
        while let Some(mut d) = stack.pop() {
            d.take_children(&mut stack);
        }
    }
}

impl Clone for Datum {
    fn clone(&self) -> Self {
        // Work list of (source, path to the destination container).
        struct Job<'a> {
            src: &'a Datum,
            children: Children<'a>,
            dst: Datum,
        }
        let mut stack: Vec<Job<'_>> = vec![Job {
            src: self,
            children: self.children(),
            dst: self.shell(),
        }];
        loop {
            let next = stack.last_mut().and_then(|j| j.children.next());
            match next {
                Some(child) => stack.push(Job {
                    src: child,
                    children: child.children(),
                    dst: child.shell(),
                }),
                None => {
                    let Some(done) = stack.pop() else {
                        return Datum::Null;
                    };
                    let Some(parent) = stack.last_mut() else {
                        return done.dst;
                    };
                    let index = match &parent.dst {
                        Datum::Map(v) => v.len(),
                        _ => 0,
                    };
                    match (&mut parent.dst, parent.src) {
                        (Datum::Array(v) | Datum::Record(v), _) => v.push(done.dst),
                        (Datum::Map(v), Datum::Map(src)) => {
                            v.push((src[index].0.clone(), done.dst));
                        }
                        (Datum::Union(_, b), _) => **b = done.dst,
                        _ => {}
                    }
                    let _ = done.src;
                }
            }
        }
    }
}

impl PartialEq for Datum {
    /// Structural equality; floats compare bit-for-bit or by `==` (so NaN
    /// equals the same NaN, and `0.0 == -0.0`).
    fn eq(&self, other: &Datum) -> bool {
        let mut stack = vec![(self.children(), other.children())];
        if !self.shallow_eq(other) {
            return false;
        }
        while let Some((a, b)) = stack.last_mut() {
            match (a.next(), b.next()) {
                (None, None) => {
                    stack.pop();
                }
                (Some(x), Some(y)) => {
                    if !x.shallow_eq(y) {
                        return false;
                    }
                    stack.push((x.children(), y.children()));
                }
                _ => return false,
            }
        }
        true
    }
}

/// Children, map keys, closing bracket kind, first-child flag.
type DebugFrame<'a> = (
    Children<'a>,
    Option<core::slice::Iter<'a, (String, Datum)>>,
    bool,
    bool,
);

impl fmt::Debug for Datum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut stack: Vec<DebugFrame<'_>> = Vec::new();
        let mut cur = Some(self);
        loop {
            if let Some(d) = cur.take() {
                match d {
                    Datum::Array(_) | Datum::Record(_) | Datum::Map(_) => {
                        let name = match d {
                            Datum::Array(_) => "Array[",
                            Datum::Record(_) => "Record[",
                            _ => "Map[",
                        };
                        f.write_str(name)?;
                        let keys = match d {
                            Datum::Map(v) => Some(v.iter()),
                            _ => None,
                        };
                        stack.push((d.children(), keys, true, true));
                    }
                    Datum::Union(i, _) => {
                        write!(f, "Union({i}, ")?;
                        stack.push((d.children(), None, false, true));
                    }
                    Datum::Null => f.write_str("Null")?,
                    Datum::Boolean(b) => write!(f, "Boolean({b})")?,
                    Datum::Int(n) => write!(f, "Int({n})")?,
                    Datum::Long(n) => write!(f, "Long({n})")?,
                    Datum::Float(n) => write!(f, "Float({n:?})")?,
                    Datum::Double(n) => write!(f, "Double({n:?})")?,
                    Datum::Bytes(b) => write!(f, "Bytes({b:?})")?,
                    Datum::String(s) => write!(f, "String({s:?})")?,
                    Datum::Fixed(b) => write!(f, "Fixed({b:?})")?,
                    Datum::Enum(i) => write!(f, "Enum({i})")?,
                }
            }
            let Some((children, keys, close, first)) = stack.last_mut() else {
                return Ok(());
            };
            match children.next() {
                Some(c) => {
                    if !*first {
                        f.write_str(", ")?;
                    }
                    *first = false;
                    if let Some(k) = keys.as_mut().and_then(|k| k.next()) {
                        write!(f, "{:?}: ", k.0)?;
                    }
                    cur = Some(c);
                }
                None => {
                    f.write_str(if *close { "]" } else { ")" })?;
                    stack.pop();
                }
            }
        }
    }
}

/// Values waiting to be dropped, a few at a time (async readers dismantle
/// partly built values in budgeted steps). Every step is O(1): containers
/// give up one child at a time, never their whole list at once.
#[derive(Default)]
pub(crate) struct Trash {
    items: Vec<TrashItem>,
}

enum TrashItem {
    Value(Datum),
    Values(alloc::vec::IntoIter<Datum>),
    Entries(alloc::vec::IntoIter<(String, Datum)>),
}

impl Trash {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Takes over another trash's values (O(its pending items)).
    pub(crate) fn absorb(&mut self, other: Trash) {
        self.items.extend(other.items);
    }

    pub(crate) fn push(&mut self, d: Datum) {
        if d.has_children_shallow() {
            self.items.push(TrashItem::Value(d));
        }
    }

    pub(crate) fn push_values(&mut self, v: alloc::vec::IntoIter<Datum>) {
        if v.len() > 0 {
            self.items.push(TrashItem::Values(v));
        }
    }

    pub(crate) fn push_entries(&mut self, v: alloc::vec::IntoIter<(String, Datum)>) {
        if v.len() > 0 {
            self.items.push(TrashItem::Entries(v));
        }
    }

    /// Drops values for at most `work` steps; `true` when empty.
    pub(crate) fn dismantle(&mut self, work: &mut u64) -> bool {
        while *work > 0 {
            *work -= 1;
            let Some(top) = self.items.last_mut() else {
                return true;
            };
            let child = match top {
                TrashItem::Value(d) => match d {
                    Datum::Array(v) | Datum::Record(v) => v.pop(),
                    Datum::Map(v) => v.pop().map(|(_, c)| c),
                    Datum::Union(_, b) => {
                        let inner = core::mem::take(&mut **b);
                        self.items.pop();
                        self.push(inner);
                        continue;
                    }
                    _ => None,
                },
                TrashItem::Values(it) => it.next(),
                TrashItem::Entries(it) => it.next().map(|(_, c)| c),
            };
            match child {
                Some(c) => self.push(c),
                None => {
                    self.items.pop();
                }
            }
        }
        self.items.is_empty()
    }
}
