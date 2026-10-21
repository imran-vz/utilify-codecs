//! Object container files (Avro 1.12 specification, "Object Container
//! Files", "Required Codecs", "Optional Codecs").
//!
//! Reading is done by a sans-IO core ([`Feed`]): it is handed the bytes
//! available so far and produces a record, says how many bytes it needs, or
//! finishes. The slice reader, the `std::io` reader and the async readers
//! all drive it, so they accept the same files with the same limits and
//! report the same errors. Writing is the same: [`WriteCore`] produces the
//! header and block bytes; the writers only move them.

use alloc::sync::Arc;

use crate::compress::{self, BlockCodec, Codec, CodecRegistry, DecompressError};
use crate::datum::Datum;
use crate::decode::{DecodeOptions, Decoder, Reader};
use crate::encode::{EncodeOptions, put_bytes, put_long};
use crate::error::Error;
use crate::prelude::*;
use crate::resolve::Resolution;
use crate::schema::Schema;

type HashSet<K> = Set<K>;

/// The container magic: ASCII `Obj` followed by the byte 1.
pub const MAGIC: [u8; 4] = [b'O', b'b', b'j', 1];

/// A decoded object container file.
#[derive(Debug, Clone)]
pub struct Container {
    /// The writer's schema from `avro.schema`.
    pub schema: Schema,
    /// The block codec.
    pub codec: Codec,
    /// All header metadata entries in file order (including `avro.schema`
    /// and `avro.codec`).
    pub metadata: Vec<(String, Vec<u8>)>,
    /// The 16-byte sync marker.
    pub sync: [u8; 16],
    /// The decoded records of all blocks, in order (resolved to the reader's
    /// schema with [`ReadOptions::reader_schema`]).
    pub records: Vec<Datum>,
    /// Number of data blocks read.
    pub blocks: usize,
    /// Whether the input ended inside a block and the records of that block
    /// were dropped (only with [`DecodeOptions::allow_truncated`]).
    pub truncated: bool,
}

impl Container {
    /// The value of a metadata key. O(number of entries).
    pub fn metadata(&self, key: &str) -> Option<&[u8]> {
        metadata_value(&self.metadata, key)
    }
}

pub(crate) fn metadata_value<'a>(metadata: &'a [(String, Vec<u8>)], key: &str) -> Option<&'a [u8]> {
    metadata
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_slice())
}

/// What container readers need besides [`DecodeOptions`]: application
/// codecs, and a reader's schema to resolve records to (§ Schema
/// Resolution).
#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    pub(crate) decode: DecodeOptions,
    pub(crate) codecs: CodecRegistry,
    pub(crate) reader: Option<Schema>,
    pub(crate) resolve: crate::resolve::ResolveOptions,
}

impl ReadOptions {
    /// Strict decoding, no application codecs, records in the writer's
    /// schema.
    ///
    /// Cost: O(1).
    pub fn new() -> ReadOptions {
        ReadOptions::default()
    }

    /// The decoding options (limits and leniency).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn decode(mut self, decode: DecodeOptions) -> Self {
        self.decode = decode;
        self
    }

    /// Codecs for `avro.codec` names the crate does not implement.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn codecs(mut self, codecs: CodecRegistry) -> Self {
        self.codecs = codecs;
        self
    }

    /// Resolve every record from the file's (writer's) schema to `reader`
    /// (§ Schema Resolution). Incompatible schemas fail when the header is
    /// read, with [`Error::Schema`].
    ///
    /// Cost: O(1) here; see [`Resolution::new`].
    #[must_use]
    pub fn reader_schema(mut self, reader: Schema) -> Self {
        self.reader = Some(reader);
        self
    }

    /// Limits for building the resolution plan.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn resolve_options(mut self, options: crate::resolve::ResolveOptions) -> Self {
        self.resolve = options;
        self
    }
}

impl From<DecodeOptions> for ReadOptions {
    fn from(decode: DecodeOptions) -> Self {
        ReadOptions::new().decode(decode)
    }
}

/// A parsed container header.
pub(crate) struct Header {
    pub(crate) metadata: Vec<(String, Vec<u8>)>,
    pub(crate) sync: [u8; 16],
    pub(crate) schema: Schema,
    pub(crate) codec: Codec,
    pub(crate) custom: Option<Arc<dyn BlockCodec>>,
}

/// Metadata entries: key and value bytes, in file order.
type Metadata = Vec<(String, Vec<u8>)>;

fn read_metadata(
    r: &mut Reader<'_>,
    options: &DecodeOptions,
) -> Result<(Metadata, [u8; 16]), Error> {
    let magic = r.bytes(4)?;
    if magic != MAGIC {
        return Err(Error::BadMagic);
    }
    let mut metadata: Vec<(String, Vec<u8>)> = Vec::new();
    let mut keys: HashSet<String> = HashSet::new();
    loop {
        let c = r.long()?;
        if c == 0 {
            break;
        }
        // A negative count is followed by the block's size in bytes
        // (§ Object Container Files: the metadata is a map, § Maps).
        let mut block_end = None;
        if c < 0 {
            let size_at = r.offset();
            let size = r.long()?;
            if size < 0 {
                return Err(Error::BadHeader {
                    offset: size_at,
                    message: "negative metadata block size".into(),
                });
            }
            if options.check_block_sizes {
                if size as u64 > r.remaining() as u64 {
                    return Err(r.eof());
                }
                block_end = Some(r.pos + size as usize);
            }
        }
        let count = c.unsigned_abs();
        if count > (options.max_metadata_entries - metadata.len()) as u64 {
            return Err(Error::LimitExceeded {
                offset: r.offset(),
                block: None,
                message: format!(
                    "more than {} metadata entries",
                    options.max_metadata_entries
                ),
            });
        }
        // Each entry takes at least two bytes.
        if count > (r.remaining() as u64) / 2 {
            return Err(r.eof());
        }
        for _ in 0..count {
            let key_at = r.offset();
            let n = r.length()?;
            let key = core::str::from_utf8(r.bytes(n)?).map_err(|_| Error::BadHeader {
                offset: key_at,
                message: "metadata key is not valid UTF-8".into(),
            })?;
            if !keys.insert(key.to_owned()) {
                return Err(Error::BadHeader {
                    offset: key_at,
                    message: format!("duplicate metadata key {}", crate::error::excerpt(key)),
                });
            }
            let key = key.to_owned();
            let n = r.length()?;
            let value = r.bytes(n)?.to_vec();
            metadata.push((key, value));
        }
        if let Some(end) = block_end {
            if end != r.pos {
                return Err(Error::BadHeader {
                    offset: r.offset(),
                    message: "metadata block size does not match its contents".into(),
                });
            }
        }
    }
    let mut sync = [0u8; 16];
    sync.copy_from_slice(r.bytes(16)?);
    Ok((metadata, sync))
}

/// Parses a header from the start of `buf`, returning it and its length.
/// [`Error::UnexpectedEof`] means `buf` holds only part of it.
///
/// Cost: linear in the header; at most `max_metadata_entries` entries and
/// `max_header_size` bytes; the schema as in [`Schema::parse_with`].
pub(crate) fn parse_header(
    buf: &[u8],
    options: &DecodeOptions,
    codecs: &CodecRegistry,
) -> Result<(Header, usize), Error> {
    let window = &buf[..buf.len().min(options.max_header_size)];
    let mut r = Reader::new(window, 0, None);
    let (metadata, sync) = match read_metadata(&mut r, options) {
        Err(Error::UnexpectedEof { .. }) if buf.len() > options.max_header_size => {
            return Err(Error::LimitExceeded {
                offset: options.max_header_size,
                block: None,
                message: format!(
                    "the container header is longer than {} bytes",
                    options.max_header_size
                ),
            });
        }
        other => other?,
    };
    let schema_bytes =
        metadata_value(&metadata, "avro.schema").ok_or_else(|| Error::BadHeader {
            offset: 4,
            message: "missing avro.schema".into(),
        })?;
    let schema_text = core::str::from_utf8(schema_bytes).map_err(|_| Error::BadHeader {
        offset: 4,
        message: "avro.schema is not valid UTF-8".into(),
    })?;
    let schema = Schema::parse_with(schema_text, &options.schema)?;
    let (codec, custom) = match metadata_value(&metadata, "avro.codec") {
        None => (Codec::Null, None),
        Some(name) => match Codec::from_name(name) {
            Some(c) if c.is_supported() => (c, None),
            _ => match codecs.get(name) {
                Some(c) => (Codec::Custom, Some(c.clone())),
                None => {
                    return Err(Error::UnsupportedCodec(crate::error::excerpt_bytes(name)));
                }
            },
        },
    };
    Ok((
        Header {
            metadata,
            sync,
            schema,
            codec,
            custom,
        },
        r.pos,
    ))
}

