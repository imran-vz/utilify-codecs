//! Distinct flattened paths, for JSON → CSV columns and [`flatten`](crate::flatten)
//! keys: a radix trie of UTF-16 strings.
//!
//! Two different key sequences can flatten to the same string
//! (`{"a.b": 1}` and `{"a": {"b": 2}}` both give `a.b`), so paths are
//! interned by their *text*, not by their key sequence: a node is a
//! distinct string of UTF-16 code units, and an edge is labelled by a
//! slice borrowed from an object key, or by a range of a small arena that
//! holds array-index digits and (once it is first needed, and only if it
//! fits the budget) the delimiter.
//!
//! * Extending a path by a key of `k` code units costs O(k + 1) (one hash
//!   lookup per edge and a slice comparison), whatever the length of the
//!   prefix: a long shared prefix is never re-hashed or re-compared.
//! * Every path that ends a step is an explicit node, so a container's
//!   children resume from a node id; ids never change (an edge split puts
//!   the new node above the existing one), so "node + delimiter" is cached.
//! * Each step adds at most two nodes (one edge split, one new leaf), so
//!   the trie has O(entries walked) nodes, and stores no copy of a key.
//! * Every node is a prefix of some final name, so a path longer than the
//!   name budget (in code units) is refused before it is walked.

use std::collections::HashMap;

use alloc::vec;
use alloc::vec::Vec;

use super::tree::{Tree, Unit, index_digits};
use super::walk::{Key, Paths};
use crate::error::{Error, Limit, Result};
use crate::stats;

const NONE: u32 = u32::MAX;
const ROOT: u32 = 0;

#[derive(Clone, Copy)]
enum Label<'a, U> {
    Borrowed(&'a [U]),
    /// `arena[start..start + len]`.
    Arena {
        start: usize,
        len: usize,
    },
}

struct Node<'a, U> {
    /// The edge from the parent (empty only for the root).
    label: Label<'a, U>,
    parent: u32,
    /// Length of the node's string in code units.
    depth: usize,
    /// Length of the node's string in UTF-8 bytes, lone surrogates as
    /// U+FFFD.
    utf8: usize,
    column: u32,
    /// The node of this string + delimiter, once known.
    after_delim: u32,
}

/// A step's units: borrowed from the value (stored as labels without
/// copying), temporary (array-index digits, copied when stored), or
/// already in the arena (the delimiter).
#[derive(Clone, Copy)]
enum Units<'a, 't, U> {
    Borrowed(&'a [U]),
    Temp(&'t [U]),
    Arena { start: usize, len: usize },
}

/// The limits applied as names are found.
pub(crate) struct Limits {
    /// Records the table will have (rows, plus the header), for `max_cells`.
    pub(crate) records: usize,
    pub(crate) max_columns: usize,
    pub(crate) max_cells: usize,
    /// Total UTF-8 bytes of the distinct names.
    pub(crate) max_names_len: usize,
    /// The limit reported when `max_names_len` is exceeded.
    pub(crate) names_limit: Limit,
}

impl Limits {
    /// No limit but the name budget.
    pub(crate) fn names_only(max_names_len: usize, names_limit: Limit) -> Limits {
        Limits {
            records: 1,
            max_columns: usize::MAX,
            max_cells: usize::MAX,
            max_names_len,
            names_limit,
        }
    }
}

/// The distinct names of the flattened leaves, in order of first
/// appearance, each with the last value found for it, with the limits
/// enforced as they are found.
pub(crate) struct Columns<'a, T: Tree<'a>> {
    nodes: Vec<Node<'a, T::Unit>>,
    children: HashMap<(u32, T::Unit), u32>,
    arena: Vec<T::Unit>,
    delimiter: &'a str,
    /// The delimiter's range in the arena, once copied there.
    delimiter_units: Option<(usize, usize)>,
    /// Column → node.
    names: Vec<u32>,
    /// Column → the last value found for it.
    values: Vec<T>,
    names_len: usize,
    limits: Limits,
}

impl<'a, T: Tree<'a>> Columns<'a, T> {
    pub(crate) fn new(delimiter: &'a str, limits: Limits) -> Self {
        Columns {
            nodes: vec![Node {
                label: Label::Borrowed(&[]),
                parent: NONE,
                depth: 0,
                utf8: 0,
                column: NONE,
                after_delim: NONE,
            }],
            children: HashMap::new(),
            arena: Vec::new(),
            delimiter,
            delimiter_units: None,
            names: Vec::new(),
            values: Vec::new(),
            names_len: 0,
            limits,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.names.len()
    }

    fn label(&self, l: Label<'a, T::Unit>) -> &[T::Unit] {
        match l {
            Label::Borrowed(s) => s,
            Label::Arena { start, len } => self.arena.get(start..start + len).unwrap_or(&[]),
        }
    }

    fn units<'s>(&'s self, u: &Units<'a, 's, T::Unit>) -> &'s [T::Unit] {
        match *u {
            Units::Borrowed(s) | Units::Temp(s) => s,
            Units::Arena { start, len } => self.arena.get(start..start + len).unwrap_or(&[]),
        }
    }

