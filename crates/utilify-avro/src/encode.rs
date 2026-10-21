//! Binary encoding (Avro 1.12 specification, "Binary Encoding") and
//! single-object encoding.
//!
//! The encoder walks the value with an explicit stack (no recursion per
//! nesting level) and checks it against the schema as it goes.

use crate::datum::Datum;
use crate::decode::DEFAULT_MAX_DEPTH;
use crate::error::Error;
use crate::prelude::*;
use crate::schema::{Schema, Type, TypeId};

/// Encoding options. [`EncodeOptions::SPEC`] (the default) writes each array
/// and map as one block with a positive count, the most common form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    pub(crate) max_depth: usize,
    pub(crate) max_output_len: usize,
    pub(crate) block_items: usize,
    pub(crate) block_sizes: bool,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions::SPEC
    }
}

impl EncodeOptions {
    /// One block per array and map, positive counts; nesting up to
    /// [`DEFAULT_MAX_DEPTH`].
    pub const SPEC: EncodeOptions = EncodeOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        max_output_len: DEFAULT_MAX_ENCODED_LEN,
        block_items: 0,
        block_sizes: false,
    };

    /// Maximum value nesting depth (records, arrays, maps and unions each
    /// count one level; default [`DEFAULT_MAX_DEPTH`]). The encoder does
    /// not recurse, so this only keeps encoding symmetric with decoding:
    /// a value nested deeper than a reader allows is refused when written.
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Limit on the bytes one call encodes (default
    /// [`DEFAULT_MAX_ENCODED_LEN`], 1 GiB): payloads are measured before
    /// they are copied, and going over is [`Error::OutputLimitExceeded`]
    /// (the output is then left as it was).
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn max_output_len(mut self, bytes: usize) -> Self {
        self.max_output_len = bytes;
        self
    }

    /// Items per array or map block (§ Arrays: "a series of blocks"); 0,
    /// the default, writes one block per array or map.
    ///
    /// Cost: O(1).
    #[must_use]
    pub const fn block_items(mut self, n: usize) -> Self {
        self.block_items = n;
        self
    }

    /// Write each array and map block as a negative count followed by the
    /// block's size in bytes (§ Arrays: "the count is followed by a long
    /// block size"), so readers can skip blocks without decoding them.
    ///
    /// Cost: O(1). Encoding cost: the value is walked twice (counted twice
    /// against an async writer's per-poll work), first to
    /// measure every block (payloads are measured, not copied), then to
    /// write it with each block's size known in advance, so nothing is
    /// shifted: linear in the value and its output, and the output is the
    /// same as writing each block and inserting its size afterwards.
    /// Memory: the first pass keeps one `u64` per non-empty block until
    /// the value is written (500,000 blocks: 4 MiB), within the output
    /// limit, since every non-empty block holds at least one byte.
    #[must_use]
    pub const fn block_sizes(mut self, yes: bool) -> Self {
        self.block_sizes = yes;
        self
    }
}

/// The default limit on the output of one encoding call
/// ([`EncodeOptions::max_output_len`]): 1 GiB.
pub const DEFAULT_MAX_ENCODED_LEN: usize = 1 << 30;

/// The length of the zig-zag varint of `n`.
pub(crate) fn long_len(n: i64) -> usize {
    let u = ((n << 1) ^ (n >> 63)) as u64;
    (64 - u.leading_zeros() as usize).div_ceil(7).max(1)
}

/// Appends the zig-zag varint of `n` (§ Binary Encoding, `int` and `long`).
pub(crate) fn put_long(out: &mut Vec<u8>, n: i64) {
    let mut u = ((n << 1) ^ (n >> 63)) as u64;
    while u >= 0x80 {
        out.push((u as u8) | 0x80);
        u >>= 7;
    }
    out.push(u as u8);
}

pub(crate) fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_long(out, b.len() as i64);
    out.extend_from_slice(b);
}