/// Finds how many bytes a container header needs, resumably: it steps over
/// complete tokens as bytes arrive (never re-reading them) and asks for
/// exactly what the next token needs, so a reader neither waits for bytes
/// that will not come (a short header on an open connection) nor re-parses
/// the header once per read.
#[cfg(feature = "std")]
#[derive(Debug, Default)]
pub(crate) struct HeaderScan {
    pos: usize,
    stage: ScanStage,
    /// Entries left in the current metadata block.
    left: u64,
    entries: u64,
}

#[cfg(feature = "std")]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ScanStage {
    #[default]
    Magic,
    Count,
    BlockSize,
    Key,
    Value,
    Sync,
    Done,
}

#[cfg(feature = "std")]
impl HeaderScan {
    /// `Ok(None)`: `buf` holds the whole header (or a malformed one, which
    /// [`parse_header`] reports); `Ok(Some(n))`: at least `n` bytes are
    /// needed before more can be known.
    ///
    /// Cost: linear in the bytes not yet stepped over.
    pub(crate) fn advance(
        &mut self,
        buf: &[u8],
        options: &DecodeOptions,
    ) -> Result<Option<usize>, Error> {
        loop {
            let need = match self.stage {
                ScanStage::Done => return Ok(None),
                ScanStage::Magic => {
                    // Wrong magic is reported as soon as it can be seen.
                    let n = buf.len().min(4);
                    if buf[..n] != MAGIC[..n] {
                        return Ok(None);
                    }
                    if buf.len() < 4 {
                        Some(4)
                    } else {
                        self.pos = 4;
                        self.stage = ScanStage::Count;
                        None
                    }
                }
                ScanStage::Sync => {
                    if buf.len() < self.pos + 16 {
                        Some(self.pos + 16)
                    } else {
                        self.pos += 16;
                        self.stage = ScanStage::Done;
                        return Ok(None);
                    }
                }
                ScanStage::Count | ScanStage::BlockSize | ScanStage::Key | ScanStage::Value => {
                    let mut r = Reader::new(&buf[self.pos.min(buf.len())..], 0, None);
                    match r.long() {
                        Err(Error::UnexpectedEof { .. }) => Some(buf.len() + 1),
                        // Malformed: parse_header reports it.
                        Err(_) => return Ok(None),
                        Ok(v) => {
                            let at = self.pos + r.pos;
                            match self.stage {
                                ScanStage::Count => {
                                    self.pos = at;
                                    if v == 0 {
                                        self.stage = ScanStage::Sync;
                                    } else {
                                        self.left = v.unsigned_abs();
                                        self.entries = self.entries.saturating_add(self.left);
                                        if self.entries > options.max_metadata_entries as u64 {
                                            return Ok(None);
                                        }
                                        self.stage = if v < 0 {
                                            ScanStage::BlockSize
                                        } else {
                                            ScanStage::Key
                                        };
                                    }
                                    None
                                }
                                ScanStage::BlockSize => {
                                    self.pos = at;
                                    self.stage = ScanStage::Key;
                                    None
                                }
                                _ => {
                                    if v < 0 {
                                        return Ok(None);
                                    }
                                    let end = at.saturating_add(v as u64 as usize);
                                    if buf.len() < end {
                                        Some(end)
                                    } else {
                                        self.pos = end;
                                        self.stage = if self.stage == ScanStage::Key {
                                            ScanStage::Value
                                        } else {
                                            self.left -= 1;
                                            if self.left == 0 {
                                                ScanStage::Count
                                            } else {
                                                ScanStage::Key
                                            }
                                        };
                                        None
                                    }
                                }
                            }
                        }
                    }
                }
            };
            if let Some(n) = need {
                if n > options.max_header_size {
                    return Err(Error::LimitExceeded {
                        offset: options.max_header_size,
                        block: None,
                        message: format!(
                            "the container header is longer than {} bytes",
                            options.max_header_size
                        ),
                    });
                }
                return Ok(Some(n));
            }
        }
    }
}

/// What the feed core produced.
pub(crate) enum Event {
    /// A record.
    Record(Datum),
    /// Bytes were consumed (a block was loaded); call again.
    Progress,
    /// `buf` must hold at least this many bytes (or the input must end)
    /// before the next call can progress.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    Need(usize),
    /// The container is complete (see [`Feed::truncated`]).
    End,
    /// The work budget ran out; call again (nothing needs to arrive).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    Yield,
}

/// A block's stored data being copied out of the input.
struct Copying {
    data: Vec<u8>,
    /// Where the data starts in `buf`, its size, and where the block (with
    /// its sync marker) ends in `buf`.
    from: usize,
    size: usize,
    end: usize,
    count: u64,
    count_at: usize,
    data_at: usize,
    limit: usize,
    what: &'static str,
}

/// A block being decompressed.
struct Loading {
    dec: compress::Decompressor,
    count: u64,
    count_at: usize,
    data_at: usize,
    limit: usize,
    what: &'static str,
}

/// The sans-IO reading core, after the header.
pub(crate) struct Feed {
    pub(crate) header: Header,
    options: DecodeOptions,
    resolution: Option<Resolution>,
    /// Absolute input offset of the first byte of the next `buf`.
    offset: usize,
    /// Values decoded without consuming input so far (the decoder's budget).
    zero_size_items: u64,
    /// Block data presented to the decoder so far (after decompression).
    total: usize,
    /// Index of the current (or next) block.
    index: usize,
    /// The current block, decompressed; its error offset base; the read
    /// position; records left.
    block: Vec<u8>,
    base: usize,
    pos: usize,
    left: u64,
    pub(crate) truncated: bool,
    done: bool,
    /// The block's stored data being copied, then decompressed.
    copying: Option<Copying>,
    loading: Option<Loading>,
    /// The record being decoded, and being resolved.
    value: crate::decode::ValueState,
    resolving: Option<crate::resolve::ResolveState>,
    /// The block of the record being resolved.
    res_block: usize,
    /// Partly built values left by an error, dropped in budgeted steps.
    trash: crate::datum::Trash,
    /// An error to report once `trash` is empty.
    error: Option<Error>,
}

impl Feed {
    /// The core for a header that took `header_len` input bytes.
    pub(crate) fn new(
        header: Header,
        header_len: usize,
        options: &ReadOptions,
    ) -> Result<Feed, Error> {
        let resolution = match &options.reader {
            Some(reader) => Some(
                Resolution::new(&header.schema, reader, &options.resolve).map_err(Error::Schema)?,
            ),
            None => None,
        };
        let root = header.schema.root();
        Ok(Feed {
            header,
            options: options.decode,
            resolution,
            offset: header_len,
            zero_size_items: 0,
            total: 0,
            index: 0,
            block: Vec::new(),
            base: 0,
            pos: 0,
            left: 0,
            truncated: false,
            done: false,
            copying: None,
            loading: None,
            value: crate::decode::ValueState::new(root),
            resolving: None,
            res_block: 0,
            trash: crate::datum::Trash::default(),
            error: None,
        })
    }

