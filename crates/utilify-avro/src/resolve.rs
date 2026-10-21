//! Schema resolution (Avro 1.12 specification, "Schema Resolution"):
//! reading data written with one schema (the writer's) as values of another
//! (the reader's).
//!
//! A [`Resolution`] is a plan built once per schema pair: a graph of steps
//! indexed by (writer type, reader type), built with a work queue (named
//! types can be recursive; nothing recurses on the call stack). Data is then
//! decoded with the writer's schema and transformed by the plan into a
//! value of the reader's schema, also without recursion.

use crate::datum::Datum;
use crate::decode::DecodeOptions;
use crate::error::{Error, SchemaError};
use crate::prelude::*;
use crate::schema::{LogicalType, Schema, Type, TypeId};

type HashMap<K, V> = Map<K, V>;

/// The default limit on the number of steps in a resolution plan
/// ([`ResolveOptions::max_plan_nodes`]): 2^20.
pub const DEFAULT_MAX_PLAN_NODES: usize = 1 << 20;

/// Options for building a [`Resolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ResolveOptions {
    pub(crate) max_plan_nodes: usize,
    pub(crate) prefer_exact_branch: bool,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        ResolveOptions::SPEC
    }
}

impl ResolveOptions {
    /// The specification's rules, with the default plan limit.
    pub const SPEC: ResolveOptions = ResolveOptions {
        max_plan_nodes: DEFAULT_MAX_PLAN_NODES,
        prefer_exact_branch: false,
    };

    /// The Java implementation's union rule: a reader union branch the
    /// writer's schema matches without promotion is taken before the first
    /// that matches with one (see [`ResolveOptions::prefer_exact_branch`]).
    pub const JAVA_COMPAT: ResolveOptions = ResolveOptions {
        max_plan_nodes: DEFAULT_MAX_PLAN_NODES,
        prefer_exact_branch: true,
    };

    /// Limit on the steps of a plan (default [`DEFAULT_MAX_PLAN_NODES`]):
    /// one per (writer type, reader type) pair reached, so at most the
    /// product of the schemas' sizes. Exceeding it is
    /// [`SchemaError::LimitExceeded`].
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_plan_nodes(mut self, n: usize) -> Self {
        self.max_plan_nodes = n;
        self
    }

    /// How a reader union branch is chosen. The specification takes "the
    /// first schema in the reader's union that matches" (§ Schema
    /// Resolution), and its matches include promotions; that is the default
    /// (`false`, and [`ResolveOptions::SPEC`]). So a `long` written as the
    /// `long` branch of `["float", "long"]` is read as the `float` branch
    /// when the reader's union is also `["float", "long"]` (`long` promotes
    /// to `float`), and resolving such a schema against itself changes its
    /// values. `true` (and [`ResolveOptions::JAVA_COMPAT`]) takes a branch
    /// that matches without promotion first, then the first that matches
    /// with one (and among exact matches of named types, the one with the
    /// same fullname first), as the Java implementation does; resolving a
    /// schema against itself is then the identity.
    ///
    /// Under the default rule, named types match by unqualified name
    /// (§ Schema Resolution), so a union holding same-named types from
    /// different namespaces (`a.R` and `b.R`) resolves both branches to the
    /// first: resolving such a schema against itself can change values or
    /// fail with [`Error::Mismatch`](crate::Error::Mismatch).
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn prefer_exact_branch(mut self, yes: bool) -> Self {
        self.prefer_exact_branch = yes;
        self
    }
}

/// A numeric or text promotion (§ Schema Resolution: "the writer's schema
/// may be promoted to the reader's").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Promotion {
    IntLong,
    IntFloat,
    IntDouble,
    LongFloat,
    LongDouble,
    FloatDouble,
    StringBytes,
    BytesString,
}

/// What a writer field becomes.
#[derive(Debug, Clone, Copy)]
enum FieldStep {
    /// Not in the reader's record: decoded and dropped.
    Skip,
    /// Into reader field `.0`, through step `.1`.
    Into(usize, u32),
}

#[derive(Debug)]
enum Node {
    /// Placeholder while the plan is built.
    Pending,
    /// The value is copied (same primitive type, fixed, or a fixed / enum
    /// with identical symbols).
    Same,
    Promote(Promotion),
    Record {
        steps: Vec<FieldStep>,
        reader_fields: usize,
        /// Reader fields the writer lacks: index, default, its node count.
        /// Reader fields the writer lacks: index, default (flattened, to be
        /// rebuilt in steps), its value count, its nesting depth.
        defaults: Vec<(usize, Vec<FlatItem>, u64, usize)>,
    },
    /// Writer symbol index → reader symbol index (`None`: neither present
    /// nor defaulted, an error when it occurs).
    Enum(Vec<Option<u32>>),
    Array(u32),
    Map(u32),
    /// A writer union: per branch, the step (`None`: no reader match, an
    /// error when that branch occurs).
    WriterUnion(Vec<Option<u32>>),
    /// A writer non-union read as reader-union branch `.0`.
    ReaderBranch(u32, u32),
    /// The pair cannot be resolved.
    Fail(String),
}

