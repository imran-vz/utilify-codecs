//! Binary decoding (Avro 1.12 specification, "Binary Encoding").
//!
//! The decoder is an explicit state machine: nesting is tracked on a heap
//! stack, never on the call stack.

use crate::datum::Datum;
use crate::error::Error;
use crate::prelude::*;
use crate::schema::{Schema, SchemaOptions, Type, TypeId};

/// The default limit on a codec decoder's memory
/// ([`DecodeOptions::max_codec_memory`]): 128 MiB, enough for every
/// `xz` preset and `zstandard` level written with default settings.
pub const DEFAULT_MAX_CODEC_MEMORY: u64 = 128 << 20;

/// The default limit on value nesting (records, arrays, maps and unions each
/// count one level).
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// Decoding options. [`DecodeOptions::SPEC`] (the default) is strict: input
/// the specification does not allow is an error. Three switches relax that
/// for salvaging damaged data, and three limits bound the work done on
/// hostile input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOptions {
    pub(crate) schema: SchemaOptions,
    pub(crate) max_depth: usize,
    pub(crate) max_zero_size_items: u64,
    pub(crate) max_block_size: usize,
    pub(crate) max_metadata_entries: usize,
    pub(crate) max_total_size: usize,
    pub(crate) max_header_size: usize,
    pub(crate) max_async_header_size: usize,
    pub(crate) max_compressed_block_size: usize,
    pub(crate) max_codec_memory: u64,
    pub(crate) lossy_utf8: bool,
    pub(crate) check_block_sizes: bool,
    pub(crate) allow_truncated: bool,
}

/// The default [`DecodeOptions::max_async_header_size`]: 256 KiB.
pub const DEFAULT_MAX_ASYNC_HEADER_SIZE: usize = 256 << 10;

impl Default for DecodeOptions {
    fn default() -> Self {
        DecodeOptions::SPEC
    }
}

impl DecodeOptions {
    /// Strict decoding per the specification, with the default limits.
    pub const SPEC: DecodeOptions = DecodeOptions {
        schema: SchemaOptions::SPEC,
        max_depth: DEFAULT_MAX_DEPTH,
        max_zero_size_items: 1 << 20,
        max_block_size: 1 << 28,
        max_metadata_entries: 1 << 16,
        max_total_size: 1 << 30,
        max_header_size: 64 << 20,
        max_async_header_size: DEFAULT_MAX_ASYNC_HEADER_SIZE,
        max_compressed_block_size: 1 << 28,
        max_codec_memory: DEFAULT_MAX_CODEC_MEMORY,
        lossy_utf8: false,
        check_block_sizes: true,
        allow_truncated: false,
    };

    /// Options for parsing the container's embedded schema.
    ///
    /// Cost: O(1).
    pub const fn schema_options(mut self, options: SchemaOptions) -> Self {
        self.schema = options;
        self
    }

    /// Maximum value nesting depth (default [`DEFAULT_MAX_DEPTH`]).
    ///
    /// Cost: O(1).
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Maximum total number of values decoded without consuming input
    /// (default 2^20), which could otherwise make a few input bytes produce
    /// unbounded output. Counted against it:
    ///
    /// - each array item and container record of a type that encodes in
    ///   zero bytes (such as `null` or an empty record): one;
    /// - each record decoded: the values of its fields whose types encode
    ///   in zero bytes, and everything inside them (shared named types can
    ///   make that exponential in the schema size);
    /// - a record that encodes in zero bytes and is not itself a record
    ///   field (a union branch, map value, array item or the root): all its
    ///   values but itself.
    ///
    /// Map entries are never counted: their keys take input. Together this
    /// bounds the number of [`Datum`] nodes one decode produces (one value,
    /// or all records of a container): at most
    /// `(d + 2) × n + max_zero_size_items + 1`, where `d ≤ max_depth` is the
    /// nesting depth and `n` the number of bytes presented to the value
    /// decoder — the input for [`decode_datum`], the block data *after
    /// decompression* for containers (itself bounded by
    /// [`DecodeOptions::max_total_size`]). Every other node takes at least
    /// one of those bytes, which it shares with at most `d` enclosing nodes,
    /// or hangs off a union index or map key. This counts nodes, not
    /// memory (a node also owns its string or byte payload, at most `n`
    /// bytes in all, `3n` with `lossy_utf8`) nor the size of JSON renderings (see
    /// [`JsonOptions::max_output_len`](crate::JsonOptions::max_output_len)).
    ///
    /// Cost: O(1).
    pub const fn max_zero_size_items(mut self, n: u64) -> Self {
        self.max_zero_size_items = n;
        self
    }

    /// Maximum decompressed size of one container block (default 256 MiB);
    /// for the `null` codec, the size of the block data itself.
    ///
    /// Cost: O(1).
    pub const fn max_block_size(mut self, bytes: usize) -> Self {
        self.max_block_size = bytes;
        self
    }