enum Frame<'a> {
    Record {
        /// The record's type (its fields are looked up in the schema, so a
        /// job borrows only the value).
        rec: TypeId,
        values: &'a [Datum],
        next: usize,
    },
    Array {
        items: TypeId,
        values: &'a [Datum],
        next: usize,
        block: Block,
    },
    Map {
        values: TypeId,
        entries: &'a [(String, Datum)],
        next: usize,
        block: Block,
    },
    Union(u32),
}

/// An array or map block being written.
#[derive(Clone, Copy)]
struct Block {
    /// Where the block's items start (when measuring: the logical offset
    /// from the value's start).
    start: usize,
    /// Items in the current block.
    count: usize,
    /// The block's index among the value's sized blocks, in order of
    /// opening.
    idx: usize,
}

/// Sized blocks (`EncodeOptions::block_sizes`): a first pass measures each
/// block's byte size without keeping the output, then the second writes
/// `-count, size` before each block directly.
#[derive(Default)]
struct Sizing {
    started: bool,
    measuring: bool,
    /// Block sizes, in order of opening.
    sizes: Vec<u64>,
    /// The next block to write (second pass).
    seq: usize,
    /// Bytes measured but not kept (first pass).
    discarded: usize,
}

/// Counts `n` logical work units against `max`.
fn count_units(units: &mut u64, max: u64, n: u64) -> Result<(), Error> {
    *units = units.saturating_add(n);
    if *units > max {
        return Err(Error::LimitExceeded {
            offset: 0,
            block: None,
            message: format!("the value takes more than {max} units of work"),
        });
    }
    Ok(())
}

struct Encoder<'s, 'o> {
    schema: &'s Schema,
    opts: &'o EncodeOptions,
    /// Where this call's output starts in `out`.
    start: usize,
    /// Values a decoder would count as decoded from no bytes, at most
    /// (`max_zero_size_items` of the reader the output is for).
    zero_left: u64,
}