/// A writer → reader resolution plan (§ Schema Resolution).
///
/// ```
/// use utilify_avro::{decode_datum_exact, encode_datum, Datum, DecodeOptions, EncodeOptions, Resolution, ResolveOptions, Schema};
///
/// let writer = Schema::parse(r#"{"type":"record","name":"P","fields":[
///     {"name":"id","type":"int"},{"name":"tmp","type":"string"}]}"#)?;
/// let reader = Schema::parse(r#"{"type":"record","name":"P","fields":[
///     {"name":"id","type":"long"},{"name":"tag","type":"string","default":"none"}]}"#)?;
/// let plan = Resolution::new(&writer, &reader, &ResolveOptions::SPEC)?;
/// let bytes = encode_datum(&writer, &Datum::Record(vec![Datum::Int(7), Datum::String("x".into())]), &EncodeOptions::SPEC)?;
/// let d = plan.decode(&bytes, &DecodeOptions::SPEC)?;
/// assert_eq!(d, Datum::Record(vec![Datum::Long(7), Datum::String("none".into())]));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Resolution {
    writer: Schema,
    reader: Schema,
    nodes: alloc::sync::Arc<Vec<Node>>,
}

/// Whether two named types have the same name for resolution: the reader's
/// fullname or unqualified name (§ Schema Resolution, 1.12: "the same
/// (unqualified) name"), or one of the reader's aliases (§ Aliases), equals
/// the writer's.
fn names_match(w: &Type, r: &Type) -> bool {
    let (Some(wn), Some(rn)) = (w.name(), r.name()) else {
        return false;
    };
    if wn.name() == rn.name() {
        return true;
    }
    let aliases = match r {
        Type::Record(x) => &x.aliases,
        Type::Enum(x) => &x.aliases,
        Type::Fixed(x) => &x.aliases,
        _ => return false,
    };
    // Aliases are fullnames (§ Aliases: relative to the type's namespace,
    // already resolved): they match the writer's fullname exactly.
    aliases.iter().any(|a| a == wn)
}

fn promotion(w: &Type, r: &Type) -> Option<Promotion> {
    Some(match (w, r) {
        (Type::Int, Type::Long) => Promotion::IntLong,
        (Type::Int, Type::Float) => Promotion::IntFloat,
        (Type::Int, Type::Double) => Promotion::IntDouble,
        (Type::Long, Type::Float) => Promotion::LongFloat,
        (Type::Long, Type::Double) => Promotion::LongDouble,
        (Type::Float, Type::Double) => Promotion::FloatDouble,
        (Type::String, Type::Bytes) => Promotion::StringBytes,
        (Type::Bytes, Type::String) => Promotion::BytesString,
        _ => return None,
    })
}

struct Builder<'s> {
    writer: &'s Schema,
    reader: &'s Schema,
    nodes: Vec<Node>,
    memo: HashMap<(TypeId, TypeId), u32>,
    queue: Vec<(u32, TypeId, TypeId)>,
    limit: usize,
    exact_first: bool,
}