    fn last_unit(&self, node: u32) -> Option<T::Unit> {
        self.label(self.nodes[node as usize].label).last().copied()
    }

    fn note(&self) {
        let bytes = self.nodes.capacity() * core::mem::size_of::<Node<'_, T::Unit>>()
            + self.children.capacity() * (core::mem::size_of::<((u32, T::Unit), u32)>() + 1)
            + self.arena.capacity() * core::mem::size_of::<T::Unit>()
            + self.names.capacity() * 4
            + self.values.capacity() * core::mem::size_of::<T>();
        stats::peak(stats::Kind::Trie, bytes);
    }

    fn limit(&self, limit: Limit) -> Error {
        let max = match limit {
            Limit::Columns => self.limits.max_columns,
            Limit::Cells => self.limits.max_cells,
            _ => self.limits.max_names_len,
        };
        Error::limit(limit, max)
    }

    fn names_limit(&self) -> Error {
        self.limit(self.limits.names_limit)
    }

    fn new_node(&mut self, node: Node<'a, T::Unit>) -> Result<u32> {
        let id = u32::try_from(self.nodes.len())
            .ok()
            .filter(|&id| id < NONE)
            .ok_or_else(|| self.names_limit())?;
        self.nodes.push(node);
        Ok(id)
    }

    /// Stores `units[from..]` as a label (copying only temporary units).
    fn store(&mut self, units: Units<'a, '_, T::Unit>, from: usize) -> Label<'a, T::Unit> {
        match units {
            Units::Borrowed(s) => Label::Borrowed(&s[from..]),
            Units::Temp(s) => {
                let start = self.arena.len();
                self.arena.extend_from_slice(&s[from..]);
                Label::Arena {
                    start,
                    len: s.len() - from,
                }
            }
            Units::Arena { start, len } => Label::Arena {
                start: start + from,
                len: len - from,
            },
        }
    }

    /// Splits the edge into `child` after `at` code units, returning the
    /// new node in the middle.
    fn split(&mut self, child: u32, at: usize) -> Result<u32> {
        let c = &self.nodes[child as usize];
        let (label, parent) = (c.label, c.parent);
        let (head, tail) = match label {
            Label::Borrowed(s) => (Label::Borrowed(&s[..at]), Label::Borrowed(&s[at..])),
            Label::Arena { start, len } => (
                Label::Arena { start, len: at },
                Label::Arena {
                    start: start + at,
                    len: len - at,
                },
            ),
        };
        let p = &self.nodes[parent as usize];
        let head_units = self.label(head);
        let first = head_units[0];
        let tail_first = self.label(tail)[0];
        let utf8 = p.utf8 + T::Unit::utf8_extend(self.last_unit(parent), head_units);
        let depth = p.depth + at;
        stats::work(at);
        let mid = self.new_node(Node {
            label: head,
            parent,
            depth,
            utf8,
            column: NONE,
            after_delim: NONE,
        })?;
        let c = &mut self.nodes[child as usize];
        c.label = tail;
        c.parent = mid;
        self.children.insert((parent, first), mid);
        self.children.insert((mid, tail_first), child);
        Ok(mid)
    }

    /// The node of `node`'s string + `units`, created if new. Time
    /// O(units + 1); at most two new nodes.
    fn push(&mut self, mut node: u32, units: Units<'a, '_, T::Unit>) -> Result<u32> {
        let len = self.units(&units).len();
        if len
            > self
                .limits
                .max_names_len
                .saturating_sub(self.nodes[node as usize].depth)
        {
            return Err(self.names_limit());
        }
        let mut i = 0;
        while i < len {
            stats::work(1);
            let first = self.units(&units)[i];
            let Some(&child) = self.children.get(&(node, first)) else {
                let label = self.store(units, i);
                let n = &self.nodes[node as usize];
                let (depth, utf8) = (n.depth, n.utf8);
                let utf8 = utf8 + T::Unit::utf8_extend(self.last_unit(node), self.label(label));
                stats::work(len - i);
                let id = self.new_node(Node {
                    label,
                    parent: node,
                    depth: depth + (len - i),
                    utf8,
                    column: NONE,
                    after_delim: NONE,
                })?;
                self.children.insert((node, first), id);
                self.note();
                return Ok(id);
            };
            let label = self.label(self.nodes[child as usize].label);
            let common = label
                .iter()
                .zip(&self.units(&units)[i..])
                .take_while(|(a, b)| a == b)
                .count();
            let label_len = label.len();
            stats::work(common);
            if common == label_len {
                node = child;
            } else {
                // `common >= 1`: the first units matched.
                node = self.split(child, common)?;
                self.note();
            }
            i += common;
        }
        Ok(node)
    }

    fn push_delimiter(&mut self, node: u32) -> Result<u32> {
        let cached = self.nodes[node as usize].after_delim;
        if cached != NONE {
            return Ok(cached);
        }
        let (start, len) = match self.delimiter_units {
            Some(range) => range,
            None => {
                // Copied once, on first use, and only if a path holding it
                // can fit the name budget.
                let room = self
                    .limits
                    .max_names_len
                    .saturating_sub(self.nodes[node as usize].depth);
                // Counted only up to the room left: O(min(length, budget)).
                let len = T::Unit::encode(self.delimiter)
                    .take(room.saturating_add(1))
                    .count();
                stats::work(len);
                if len > room {
                    return Err(self.names_limit());
                }
                let start = self.arena.len();
                self.arena.reserve_exact(len);
                self.arena.extend(T::Unit::encode(self.delimiter));
                self.delimiter_units = Some((start, len));
                self.note();
                (start, len)
            }
        };
        let next = self.push(node, Units::Arena { start, len })?;
        self.nodes[node as usize].after_delim = next;
        Ok(next)
    }

    /// Records `value` for `node`'s string, making it a new name (with the
    /// limits checked before it is stored) or replacing the earlier value.
    fn add(&mut self, node: u32, value: T) -> Result<()> {
        let column = self.nodes[node as usize].column;
        if column != NONE {
            self.values[column as usize] = value;
            return Ok(());
        }
        let n = self.names.len() + 1;
        if n > self.limits.max_columns {
            return Err(self.limit(Limit::Columns));
        }
        if self
            .limits
            .records
            .checked_mul(n)
            .is_none_or(|c| c > self.limits.max_cells)
        {
            return Err(self.limit(Limit::Cells));
        }
        self.names_len = self
            .names_len
            .checked_add(self.nodes[node as usize].utf8)
            .filter(|&len| len <= self.limits.max_names_len)
            .ok_or_else(|| self.names_limit())?;
        let id = u32::try_from(self.names.len()).map_err(|_| self.names_limit())?;
        self.nodes[node as usize].column = id;
        self.names.push(node);
        self.values.push(value);
        self.note();
        Ok(())
    }

    /// The UTF-8 length of name `col` (lone surrogates as U+FFFD).
    pub(crate) fn name_len(&self, col: usize) -> usize {
        self.names
            .get(col)
            .map_or(0, |&n| self.nodes[n as usize].utf8)
    }

    /// Name `col`'s edges, root first. Scratch: 4 bytes per edge.
    fn edges(&self, col: usize) -> Vec<u32> {
        let mut edges = Vec::new();
        let mut n = self.names.get(col).copied().unwrap_or(ROOT);
        while n != ROOT && n != NONE {
            edges.push(n);
            n = self.nodes[n as usize].parent;
        }
        edges.reverse();
        stats::peak(stats::Kind::Field, edges.capacity() * 4);
        edges
    }

    /// Name `col` as code units, for `flatten`'s keys.
    pub(crate) fn name_units(&self, col: usize) -> Vec<T::Unit> {
        let edges = self.edges(col);
        let depth = self
            .names
            .get(col)
            .map_or(0, |&n| self.nodes[n as usize].depth);
        let mut units = Vec::with_capacity(depth);
        for e in edges {
            units.extend_from_slice(self.label(self.nodes[e as usize].label));
        }
        units
    }

    /// Calls `f` with name `col` in pieces (lone surrogates as U+FFFD),
    /// without building it; returns early when `f` returns false.
    pub(crate) fn emit_name(&self, col: usize, f: &mut dyn FnMut(&str) -> bool) {
        let edges = self.edges(col);
        let units = edges
            .iter()
            .flat_map(|&e| self.label(self.nodes[e as usize].label).iter().copied());
        T::Unit::emit(units, f);
    }

    /// The last value found for name `col`.
    pub(crate) fn value(&self, col: usize) -> Option<T> {
        self.values.get(col).copied()
    }

    /// The node of `node`'s string + `units`, if it exists (no allocation).
    fn find(&self, mut node: u32, s: &[T::Unit]) -> u32 {
        let mut i = 0;
        while i < s.len() {
            stats::work(1);
            let Some(&child) = self.children.get(&(node, s[i])) else {
                return NONE;
            };
            let label = self.label(self.nodes[child as usize].label);
            if !s[i..].starts_with(label) {
                return NONE;
            }
            stats::work(label.len());
            i += label.len();
            node = child;
        }
        node
    }
}