    /// The schema records are produced in: the reader's, when resolving.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn record_schema(&self) -> &Schema {
        match &self.resolution {
            Some(r) => r.reader(),
            None => &self.header.schema,
        }
    }

    /// Complete blocks read so far.
    pub(crate) fn blocks(&self) -> usize {
        self.index
    }

    /// Ends the input in the middle of a block: an error, or with
    /// `allow_truncated` the end of the container.
    fn short(&mut self, buf_len: usize, eof: bool, need: usize) -> Result<(Event, usize), Error> {
        if !eof {
            return Ok((Event::Need(need), 0));
        }
        self.done = true;
        if self.options.allow_truncated {
            self.truncated = true;
            return Ok((Event::End, 0));
        }
        Err(Error::UnexpectedEof {
            offset: self.offset + buf_len,
            block: None,
        })
    }

    /// Advances with the bytes `buf` (the input from the current offset;
    /// `eof` when no more will come), spending at most about `work` units
    /// (a value decoded or resolved, 64 bytes copied or decompressed).
    /// Returns the event and how many bytes of `buf` were consumed (the
    /// caller drops them before the next call). `Event::Yield`: the work
    /// ran out; the progress is kept here.
    ///
    /// Cost: bounded by `work`, except an application codec's step (one
    /// block, at most `max_block_size` bytes out).
    pub(crate) fn next(
        &mut self,
        buf: &[u8],
        eof: bool,
        work: &mut u64,
    ) -> Result<(Event, usize), Error> {
        // After an error: the partly built values are dropped first (in
        // budgeted steps), then the error is reported, then the end.
        if !self.trash.is_empty() && !self.trash.dismantle(work) {
            return Ok((Event::Yield, 0));
        }
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        if self.done {
            return Ok((Event::End, 0));
        }
        let r = self.step(buf, eof, work);
        if let Err(e) = r {
            self.done = true;
            self.copying = None;
            self.loading = None;
            // The block's data is not needed any more either.
            self.block = Vec::new();
            self.value.discard(&mut self.trash);
            if let Some(mut rs) = self.resolving.take() {
                rs.discard(&mut self.trash);
            }
            if self.trash.is_empty() {
                return Err(e);
            }
            self.error = Some(e);
            return Ok((Event::Yield, 0));
        }
        r
    }

    fn step(&mut self, buf: &[u8], eof: bool, work: &mut u64) -> Result<(Event, usize), Error> {
        if *work == 0 {
            return Ok((Event::Yield, 0));
        }
        if let Some(rs) = &mut self.resolving {
            let Some(res) = &self.resolution else {
                return Err(Error::Custom("internal reader error".into()));
            };
            let index = self.res_block;
            return match res
                .step(rs, &self.options, &mut self.zero_size_items, work)
                .map_err(|e| e.in_block(index))?
            {
                Some(d) => {
                    self.resolving = None;
                    Ok((Event::Record(d), 0))
                }
                None => Ok((Event::Yield, 0)),
            };
        }
        if self.left > 0 {
            return self.record(work);
        }
        if self.copying.is_some() {
            return self.copy(buf, work);
        }
        if self.loading.is_some() {
            return self.load(work);
        }
        if buf.is_empty() {
            if eof {
                self.done = true;
                return Ok((Event::End, 0));
            }
            return Ok((Event::Need(1), 0));
        }
        let index = self.index;
        let options = self.options;
        let mut r = Reader::new(buf, self.offset, None);
        let count_at = r.offset();
        let count = match r.long() {
            Err(Error::UnexpectedEof { .. }) => return self.short(buf.len(), eof, buf.len() + 1),
            other => other?,
        };
        if count < 0 {
            return Err(r
                .invalid_at(count_at, format!("negative block count {count}"))
                .in_block(index));
        }
        let size_at = r.offset();
        let size = match r.long() {
            Err(Error::UnexpectedEof { .. }) => return self.short(buf.len(), eof, buf.len() + 1),
            other => other?,
        };
        if size < 0 {
            return Err(r
                .invalid_at(size_at, format!("negative block size {size}"))
                .in_block(index));
        }
        let data_at = r.offset();
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        if size > options.max_compressed_block_size {
            return Err(Error::LimitExceeded {
                offset: data_at,
                block: Some(index),
                message: format!(
                    "block data exceeds {} bytes",
                    options.max_compressed_block_size
                ),
            });
        }
        let need = r.pos.saturating_add(size).saturating_add(16);
        if buf.len() < need {
            return self.short(buf.len(), eof, need);
        }
        let data = r.bytes(size)?;
        let marker_at = r.offset();
        let marker = r.bytes(16)?;
        if marker != self.header.sync {
            return Err(Error::SyncMismatch {
                offset: marker_at,
                block: index,
            });
        }
        // The smaller of the per-block limit and what the container total
        // still allows.
        let total_left = options.max_total_size - self.total;
        let (limit, what) = if total_left < options.max_block_size {
            (total_left, "the container's decompressed data")
        } else if self.header.codec == Codec::Null {
            (options.max_block_size, "block data")
        } else {
            (options.max_block_size, "a decompressed block")
        };
        // Stored data larger than the output it may produce is rejected
        // before it is copied (`null` stores the output itself).
        if self.header.codec == Codec::Null && size > limit {
            return Err(self.codec_error(DecompressError::TooBig, data_at, limit, what));
        }
        let _ = data;
        self.copying = Some(Copying {
            data: Vec::new(),
            from: data_at - self.offset,
            size,
            end: r.pos,
            count: count as u64,
            count_at,
            data_at,
            limit,
            what,
        });
        Ok((Event::Progress, 0))
    }

    /// Copies the stored block out of the input in steps (`buf` still holds
    /// it), then starts decompressing it.
    fn copy(&mut self, buf: &[u8], work: &mut u64) -> Result<(Event, usize), Error> {
        let Some(c) = &mut self.copying else {
            return Ok((Event::Progress, 0));
        };
        let done = c.data.len();
        let room = usize::try_from(*work)
            .unwrap_or(usize::MAX)
            .saturating_mul(64);
        let n = (c.size - done).min(room.max(1));
        let Some(part) = buf.get(c.from + done..c.from + done + n) else {
            return Err(Error::Custom("internal reader error".into()));
        };
        c.data.extend_from_slice(part);
        *work = work.saturating_sub(1 + (n / 64) as u64);
        if c.data.len() < c.size {
            return Ok((Event::Yield, 0));
        }
        let Some(c) = self.copying.take() else {
            return Ok((Event::Progress, 0));
        };
        let codec = self.header.codec;
        let dec = compress::Decompressor::new(
            codec,
            self.header.custom.as_ref(),
            c.data,
            c.limit,
            &self.options,
        )
        .map_err(|e| self.codec_error(e, c.data_at, c.limit, c.what))?;
        self.offset += c.end;
        self.loading = Some(Loading {
            dec,
            count: c.count,
            count_at: c.count_at,
            data_at: c.data_at,
            limit: c.limit,
            what: c.what,
        });
        Ok((Event::Progress, c.end))
    }

    fn codec_error(&self, e: DecompressError, data_at: usize, limit: usize, what: &str) -> Error {
        let index = self.index;
        match e {
            DecompressError::TooBig => Error::LimitExceeded {
                offset: data_at,
                block: Some(index),
                message: format!("{what} exceeds {limit} bytes"),
            },
            DecompressError::Invalid(m) => Error::Codec {
                block: index,
                offset: data_at,
                message: match self.header.codec {
                    Codec::Deflate => format!("invalid deflate data ({m})"),
                    _ => m,
                },
            },
        }
    }

    /// Continues decompressing the current block.
    fn load(&mut self, work: &mut u64) -> Result<(Event, usize), Error> {
        let Some(ld) = &mut self.loading else {
            return Ok((Event::Progress, 0));
        };
        loop {
            match ld.dec.step(work) {
                Ok(true) => break,
                Ok(false) if *work == 0 => return Ok((Event::Yield, 0)),
                Ok(false) => {}
                Err(e) => {
                    let (at, limit, what) = (ld.data_at, ld.limit, ld.what);
                    return Err(self.codec_error(e, at, limit, what));
                }
            }
        }
        let Some(ld) = self.loading.take() else {
            return Ok((Event::Progress, 0));
        };
        let index = self.index;
        let codec = self.header.codec;
        let (plain, trailing) = ld.dec.finish();
        if self.options.check_block_sizes && trailing > 0 {
            return Err(Error::Codec {
                block: index,
                offset: ld.data_at,
                message: format!(
                    "{} bytes after the end of the {} stream",
                    trailing,
                    codec.name()
                ),
            });
        }
        self.total += plain.len();
        // Offsets inside compressed blocks count decompressed bytes.
        self.base = if codec == Codec::Null { ld.data_at } else { 0 };
        self.block = plain;
        self.pos = 0;
        let schema = &self.header.schema;
        let br = Reader::new(&self.block, self.base, Some(index));
        let mut d = Decoder::new(schema, &self.options);
        d.zero_size_items = self.zero_size_items;
        d.check_count(&br, schema.min_size(schema.root()), ld.count, ld.count_at)
            .map_err(|e| e.in_block(index))?;
        self.zero_size_items = d.zero_size_items;
        self.left = ld.count;
        if self.left == 0 {
            self.end_block()?;
        }
        Ok((Event::Progress, 0))
    }

    /// Decodes (part of) the next record of the current block.
    fn record(&mut self, work: &mut u64) -> Result<(Event, usize), Error> {
        let index = self.index;
        let schema = &self.header.schema;
        let mut r = Reader::new(&self.block, self.base, Some(self.index));
        r.pos = self.pos;
        let mut d = Decoder::new(schema, &self.options);
        d.zero_size_items = self.zero_size_items;
        let v = d.step(&mut r, &mut self.value, work);
        self.zero_size_items = d.zero_size_items;
        self.pos = r.pos;
        let Some(v) = v.map_err(|e| e.in_block(index))? else {
            return Ok((Event::Yield, 0));
        };
        self.left -= 1;
        if self.left == 0 {
            if let Err(e) = self.end_block() {
                // The finished record is dropped in steps before the error
                // is reported.
                self.trash.push(v);
                return Err(e);
            }
        }
        if self.resolution.is_some() {
            self.res_block = index;
            self.resolving = Some(crate::resolve::ResolveState::new(v));
            return Ok((Event::Progress, 0));
        }
        Ok((Event::Record(v), 0))
    }

    fn end_block(&mut self) -> Result<(), Error> {
        if self.options.check_block_sizes && self.pos != self.block.len() {
            return Err(Error::TrailingData {
                offset: self.base + self.pos,
                block: Some(self.index),
            });
        }
        self.block = Vec::new();
        self.pos = 0;
        self.index += 1;
        Ok(())
    }
}