    /// Maximum total size of a container's block data as presented to the
    /// decoder, after decompression, summed over all blocks (default
    /// 1 GiB). Bounds the records of one container together with
    /// [`DecodeOptions::max_zero_size_items`].
    ///
    /// Cost: O(1).
    pub const fn max_total_size(mut self, bytes: usize) -> Self {
        self.max_total_size = bytes;
        self
    }

    /// Maximum size in bytes of a container header (magic, metadata and
    /// sync marker; default 64 MiB). Streaming readers buffer the header
    /// before parsing it, so this bounds that buffer; slice readers apply
    /// it too, so every reader accepts the same files.
    ///
    /// Cost: O(1).
    pub const fn max_header_size(mut self, bytes: usize) -> Self {
        self.max_header_size = bytes;
        self
    }

    /// Maximum size in bytes of a container header read by an async reader
    /// (`tokio` and `futures-io` `ContainerReader::new`; default 256 KiB,
    /// [`DEFAULT_MAX_ASYNC_HEADER_SIZE`]). Async readers apply the smaller of
    /// this and [`max_header_size`](Self::max_header_size).
    ///
    /// The header's schema is parsed and validated (defaults included) in
    /// one step, inside one poll. Its size bounds the parsing and the
    /// default-check budget ([`SchemaOptions::max_default_checks`](crate::SchemaOptions::max_default_checks),
    /// 2^19 units by default) bounds default validation however often a
    /// default is retried against union branches. Measured in an optimised
    /// build (Apple M-series), the costliest 256 KiB headers take about 8 ms
    /// in that poll (deeply nested JSON attributes 7.4–7.7 ms; a default
    /// retried against 1,000 union branches until the budget runs out
    /// 7.7–7.9 ms; large map defaults about 4 ms); a fresh process can be
    /// slower by a few milliseconds. Raising this limit raises the worst
    /// poll of reader setup in proportion (a 1 MiB header: up to about
    /// 30 ms); blocking and slice readers are not affected.
    ///
    /// Cost: O(1).
    pub const fn max_async_header_size(mut self, bytes: usize) -> Self {
        self.max_async_header_size = bytes;
        self
    }

    /// Maximum size in bytes of one container block's data as stored, before
    /// decompression (default 256 MiB). Streaming readers buffer a whole
    /// block before decoding it, so this bounds that buffer; slice readers
    /// apply it too. (For the `null` codec the stored data is the
    /// decompressed data, also limited by
    /// [`DecodeOptions::max_block_size`].)
    ///
    /// Cost: O(1).
    pub const fn max_compressed_block_size(mut self, bytes: usize) -> Self {
        self.max_compressed_block_size = bytes;
        self
    }

    /// Maximum memory a codec's decoder may use for one block (default
    /// [`DEFAULT_MAX_CODEC_MEMORY`], 128 MiB): passed to liblzma as its
    /// memory limit for `xz`, and as the largest window (`2^n` bytes, `n` =
    /// the limit's base-2 logarithm) a `zstandard` frame may use. A block
    /// needing more is [`Error::Codec`]. (`deflate` uses 32 KiB, `snappy`
    /// none, `bzip2` at most 3.6 MB.) Writers refuse levels whose output
    /// would need more.
    ///
    /// Cost: O(1).
    pub const fn max_codec_memory(mut self, bytes: u64) -> Self {
        self.max_codec_memory = bytes;
        self
    }

    /// Maximum number of metadata entries in a container header
    /// (default 2^16). Real files carry a handful (`avro.schema`,
    /// `avro.codec` and a few user keys).
    ///
    /// Cost: O(1).
    pub const fn max_metadata_entries(mut self, n: usize) -> Self {
        self.max_metadata_entries = n;
        self
    }

    /// Replace invalid UTF-8 in `string` values with U+FFFD instead of
    /// failing. The specification requires UTF-8 (§ Primitive Types); this
    /// is for reading data written by faulty writers.
    ///
    /// Cost: O(1).
    pub const fn lossy_utf8(mut self, yes: bool) -> Self {
        self.lossy_utf8 = yes;
        self
    }

    /// Check that array and map block byte sizes (§ Arrays, § Maps: the
    /// optional size after a negative count, also in the container header's
    /// metadata map), and container block data sizes (§ Object Container
    /// Files, including that a `deflate` stream ends exactly at the end of
    /// the block), match what was decoded (default on). When off, the sizes
    /// are read and ignored, as readers that never skip blocks do.
    ///
    /// Cost: O(1).
    pub const fn check_block_sizes(mut self, yes: bool) -> Self {
        self.check_block_sizes = yes;
        self
    }