/// Pass 1: discovers the names (and, for `flatten`, their values).
pub(crate) struct Discover<'c, 'a, T: Tree<'a>>(pub(crate) &'c mut Columns<'a, T>);

impl<'a, T: Tree<'a>> Paths<'a, T> for Discover<'_, 'a, T> {
    type Mark = u32;

    fn root(&self) -> u32 {
        ROOT
    }

    fn child(&mut self, parent: Option<u32>, key: Key<'a, T::Unit>) -> Result<u32> {
        let c = &mut *self.0;
        let from = match parent {
            None => ROOT,
            Some(p) => c.push_delimiter(p)?,
        };
        match key {
            Key::Name(k) => c.push(from, Units::Borrowed(k)),
            Key::Index(i) => {
                let mut buf = [T::Unit::default(); 20];
                c.push(from, Units::Temp(index_digits(i, &mut buf)))
            }
        }
    }

    /// The keys of one object give distinct paths (the same prefix with
    /// different suffixes), each a prefix of a final name; there are at
    /// most `max_names_len + 1` distinct prefixes of names whose total
    /// length is `max_names_len`, so a larger object cannot fit.
    fn enter_object(&mut self, len: usize) -> Result<()> {
        if len > self.0.limits.max_names_len.saturating_add(1) {
            return Err(self.0.names_limit());
        }
        Ok(())
    }

    fn leaf(&mut self, at: u32, value: T) -> Result<()> {
        self.0.add(at, value)
    }
}