/// Reads an object container file: header (magic, metadata, sync marker),
/// then every data block (count, size, data, sync marker), decoding all
/// records with the embedded schema.
///
/// With [`DecodeOptions::SPEC`] every block must be complete, followed by the
/// sync marker and hold exactly `count` records; a file may have no blocks.
///
/// # Cost
///
/// The header: linear in its size, at most `max_metadata_entries` entries
/// and `max_header_size` bytes; the schema as in [`Schema::parse_with`].
/// Each block's stored data is at most `max_compressed_block_size` bytes; it
/// is decompressed into at most `max_block_size` bytes, and all blocks
/// together into at most `max_total_size` bytes (`n`, both checked while
/// decompressing, before more is allocated). The records then take at most
/// `(d + 2) × n + max_zero_size_items + 1` [`Datum`] nodes in all (see
/// [`DecodeOptions::max_zero_size_items`]). Time is linear in the input,
/// the decompressed bytes and the nodes.
///
/// ```
/// use utilify_avro::{read_container, DecodeOptions};
///
/// let mut file = b"Obj\x01".to_vec();
/// file.extend([2, 22]); // one metadata entry; key length 11
/// file.extend(b"avro.schema");
/// file.extend([10]); // value length 5
/// file.extend(b"\"int\"");
/// file.push(0); // end of metadata
/// file.extend([7u8; 16]); // sync marker
/// file.extend([4, 4, 0x54, 0x55]); // block: 2 records, 2 bytes: 42, -43
/// file.extend([7u8; 16]);
/// let c = read_container(&file, &DecodeOptions::SPEC)?;
/// assert_eq!(c.records.len(), 2);
/// assert_eq!(utilify_avro::to_json(&c.schema, &c.records[1])?, "-43");
/// # Ok::<(), utilify_avro::Error>(())
/// ```
pub fn read_container(input: &[u8], options: &DecodeOptions) -> Result<Container, Error> {
    read_container_with(input, &ReadOptions::new().decode(*options))
}

/// [`read_container`] with application codecs and schema resolution
/// ([`ReadOptions`]). With a reader schema, [`Container::schema`] is the
/// writer's and the records are the reader's.
///
/// # Cost
///
/// As [`read_container`], plus building the resolution plan
/// ([`Resolution::new`]) and resolving each record ([`Resolution::resolve`]).
pub fn read_container_with(input: &[u8], options: &ReadOptions) -> Result<Container, Error> {
    // A header cut short is an `UnexpectedEof` without a block index, even
    // with `allow_truncated` (there is no schema to return).
    let (header, len) = parse_header(input, &options.decode, &options.codecs)?;
    let mut feed = Feed::new(header, len, options)?;
    let mut records = Vec::new();
    let mut at = len;
    loop {
        let mut work = u64::MAX;
        let (event, used) = feed.next(&input[at..], true, &mut work)?;
        at += used;
        match event {
            Event::Record(d) => records.push(d),
            Event::Progress | Event::Yield => {}
            Event::Need(_) | Event::End => break,
        }
    }
    let blocks = feed.blocks();
    let truncated = feed.truncated;
    let h = feed.header;
    Ok(Container {
        schema: h.schema,
        codec: h.codec,
        metadata: h.metadata,
        sync: h.sync,
        records,
        blocks,
        truncated,
    })
}

/// The default target size of a container block before compression
/// ([`WriterOptions::block_size`]): 64 KiB.
pub const DEFAULT_BLOCK_SIZE: usize = 64 << 10;

/// Options for writing object container files.
#[derive(Clone)]
pub struct WriterOptions {
    pub(crate) codec: Codec,
    pub(crate) custom: Option<Arc<dyn BlockCodec>>,
    pub(crate) level: Option<u32>,
    pub(crate) block_size: usize,
    pub(crate) max_block_records: u64,
    pub(crate) sync: Option<[u8; 16]>,
    pub(crate) metadata: Vec<(String, Vec<u8>)>,
    pub(crate) encode: EncodeOptions,
    pub(crate) reader: DecodeOptions,
}

impl core::fmt::Debug for WriterOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WriterOptions")
            .field("codec", &self.codec)
            .field("custom", &self.custom.as_ref().map(|c| c.name().to_owned()))
            .field("level", &self.level)
            .field("block_size", &self.block_size)
            .field("max_block_records", &self.max_block_records)
            .field("metadata", &self.metadata.len())
            .finish_non_exhaustive()
    }
}

impl Default for WriterOptions {
    fn default() -> Self {
        WriterOptions::new()
    }
}

impl WriterOptions {
    /// The `null` codec, 64 KiB blocks, a random sync marker (with `std`).
    ///
    /// Cost: O(1).
    pub fn new() -> WriterOptions {
        WriterOptions {
            codec: Codec::Null,
            custom: None,
            level: None,
            block_size: DEFAULT_BLOCK_SIZE,
            max_block_records: u64::MAX,
            sync: None,
            metadata: Vec::new(),
            encode: EncodeOptions::SPEC,
            reader: DecodeOptions::SPEC,
        }
    }

    /// The block codec (default `null`). A codec whose feature is not
    /// enabled fails when the writer is created
    /// ([`Error::UnsupportedCodec`]).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn codec(mut self, codec: Codec) -> Self {
        self.codec = codec;
        self.custom = None;
        self
    }

    /// An application codec, written under its own name.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn custom_codec(mut self, codec: Arc<dyn BlockCodec>) -> Self {
        self.codec = Codec::Custom;
        self.custom = Some(codec);
        self
    }

    /// The compression level on the codec's own scale (deflate 0–10,
    /// zstandard 1–22, bzip2 1–9, xz 0–9); default: the codec's default.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn level(mut self, level: u32) -> Self {
        self.level = Some(level);
        self
    }

    /// A block is written once its encoded records reach this many bytes
    /// (default [`DEFAULT_BLOCK_SIZE`]); this bounds the writer's buffer
    /// (one block, plus one record).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn block_size(mut self, bytes: usize) -> Self {
        self.block_size = bytes;
        self
    }

    /// A block is written once it holds this many records (default: no
    /// limit besides [`WriterOptions::block_size`]).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_block_records(mut self, n: u64) -> Self {
        self.max_block_records = n.max(1);
        self
    }

    /// The 16-byte sync marker. The specification asks for a random one,
    /// which is the default with `std`; without `std` there is no source of
    /// randomness, and the default is derived from the schema's text (set
    /// one here when files must be distinguishable).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn sync_marker(mut self, sync: [u8; 16]) -> Self {
        self.sync = Some(sync);
        self
    }

    /// Adds a metadata entry. Keys starting with `avro.` are reserved by
    /// the specification and fail when the writer is created.
    ///
    /// Cost: O(key + value).
    #[must_use]
    pub fn metadata(mut self, key: impl Into<String>, value: impl Into<Vec<u8>>) -> Self {
        self.metadata.push((key.into(), value.into()));
        self
    }

    /// The reader limits the files must satisfy (default
    /// [`DecodeOptions::SPEC`]): the writer refuses a record that would make
    /// a file such a reader rejects (header and metadata size, block and
    /// total sizes, values encoded in zero bytes, nesting depth), so with
    /// the defaults every file it writes reads back with the default
    /// reader. Raise them together with the reader's to write larger files.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn reader_limits(mut self, reader: DecodeOptions) -> Self {
        self.reader = reader;
        self
    }

    /// Options for encoding records.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn encode_options(mut self, encode: EncodeOptions) -> Self {
        self.encode = encode;
        self
    }
}