impl Builder<'_> {
    /// Two schemas match without promotion (§ Schema Resolution, the list
    /// of matching cases), looking only at the top level.
    fn matches_exactly(&self, w: TypeId, r: TypeId) -> bool {
        let (wt, rt) = (self.writer.get(w), self.reader.get(r));
        let decimal_ok = match (self.writer.logical_type(w), self.reader.logical_type(r)) {
            // § Logical Types, Decimal: decimals match when their scales
            // and precisions do.
            (
                Some(LogicalType::Decimal {
                    precision: a,
                    scale: b,
                }),
                Some(LogicalType::Decimal {
                    precision: c,
                    scale: d,
                }),
            ) => a == c && b == d,
            _ => true,
        };
        decimal_ok
            && match (wt, rt) {
                (Type::Null, Type::Null)
                | (Type::Boolean, Type::Boolean)
                | (Type::Int, Type::Int)
                | (Type::Long, Type::Long)
                | (Type::Float, Type::Float)
                | (Type::Double, Type::Double)
                | (Type::Bytes, Type::Bytes)
                | (Type::String, Type::String)
                | (Type::Array(_), Type::Array(_))
                | (Type::Map(_), Type::Map(_)) => true,
                (Type::Record(_), Type::Record(_)) | (Type::Enum(_), Type::Enum(_)) => {
                    names_match(wt, rt)
                }
                (Type::Fixed(a), Type::Fixed(b)) => a.size == b.size && names_match(wt, rt),
                _ => false,
            }
    }

    fn matches(&self, w: TypeId, r: TypeId) -> bool {
        self.matches_exactly(w, r) || promotion(self.writer.get(w), self.reader.get(r)).is_some()
    }

    /// The first branch of reader union `branches` that matches `w`
    /// (promotions included), or with
    /// [`ResolveOptions::prefer_exact_branch`] the first exact match, then
    /// the first promotion.
    fn reader_branch(&self, w: TypeId, branches: &[TypeId]) -> Option<(usize, TypeId)> {
        let exact = if self.exact_first {
            // The same fullname first (a schema resolved against itself
            // keeps every branch), then any exact match.
            let wn = self.writer.get(w).name();
            branches
                .iter()
                .position(|&b| {
                    wn.is_some() && self.reader.get(b).name() == wn && self.matches_exactly(w, b)
                })
                .or_else(|| branches.iter().position(|&b| self.matches_exactly(w, b)))
        } else {
            None
        };
        exact
            .or_else(|| branches.iter().position(|&b| self.matches(w, b)))
            .map(|i| (i, branches[i]))
    }

    /// The step for a pair, queued when new.
    fn node(&mut self, w: TypeId, r: TypeId) -> Result<u32, SchemaError> {
        if let Some(&n) = self.memo.get(&(w, r)) {
            return Ok(n);
        }
        if self.nodes.len() >= self.limit {
            return Err(SchemaError::LimitExceeded {
                path: "/".into(),
                message: format!("the resolution plan needs more than {} steps", self.limit),
            });
        }
        let n = self.nodes.len() as u32;
        self.nodes.push(Node::Pending);
        self.memo.insert((w, r), n);
        self.queue.push((n, w, r));
        Ok(n)
    }

    fn build(&mut self, w: TypeId, r: TypeId) -> Result<Node, SchemaError> {
        let (wt, rt) = (self.writer.get(w), self.reader.get(r));
        // A writer union: each branch on its own (errors when it occurs).
        if let Type::Union(wb) = wt {
            let mut steps = Vec::with_capacity(wb.len());
            for &b in wb {
                let ok = match rt {
                    Type::Union(rb) => self.reader_branch(b, rb).is_some(),
                    _ => self.matches(b, r),
                };
                steps.push(if ok { Some(self.node(b, r)?) } else { None });
            }
            return Ok(Node::WriterUnion(steps));
        }
        if let Type::Union(rb) = rt {
            return Ok(match self.reader_branch(w, rb) {
                Some((i, b)) => Node::ReaderBranch(i as u32, self.node(w, b)?),
                None => Node::Fail(format!(
                    "no branch of the reader's union matches the writer's {}",
                    describe(wt)
                )),
            });
        }
        if !self.matches_exactly(w, r) {
            return Ok(match promotion(wt, rt) {
                Some(p) => Node::Promote(p),
                None => Node::Fail(format!(
                    "the writer's {} does not match the reader's {}",
                    describe(wt),
                    describe(rt)
                )),
            });
        }
        Ok(match (wt, rt) {
            (Type::Array(a), Type::Array(b)) => Node::Array(self.node(*a, *b)?),
            (Type::Map(a), Type::Map(b)) => Node::Map(self.node(*a, *b)?),
            (Type::Enum(we), Type::Enum(re)) => {
                let default = re
                    .default
                    .as_deref()
                    .and_then(|s| self.reader.enum_symbol_index(r, s));
                Node::Enum(
                    we.symbols
                        .iter()
                        .map(|s| self.reader.enum_symbol_index(r, s).or(default))
                        .collect(),
                )
            }
            (Type::Record(wr), Type::Record(rr)) => {
                // Reader field by name and by alias.
                let mut by_name: HashMap<&str, usize> = HashMap::new();
                for (i, f) in rr.fields.iter().enumerate() {
                    by_name.insert(f.name.as_str(), i);
                }
                for (i, f) in rr.fields.iter().enumerate() {
                    for a in &f.aliases {
                        by_name.entry(a.as_str()).or_insert(i);
                    }
                }
                let mut seen = vec![false; rr.fields.len()];
                let mut steps = Vec::with_capacity(wr.fields.len());
                for wf in &wr.fields {
                    match by_name.get(wf.name.as_str()).copied() {
                        Some(i) if !seen[i] => {
                            seen[i] = true;
                            steps.push(FieldStep::Into(i, self.node(wf.ty, rr.fields[i].ty)?));
                        }
                        _ => steps.push(FieldStep::Skip),
                    }
                }
                let mut defaults = Vec::new();
                for (i, f) in rr.fields.iter().enumerate() {
                    if seen[i] {
                        continue;
                    }
                    match self.reader.field_default(r, i) {
                        Some(Ok(d)) => {
                            let n = count_nodes(&d);
                            let depth = nesting(&d);
                            defaults.push((i, flatten(&d), n, depth));
                        }
                        Some(Err(e)) => return Err(e),
                        None => {
                            return Ok(Node::Fail(format!(
                                "the reader's field {} is not in the writer's record and has no default",
                                crate::error::excerpt(&f.name)
                            )));
                        }
                    }
                }
                Node::Record {
                    steps,
                    reader_fields: rr.fields.len(),
                    defaults,
                }
            }
            _ => Node::Same,
        })
    }
}

fn describe(t: &Type) -> String {
    match t.name() {
        Some(n) => format!("{} {}", t.type_name(), n.excerpt()),
        None => t.type_name().to_owned(),
    }
}

/// One value of a default in pre-order: a scalar, or a container with its
/// number of children (map entries are a key, then the value).
#[derive(Debug)]
enum FlatItem {
    Leaf(Datum),
    Array(usize),
    Record(usize),
    Map(usize),
    Key(String),
    Union(u32),
}