/// Pass 2 of JSON → CSV: puts each leaf of a row in its column's slot (a
/// later value for the same column overwrites an earlier one, as in
/// `flatten`).
pub(crate) struct Fill<'c, 'a, T: Tree<'a>> {
    pub(crate) columns: &'c Columns<'a, T>,
    pub(crate) slots: &'c mut [Option<T>],
}

impl<'a, T: Tree<'a>> Paths<'a, T> for Fill<'_, 'a, T> {
    type Mark = u32;

    fn root(&self) -> u32 {
        ROOT
    }

    fn child(&mut self, parent: Option<u32>, key: Key<'a, T::Unit>) -> Result<u32> {
        let c = self.columns;
        let from = match parent {
            None => ROOT,
            Some(NONE) => return Ok(NONE),
            Some(p) => c.nodes[p as usize].after_delim,
        };
        if from == NONE {
            return Ok(NONE);
        }
        Ok(match key {
            Key::Name(k) => c.find(from, k),
            Key::Index(i) => {
                let mut buf = [T::Unit::default(); 20];
                c.find(from, index_digits(i, &mut buf))
            }
        })
    }

    fn leaf(&mut self, at: u32, value: T) -> Result<()> {
        if let Some(n) = self.columns.nodes.get(at as usize) {
            if let Some(slot) = self.slots.get_mut(n.column as usize) {
                *slot = Some(value);
            }
        }
        Ok(())
    }
}