/// One value being encoded, resumably (it borrows the value).
pub(crate) struct EncodeJob<'a> {
    stack: Vec<Frame<'a>>,
    next: Option<(TypeId, &'a Datum)>,
    /// Values counted as decoded from no bytes so far.
    pub(crate) zero_used: u64,
    /// A long payload being copied in pieces: the bytes left.
    payload: Option<&'a [u8]>,
    root: (TypeId, &'a Datum),
    sizing: Sizing,
    /// Logical work units (as the decoder counts them) and their limit.
    pub(crate) units: u64,
    pub(crate) max_units: u64,
}

impl<'a> EncodeJob<'a> {
    pub(crate) fn new(ty: TypeId, datum: &'a Datum) -> EncodeJob<'a> {
        EncodeJob {
            stack: Vec::new(),
            next: Some((ty, datum)),
            zero_used: 0,
            payload: None,
            root: (ty, datum),
            sizing: Sizing::default(),
            units: 0,
            max_units: u64::MAX,
        }
    }
}

impl Encoder<'_, '_> {
    /// Fails unless `n` more bytes fit within the output limit
    /// (`discarded`: bytes measured but not kept).
    fn room(&self, out: &[u8], discarded: usize, n: usize) -> Result<(), Error> {
        let used = out.len() - self.start + discarded;
        match used.checked_add(n) {
            Some(t) if t <= self.opts.max_output_len => Ok(()),
            _ => Err(Error::OutputLimitExceeded {
                limit: self.opts.max_output_len,
            }),
        }
    }

    /// The path of the value being encoded, from the stack.
    fn path(&self, stack: &[Frame<'_>]) -> String {
        let mut p = String::new();
        for f in stack {
            match f {
                Frame::Record { rec, next, .. } => {
                    let fields = match self.schema.get(*rec) {
                        Type::Record(r) => r.fields.as_slice(),
                        _ => &[],
                    };
                    if let Some(fl) = next.checked_sub(1).and_then(|i| fields.get(i)) {
                        p.push('/');
                        p.push_str(&crate::error::truncated(fl.name.chars()));
                    }
                }
                Frame::Array { next, .. } => p.push_str(&format!("/{}", next.saturating_sub(1))),
                Frame::Map { entries, next, .. } => {
                    if let Some((k, _)) = next.checked_sub(1).and_then(|i| entries.get(i)) {
                        p.push('/');
                        p.push_str(&crate::error::truncated(k.chars()));
                    }
                }
                Frame::Union(i) => p.push_str(&format!("/<branch {i}>")),
            }
        }
        p
    }

    fn mismatch(&self, stack: &[Frame<'_>], t: &Type, d: &Datum) -> Error {
        Error::mismatch(
            &self.path(stack),
            format!(
                "expected a value of type {}, found {}",
                t.type_name(),
                datum_kind(d)
            ),
        )
    }

    /// Starts a block of up to `left` items; writes the count now unless
    /// blocks are sized (then it is written when the block ends).
    fn open_block(&self, out: &mut Vec<u8>, sz: &mut Sizing, left: usize) -> Result<Block, Error> {
        let n = self.block_len(left);
        // An empty array or map is the end marker alone.
        if !self.opts.block_sizes || n == 0 {
            self.room(out, sz.discarded, long_len(n as i64))?;
            put_long(out, n as i64);
            return Ok(Block {
                start: out.len(),
                count: n,
                idx: usize::MAX,
            });
        }
        if sz.measuring {
            sz.sizes.push(0);
            return Ok(Block {
                start: out.len() - self.start + sz.discarded,
                count: n,
                idx: sz.sizes.len() - 1,
            });
        }
        let idx = sz.seq;
        sz.seq += 1;
        let size = sz.sizes.get(idx).copied().unwrap_or(0);
        self.room(out, 0, long_len(-(n as i64)) + long_len(size as i64))?;
        put_long(out, -(n as i64));
        put_long(out, size as i64);
        Ok(Block {
            start: out.len(),
            count: n,
            idx,
        })
    }

    fn block_len(&self, left: usize) -> usize {
        match self.opts.block_items {
            0 => left,
            b => left.min(b),
        }
    }

    /// Ends a block: when measuring sized blocks, records its size and
    /// counts the `-count, size` header the second pass writes before it.
    fn close_block(&self, out: &[u8], sz: &mut Sizing, b: Block) -> Result<(), Error> {
        if self.opts.block_sizes && b.count > 0 && sz.measuring {
            let size = out.len() - self.start + sz.discarded - b.start;
            if let Some(s) = sz.sizes.get_mut(b.idx) {
                *s = size as u64;
            }
            let head = long_len(-(b.count as i64)) + long_len(size as i64);
            self.room(out, sz.discarded, head)?;
            sz.discarded += head;
        }
        Ok(())
    }

    /// Counts values a decoder decodes from no bytes, as it does.
    fn charge(&self, job_used: &mut u64, n: u64) -> Result<(), Error> {
        *job_used = job_used.saturating_add(n);
        if *job_used > self.zero_left {
            return Err(Error::LimitExceeded {
                offset: 0,
                block: None,
                message: "too many values encoded in zero bytes".into(),
            });
        }
        Ok(())
    }

    /// Encodes (part of) the value of `job`, spending `work`: one unit per
    /// value, plus one per 64 bytes written. `Ok(false)`: the work ran
    /// out; `job` holds the progress (and `out` the bytes so far).
    fn step<'a>(
        &self,
        out: &mut Vec<u8>,
        job: &mut EncodeJob<'a>,
        work: &mut u64,
    ) -> Result<bool, Error> {
        let schema = self.schema;
        let stack = &mut job.stack;
        let next = &mut job.next;
        let used = &mut job.zero_used;
        let payload = &mut job.payload;
        let sz = &mut job.sizing;
        let units = &mut job.units;
        let max_units = job.max_units;
        let root = job.root;
        if !sz.started {
            sz.started = true;
            sz.measuring = self.opts.block_sizes;
        }
        let mut last = out.len();
        'outer: loop {
            let cost = 1 + ((out.len() - last) / 64) as u64;
            if sz.measuring {
                // Measured, not kept.
                sz.discarded += out.len() - self.start;
                out.truncate(self.start);
            }
            last = out.len();
            if *work < cost {
                *work = 0;
                return Ok(false);
            }
            *work -= cost;
            if sz.measuring {
                if let Some(rest) = payload.take() {
                    sz.discarded += rest.len();
                }
            }
            // A long payload: the next piece (its room was checked whole).
            if let Some(rest) = payload {
                let n = rest.len().min(crate::decode::PAYLOAD_STEP);
                out.extend_from_slice(&rest[..n]);
                *rest = &rest[n..];
                if !rest.is_empty() {
                    continue;
                }
                *payload = None;
            }
            if let Some((ty, d)) = next.take() {
                let t = schema.get(ty);
                // Logical units, as the decoder counts them.
                count_units(units, max_units, 1)?;
                if matches!(t, Type::String | Type::Bytes | Type::Fixed(_)) {
                    *work = work.saturating_sub(crate::decode::WORK_ALLOC);
                    count_units(units, max_units, crate::decode::WORK_ALLOC)?;
                }
                let frame = match (t, d) {
                    (Type::Null, Datum::Null) => None,
                    (Type::Boolean, Datum::Boolean(b)) => {
                        self.room(out, sz.discarded, 1)?;
                        out.push(u8::from(*b));
                        None
                    }
                    (Type::Int, Datum::Int(n)) => {
                        self.room(out, sz.discarded, long_len((*n).into()))?;
                        put_long(out, i64::from(*n));
                        None
                    }
                    (Type::Long, Datum::Long(n)) => {
                        self.room(out, sz.discarded, long_len(*n))?;
                        put_long(out, *n);
                        None
                    }
                    (Type::Float, Datum::Float(f)) => {
                        self.room(out, sz.discarded, 4)?;
                        out.extend_from_slice(&f.to_le_bytes());
                        None
                    }
                    (Type::Double, Datum::Double(f)) => {
                        self.room(out, sz.discarded, 8)?;
                        out.extend_from_slice(&f.to_le_bytes());
                        None
                    }
                    (Type::Bytes, Datum::Bytes(b)) => {
                        self.room(out, sz.discarded, long_len(b.len() as i64) + b.len())?;
                        put_long(out, b.len() as i64);
                        *payload = Some(b);
                        continue;
                    }
                    (Type::String, Datum::String(s)) => {
                        self.room(out, sz.discarded, long_len(s.len() as i64) + s.len())?;
                        put_long(out, s.len() as i64);
                        *payload = Some(s.as_bytes());
                        continue;
                    }
                    (Type::Fixed(f), Datum::Fixed(b)) => {
                        if b.len() != f.size {
                            return Err(Error::mismatch(
                                &self.path(stack),
                                format!("fixed value of {} bytes, expected {}", b.len(), f.size),
                            ));
                        }
                        self.room(out, sz.discarded, b.len())?;
                        *payload = Some(b);
                        continue;
                    }
                    (Type::Enum(e), Datum::Enum(i)) => {
                        if *i as usize >= e.symbols.len() {
                            return Err(Error::mismatch(
                                &self.path(stack),
                                format!("enum index {i} out of range"),
                            ));
                        }
                        self.room(out, sz.discarded, long_len((*i).into()))?;
                        put_long(out, i64::from(*i));
                        None
                    }
                    (Type::Record(r), Datum::Record(v)) => {
                        if v.len() != r.fields.len() {
                            return Err(Error::mismatch(
                                &self.path(stack),
                                format!(
                                    "record value with {} fields, expected {}",
                                    v.len(),
                                    r.fields.len()
                                ),
                            ));
                        }
                        // A record's parts that encode in no bytes are counted
                        // as the decoder counts them (prepaid by an enclosing
                        // record when the record itself encodes in none).
                        let prepaid = schema.min_size(ty) == 0
                            && matches!(stack.last(), Some(Frame::Record { .. }));
                        if !r.fields.is_empty() && !prepaid {
                            self.charge(used, schema.zero_size_part(ty))?;
                        }
                        Some(Frame::Record {
                            rec: ty,
                            values: v,
                            next: 0,
                        })
                    }
                    (Type::Array(items), Datum::Array(v)) => {
                        // Each zero-size item counts once here, as the
                        // decoder counts a block; a record item's own
                        // zero-size parts are charged when it is entered.
                        if schema.min_size(*items) == 0 {
                            self.charge(used, v.len() as u64)?;
                        }
                        let block = self.open_block(out, sz, v.len())?;
                        Some(Frame::Array {
                            items: *items,
                            values: v,
                            next: 0,
                            block,
                        })
                    }
                    (Type::Map(values), Datum::Map(v)) => {
                        let block = self.open_block(out, sz, v.len())?;
                        Some(Frame::Map {
                            values: *values,
                            entries: v,
                            next: 0,
                            block,
                        })
                    }
                    (Type::Union(branches), Datum::Union(i, inner)) => {
                        let Some(&b) = branches.get(*i as usize) else {
                            return Err(Error::mismatch(
                                &self.path(stack),
                                format!("union branch {i} out of range"),
                            ));
                        };
                        self.room(out, sz.discarded, long_len((*i).into()))?;
                        put_long(out, i64::from(*i));
                        *next = Some((b, inner));
                        Some(Frame::Union(*i))
                    }
                    _ => return Err(self.mismatch(stack, t, d)),
                };
                if let Some(f) = frame {
                    // Composites cost more than scalars, as when decoding.
                    *work = work.saturating_sub(crate::decode::COMPOSITE_EXTRA);
                    count_units(units, max_units, crate::decode::COMPOSITE_EXTRA)?;
                    if stack.len() >= self.opts.max_depth {
                        return Err(Error::DepthLimitExceeded {
                            offset: out.len(),
                            block: None,
                        });
                    }
                    stack.push(f);
                }
                if next.is_some() {
                    continue;
                }
            }
            // The next child of the top frame.
            loop {
                let Some(top) = stack.last_mut() else {
                    if sz.measuring {
                        // Measured: now write it, every block's size known.
                        sz.measuring = false;
                        sz.discarded = 0;
                        out.truncate(self.start);
                        last = out.len();
                        *used = 0;
                        *units = 0;
                        *next = Some(root);
                        continue 'outer;
                    }
                    return Ok(true);
                };
                match top {
                    Frame::Record {
                        rec,
                        values,
                        next: i,
                    } => match (
                        match schema.get(*rec) {
                            Type::Record(r) => r.fields.get(*i),
                            _ => None,
                        },
                        values.get(*i),
                    ) {
                        (Some(f), Some(v)) => {
                            *i += 1;
                            *next = Some((f.ty, v));
                            break;
                        }
                        _ => {
                            stack.pop();
                        }
                    },
                    Frame::Array {
                        items,
                        values,
                        next: i,
                        block,
                    } => {
                        let item = *items;
                        if let Some(v) = values.get(*i) {
                            if block_full(block, *i, self.opts.block_items) {
                                let b = *block;
                                let left = values.len() - *i;
                                self.close_block(out, sz, b)?;
                                *block = self.open_block(out, sz, left)?;
                            }
                            *i += 1;
                            *next = Some((item, v));
                            break;
                        }
                        let (b, empty) = (*block, values.is_empty());
                        stack.pop();
                        if !empty {
                            self.close_block(out, sz, b)?;
                            self.room(out, sz.discarded, 1)?;
                            put_long(out, 0);
                        }
                    }
                    Frame::Map {
                        values,
                        entries,
                        next: i,
                        block,
                    } => {
                        let vt = *values;
                        if let Some((k, v)) = entries.get(*i) {
                            if block_full(block, *i, self.opts.block_items) {
                                let b = *block;
                                let left = entries.len() - *i;
                                self.close_block(out, sz, b)?;
                                *block = self.open_block(out, sz, left)?;
                            }
                            *i += 1;
                            *work = work.saturating_sub(crate::decode::WORK_ALLOC);
                            count_units(units, max_units, crate::decode::WORK_ALLOC)?;
                            self.room(out, sz.discarded, long_len(k.len() as i64) + k.len())?;
                            put_long(out, k.len() as i64);
                            // The key's bytes go through the payload path
                            // (pieces; measured without copying), then the
                            // value.
                            *payload = Some(k.as_bytes());
                            *next = Some((vt, v));
                            break;
                        }
                        let (b, empty) = (*block, entries.is_empty());
                        stack.pop();
                        if !empty {
                            self.close_block(out, sz, b)?;
                            self.room(out, sz.discarded, 1)?;
                            put_long(out, 0);
                        }
                    }
                    Frame::Union(_) => {
                        stack.pop();
                    }
                }
            }
        }
    }
}

/// Whether item `i` starts a new block: the current block holds
/// `block.count` items, and blocks hold `per` items (0: one block).
fn block_full(_block: &Block, i: usize, per: usize) -> bool {
    per > 0 && i > 0 && i % per == 0
}

/// A short description of a datum's kind, for messages.
pub(crate) fn datum_kind(d: &Datum) -> &'static str {
    match d {
        Datum::Null => "null",
        Datum::Boolean(_) => "a boolean",
        Datum::Int(_) => "an int",
        Datum::Long(_) => "a long",
        Datum::Float(_) => "a float",
        Datum::Double(_) => "a double",
        Datum::Bytes(_) => "bytes",
        Datum::String(_) => "a string",
        Datum::Fixed(_) => "a fixed",
        Datum::Enum(_) => "an enum",
        Datum::Array(_) => "an array",
        Datum::Map(_) => "a map",
        Datum::Record(_) => "a record",
        Datum::Union(..) => "a union value",
    }
}

/// Encodes `datum` as a value of `schema`'s root type (§ Binary Encoding).
///
/// The datum must match the schema exactly: each [`Datum`] variant is
/// the one its type decodes to (`Int` for `int`, `Long` for `long`, …),
/// records have one value per field, `fixed` values have the declared
/// size, enum and union indexes are in range; otherwise
/// [`Error::Mismatch`] says where.
///
/// ```
/// use utilify_avro::{encode_datum, Datum, EncodeOptions, Schema};
///
/// // § Binary Encoding, Records: {"a": 27, "b": "foo"} is 36 06 66 6f 6f.
/// let schema = Schema::parse(r#"{"type":"record","name":"test","fields":[
///     {"name":"a","type":"long"},{"name":"b","type":"string"}]}"#)?;
/// let d = Datum::Record(vec![Datum::Long(27), Datum::String("foo".into())]);
/// assert_eq!(encode_datum(&schema, &d, &EncodeOptions::SPEC)?, [0x36, 0x06, 0x66, 0x6f, 0x6f]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Cost
///
/// Time and output linear in the datum (at most 10 bytes per node plus
/// its payload; [`EncodeOptions::block_sizes`] adds a shift per block).
/// No recursion; memory besides the output is one frame per nesting level.
pub fn encode_datum(
    schema: &Schema,
    datum: &Datum,
    options: &EncodeOptions,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    encode_datum_into(&mut out, schema, schema.root(), datum, options)?;
    Ok(out)
}

/// Appends the encoding of `datum` as a value of type `ty` to `out`; on
/// error `out` is left as it was.
///
/// # Cost
///
/// As [`encode_datum`].
pub fn encode_datum_into(
    out: &mut Vec<u8>,
    schema: &Schema,
    ty: TypeId,
    datum: &Datum,
    options: &EncodeOptions,
) -> Result<(), Error> {
    encode_counted(out, schema, ty, datum, options, u64::MAX).map(|_| ())
}

/// [`encode_datum_into`] counting the values a decoder decodes from no
/// bytes (at most `zero_left`, else [`Error::LimitExceeded`]); returns the
/// count.
pub(crate) fn encode_counted(
    out: &mut Vec<u8>,
    schema: &Schema,
    ty: TypeId,
    datum: &Datum,
    options: &EncodeOptions,
    zero_left: u64,
) -> Result<u64, Error> {
    let start = out.len();
    let mut job = EncodeJob::new(ty, datum);
    let mut work = u64::MAX;
    let r = encode_step(out, schema, &mut job, options, start, zero_left, &mut work);
    match r {
        Ok(_) => Ok(job.zero_used),
        Err(e) => {
            out.truncate(start);
            Err(e)
        }
    }
}

/// Encodes (part of) `job` into `out` (whose bytes from `start` are this
/// value's), spending `work`. `Ok(true)` when the value is complete. On
/// error the caller truncates `out` to `start`.
pub(crate) fn encode_step(
    out: &mut Vec<u8>,
    schema: &Schema,
    job: &mut EncodeJob<'_>,
    options: &EncodeOptions,
    start: usize,
    zero_left: u64,
    work: &mut u64,
) -> Result<bool, Error> {
    let e = Encoder {
        schema,
        opts: options,
        start,
        zero_left,
    };
    e.step(out, job, work)
}

/// The single-object marker (§ Single-object encoding): `C3 01`.
pub const SINGLE_OBJECT_MARKER: [u8; 2] = [0xC3, 0x01];

/// Encodes `datum` in the single-object encoding (§ Single-object
/// encoding): the marker `C3 01`, the schema's CRC-64-AVRO fingerprint
/// (8 bytes, little-endian), then the binary value.
///
/// # Cost
///
/// As [`encode_datum`], plus the schema's fingerprint (streamed; cached
/// with `std`; a schema whose canonical form exceeds its limit gives
/// [`Error::Schema`]).
pub fn encode_single_object(
    schema: &Schema,
    datum: &Datum,
    options: &EncodeOptions,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    encode_single_object_into(&mut out, schema, datum, options)?;
    Ok(out)
}

/// Appends the single-object encoding of `datum` to `out`; on error `out`
/// is left exactly as it was (contents and capacity).
///
/// # Cost
///
/// As [`encode_single_object`].
pub fn encode_single_object_into(
    out: &mut Vec<u8>,
    schema: &Schema,
    datum: &Datum,
    options: &EncodeOptions,
) -> Result<(), Error> {
    let fp = schema.fingerprint64().map_err(Error::Schema)?;
    // The value is encoded (and so validated) into a local buffer, which
    // grows with validated output only; `out` grows once, by exactly the
    // message, and is untouched on error.
    let mut body = Vec::new();
    encode_datum_into(&mut body, schema, schema.root(), datum, options)?;
    out.reserve(body.len() + 10);
    out.extend_from_slice(&SINGLE_OBJECT_MARKER);
    out.extend_from_slice(&fp.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn varints() {
        for (n, b) in [
            (0i64, &[0x00][..]),
            (-1, &[0x01]),
            (1, &[0x02]),
            (-2, &[0x03]),
            (2, &[0x04]),
            (-64, &[0x7f]),
            (64, &[0x80, 0x01]),
            (
                i64::MAX,
                &[0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
            ),
            (
                i64::MIN,
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
            ),
        ] {
            let mut out = Vec::new();
            put_long(&mut out, n);
            assert_eq!(out, b, "{n}");
        }
    }

    #[test]
    fn blocks() {
        let s = Schema::parse(r#"{"type":"array","items":"long"}"#).unwrap();
        let d = Datum::Array((1..=5).map(Datum::Long).collect());
        let one = encode_datum(&s, &d, &EncodeOptions::SPEC).unwrap();
        assert_eq!(one, [10, 2, 4, 6, 8, 10, 0]);
        let two = encode_datum(&s, &d, &EncodeOptions::SPEC.block_items(2)).unwrap();
        assert_eq!(two, [4, 2, 4, 4, 6, 8, 2, 10, 0]);
        let sized = encode_datum(
            &s,
            &d,
            &EncodeOptions::SPEC.block_items(3).block_sizes(true),
        )
        .unwrap();
        assert_eq!(sized, [5, 6, 2, 4, 6, 3, 4, 8, 10, 0]);
        for o in [EncodeOptions::SPEC, EncodeOptions::SPEC.block_sizes(true)] {
            let empty = encode_datum(&s, &Datum::Array(vec![]), &o).unwrap();
            assert_eq!(empty, [0]);
        }
    }
}