/// A sync marker: random with `std`, else derived from the schema text.
fn sync_marker(schema: &Schema) -> [u8; 16] {
    #[cfg(feature = "std")]
    {
        use core::hash::{BuildHasher, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut out = [0u8; 16];
        for (i, half) in out.chunks_mut(8).enumerate() {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(now);
            h.write_u64(n);
            h.write_usize(i);
            half.copy_from_slice(&h.finish().to_le_bytes());
        }
        let _ = schema;
        out
    }
    #[cfg(not(feature = "std"))]
    {
        let a = crate::canonical::fingerprint64(schema.text().as_bytes());
        let b = crate::canonical::fingerprint64(&a.to_le_bytes());
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&a.to_le_bytes());
        out[8..].copy_from_slice(&b.to_le_bytes());
        out
    }
}

/// The sans-IO writing core: it encodes records into a block, frames full
/// blocks, and keeps the framed bytes until the destination has accepted
/// them (`outstanding`, `accepted`), so a failed or cancelled write loses
/// nothing and a retry resumes where it stopped.
pub(crate) struct WriteCore {
    pub(crate) schema: Schema,
    options: WriterOptions,
    sync: [u8; 16],
    block: Vec<u8>,
    count: u64,
    /// Framed bytes (the header, then each block's count and size, its
    /// data and its sync marker, as separate pieces so a block's data is
    /// delivered from its own buffer, never copied) not yet all accepted.
    out: alloc::collections::VecDeque<Vec<u8>>,
    /// How many bytes of the first piece the destination has accepted.
    sent: usize,
    /// A data error (compression) that every later call reports.
    failed: Option<Error>,
    /// What a default reader will have counted after the records so far:
    /// values decoded from zero bytes, and block data bytes.
    zero_size_items: u64,
    total: usize,
    /// Where the block ended before a record still being encoded (an async
    /// append that was cancelled): rolled back by the next call.
    partial: Option<usize>,
    /// The block being compressed, and its record count.
    compressing: Option<(compress::Compressor, u64)>,
}

/// A raw (already encoded) record being copied in steps.
pub(crate) struct RawJob<'a> {
    rest: &'a [u8],
    zero: u64,
}

/// A record being appended in steps (async writers).
pub(crate) struct AppendJob<'a> {
    datum: &'a Datum,
    job: crate::encode::EncodeJob<'a>,
    start: usize,
    opts: EncodeOptions,
    zero_left: u64,
    root_charge: u64,
    file_room: usize,
    room: usize,
}

impl WriteCore {
    /// Checks the options; the header becomes the first outstanding bytes.
    /// Nothing is written.
    ///
    /// Cost: linear in the schema text and the metadata.
    pub(crate) fn new(schema: &Schema, options: &WriterOptions) -> Result<WriteCore, Error> {
        let codec_name: String = match (options.codec, &options.custom) {
            (Codec::Custom, Some(c)) => c.name().to_owned(),
            (Codec::Custom, None) => return Err(Error::UnsupportedCodec("custom".into())),
            (c, _) if !c.is_supported() => return Err(Error::UnsupportedCodec(c.name().into())),
            (c, _) => c.name().to_owned(),
        };
        let mut keys: HashSet<&str> = HashSet::new();
        for (k, _) in &options.metadata {
            if k.starts_with("avro.") || !keys.insert(k.as_str()) {
                return Err(Error::BadHeader {
                    offset: 0,
                    message: format!(
                        "metadata key {} is reserved or repeated",
                        crate::error::excerpt(k)
                    ),
                });
            }
        }
        if options.metadata.len() + 2 > options.reader.max_metadata_entries {
            return Err(Error::LimitExceeded {
                offset: 0,
                block: None,
                message: "more metadata entries than readers accept".into(),
            });
        }
        // The header's length, from the parts' lengths, before anything
        // is copied (checked arithmetic: lengths come from the caller).
        let entry = |k: usize, v: usize| -> Option<usize> {
            crate::encode::long_len(k as i64)
                .checked_add(k)?
                .checked_add(crate::encode::long_len(v as i64))?
                .checked_add(v)
        };
        let mut len =
            Some(4usize + crate::encode::long_len((options.metadata.len() + 2) as i64) + 1 + 16);
        for (k, v) in [
            ("avro.schema", schema.text().len()),
            ("avro.codec", codec_name.len()),
        ]
        .into_iter()
        .map(|(k, v)| (k.len(), v))
        .chain(options.metadata.iter().map(|(k, v)| (k.len(), v.len())))
        {
            len = len.and_then(|l| l.checked_add(entry(k, v)?));
        }
        if len.is_none_or(|l| l > options.reader.max_header_size) {
            return Err(Error::LimitExceeded {
                offset: 0,
                block: None,
                message: format!(
                    "the header would be longer than the {} bytes readers accept",
                    options.reader.max_header_size
                ),
            });
        }
        // Its readers must be able to afford the codec's memory.
        let memory = compress::decoder_memory(options.codec, options.level);
        if memory > options.reader.max_codec_memory {
            return Err(Error::LimitExceeded {
                offset: 0,
                block: None,
                message: format!(
                    "{} at this level needs {memory} bytes to decode; its readers allow {}",
                    options.codec, options.reader.max_codec_memory
                ),
            });
        }
        // The embedded schema must be one its readers accept.
        Schema::parse_with(schema.text(), &options.reader.schema)?;
        let sync = options.sync.unwrap_or_else(|| sync_marker(schema));
        let mut h = MAGIC.to_vec();
        let entries = options.metadata.len() + 2;
        put_long(&mut h, entries as i64);
        put_bytes(&mut h, b"avro.schema");
        put_bytes(&mut h, schema.text().as_bytes());
        put_bytes(&mut h, b"avro.codec");
        put_bytes(&mut h, codec_name.as_bytes());
        for (k, v) in &options.metadata {
            put_bytes(&mut h, k.as_bytes());
            put_bytes(&mut h, v);
        }
        put_long(&mut h, 0);
        h.extend_from_slice(&sync);
        if h.len() > options.reader.max_header_size {
            return Err(Error::LimitExceeded {
                offset: 0,
                block: None,
                message: format!(
                    "the header would be longer than the {} bytes readers accept",
                    options.reader.max_header_size
                ),
            });
        }
        Ok(WriteCore {
            schema: schema.clone(),
            options: options.clone(),
            sync,
            block: Vec::new(),
            count: 0,
            out: alloc::collections::VecDeque::from([h]),
            sent: 0,
            failed: None,
            zero_size_items: 0,
            total: 0,
            partial: None,
            compressing: None,
        })
    }

    /// The sticky data error, if any.
    pub(crate) fn check(&self) -> Result<(), Error> {
        match &self.failed {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// The next framed bytes the destination has not accepted yet (one
    /// piece; empty when everything was accepted). O(1).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn outstanding(&self) -> &[u8] {
        self.out.front().map_or(&[], |p| &p[self.sent..])
    }

    /// All framed bytes not accepted yet. O(pieces).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn outstanding_len(&self) -> usize {
        self.out.iter().map(Vec::len).sum::<usize>() - self.sent
    }

    /// The destination accepted `n` more bytes of [`WriteCore::outstanding`].
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn accepted(&mut self, n: usize) {
        let Some(front) = self.out.front() else {
            return;
        };
        self.sent = (self.sent + n).min(front.len());
        if self.sent == front.len() {
            self.out.pop_front();
            self.sent = 0;
            // Empty pieces are never left at the front.
            while self.out.front().is_some_and(Vec::is_empty) {
                self.out.pop_front();
            }
        }
    }

    /// Appends all outstanding bytes to `dst` (in-memory output).
    pub(crate) fn drain_into(&mut self, dst: &mut Vec<u8>) {
        while let Some(p) = self.out.pop_front() {
            if dst.is_empty() && self.sent == 0 {
                *dst = p;
            } else {
                dst.extend_from_slice(&p[self.sent..]);
            }
            self.sent = 0;
        }
    }

    /// Queues framed bytes behind the outstanding ones. O(1).
    fn queue(&mut self, piece: Vec<u8>) {
        if !piece.is_empty() {
            self.out.push_back(piece);
        }
    }

    /// Undoes the bytes of a record whose (async) append did not finish.
    fn rollback(&mut self) {
        if let Some(len) = self.partial.take() {
            self.block.truncate(len);
        }
    }