/// A datum in pre-order (iterative).
fn flatten(d: &Datum) -> Vec<FlatItem> {
    enum Emit<'a> {
        Value(&'a Datum),
        Key(&'a str),
    }
    let mut out = Vec::new();
    let mut stack = vec![Emit::Value(d)];
    while let Some(e) = stack.pop() {
        let d = match e {
            Emit::Key(k) => {
                out.push(FlatItem::Key(k.to_owned()));
                continue;
            }
            Emit::Value(d) => d,
        };
        match d {
            Datum::Array(v) => {
                out.push(FlatItem::Array(v.len()));
                stack.extend(v.iter().rev().map(Emit::Value));
            }
            Datum::Record(v) => {
                out.push(FlatItem::Record(v.len()));
                stack.extend(v.iter().rev().map(Emit::Value));
            }
            Datum::Map(v) => {
                out.push(FlatItem::Map(v.len()));
                for (k, x) in v.iter().rev() {
                    stack.push(Emit::Value(x));
                    stack.push(Emit::Key(k));
                }
            }
            Datum::Union(i, x) => {
                out.push(FlatItem::Union(*i));
                stack.push(Emit::Value(x));
            }
            leaf => out.push(FlatItem::Leaf(leaf.clone())),
        }
    }
    out
}

/// A default being rebuilt from its flat form, one item per step.
struct Rebuild {
    pos: usize,
    /// Open containers: the value being built, children still to come, and
    /// a map key waiting for its value.
    open: Vec<(Datum, usize, Option<String>)>,
    /// A long `bytes`, `string` or `fixed` leaf being copied in pieces: the
    /// copy so far and the next offset.
    copy: Option<(Datum, usize)>,
}

impl Rebuild {
    /// Adds one item (or one 64 KiB piece of a long payload); `Some(value)`
    /// when the default is complete. The cost (1, plus 1 per 64 bytes
    /// copied) is added to `work_used`.
    fn step(&mut self, items: &[FlatItem], work_used: &mut u64) -> Option<Datum> {
        *work_used += 1;
        let mut done = if let Some((part, at)) = self.copy.take() {
            let Some(FlatItem::Leaf(src)) = items.get(self.pos.wrapping_sub(1)) else {
                return None;
            };
            self.copy_piece(src, part, at, work_used)?
        } else {
            let item = items.get(self.pos)?;
            self.pos += 1;
            match item {
                FlatItem::Leaf(d) => {
                    let part = match d {
                        Datum::Bytes(b) if b.len() > crate::decode::PAYLOAD_STEP => {
                            Some(Datum::Bytes(Vec::new()))
                        }
                        Datum::Fixed(b) if b.len() > crate::decode::PAYLOAD_STEP => {
                            Some(Datum::Fixed(Vec::new()))
                        }
                        Datum::String(t) if t.len() > crate::decode::PAYLOAD_STEP => {
                            Some(Datum::String(String::new()))
                        }
                        _ => None,
                    };
                    match part {
                        Some(part) => self.copy_piece(d, part, 0, work_used)?,
                        None => {
                            *work_used += match d {
                                Datum::Bytes(b) | Datum::Fixed(b) => (b.len() / 64) as u64,
                                Datum::String(s) => (s.len() / 64) as u64,
                                _ => 0,
                            };
                            d.clone()
                        }
                    }
                }
                FlatItem::Key(k) => {
                    if let Some(top) = self.open.last_mut() {
                        top.2 = Some(k.clone());
                    }
                    return None;
                }
                FlatItem::Array(n) => self.open_container(Datum::Array(Vec::new()), *n)?,
                FlatItem::Record(n) => self.open_container(Datum::Record(Vec::new()), *n)?,
                FlatItem::Map(n) => self.open_container(Datum::Map(Vec::new()), *n)?,
                FlatItem::Union(i) => {
                    self.open
                        .push((Datum::Union(*i, Box::new(Datum::Null)), 1, None));
                    return None;
                }
            }
        };
        // Hand finished values to their containers.
        loop {
            let Some((parent, left, key)) = self.open.last_mut() else {
                return Some(done);
            };
            match parent {
                Datum::Array(v) | Datum::Record(v) => v.push(done),
                Datum::Map(v) => v.push((key.take().unwrap_or_default(), done)),
                Datum::Union(_, b) => **b = done,
                _ => {}
            }
            *left -= 1;
            if *left > 0 {
                return None;
            }
            let (d, _, _) = self.open.pop()?;
            done = d;
        }
    }

    /// Copies the next piece (at most `PAYLOAD_STEP` bytes, charged before
    /// copying) of the payload `src` into `part`; `Some` when complete.
    fn copy_piece(
        &mut self,
        src: &Datum,
        mut part: Datum,
        at: usize,
        work_used: &mut u64,
    ) -> Option<Datum> {
        let step = crate::decode::PAYLOAD_STEP;
        let (end, len) = match (src, &mut part) {
            (Datum::Bytes(b), Datum::Bytes(p)) | (Datum::Fixed(b), Datum::Fixed(p)) => {
                let end = (at + step).min(b.len());
                *work_used += ((end - at) / 64) as u64;
                p.extend_from_slice(&b[at..end]);
                (end, b.len())
            }
            (Datum::String(t), Datum::String(p)) => {
                let mut end = (at + step).min(t.len());
                while !t.is_char_boundary(end) {
                    end -= 1;
                }
                *work_used += ((end - at) / 64) as u64;
                p.push_str(&t[at..end]);
                (end, t.len())
            }
            _ => return Some(part),
        };
        if end == len {
            return Some(part);
        }
        self.copy = Some((part, end));
        None
    }

    /// Opens a container of `n` children (an empty one is complete).
    fn open_container(&mut self, d: Datum, n: usize) -> Option<Datum> {
        if n == 0 {
            return Some(d);
        }
        self.open.push((d, n, None));
        None
    }
}

/// The nesting depth of a datum: records, arrays, maps and unions each
/// count one level, as in the decoder (iterative).
pub(crate) fn nesting(d: &Datum) -> usize {
    let mut max = 0;
    let mut stack = vec![(d, 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let inner = depth + 1;
        match d {
            Datum::Array(v) | Datum::Record(v) => {
                max = max.max(inner);
                stack.extend(v.iter().map(|x| (x, inner)));
            }
            Datum::Map(v) => {
                max = max.max(inner);
                stack.extend(v.iter().map(|(_, x)| (x, inner)));
            }
            Datum::Union(_, b) => {
                max = max.max(inner);
                stack.push((b, inner));
            }
            _ => {}
        }
    }
    max
}

/// The number of values in a datum (iterative).
pub(crate) fn count_nodes(d: &Datum) -> u64 {
    let mut n = 0u64;
    let mut stack = vec![d];
    while let Some(d) = stack.pop() {
        n += 1;
        match d {
            Datum::Array(v) | Datum::Record(v) => stack.extend(v.iter()),
            Datum::Map(v) => stack.extend(v.iter().map(|(_, x)| x)),
            Datum::Union(_, b) => stack.push(b),
            _ => {}
        }
    }
    n
}

/// One value being resolved, resumably.
pub(crate) struct ResolveState {
    stack: Vec<Frame>,
    next: Option<(u32, Datum)>,
    /// Writer-only values, dropped in steps.
    trash: crate::datum::Trash,
    /// The resolved value, held until `trash` is empty.
    result: Option<Datum>,
}

impl ResolveState {
    pub(crate) fn new(datum: Datum) -> ResolveState {
        ResolveState {
            stack: Vec::new(),
            next: Some((0, datum)),
            trash: crate::datum::Trash::default(),
            result: None,
        }
    }

    /// Moves the values held into `trash` (O(1) per open level).
    pub(crate) fn discard(&mut self, trash: &mut crate::datum::Trash) {
        if let Some((_, d)) = self.next.take() {
            trash.push(d);
        }
        if let Some(d) = self.result.take() {
            trash.push(d);
        }
        core::mem::swap(trash, &mut self.trash);
        trash.absorb(core::mem::take(&mut self.trash));
        for f in self.stack.drain(..) {
            match f {
                Frame::Record { src, out: o, .. } => {
                    trash.push_values(src);
                    trash.push_values(o.into_iter());
                }
                Frame::Array { src, out: o, .. } => {
                    trash.push_values(src);
                    trash.push_values(o.into_iter());
                }
                Frame::Map { src, out: o, .. } => {
                    trash.push_entries(src);
                    trash.push_entries(o.into_iter());
                }
                Frame::Wrap(_) | Frame::Utf8 { .. } => {}
            }
        }
    }
}

enum Frame {
    Record {
        node: u32,
        src: alloc::vec::IntoIter<Datum>,
        next: usize,
        /// The reader's fields (made in steps), how many are set, and how
        /// many defaults' budgets were checked.
        out: Vec<Datum>,
        filled: usize,
        checked: usize,
        /// The next reader default to rebuild, and the one being rebuilt.
        def_next: usize,
        rebuild: Option<Rebuild>,
    },
    Array {
        node: u32,
        src: alloc::vec::IntoIter<Datum>,
        out: Vec<Datum>,
    },
    Map {
        node: u32,
        src: alloc::vec::IntoIter<(String, Datum)>,
        out: Vec<(String, Datum)>,
        key: String,
    },
    Wrap(u32),
    /// Bytes being promoted to a string: the bytes, the next piece's
    /// offset, the text so far and a character cut by the last piece.
    Utf8 {
        src: Vec<u8>,
        pos: usize,
        text: String,
        carry: Vec<u8>,
    },
}

impl Resolution {
    /// Builds the plan for reading data written with `writer` as values of
    /// `reader`.
    ///
    /// Fails ([`SchemaError::Incompatible`]) when some writer value can
    /// never be read: the root types do not match, a reader record field
    /// the writer lacks has no default, and so on. Problems that depend on
    /// the data are reported when they occur ([`Error::Mismatch`]): a
    /// writer union branch with no match in the reader, an enum symbol the
    /// reader lacks (without a reader default). [`check_compatibility`]
    /// rejects those too.
    ///
    /// # Cost
    ///
    /// One step per (writer type, reader type) pair reached, at most
    /// [`ResolveOptions::max_plan_nodes`]; each costs the pair's fields,
    /// symbols or branches (hash lookups by name), plus converting reader
    /// defaults ([`Schema::field_default`]). Both schemas are cloned (the
    /// plan owns them).
    pub fn new(
        writer: &Schema,
        reader: &Schema,
        options: &ResolveOptions,
    ) -> Result<Resolution, SchemaError> {
        let mut b = Builder {
            writer,
            reader,
            nodes: Vec::new(),
            memo: HashMap::new(),
            queue: Vec::new(),
            limit: options.max_plan_nodes,
            exact_first: options.prefer_exact_branch,
        };
        b.node(writer.root(), reader.root())?;
        while let Some((n, w, r)) = b.queue.pop() {
            let node = b.build(w, r)?;
            b.nodes[n as usize] = node;
        }
        // A writer union branch whose step reaches a failure (without a
        // further writer union in between) cannot be read: it fails when
        // that branch occurs, before any of its value is resolved.
        let doomed = doomed(&b.nodes);
        for node in &mut b.nodes {
            if let Node::WriterUnion(steps) = node {
                for st in steps.iter_mut() {
                    if st.is_some_and(|x| doomed[x as usize]) {
                        *st = None;
                    }
                }
            }
        }
        // A failure reachable from the root without passing through a
        // writer union branch happens for every value: report it now.
        if let Some(msg) = first_failure(&b.nodes, false) {
            return Err(SchemaError::Incompatible {
                path: "/".into(),
                message: msg,
            });
        }
        Ok(Resolution {
            writer: writer.clone(),
            reader: reader.clone(),
            nodes: alloc::sync::Arc::new(b.nodes),
        })
    }

    /// The writer's schema. O(1).
    pub fn writer(&self) -> &Schema {
        &self.writer
    }

    /// The reader's schema. O(1).
    pub fn reader(&self) -> &Schema {
        &self.reader
    }

    /// Decodes a binary value of the writer's schema (all of `input`) and
    /// resolves it.
    ///
    /// # Cost
    ///
    /// As [`decode_datum_exact`](crate::decode_datum_exact) and
    /// [`Resolution::resolve`]; the zero-size budget is shared by both.
    pub fn decode(&self, input: &[u8], options: &DecodeOptions) -> Result<Datum, Error> {
        let mut r = crate::decode::Reader::new(input, 0, None);
        let mut d = crate::decode::Decoder::new(&self.writer, options);
        let v = d.value(&mut r, self.writer.root())?;
        if r.remaining() != 0 {
            return Err(Error::TrailingData {
                offset: r.pos,
                block: None,
            });
        }
        let mut budget = d.zero_size_items;
        self.resolve_with(v, options, &mut budget)
    }

    /// Transforms a value of the writer's schema into one of the reader's
    /// (promotions, field reordering, dropping writer-only fields, filling
    /// reader defaults, enum symbols by name, union branches).
    ///
    /// # Cost
    ///
    /// Linear in the value plus the reader defaults filled in. Defaults are
    /// values produced from no input, so their nodes count against
    /// [`DecodeOptions::max_zero_size_items`]; nesting is limited by
    /// [`DecodeOptions::max_depth`]. No recursion.
    pub fn resolve(&self, datum: Datum, options: &DecodeOptions) -> Result<Datum, Error> {
        let mut budget = 0;
        self.resolve_with(datum, options, &mut budget)
    }

    pub(crate) fn resolve_with(
        &self,
        datum: Datum,
        options: &DecodeOptions,
        zero_size_items: &mut u64,
    ) -> Result<Datum, Error> {
        let mut st = ResolveState::new(datum);
        let mut work = u64::MAX;
        self.step(&mut st, options, zero_size_items, &mut work)?
            .ok_or_else(|| Error::Custom("internal resolution error".into()))
    }

    /// Resolves (part of) the value of `st`, spending `work` (one unit per
    /// value; reader defaults one per value they hold). `Ok(None)` when the
    /// work ran out first: `st` holds the progress.
    pub(crate) fn step(
        &self,
        st: &mut ResolveState,
        options: &DecodeOptions,
        zero_size_items: &mut u64,
        work: &mut u64,
    ) -> Result<Option<Datum>, Error> {
        let nodes = &self.nodes;
        let fail = |m: String| Error::mismatch("/", m);
        let stack = &mut st.stack;
        let next = &mut st.next;
        let trash = &mut st.trash;
        let result = &mut st.result;
        loop {
            if !trash.is_empty() && !trash.dismantle(work) {
                return Ok(None);
            }
            if result.is_some() {
                return Ok(result.take());
            }
            if *work == 0 {
                return Ok(None);
            }
            *work -= 1;
            let mut done: Option<Datum> = None;
            if let Some((n, mut d)) = next.take() {
                // Every failure leaves the value (and anything taken out of
                // it) in `trash`, dropped in steps by the caller.
                let res: Result<Option<Frame>, Error> = 'm: {
                    Ok(match (&nodes[n as usize], &mut d) {
                        (Node::Same | Node::Pending, d) => {
                            done = Some(core::mem::take(d));
                            None
                        }
                        (Node::Promote(Promotion::BytesString), Datum::Bytes(b))
                            if b.len() > crate::decode::PAYLOAD_STEP =>
                        {
                            Some(Frame::Utf8 {
                                src: core::mem::take(b),
                                pos: 0,
                                text: String::new(),
                                carry: Vec::new(),
                            })
                        }
                        (Node::Promote(p), d) => match promote(*p, d, options, work) {
                            Ok(v) => {
                                done = Some(v);
                                None
                            }
                            Err(e) => break 'm Err(e),
                        },
                        (Node::Fail(m), _) => break 'm Err(fail(m.clone())),
                        (Node::Enum(map), Datum::Enum(i)) => {
                            let Some(Some(j)) = map.get(*i as usize) else {
                                break 'm Err(fail(format!(
                                    "enum symbol {i} of the writer is not in the reader's enum, which has no default"
                                )));
                            };
                            done = Some(Datum::Enum(*j));
                            None
                        }
                        (Node::Array(c), d @ Datum::Array(_)) => Some(Frame::Array {
                            node: *c,
                            src: core::mem::take(d)
                                .into_array()
                                .unwrap_or_default()
                                .into_iter(),
                            out: Vec::new(),
                        }),
                        (Node::Map(c), d @ Datum::Map(_)) => Some(Frame::Map {
                            node: *c,
                            src: core::mem::take(d)
                                .into_map()
                                .unwrap_or_default()
                                .into_iter(),
                            out: Vec::new(),
                            key: String::new(),
                        }),
                        // The output slots are made and the defaults'
                        // budgets checked in steps by the frame.
                        (Node::Record { .. }, d @ Datum::Record(_)) => Some(Frame::Record {
                            node: n,
                            src: core::mem::take(d)
                                .into_record()
                                .unwrap_or_default()
                                .into_iter(),
                            next: 0,
                            out: Vec::new(),
                            filled: 0,
                            checked: 0,
                            def_next: 0,
                            rebuild: None,
                        }),
                        (Node::WriterUnion(steps), d @ Datum::Union(..)) => {
                            let Some((i, inner)) = core::mem::take(d).into_union() else {
                                break 'm Err(fail("expected a union value".into()));
                            };
                            match steps.get(i as usize) {
                                Some(Some(s)) => *next = Some((*s, inner)),
                                _ => {
                                    trash.push(inner);
                                    break 'm Err(fail(format!(
                                        "branch {i} of the writer's union matches no reader schema"
                                    )));
                                }
                            }
                            None
                        }
                        (Node::ReaderBranch(b, s), d) => {
                            *next = Some((*s, core::mem::take(d)));
                            Some(Frame::Wrap(*b))
                        }
                        (_, d) => {
                            break 'm Err(fail(format!(
                                "{} does not match the writer's schema",
                                crate::encode::datum_kind(d)
                            )));
                        }
                    })
                };
                let frame = match res {
                    Ok(f) => f,
                    Err(e) => {
                        trash.push(d);
                        return Err(e);
                    }
                };
                if let Some(f) = frame {
                    // A promotion in progress is not a level.
                    if !matches!(f, Frame::Utf8 { .. }) && stack.len() >= options.max_depth {
                        stack.push(f);
                        return Err(Error::DepthLimitExceeded {
                            offset: 0,
                            block: None,
                        });
                    }
                    stack.push(f);
                }
                if next.is_some() {
                    continue;
                }
            }
            let depth = stack.len();
            loop {
                let Some(top) = stack.last_mut() else {
                    // Writer-only values are dropped (in steps) first.
                    *result = Some(done.unwrap_or_default());
                    break;
                };
                if let Some(v) = done.take() {
                    match top {
                        Frame::Array { out, .. } => out.push(v),
                        Frame::Map { out, key, .. } => out.push((core::mem::take(key), v)),
                        Frame::Record {
                            node,
                            next: i,
                            out,
                            filled,
                            ..
                        } => {
                            if let Node::Record { steps, .. } = &nodes[*node as usize] {
                                if let Some(FieldStep::Into(k, _)) = steps.get(*i - 1) {
                                    if let Some(slot) = out.get_mut(*k) {
                                        *slot = v;
                                        *filled += 1;
                                    }
                                }
                            }
                        }
                        Frame::Wrap(b) => {
                            let b = *b;
                            stack.pop();
                            done = Some(Datum::Union(b, Box::new(v)));
                            continue;
                        }
                        Frame::Utf8 { .. } => {}
                    }
                }
                match top {
                    Frame::Array { node, src, out } => match src.next() {
                        Some(x) => {
                            *next = Some((*node, x));
                            break;
                        }
                        None => {
                            done = Some(Datum::Array(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    Frame::Map {
                        node,
                        src,
                        out,
                        key,
                    } => match src.next() {
                        Some((k, x)) => {
                            *key = k;
                            *next = Some((*node, x));
                            break;
                        }
                        None => {
                            done = Some(Datum::Map(core::mem::take(out)));
                            stack.pop();
                        }
                    },
                    // Bytes read as a string: validated 64 KiB per step.
                    Frame::Utf8 {
                        src,
                        pos,
                        text,
                        carry,
                    } => {
                        let end = (*pos + crate::decode::PAYLOAD_STEP).min(src.len());
                        let mut chunk = core::mem::take(carry);
                        chunk.extend_from_slice(&src[*pos..end]);
                        *pos = end;
                        *work = work.saturating_sub((chunk.len() / 64) as u64);
                        let last = end == src.len();
                        match crate::decode::utf8_piece(
                            text,
                            carry,
                            &chunk,
                            last,
                            options.lossy_utf8,
                        ) {
                            Ok(false) => {}
                            // Replacement costs more per byte than copying.
                            Ok(true) => *work = work.saturating_sub((chunk.len() / 8) as u64),
                            Err(_) => {
                                return Err(fail(
                                    "bytes read as a string are not valid UTF-8".into(),
                                ));
                            }
                        }
                        if !last {
                            break;
                        }
                        done = Some(Datum::String(core::mem::take(text)));
                        stack.pop();
                    }
                    Frame::Record {
                        node,
                        src,
                        next: i,
                        out,
                        filled,
                        checked,
                        def_next,
                        rebuild,
                    } => {
                        let Node::Record {
                            steps,
                            defaults,
                            reader_fields,
                        } = &nodes[*node as usize]
                        else {
                            return Err(fail("internal resolution error".into()));
                        };
                        // Setting up, a piece per step: the output slots,
                        // then the defaults' depth and zero-size budgets.
                        if out.len() < *reader_fields {
                            let n = (*reader_fields - out.len()).min(64);
                            out.extend(core::iter::repeat_with(Datum::default).take(n));
                            break;
                        }
                        if *checked < defaults.len() {
                            let (_, _, count, d) = &defaults[*checked];
                            *checked += 1;
                            // The record is one level (on the stack), its
                            // default `d` more.
                            if depth + d > options.max_depth {
                                return Err(Error::DepthLimitExceeded {
                                    offset: 0,
                                    block: None,
                                });
                            }
                            *zero_size_items = zero_size_items.saturating_add(*count);
                            if *zero_size_items > options.max_zero_size_items {
                                return Err(Error::LimitExceeded {
                                    offset: 0,
                                    block: None,
                                    message: "too many values from reader defaults".into(),
                                });
                            }
                            break;
                        }
                        // The writer's fields are done: rebuild the reader's
                        // defaults, one item per step.
                        if src.len() == 0 && *def_next < defaults.len() {
                            let (slot, items, _, _) = &defaults[*def_next];
                            let r = rebuild.get_or_insert(Rebuild {
                                pos: 0,
                                open: Vec::new(),
                                copy: None,
                            });
                            let mut used = 0;
                            if let Some(v) = r.step(items, &mut used) {
                                if let Some(o) = out.get_mut(*slot) {
                                    *o = v;
                                    *filled += 1;
                                }
                                *rebuild = None;
                                *def_next += 1;
                            }
                            *work = work.saturating_sub(used.saturating_sub(1));
                            break;
                        }
                        // One writer field per step: into the reader's
                        // record, or dropped (in steps).
                        if let Some(x) = src.next() {
                            let step = steps.get(*i).copied();
                            *i += 1;
                            match step {
                                Some(FieldStep::Into(_, s)) => *next = Some((s, x)),
                                _ => trash.push(x),
                            }
                            break;
                        }
                        if *filled != *reader_fields {
                            return Err(fail("record value has too few fields".into()));
                        }
                        done = Some(Datum::Record(core::mem::take(out)));
                        stack.pop();
                    }
                    Frame::Wrap(_) => break,
                }
            }
        }
    }
}

/// A promotion of `d` (left in place on failure). O(1), except bytes read
/// as a string (at most `PAYLOAD_STEP` bytes here, charged to `work` one
/// unit per 64 bytes and one per 8 replaced; longer ones are validated in
/// steps by the caller).
fn promote(
    p: Promotion,
    d: &mut Datum,
    options: &DecodeOptions,
    work: &mut u64,
) -> Result<Datum, Error> {
    Ok(match (p, d) {
        (Promotion::IntLong, Datum::Int(n)) => Datum::Long(i64::from(*n)),
        (Promotion::IntFloat, Datum::Int(n)) => Datum::Float(*n as f32),
        (Promotion::IntDouble, Datum::Int(n)) => Datum::Double(f64::from(*n)),
        (Promotion::LongFloat, Datum::Long(n)) => Datum::Float(*n as f32),
        (Promotion::LongDouble, Datum::Long(n)) => Datum::Double(*n as f64),
        (Promotion::FloatDouble, Datum::Float(f)) => Datum::Double(f64::from(*f)),
        (Promotion::StringBytes, Datum::String(s)) => Datum::Bytes(core::mem::take(s).into_bytes()),
        (Promotion::BytesString, Datum::Bytes(b)) => {
            let mut text = String::new();
            let mut carry = Vec::new();
            *work = work.saturating_sub((b.len() / 64) as u64);
            match crate::decode::utf8_piece(&mut text, &mut carry, b, true, options.lossy_utf8) {
                Ok(false) => {}
                Ok(true) => *work = work.saturating_sub((b.len() / 8) as u64),
                Err(_) => {
                    return Err(Error::mismatch(
                        "/",
                        "bytes read as a string are not valid UTF-8",
                    ));
                }
            }
            Datum::String(text)
        }
        (_, d) => {
            return Err(Error::mismatch(
                "/",
                format!("{} cannot be promoted", crate::encode::datum_kind(d)),
            ));
        }
    })
}

/// The steps that reach a failing step through edges other than writer
/// union branches (computed backwards from the failures: linear in the
/// plan).
fn doomed(nodes: &[Node]) -> Vec<bool> {
    let mut parents: Vec<Vec<u32>> = vec![Vec::new(); nodes.len()];
    let mut work = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let i = i as u32;
        match n {
            Node::Fail(_) => work.push(i),
            Node::Array(c) | Node::Map(c) | Node::ReaderBranch(_, c) => {
                parents[*c as usize].push(i)
            }
            Node::Record { steps, .. } => {
                for st in steps {
                    if let FieldStep::Into(_, c) = st {
                        parents[*c as usize].push(i);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = vec![false; nodes.len()];
    for &w in &work {
        out[w as usize] = true;
    }
    while let Some(n) = work.pop() {
        for &p in &parents[n as usize] {
            if !out[p as usize] {
                out[p as usize] = true;
                work.push(p);
            }
        }
    }
    out
}

/// The message of the first failing step reachable from the root; with
/// `through_unions`, also through writer union branches (and enum symbols
/// the reader cannot map).
fn first_failure(nodes: &[Node], through_unions: bool) -> Option<String> {
    let mut seen = vec![false; nodes.len()];
    let mut stack = vec![0u32];
    while let Some(n) = stack.pop() {
        let Some(s) = seen.get_mut(n as usize) else {
            continue;
        };
        if *s {
            continue;
        }
        *s = true;
        match &nodes[n as usize] {
            Node::Fail(m) => return Some(m.clone()),
            Node::Array(c) | Node::Map(c) | Node::ReaderBranch(_, c) => stack.push(*c),
            Node::Record { steps, .. } => stack.extend(steps.iter().filter_map(|s| match s {
                FieldStep::Into(_, c) => Some(*c),
                FieldStep::Skip => None,
            })),
            // Failures behind a writer union happen only for the branches
            // that occur: reported when they do, unless asked.
            Node::WriterUnion(b) if through_unions => {
                if let Some(i) = b.iter().position(Option::is_none) {
                    return Some(format!(
                        "branch {i} of the writer's union matches no reader schema"
                    ));
                }
                stack.extend(b.iter().flatten().copied());
            }
            Node::Enum(map) if through_unions => {
                if let Some(i) = map.iter().position(Option::is_none) {
                    return Some(format!(
                        "symbol {i} of the writer's enum is not in the reader's enum, which has no default"
                    ));
                }
            }
            _ => {}
        }
    }
    None
}

/// Checks that every value written with `writer` can be read as a value of
/// `reader` (§ Schema Resolution): [`Resolution::new`] succeeds, and no
/// writer union branch or enum symbol is left without a match. This is the
/// "can the reader read all the writer's data" (backward / forward)
/// compatibility check of schema registries.
///
/// # Cost
///
/// As [`Resolution::new`], plus a walk of the plan.
pub fn check_compatibility(
    writer: &Schema,
    reader: &Schema,
    options: &ResolveOptions,
) -> Result<(), SchemaError> {
    let r = Resolution::new(writer, reader, options)?;
    match first_failure(&r.nodes, true) {
        Some(message) => Err(SchemaError::Incompatible {
            path: "/".into(),
            message,
        }),
        None => Ok(()),
    }
}