    /// Treat a container that ends in the middle of a block as ending after
    /// the last complete block, instead of failing (see
    /// [`Container::truncated`](crate::Container::truncated)). A truncated
    /// header is still an error.
    ///
    /// Cost: O(1).
    pub const fn allow_truncated(mut self, yes: bool) -> Self {
        self.allow_truncated = yes;
        self
    }
}

/// A byte reader that knows its absolute offset and block index for errors.
pub(crate) struct Reader<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) base: usize,
    pub(crate) block: Option<usize>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8], base: usize, block: Option<usize>) -> Self {
        Reader {
            data,
            pos: 0,
            base,
            block,
        }
    }

    pub(crate) fn offset(&self) -> usize {
        self.base + self.pos
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub(crate) fn eof(&self) -> Error {
        Error::UnexpectedEof {
            offset: self.base + self.data.len(),
            block: self.block,
        }
    }

    pub(crate) fn invalid_at(&self, offset: usize, message: impl Into<String>) -> Error {
        Error::Invalid {
            offset,
            block: self.block,
            message: message.into(),
        }
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if self.remaining() < n {
            return Err(self.eof());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    /// The raw zig-zag varint as an unsigned 64-bit value (at most 10 bytes).
    pub(crate) fn varint(&mut self) -> Result<u64, Error> {
        let start = self.offset();
        let mut v: u64 = 0;
        let mut shift = 0u32;
        loop {
            let Some(&b) = self.data.get(self.pos) else {
                return Err(self.eof());
            };
            self.pos += 1;
            if shift == 63 && b > 1 {
                return Err(Error::VarintOverflow {
                    offset: start,
                    block: self.block,
                });
            }
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
            if shift > 63 {
                return Err(Error::VarintOverflow {
                    offset: start,
                    block: self.block,
                });
            }
        }
    }

    /// A `long` (zig-zag varint).
    pub(crate) fn long(&mut self) -> Result<i64, Error> {
        let u = self.varint()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    pub(crate) fn int(&mut self) -> Result<i32, Error> {
        let start = self.offset();
        let v = self.long()?;
        i32::try_from(v)
            .map_err(|_| self.invalid_at(start, format!("int value {v} is out of range")))
    }

    /// A non-negative length or count that must fit in `usize`.
    pub(crate) fn length(&mut self) -> Result<usize, Error> {
        let start = self.offset();
        let v = self.long()?;
        if v < 0 {
            return Err(self.invalid_at(start, format!("negative length {v}")));
        }
        let n = usize::try_from(v).map_err(|_| self.invalid_at(start, "length too large"))?;
        if n > self.remaining() {
            return Err(self.eof());
        }
        Ok(n)
    }
}

enum Frame {
    Record {
        ty: TypeId,
        values: Vec<Datum>,
    },
    Array {
        items: TypeId,
        values: Vec<Datum>,
        left: u64,
        block_end: Option<usize>,
    },
    Map {
        values_ty: TypeId,
        entries: Vec<(String, Datum)>,
        key: String,
        left: u64,
        block_end: Option<usize>,
    },
    Union(u32),
}

/// One value being decoded, resumably: the open records, arrays, maps and
/// unions (with their partly built values) and the type to decode next.
pub(crate) struct ValueState {
    stack: Vec<Frame>,
    want: TypeId,
    root: TypeId,
    /// A long `bytes`, `string` or `fixed` payload being copied in steps.
    payload: Option<Payload>,
}

/// Validates and appends one piece of a string's bytes (`chunk`: the
/// bytes carried from the previous piece followed by this piece) to `text`.
/// A character cut by the end of a piece that is not the `last` is kept in
/// `carry` for the next piece. With `lossy`, each invalid sequence becomes
/// U+FFFD exactly as [`String::from_utf8_lossy`] of the whole input would
/// render it, whatever the piece boundaries; otherwise `Err` gives the
/// offset in `chunk` of the first invalid byte. `Ok(true)` when something
/// was replaced.
///
/// Cost: O(`chunk.len()`) time; `text` grows by at most `3 * chunk.len()`.
pub(crate) fn utf8_piece(
    text: &mut String,
    carry: &mut Vec<u8>,
    chunk: &[u8],
    last: bool,
    lossy: bool,
) -> Result<bool, usize> {
    let mut rest = chunk;
    let mut replaced = false;
    loop {
        match core::str::from_utf8(rest) {
            Ok(t) => {
                text.push_str(t);
                return Ok(replaced);
            }
            Err(e) => {
                let ok = e.valid_up_to();
                text.push_str(core::str::from_utf8(&rest[..ok]).unwrap_or_default());
                match e.error_len() {
                    None if !last => {
                        *carry = rest[ok..].to_vec();
                        return Ok(replaced);
                    }
                    _ if !lossy => return Err(chunk.len() - rest.len() + ok),
                    None => {
                        text.push(char::REPLACEMENT_CHARACTER);
                        return Ok(true);
                    }
                    Some(k) => {
                        replaced = true;
                        text.push(char::REPLACEMENT_CHARACTER);
                        rest = &rest[ok + k..];
                    }
                }
            }
        }
    }
}

pub(crate) use crate::schema::{WORK_ALLOC, WORK_COMPOSITE as COMPOSITE_EXTRA};

/// Payloads longer than this are copied in steps of this size.
pub(crate) const PAYLOAD_STEP: usize = 64 << 10;

struct Payload {
    kind: PayloadKind,
    /// Bytes and fixed: the bytes so far.
    buf: Vec<u8>,
    /// Strings: the text so far, and the bytes of a character cut by the
    /// end of the last piece.
    text: String,
    carry: Vec<u8>,
    left: usize,
    /// The input offset of the next byte to validate (strings).
    at: usize,
}

#[derive(Clone, Copy)]
enum PayloadKind {
    Bytes,
    String,
    Fixed,
    /// A map key: when complete it becomes the key of the map frame on top
    /// of the stack (the value to decode next is already `want`).
    Key,
}

impl ValueState {
    pub(crate) fn new(root: TypeId) -> ValueState {
        ValueState {
            stack: Vec::new(),
            want: root,
            root,
            payload: None,
        }
    }

    /// Moves the partly built values into `trash` (O(1) per open level)
    /// and resets the state.
    pub(crate) fn discard(&mut self, trash: &mut crate::datum::Trash) {
        for f in self.stack.drain(..) {
            match f {
                Frame::Record { values, .. } | Frame::Array { values, .. } => {
                    trash.push_values(values.into_iter());
                }
                Frame::Map { entries, .. } => trash.push_entries(entries.into_iter()),
                Frame::Union(_) => {}
            }
        }
        self.want = self.root;
        self.payload = None;
    }
}

/// Decoder state shared across the values of one input (budgets).
pub(crate) struct Decoder<'s, 'o> {
    pub(crate) schema: &'s Schema,
    pub(crate) opts: &'o DecodeOptions,
    pub(crate) zero_size_items: u64,
    /// Logical work units of the values decoded (one per value, more for
    /// composites and allocating values; bytes are not counted), and their
    /// limit: the same count as the encoder's and the single-object
    /// scanner's, whatever the input's chunking.
    pub(crate) units: u64,
    pub(crate) max_units: u64,
}

impl<'s, 'o> Decoder<'s, 'o> {
    pub(crate) fn new(schema: &'s Schema, opts: &'o DecodeOptions) -> Self {
        Decoder {
            schema,
            opts,
            zero_size_items: 0,
            units: 0,
            max_units: u64::MAX,
        }
    }

    /// Counts `n` logical units (also spent from `work` when `spend`).
    fn units(&mut self, r: &Reader<'_>, work: &mut u64, n: u64, spend: bool) -> Result<(), Error> {
        if spend {
            *work = work.saturating_sub(n);
        }
        self.units = self.units.saturating_add(n);
        if self.units > self.max_units {
            return Err(Error::LimitExceeded {
                offset: r.offset(),
                block: r.block,
                message: format!("the value takes more than {} units of work", self.max_units),
            });
        }
        Ok(())
    }

    /// Checks a block count against the remaining input and the zero-size
    /// budget; `min` is the minimum encoded size of one item.
    pub(crate) fn check_count(
        &mut self,
        r: &Reader<'_>,
        min: u64,
        count: u64,
        at: usize,
    ) -> Result<(), Error> {
        if min == 0 {
            self.charge_zero_size(r, count, at)?;
        } else if count > (r.remaining() as u64) / min {
            return Err(r.eof());
        }
        Ok(())
    }

    /// Counts `n` values against the zero-size budget.
    pub(crate) fn charge_zero_size(
        &mut self,
        r: &Reader<'_>,
        n: u64,
        at: usize,
    ) -> Result<(), Error> {
        self.zero_size_items = self.zero_size_items.saturating_add(n);
        if self.zero_size_items > self.opts.max_zero_size_items {
            return Err(Error::LimitExceeded {
                offset: at,
                block: r.block,
                message: "too many values encoded in zero bytes".into(),
            });
        }
        Ok(())
    }

    /// A short string; lossy replacement is charged to `work` (one unit
    /// per 8 bytes of a string that needed it).
    fn string(&self, r: &mut Reader<'_>, work: &mut u64) -> Result<String, Error> {
        let n = r.length()?;
        let start = r.offset();
        let b = r.bytes(n)?;
        if self.opts.lossy_utf8 {
            return Ok(match String::from_utf8_lossy(b) {
                alloc::borrow::Cow::Borrowed(t) => t.to_owned(),
                alloc::borrow::Cow::Owned(t) => {
                    *work = work.saturating_sub((b.len() / 8) as u64);
                    t
                }
            });
        }
        match core::str::from_utf8(b) {
            Ok(s) => Ok(s.to_owned()),
            Err(e) => Err(r.invalid_at(start + e.valid_up_to(), "invalid UTF-8 in string")),
        }
    }

    /// Reads a block count (§ Arrays / Maps), handling negative counts.
    /// Returns the count and the end offset of the block when a byte size
    /// was given and sizes are checked.
    /// `min` is the minimum encoded size of one item (map entries include
    /// their key, so are never zero-size).
    pub(crate) fn block_header(
        &mut self,
        r: &mut Reader<'_>,
        min: u64,
    ) -> Result<(u64, Option<usize>), Error> {
        let at = r.offset();
        let c = r.long()?;
        let (count, end) = if c < 0 {
            let size_at = r.offset();
            let size = r.long()?;
            if size < 0 {
                return Err(r.invalid_at(size_at, format!("negative block size {size}")));
            }
            let end = (r.pos as u64).checked_add(size as u64);
            let end = match end {
                Some(e) if e <= r.data.len() as u64 => e as usize,
                _ if self.opts.check_block_sizes => return Err(r.eof()),
                _ => 0,
            };
            (
                c.unsigned_abs(),
                if self.opts.check_block_sizes {
                    Some(end)
                } else {
                    None
                },
            )
        } else {
            (c as u64, None)
        };
        if count > 0 {
            self.check_count(r, min, count, at)?;
        }
        Ok((count, end))
    }

    pub(crate) fn check_block_end(r: &Reader<'_>, end: Option<usize>) -> Result<(), Error> {
        match end {
            Some(e) if e != r.pos => Err(r.invalid_at(
                r.offset(),
                "array or map block size does not match its contents",
            )),
            _ => Ok(()),
        }
    }

    /// Decodes one value of type `root`.
    pub(crate) fn value(&mut self, r: &mut Reader<'_>, root: TypeId) -> Result<Datum, Error> {
        let mut st = ValueState::new(root);
        let mut work = u64::MAX;
        self.step(r, &mut st, &mut work)?.ok_or_else(internal_error)
    }

    /// Decodes (part of) the value of `st`, spending `work`: one unit per
    /// value, plus one per 64 bytes of input. `Ok(None)` when the work ran
    /// out first: `st` holds the progress (the reader's position is the
    /// caller's), and the next call continues.
    pub(crate) fn step(
        &mut self,
        r: &mut Reader<'_>,
        st: &mut ValueState,
        work: &mut u64,
    ) -> Result<Option<Datum>, Error> {
        let schema = self.schema;
        let stack = &mut st.stack;
        let payload = &mut st.payload;
        let mut want = st.want;
        let mut last = r.pos;
        loop {
            let cost = 1 + ((r.pos - last) / 64) as u64;
            last = r.pos;
            if *work < cost {
                *work = 0;
                st.want = want;
                return Ok(None);
            }
            *work -= cost;
            // A long payload: the next piece.
            if let Some(p) = payload {
                let n = p.left.min(PAYLOAD_STEP);
                let piece = r.bytes(n)?;
                p.left -= n;
                if matches!(p.kind, PayloadKind::String | PayloadKind::Key) {
                    // Validated and appended piece by piece; a character
                    // cut by the end of a piece waits for the next.
                    let mut chunk = core::mem::take(&mut p.carry);
                    chunk.extend_from_slice(piece);
                    let from = p.at - (chunk.len() - piece.len());
                    match utf8_piece(
                        &mut p.text,
                        &mut p.carry,
                        &chunk,
                        p.left == 0,
                        self.opts.lossy_utf8,
                    ) {
                        Ok(false) => {}
                        // Replacement costs more per byte than copying.
                        Ok(true) => *work = work.saturating_sub((chunk.len() / 8) as u64),
                        Err(i) => {
                            return Err(r.invalid_at(from + i, "invalid UTF-8 in string"));
                        }
                    }
                    p.at += n;
                } else {
                    p.buf.extend_from_slice(piece);
                }
                if p.left > 0 {
                    continue;
                }
            }
            // Decode `want`: either a complete value, or push a frame.
            let mut value = if let Some(p) = payload.take() {
                match p.kind {
                    PayloadKind::Bytes => Datum::Bytes(p.buf),
                    PayloadKind::Fixed => Datum::Fixed(p.buf),
                    PayloadKind::String => Datum::String(p.text),
                    PayloadKind::Key => {
                        if let Some(Frame::Map { key, .. }) = stack.last_mut() {
                            *key = p.text;
                        }
                        continue;
                    }
                }
            } else {
                // One unit per value (its work was spent above), more for
                // values that allocate.
                let alloc = matches!(
                    schema.get(want),
                    Type::String | Type::Bytes | Type::Fixed(_)
                );
                self.units(r, work, 1, false)?;
                if alloc {
                    self.units(r, work, WORK_ALLOC, true)?;
                }
                match schema.get(want) {
                    Type::Null => Datum::Null,
                    Type::Boolean => {
                        let at = r.offset();
                        let b = r.bytes(1)?[0];
                        match b {
                            0 => Datum::Boolean(false),
                            1 => Datum::Boolean(true),
                            _ => {
                                return Err(
                                    r.invalid_at(at, format!("invalid boolean byte {b:#04x}"))
                                );
                            }
                        }
                    }
                    Type::Int => Datum::Int(r.int()?),
                    Type::Long => Datum::Long(r.long()?),
                    Type::Float => {
                        let b = r.bytes(4)?;
                        Datum::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    }
                    Type::Double => {
                        let b = r.bytes(8)?;
                        let mut a = [0u8; 8];
                        a.copy_from_slice(b);
                        Datum::Double(f64::from_le_bytes(a))
                    }
                    Type::Bytes | Type::String | Type::Fixed(_)
                        if {
                            // A long payload is copied in pieces (the length is
                            // read first and checked against the input).
                            let mut peek = Reader::new(r.data, r.base, r.block);
                            peek.pos = r.pos;
                            let n = match schema.get(want) {
                                Type::Fixed(f) => Ok(f.size),
                                _ => peek.length(),
                            };
                            matches!(n, Ok(n) if n > PAYLOAD_STEP)
                        } =>
                    {
                        let (kind, n) = match schema.get(want) {
                            Type::Fixed(f) => {
                                if r.remaining() < f.size {
                                    return Err(r.eof());
                                }
                                (PayloadKind::Fixed, f.size)
                            }
                            Type::String => (PayloadKind::String, r.length()?),
                            _ => (PayloadKind::Bytes, r.length()?),
                        };
                        *payload = Some(Payload {
                            kind,
                            buf: Vec::new(),
                            text: String::new(),
                            carry: Vec::new(),
                            left: n,
                            at: r.offset(),
                        });
                        continue;
                    }
                    Type::Bytes => {
                        let n = r.length()?;
                        Datum::Bytes(r.bytes(n)?.to_vec())
                    }
                    Type::String => Datum::String(self.string(r, work)?),
                    Type::Fixed(f) => Datum::Fixed(r.bytes(f.size)?.to_vec()),
                    Type::Enum(e) => {
                        let at = r.offset();
                        let i = r.long()?;
                        if i < 0 || i as u64 >= e.symbols.len() as u64 {
                            return Err(r.invalid_at(at, format!("enum index {i} out of range")));
                        }
                        Datum::Enum(i as u32)
                    }
                    Type::Record(rec) => {
                        // Every record, array and map is a nesting level, empty
                        // or not (as in every other path).
                        self.enter(r, stack)?;
                        self.units(r, work, COMPOSITE_EXTRA, true)?;
                        if rec.fields.is_empty() {
                            Datum::Record(Vec::new())
                        } else {
                            // The parts of a record that encode in zero bytes
                            // (fields of zero-size types, and everything inside
                            // them) are values that consume no input: through
                            // shared named types, exponentially many. Charge
                            // them up front. A zero-size record that is a field
                            // was paid for by its parent record.
                            let prepaid = schema.min_size(want) == 0
                                && matches!(stack.last(), Some(Frame::Record { .. }));
                            if !prepaid {
                                let n = schema.zero_size_part(want);
                                if n > 0 {
                                    self.charge_zero_size(r, n, r.offset())?;
                                }
                            }
                            stack.push(Frame::Record {
                                ty: want,
                                values: Vec::new(),
                            });
                            want = rec.fields[0].ty;
                            continue;
                        }
                    }
                    Type::Array(items) => {
                        let items = *items;
                        let (count, end) = self.block_header(r, schema.min_size(items))?;
                        self.enter(r, stack)?;
                        self.units(r, work, COMPOSITE_EXTRA, true)?;
                        if count == 0 {
                            Datum::Array(Vec::new())
                        } else {
                            stack.push(Frame::Array {
                                items,
                                values: Vec::new(),
                                left: count,
                                block_end: end,
                            });
                            want = items;
                            continue;
                        }
                    }
                    Type::Map(values_ty) => {
                        let values_ty = *values_ty;
                        let (count, end) =
                            self.block_header(r, map_entry_min(schema, values_ty))?;
                        self.enter(r, stack)?;
                        self.units(r, work, COMPOSITE_EXTRA, true)?;
                        if count == 0 {
                            Datum::Map(Vec::new())
                        } else {
                            let key = self.key(r, work, payload)?;
                            stack.push(Frame::Map {
                                values_ty,
                                entries: Vec::new(),
                                key: key.unwrap_or_default(),
                                left: count,
                                block_end: end,
                            });
                            want = values_ty;
                            continue;
                        }
                    }
                    Type::Union(branches) => {
                        let at = r.offset();
                        let i = r.long()?;
                        if i < 0 || i as u64 >= branches.len() as u64 {
                            return Err(r.invalid_at(at, format!("union index {i} out of range")));
                        }
                        self.enter(r, stack)?;
                        self.units(r, work, COMPOSITE_EXTRA, true)?;
                        stack.push(Frame::Union(i as u32));
                        want = branches[i as usize];
                        continue;
                    }
                }
            };
            // Hand the finished value to the enclosing frames.
            loop {
                let Some(top) = stack.last_mut() else {
                    st.want = st.root;
                    return Ok(Some(value));
                };
                match top {
                    Frame::Record { ty, values } => {
                        values.push(value);
                        let Type::Record(rec) = schema.get(*ty) else {
                            return Err(internal_error());
                        };
                        if values.len() < rec.fields.len() {
                            want = rec.fields[values.len()].ty;
                            break;
                        }
                        value = Datum::Record(core::mem::take(values));
                        stack.pop();
                    }
                    Frame::Array {
                        items,
                        values,
                        left,
                        block_end,
                    } => {
                        values.push(value);
                        *left -= 1;
                        let item = *items;
                        if *left == 0 {
                            Self::check_block_end(r, *block_end)?;
                            let (count, end) = self.block_header(r, schema.min_size(item))?;
                            // Re-borrow the frame after `self` was used.
                            let Some(Frame::Array {
                                left,
                                block_end,
                                values,
                                ..
                            }) = stack.last_mut()
                            else {
                                return Err(internal_error());
                            };
                            if count == 0 {
                                value = Datum::Array(core::mem::take(values));
                                stack.pop();
                                continue;
                            }
                            *left = count;
                            *block_end = end;
                        }
                        want = item;
                        break;
                    }
                    Frame::Map {
                        values_ty,
                        entries,
                        key,
                        left,
                        block_end,
                    } => {
                        entries.push((core::mem::take(key), value));
                        *left -= 1;
                        let vt = *values_ty;
                        if *left == 0 {
                            Self::check_block_end(r, *block_end)?;
                            let (count, end) = self.block_header(r, map_entry_min(schema, vt))?;
                            let Some(Frame::Map {
                                left,
                                block_end,
                                entries,
                                ..
                            }) = stack.last_mut()
                            else {
                                return Err(internal_error());
                            };
                            if count == 0 {
                                value = Datum::Map(core::mem::take(entries));
                                stack.pop();
                                continue;
                            }
                            *left = count;
                            *block_end = end;
                        }
                        // A long key is read in pieces (`PayloadKind::Key`).
                        if let Some(k) = self.key(r, work, payload)? {
                            if let Some(Frame::Map { key, .. }) = stack.last_mut() {
                                *key = k;
                            }
                        }
                        want = vt;
                        break;
                    }
                    Frame::Union(i) => {
                        value = Datum::Union(*i, Box::new(value));
                        stack.pop();
                    }
                }
            }
        }
    }

    /// A map key: read now when short, or started as a payload read in
    /// pieces (`None`) when longer than [`PAYLOAD_STEP`].
    fn key(
        &mut self,
        r: &mut Reader<'_>,
        work: &mut u64,
        payload: &mut Option<Payload>,
    ) -> Result<Option<String>, Error> {
        // A key allocates: counted like a string's extra.
        self.units(r, work, WORK_ALLOC, true)?;
        let mut peek = Reader::new(r.data, r.base, r.block);
        peek.pos = r.pos;
        if matches!(peek.length(), Ok(n) if n > PAYLOAD_STEP) {
            let n = r.length()?;
            *payload = Some(Payload {
                kind: PayloadKind::Key,
                buf: Vec::new(),
                text: String::new(),
                carry: Vec::new(),
                left: n,
                at: r.offset(),
            });
            return Ok(None);
        }
        self.string(r, work).map(Some)
    }

    fn enter(&self, r: &Reader<'_>, stack: &[Frame]) -> Result<(), Error> {
        if stack.len() >= self.opts.max_depth {
            return Err(Error::DepthLimitExceeded {
                offset: r.offset(),
                block: r.block,
            });
        }
        Ok(())
    }
}

/// The minimum encoded size of a map entry: a key (at least its length
/// byte) and a value.
pub(crate) fn map_entry_min(schema: &Schema, values: TypeId) -> u64 {
    schema.min_size(values).saturating_add(1)
}

#[cold]
fn internal_error() -> Error {
    Error::Invalid {
        offset: 0,
        block: None,
        message: "internal decoder state error".into(),
    }
}

/// Decodes one binary-encoded value of `schema`'s root type from the start
/// of `input`, returning it and the number of bytes read.
///
/// # Cost
///
/// Linear in the bytes read plus the values produced, which are at most
/// `(d + 2) × n + max_zero_size_items + 1` [`Datum`] nodes for `n` bytes
/// read and nesting depth `d ≤ max_depth` (see
/// [`DecodeOptions::max_zero_size_items`]); their string and byte payloads
/// total at most `n` bytes, or `3n` with
/// [`DecodeOptions::lossy_utf8`] (each invalid byte can become a 3-byte
/// U+FFFD). Records, arrays and maps start empty and grow as their items
/// are decoded (nothing is reserved from a declared count), so memory
/// stays within a small factor of what was decoded. Counts larger than the
/// remaining input could hold fail before anything is allocated. No
/// recursion.
///
/// ```
/// use utilify_avro::{decode_datum, Datum, DecodeOptions, Schema};
///
/// // § Binary Encoding, Records: {"a": 27, "b": "foo"} is 36 06 66 6f 6f.
/// let schema = Schema::parse(r#"{"type":"record","name":"test","fields":[
///     {"name":"a","type":"long"},{"name":"b","type":"string"}]}"#)?;
/// let (d, used) = decode_datum(&schema, &[0x36, 0x06, 0x66, 0x6f, 0x6f], &DecodeOptions::SPEC)?;
/// assert_eq!(used, 5);
/// assert_eq!(d, Datum::Record(vec![Datum::Long(27), Datum::String("foo".into())]));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn decode_datum(
    schema: &Schema,
    input: &[u8],
    options: &DecodeOptions,
) -> Result<(Datum, usize), Error> {
    let mut r = Reader::new(input, 0, None);
    let mut d = Decoder::new(schema, options);
    let v = d.value(&mut r, schema.root())?;
    Ok((v, r.pos))
}

/// Decodes a value that must use all of `input`
/// ([`Error::TrailingData`] otherwise).
///
/// # Cost
///
/// As [`decode_datum`].
pub fn decode_datum_exact(
    schema: &Schema,
    input: &[u8],
    options: &DecodeOptions,
) -> Result<Datum, Error> {
    let (v, used) = decode_datum(schema, input, options)?;
    if used != input.len() {
        return Err(Error::TrailingData {
            offset: used,
            block: None,
        });
    }
    Ok(v)
}

/// Decodes a single-object encoded value (§ Single-object encoding): the
/// marker `C3 01`, the schema's 8-byte little-endian CRC-64-AVRO
/// fingerprint, then the binary value, which must use the rest of `input`.
///
/// # Cost
///
/// As [`decode_datum`], plus the schema's fingerprint the first time
/// (streamed and cached, see [`Schema::fingerprint64`]; a schema whose
/// canonical form exceeds its limit gives [`Error::Schema`]).
pub fn decode_single_object(
    schema: &Schema,
    input: &[u8],
    options: &DecodeOptions,
) -> Result<Datum, Error> {
    if input.len() < 2 || input[0] != 0xC3 || input[1] != 0x01 {
        return Err(Error::BadMagic);
    }
    if input.len() < 10 {
        return Err(Error::UnexpectedEof {
            offset: input.len(),
            block: None,
        });
    }
    let mut fp = [0u8; 8];
    fp.copy_from_slice(&input[2..10]);
    let found = u64::from_le_bytes(fp);
    let expected = schema.fingerprint64().map_err(Error::Schema)?;
    if found != expected {
        return Err(Error::FingerprintMismatch { found, expected });
    }
    let mut r = Reader::new(&input[10..], 10, None);
    let mut d = Decoder::new(schema, options);
    let v = d.value(&mut r, schema.root())?;
    if r.remaining() != 0 {
        return Err(Error::TrailingData {
            offset: r.offset(),
            block: None,
        });
    }
    Ok(v)
}

/// Decodes one value from the start of `input` within `max_units` logical
/// work units (one per value, [`COMPOSITE_EXTRA`] more per composite,
/// [`WORK_ALLOC`] more per string, bytes, fixed value or map key; the
/// encoder and the single-object scanner count the same).
#[cfg(feature = "tokio-util")]
pub(crate) fn decode_within(
    schema: &Schema,
    input: &[u8],
    options: &DecodeOptions,
    max_units: u64,
) -> Result<(Datum, usize), Error> {
    let mut r = Reader::new(input, 0, None);
    let mut d = Decoder::new(schema, options);
    d.max_units = max_units;
    let mut st = ValueState::new(schema.root());
    let mut work = u64::MAX;
    let v = d
        .step(&mut r, &mut st, &mut work)?
        .ok_or_else(internal_error)?;
    Ok((v, r.pos))
}

/// The values one zero-size item of type `t` counts against the budget
/// as an array item: itself, and for a record its zero-size parts (an
/// array item is not prepaid by an enclosing record).
#[cfg(feature = "tokio-util")]
pub(crate) fn zero_size_item_charge(schema: &Schema, t: TypeId) -> u64 {
    match schema.get(t) {
        Type::Record(r) if !r.fields.is_empty() => 1u64.saturating_add(schema.zero_size_part(t)),
        _ => 1,
    }
}