    fn too_many(&self) -> Error {
        Error::LimitExceeded {
            offset: 0,
            block: None,
            message: format!(
                "the file would hold more than the {} values encoded in zero bytes that its readers accept",
                self.options.reader.max_zero_size_items
            ),
        }
    }

    fn too_large(&self) -> Error {
        Error::LimitExceeded {
            offset: 0,
            block: None,
            message: format!(
                "the file would hold more than the {} bytes of block data its readers accept",
                self.options.reader.max_total_size
            ),
        }
    }

    /// Starts appending a record: checks what can be checked before
    /// encoding and returns the job to step (see [`WriteCore::append`]).
    pub(crate) fn append_begin<'a>(&mut self, d: &'a Datum) -> Result<AppendJob<'a>, Error> {
        self.check()?;
        self.rollback();
        let reader = self.options.reader;
        let root = self.schema.root();
        // A record of a zero-size root type is one value decoded from no
        // bytes (the reader counts it per block); its parts are counted
        // while it is encoded, as the decoder counts them.
        let root_charge = u64::from(self.schema.min_size(root) == 0);
        let left = reader
            .max_zero_size_items
            .saturating_sub(self.zero_size_items);
        if root_charge > left {
            return Err(self.too_many());
        }
        let file_room = reader
            .max_total_size
            .saturating_sub(self.total)
            .saturating_sub(self.block.len());
        let room = reader
            .max_block_size
            .saturating_sub(self.block.len())
            .min(file_room);
        let opts = self
            .options
            .encode
            .max_output_len(self.options.encode.max_output_len.min(room))
            .max_depth(self.options.encode.max_depth.min(reader.max_depth));
        self.partial = Some(self.block.len());
        Ok(AppendJob {
            datum: d,
            job: crate::encode::EncodeJob::new(root, d),
            start: self.block.len(),
            opts,
            zero_left: left - root_charge,
            root_charge,
            file_room,
            room,
        })
    }

    /// Encodes (part of) the record of `a` into the block, spending
    /// `work`. `Ok(true)`: the record was accepted (and a full block's
    /// compression started when no other is running). An error rejects the
    /// record and leaves the block as it was.
    pub(crate) fn append_step(
        &mut self,
        a: &mut AppendJob<'_>,
        work: &mut u64,
    ) -> Result<bool, Error> {
        let r = crate::encode::encode_step(
            &mut self.block,
            &self.schema,
            &mut a.job,
            &a.opts,
            a.start,
            a.zero_left,
            work,
        );
        match r {
            Ok(false) => Ok(false),
            Ok(true) => {
                self.partial = None;
                self.zero_size_items = self
                    .zero_size_items
                    .saturating_add(a.job.zero_used)
                    .saturating_add(a.root_charge);
                self.count += 1;
                if self.full() && self.compressing.is_none() {
                    self.start_frame()?;
                }
                Ok(true)
            }
            Err(e) => {
                self.block.truncate(a.start);
                self.partial = None;
                match e {
                    Error::OutputLimitExceeded { .. }
                        if self.count > 0 && a.file_room > a.room && self.compressing.is_none() =>
                    {
                        // It may fit in a block of its own: close this one
                        // and start again in an empty block.
                        self.start_frame()?;
                        let fresh = self.append_begin(a.datum)?;
                        *a = fresh;
                        Ok(false)
                    }
                    Error::OutputLimitExceeded { .. }
                        if a.file_room <= a.room
                            && a.file_room < self.options.encode.max_output_len =>
                    {
                        Err(self.too_large())
                    }
                    Error::LimitExceeded { .. } => Err(self.too_many()),
                    e => Err(e),
                }
            }
        }
    }

    /// Encodes a record into the current block, framing (and compressing)
    /// the block when it is full. The record is rejected (nothing changes)
    /// when it does not match the schema, or would make a file its reader
    /// limits reject. Callers deliver outstanding bytes first, so they hold
    /// at most the header and one block.
    ///
    /// Cost: as [`encode_datum`](crate::encode_datum), plus a block's
    /// compression when it is full.
    pub(crate) fn append(&mut self, d: &Datum) -> Result<(), Error> {
        self.finish_compression()?;
        let mut a = self.append_begin(d)?;
        let mut work = u64::MAX;
        loop {
            if self.append_step(&mut a, &mut work)? {
                break;
            }
            // A block was started for the record: compress the last one.
            self.finish_compression()?;
            work = u64::MAX;
        }
        self.finish_compression()
    }

    /// Adds a record already encoded with the writer's schema. Checked:
    /// the block, file and per-record zero-size limits of the reader (a
    /// record of a zero-size root type counts one value, as the reader
    /// counts it). Not checked: that the bytes are a value of the schema,
    /// and the values encoded inside them.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn append_encoded(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut job = self.append_encoded_begin(bytes)?;
        let mut work = u64::MAX;
        while !self.append_encoded_step(&mut job, &mut work)? {
            work = u64::MAX;
        }
        Ok(())
    }

    /// Starts a raw append (see [`WriteCore::append_encoded`]): the checks,
    /// and a new block when the record does not fit in this one. The bytes
    /// are then copied by [`WriteCore::append_encoded_step`].
    ///
    /// Cost: O(1), plus a running compression finished at once (async
    /// writers have none running here: they are ready first).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn append_encoded_begin<'a>(
        &mut self,
        bytes: &'a [u8],
    ) -> Result<RawJob<'a>, Error> {
        self.check()?;
        self.rollback();
        let reader = self.options.reader;
        let file = self
            .total
            .saturating_add(self.block.len())
            .saturating_add(bytes.len());
        if file > reader.max_total_size {
            return Err(self.too_large());
        }
        let zero_root = self.schema.min_size(self.schema.root()) == 0;
        let zero = self.zero_size_items.saturating_add(u64::from(zero_root));
        if zero > reader.max_zero_size_items {
            return Err(self.too_many());
        }
        if self.block.len().saturating_add(bytes.len()) > reader.max_block_size {
            if self.count > 0 {
                if self.compressing.is_some() {
                    self.finish_compression()?;
                }
                self.start_frame()?;
            }
            if bytes.len() > reader.max_block_size {
                return Err(Error::OutputLimitExceeded {
                    limit: reader.max_block_size,
                });
            }
        }
        self.partial = Some(self.block.len());
        Ok(RawJob { rest: bytes, zero })
    }

    /// Copies (part of) a raw record into the block, `PAYLOAD_STEP` bytes
    /// per unit plus one per 64 bytes from `work`. `Ok(true)`: accepted. A
    /// cancelled append is rolled back by the next call.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn append_encoded_step(
        &mut self,
        job: &mut RawJob<'_>,
        work: &mut u64,
    ) -> Result<bool, Error> {
        while !job.rest.is_empty() {
            if *work == 0 {
                return Ok(false);
            }
            let n = job.rest.len().min(crate::decode::PAYLOAD_STEP);
            self.block.extend_from_slice(&job.rest[..n]);
            job.rest = &job.rest[n..];
            *work = work.saturating_sub(1 + (n / 64) as u64);
        }
        self.partial = None;
        self.zero_size_items = job.zero;
        self.count += 1;
        if self.full() && self.compressing.is_none() {
            self.start_frame()?;
        }
        Ok(true)
    }

    /// Finishes running compression, and frames a full block (sync
    /// writers, after a raw append).
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn settle(&mut self) -> Result<(), Error> {
        self.finish_compression()?;
        if self.full() {
            self.start_frame()?;
            self.finish_compression()?;
        }
        Ok(())
    }

    fn full(&self) -> bool {
        self.count > 0
            && (self.block.len() >= self.options.block_size
                || self.count >= self.options.max_block_records)
    }

    /// Starts compressing the current block (no other may be running).
    fn start_frame(&mut self) -> Result<(), Error> {
        if self.count == 0 {
            return Ok(());
        }
        let block = core::mem::take(&mut self.block);
        self.total += block.len();
        let c = compress::Compressor::new(
            self.options.codec,
            self.options.custom.as_ref(),
            block,
            self.options.level,
        );
        let c = match c {
            Ok(c) => c,
            Err(message) => return Err(self.fail(message)),
        };
        self.compressing = Some((c, self.count));
        self.count = 0;
        Ok(())
    }

    /// Records a compression failure (sticky).
    fn fail(&mut self, message: String) -> Error {
        let e = Error::Codec {
            block: 0,
            offset: 0,
            message,
        };
        self.failed = Some(e.clone());
        e
    }

    /// Advances the running compression, spending `work`; when it is done
    /// the framed block joins the outstanding bytes. `Ok(true)`: nothing is
    /// being compressed.
    pub(crate) fn pump(&mut self, work: &mut u64) -> Result<bool, Error> {
        self.check()?;
        let Some((c, _)) = &mut self.compressing else {
            return Ok(true);
        };
        loop {
            match c.step(work) {
                Ok(true) => break,
                Ok(false) if *work == 0 => return Ok(false),
                Ok(false) => {}
                Err(m) => {
                    self.compressing = None;
                    return Err(self.fail(m));
                }
            }
        }
        let Some((c, count)) = self.compressing.take() else {
            return Ok(true);
        };
        let data = c.finish();
        if data.len() > self.options.reader.max_compressed_block_size {
            return Err(self.fail("the compressed block is larger than readers accept".into()));
        }
        // Count and size, the data in its own buffer, the sync marker:
        // nothing is copied.
        let mut head = Vec::with_capacity(20);
        put_long(&mut head, count as i64);
        put_long(&mut head, data.len() as i64);
        self.queue(head);
        self.queue(data);
        self.queue(self.sync.to_vec());
        Ok(true)
    }

    fn finish_compression(&mut self) -> Result<(), Error> {
        let mut work = u64::MAX;
        while !self.pump(&mut work)? {
            work = u64::MAX;
        }
        Ok(())
    }

    /// Async writers before accepting a record or finishing: advances
    /// compression and frames a full block, spending `work`. `Ok(true)`:
    /// idle (only delivery may remain).
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn ready_step(&mut self, finishing: bool, work: &mut u64) -> Result<bool, Error> {
        self.check()?;
        self.rollback();
        loop {
            if !self.pump(work)? {
                return Ok(false);
            }
            if (self.full() || (finishing && self.count > 0)) && *work > 0 {
                self.start_frame()?;
                continue;
            }
            return Ok(!(self.full() || (finishing && self.count > 0)));
        }
    }

    /// Frames the current block (count, size, data, sync) into the
    /// outstanding bytes, compressing it at once. A compression failure is
    /// a data error: it is kept and reported by every later call.
    pub(crate) fn frame(&mut self) -> Result<(), Error> {
        self.check()?;
        self.rollback();
        self.finish_compression()?;
        self.start_frame()?;
        self.finish_compression()
    }

    /// Records in the current, unframed block.
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn pending(&self) -> u64 {
        self.count
    }
}

/// A finishing writer whose destination failed: the error, and the writer,
/// whose outstanding bytes a later [`finish`](crate::ContainerWriter::finish)
/// (or `flush`) retries. Converts into the [`Error`] with `?`.
#[derive(Debug)]
pub struct FinishError<T> {
    writer: Box<T>,
    error: Error,
}

impl<T> FinishError<T> {
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) fn new(writer: T, error: Error) -> Self {
        FinishError {
            writer: Box::new(writer),
            error,
        }
    }

    /// The error. O(1).
    pub fn error(&self) -> &Error {
        &self.error
    }

    /// The writer, to retry. O(1).
    pub fn into_writer(self) -> T {
        *self.writer
    }

    /// The error and the writer. O(1).
    pub fn into_parts(self) -> (Error, T) {
        (self.error, *self.writer)
    }
}

impl<T> core::fmt::Display for FinishError<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.error, f)
    }
}

impl<T: core::fmt::Debug> core::error::Error for FinishError<T> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl<T> From<FinishError<T>> for Error {
    fn from(e: FinishError<T>) -> Error {
        e.error
    }
}

/// Writes a whole object container file of `records`.
///
/// ```
/// use utilify_avro::{read_container, write_container, Codec, Datum, DecodeOptions, Schema, WriterOptions};
///
/// let schema = Schema::parse(r#"["null","string"]"#)?;
/// let records = [Datum::Union(1, Box::new(Datum::String("a".into()))), Datum::Union(0, Box::new(Datum::Null))];
/// let file = write_container(&schema, &records, &WriterOptions::new().codec(Codec::Deflate))?;
/// let c = read_container(&file, &DecodeOptions::SPEC)?;
/// assert_eq!(c.records, records);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Cost
///
/// Linear in the encoded records (plus compression); the output is built in
/// memory. For bounded memory use [`ContainerWriter`] (with `std`).
pub fn write_container(
    schema: &Schema,
    records: &[Datum],
    options: &WriterOptions,
) -> Result<Vec<u8>, Error> {
    let mut core = WriteCore::new(schema, options)?;
    let mut out = Vec::new();
    for r in records {
        core.append(r)?;
        core.drain_into(&mut out);
    }
    core.frame()?;
    core.drain_into(&mut out);
    Ok(out)
}

#[cfg(feature = "std")]
pub use self::io::{ContainerReader, ContainerWriter};

#[cfg(feature = "std")]
mod io {
    use super::*;
    use std::io::{Read, Write};

    /// Bytes read per call into the scratch buffer.
    pub(crate) const READ_CHUNK: usize = 16 << 10;

    /// A buffer of input bytes with a consumed prefix. Reads go into a
    /// bounded scratch buffer and only the bytes that arrived are kept, so
    /// the buffer never grows ahead of the input (a block that claims a huge
    /// size costs only what is really sent), and nothing uncommitted is left
    /// in it if a read fails or an async read is cancelled.
    #[derive(Default)]
    pub(crate) struct InBuf {
        pub(crate) buf: Vec<u8>,
        pub(crate) start: usize,
        pub(crate) eof: bool,
        pub(crate) scratch: Vec<u8>,
    }

    impl InBuf {
        pub(crate) fn avail(&self) -> &[u8] {
            &self.buf[self.start..]
        }

        pub(crate) fn consume(&mut self, n: usize) {
            self.start += n;
            if self.start == self.buf.len() {
                self.buf.clear();
                self.start = 0;
            } else if self.start > self.buf.len() / 2 && self.start > 4096 {
                self.buf.drain(..self.start);
                self.start = 0;
            }
        }

        /// The scratch buffer for one read.
        pub(crate) fn scratch(&mut self) -> &mut [u8] {
            if self.scratch.len() < READ_CHUNK {
                self.scratch.resize(READ_CHUNK, 0);
            }
            &mut self.scratch[..]
        }

        /// Commits `n` bytes read into the scratch buffer (0: end of input).
        pub(crate) fn commit(&mut self, n: usize) {
            if n == 0 {
                self.eof = true;
            } else {
                self.buf.extend_from_slice(&self.scratch[..n]);
            }
        }
    }

    /// Reads into `b` until it holds `need` bytes or the input ends.
    /// `Interrupted` is retried; another error leaves `b` as it was.
    fn fill<R: Read>(r: &mut R, b: &mut InBuf, need: usize) -> Result<(), Error> {
        while !b.eof && b.avail().len() < need {
            let n = loop {
                match r.read(b.scratch()) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            };
            b.commit(n);
        }
        Ok(())
    }

    /// A streaming container reader over [`std::io::Read`]: records come
    /// one at a time, decoded from one buffered block.
    ///
    /// ```
    /// use utilify_avro::{write_container, ContainerReader, Datum, DecodeOptions, Schema, WriterOptions};
    ///
    /// let schema = Schema::parse(r#""long""#)?;
    /// let records: Vec<Datum> = (0..1000).map(Datum::Long).collect();
    /// let file = write_container(&schema, &records, &WriterOptions::new().block_size(100))?;
    /// let reader = ContainerReader::new(&file[..], DecodeOptions::SPEC)?;
    /// let read: Result<Vec<Datum>, _> = reader.collect();
    /// assert_eq!(read?, records);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Errors: an error about the data ends the reader (later calls return
    /// `None`); an I/O error from the wrapped reader does not, and the next
    /// call retries the read.
    ///
    /// # Cost
    ///
    /// Memory: the header (at most `max_header_size`), then one block as
    /// stored (at most `max_compressed_block_size`, buffered only as its
    /// bytes arrive, in reads of 16 KiB) and decompressed (at most
    /// `max_block_size`), and the current record. The limits of
    /// [`read_container`] apply, cumulatively over the file
    /// (`max_total_size`, `max_zero_size_items`): raise them to stream
    /// files larger than 1 GiB decompressed; memory stays bounded by the
    /// block limits. Time linear in the input and the records.
    pub struct ContainerReader<R> {
        inner: R,
        buf: InBuf,
        feed: Feed,
    }

    impl<R: Read> ContainerReader<R> {
        /// Reads the header. `options` is [`DecodeOptions`] or
        /// [`ReadOptions`].
        ///
        /// Cost: the header, as in [`read_container`].
        pub fn new(inner: R, options: impl Into<ReadOptions>) -> Result<Self, Error> {
            let options = options.into();
            let mut inner = inner;
            let mut buf = InBuf::default();
            let mut scan = HeaderScan::default();
            while let Some(need) = scan.advance(buf.avail(), &options.decode)? {
                if buf.eof {
                    break;
                }
                fill(&mut inner, &mut buf, need)?;
            }
            let (header, len) = parse_header(buf.avail(), &options.decode, &options.codecs)?;
            buf.consume(len);
            let feed = Feed::new(header, len, &options)?;
            Ok(ContainerReader { inner, buf, feed })
        }

        /// The next record, `None` after the last (or after an error about
        /// the data).
        ///
        /// Cost: one record's decoding, plus reading and decompressing the
        /// next block when the current one is used up.
        pub fn next_record(&mut self) -> Option<Result<Datum, Error>> {
            loop {
                let mut work = u64::MAX;
                let r = self.feed.next(self.buf.avail(), self.buf.eof, &mut work);
                match r {
                    Ok((event, used)) => {
                        self.buf.consume(used);
                        match event {
                            Event::Record(d) => return Some(Ok(d)),
                            Event::Progress | Event::Yield => {}
                            Event::End => return None,
                            Event::Need(n) => {
                                if let Err(e) = fill(&mut self.inner, &mut self.buf, n) {
                                    return Some(Err(e));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        // A data error ends the reader: its input is not needed.
                        self.buf = InBuf::default();
                        return Some(Err(e));
                    }
                }
            }
        }
    }

    impl<R> ContainerReader<R> {
        /// The writer's schema (from `avro.schema`). O(1).
        pub fn writer_schema(&self) -> &Schema {
            &self.feed.header.schema
        }

        /// The schema of the records produced: the reader's schema with
        /// [`ReadOptions::reader_schema`], else the writer's. O(1).
        pub fn schema(&self) -> &Schema {
            self.feed.record_schema()
        }

        /// The block codec. O(1).
        pub fn codec(&self) -> Codec {
            self.feed.header.codec
        }

        /// All header metadata entries in file order. O(1).
        pub fn metadata(&self) -> &[(String, Vec<u8>)] {
            &self.feed.header.metadata
        }

        /// The value of a metadata key. O(number of entries).
        pub fn metadata_value(&self, key: &str) -> Option<&[u8]> {
            metadata_value(&self.feed.header.metadata, key)
        }

        /// The sync marker. O(1).
        pub fn sync_marker(&self) -> [u8; 16] {
            self.feed.header.sync
        }

        /// Complete blocks read so far. O(1).
        pub fn blocks(&self) -> usize {
            self.feed.blocks()
        }

        /// Whether the input ended inside a block (only with
        /// [`DecodeOptions::allow_truncated`]). O(1).
        pub fn truncated(&self) -> bool {
            self.feed.truncated
        }

        /// The underlying reader (buffered input is dropped). O(1).
        pub fn into_inner(self) -> R {
            self.inner
        }
    }

    impl<R: Read> Iterator for ContainerReader<R> {
        type Item = Result<Datum, Error>;
        fn next(&mut self) -> Option<Self::Item> {
            self.next_record()
        }
    }

    /// A streaming container writer over [`std::io::Write`].
    ///
    /// Nothing is written when it is created; the header and each full
    /// block are kept until the wrapped writer has accepted them, and
    /// written by the next call (`append`, `flush` or `finish`). So:
    ///
    /// - `append` returning `Err` means the record was **not** accepted
    ///   (it did not match the schema, or the previous output could not be
    ///   written); retrying it is correct;
    /// - an I/O error leaves the outstanding bytes in place, and a retry
    ///   resumes exactly where the wrapped writer stopped (partial writes
    ///   included): `Ok` from `flush` or `finish` means every byte was
    ///   written;
    /// - a compression failure is a data error: every later call returns
    ///   it again.
    ///
    /// Dropping an unfinished writer flushes it, ignoring errors; call
    /// [`ContainerWriter::finish`] to see them.
    ///
    /// # Cost
    ///
    /// Memory: the header and one framed block awaiting the writer, plus
    /// the block being filled (about [`WriterOptions::block_size`] and one
    /// record). Time linear in the records (plus compression).
    pub struct ContainerWriter<W: Write> {
        inner: Option<W>,
        core: WriteCore,
    }

    impl<W: Write> core::fmt::Debug for ContainerWriter<W> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("ContainerWriter")
                .field("pending", &self.core.pending())
                .field("outstanding", &self.core.outstanding_len())
                .finish_non_exhaustive()
        }
    }

    impl<W: Write> ContainerWriter<W> {
        /// Checks the options; writes nothing yet.
        ///
        /// Cost: linear in the schema text and metadata.
        pub fn new(inner: W, schema: &Schema, options: &WriterOptions) -> Result<Self, Error> {
            let core = WriteCore::new(schema, options)?;
            Ok(ContainerWriter {
                inner: Some(inner),
                core,
            })
        }

        /// Writes the outstanding bytes, resuming after partial writes.
        fn deliver(&mut self) -> Result<(), Error> {
            let Some(w) = self.inner.as_mut() else {
                return Err(Error::Custom("writer already finished".into()));
            };
            while !self.core.outstanding().is_empty() {
                match w.write(self.core.outstanding()) {
                    Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
                    Ok(n) => self.core.accepted(n),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
        }

        /// Appends a record (checked against the schema, see
        /// [`encode_datum`](crate::encode_datum)), after writing what is
        /// outstanding. `Err`: the record was not accepted.
        ///
        /// Cost: the record's encoding; a block's compression when it fills
        /// up; the outstanding block's write.
        pub fn append(&mut self, record: &Datum) -> Result<(), Error> {
            self.core.check()?;
            self.deliver()?;
            self.core.append(record)
        }

        /// Appends a record already in the binary encoding of the writer's
        /// schema (not checked: invalid bytes make an unreadable file).
        ///
        /// Cost: a copy of `bytes`; as [`ContainerWriter::append`].
        pub fn append_encoded(&mut self, bytes: &[u8]) -> Result<(), Error> {
            self.core.check()?;
            self.deliver()?;
            self.core.append_encoded(bytes)?;
            self.core.settle()
        }

        /// Frames the pending block, writes everything outstanding and
        /// flushes the wrapped writer. Retry after an I/O error.
        ///
        /// Cost: one block's compression and write.
        pub fn flush(&mut self) -> Result<(), Error> {
            self.core.check()?;
            self.deliver()?;
            self.core.frame()?;
            self.deliver()?;
            if let Some(w) = self.inner.as_mut() {
                w.flush()?;
            }
            Ok(())
        }

        /// Finishes the container: frames the pending block, writes
        /// everything and flushes (an object container has no trailer).
        /// Retry after an I/O error. Mirrors the async `close`.
        ///
        /// Cost: as [`ContainerWriter::flush`].
        pub fn close(&mut self) -> Result<(), Error> {
            self.flush()
        }

        /// The wrapped writer, without writing anything (bytes not yet
        /// written are dropped; call [`ContainerWriter::close`] first).
        /// O(1).
        pub fn into_inner(mut self) -> W {
            // Only `finish` takes the writer out, and it consumes `self`.
            #[allow(clippy::expect_used)]
            self.inner
                .take()
                .expect("a live ContainerWriter holds its writer")
        }

        /// [`ContainerWriter::flush`], then returns the wrapped writer. On
        /// failure the writer comes back inside the [`FinishError`], to
        /// retry.
        ///
        /// Cost: as [`ContainerWriter::flush`].
        pub fn finish(mut self) -> Result<W, FinishError<Self>> {
            match self.flush() {
                Ok(()) => match self.inner.take() {
                    Some(w) => Ok(w),
                    None => Err(FinishError::new(
                        self,
                        Error::Custom("writer already finished".into()),
                    )),
                },
                Err(e) => Err(FinishError::new(self, e)),
            }
        }

        /// The writer's schema. O(1).
        pub fn schema(&self) -> &Schema {
            &self.core.schema
        }

        /// Records appended but not yet framed in a block. O(1).
        pub fn pending(&self) -> u64 {
            self.core.pending()
        }
    }

    impl<W: Write> Drop for ContainerWriter<W> {
        fn drop(&mut self) {
            if self.inner.is_some() {
                let _ = self.flush();
            }
        }
    }
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) use io::InBuf;
