//! A `tokio_util::codec` for single-object encoded messages (feature
//! `tokio-util`; § Single-object encoding).
//!
//! Single-object messages carry no length: a message ends where its value
//! ends. The decoder finds the end with a resumable scanner that steps over
//! complete tokens of the encoding as bytes arrive (never re-reading them),
//! then decodes the message once: work is linear in the bytes received, and
//! a message is returned as soon as its last byte is there.
//!
//! `tokio_util` codecs are synchronous by contract, so one message is
//! handled per call; [`DEFAULT_MAX_MESSAGE_LEN`] (1 MiB) bounds it. The
//! frame-only [`SingleObjectFrameCodec`] returns raw messages without
//! decoding them.

use bytes::{Buf, BytesMut};

use crate::datum::Datum;
use crate::decode::DecodeOptions;
use crate::encode::{EncodeOptions, SINGLE_OBJECT_MARKER};
use crate::error::Error;
use crate::prelude::*;
use crate::schema::{Schema, Type, TypeId};

/// A frame of the length scanner.
#[derive(Debug, Clone)]
enum SFrame {
    Record { ty: TypeId, next: usize },
    Array { items: TypeId, left: u64 },
    Map { values: TypeId, left: u64 },
}

/// Finds the end of one binary value, resumably.
#[derive(Debug, Clone, Default)]
struct Scan {
    /// Bytes stepped over (complete tokens only).
    pos: usize,
    stack: Vec<SFrame>,
    /// The value to step over next (`None` with an empty stack: not
    /// started, or done).
    pending: Option<TypeId>,
    /// A map key is to be stepped over before the pending value.
    key: bool,
    started: bool,
    zero_size_items: u64,
    /// Logical work units of the values stepped over, counted only when a
    /// value (or key) is complete, exactly as the decoder and encoder count
    /// them: so the count does not depend on how the input is chunked.
    work: u64,
}

/// A varint at `b[at..]`: its value and length, `None` if incomplete.
fn varint(b: &[u8], at: usize) -> Result<Option<(i64, usize)>, Error> {
    let mut v: u64 = 0;
    for (i, &x) in b.get(at..).unwrap_or(&[]).iter().enumerate() {
        if i == 10 || (i == 9 && x > 1) {
            return Err(Error::VarintOverflow {
                offset: at,
                block: None,
            });
        }
        v |= u64::from(x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Ok(Some((((v >> 1) as i64) ^ -((v & 1) as i64), i + 1)));
        }
    }
    Ok(None)
}

impl Scan {
    /// Counts values decoded from no bytes, as the decoder does.
    fn charge(&mut self, n: u64, opts: &DecodeOptions) -> Result<(), Error> {
        let at = self.pos;
        self.charge_at(n, opts, at)
    }

    /// [`Scan::charge`], reporting offset `at` (where the decoder would).
    fn charge_at(&mut self, n: u64, opts: &DecodeOptions, at: usize) -> Result<(), Error> {
        self.zero_size_items = self.zero_size_items.saturating_add(n);
        if self.zero_size_items > opts.max_zero_size_items {
            return Err(Error::LimitExceeded {
                offset: at,
                block: None,
                message: "too many values encoded in zero bytes".into(),
            });
        }
        Ok(())
    }

    fn begin(&mut self, root: TypeId) {
        if !self.started {
            self.started = true;
            self.pending = Some(root);
        }
    }

    /// Steps over a length-prefixed value (bytes, string, map key).
    fn counted(&mut self, b: &[u8]) -> Result<bool, Error> {
        let Some((n, l)) = varint(b, self.pos)? else {
            return Ok(false);
        };
        if n < 0 {
            return Err(Error::Invalid {
                offset: self.pos,
                block: None,
                message: format!("negative length {n}"),
            });
        }
        let end = (self.pos + l).checked_add(n as u64 as usize);
        match end {
            Some(e) if e <= b.len() => {
                self.pos = e;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Advances over `b` (the whole message so far); `Some(len)` once the
    /// value is complete.
    ///
    /// Cost: linear in the bytes not yet stepped over, plus one step per
    /// value (zero-size array items are skipped a block at a time and
    /// counted against `max_zero_size_items`).
    fn advance(
        &mut self,
        b: &[u8],
        schema: &Schema,
        opts: &DecodeOptions,
        limit: u64,
    ) -> Result<Option<usize>, Error> {
        use crate::decode::{COMPOSITE_EXTRA, WORK_ALLOC};
        let units = |s: &mut Scan, n: u64| {
            s.work = s.work.saturating_add(n);
            if s.work > limit {
                return Err(too_much_work(s.pos, limit));
            }
            Ok(())
        };
        loop {
            if self.key {
                if !self.counted(b)? {
                    return Ok(None);
                }
                self.key = false;
                units(self, WORK_ALLOC)?;
            }
            if let Some(ty) = self.pending {
                let fixed = |s: &mut Scan, n: usize| {
                    if b.len() - s.pos.min(b.len()) >= n {
                        s.pos += n;
                        true
                    } else {
                        false
                    }
                };
                let done = match schema.get(ty) {
                    Type::Null => true,
                    Type::Boolean => fixed(self, 1),
                    Type::Float => fixed(self, 4),
                    Type::Double => fixed(self, 8),
                    Type::Fixed(f) => fixed(self, f.size),
                    Type::Int | Type::Long | Type::Enum(_) => match varint(b, self.pos)? {
                        Some((_, l)) => {
                            self.pos += l;
                            true
                        }
                        None => false,
                    },
                    Type::Bytes | Type::String => self.counted(b)?,
                    Type::Union(branches) => match varint(b, self.pos)? {
                        Some((i, l)) => {
                            let Some(&bt) = usize::try_from(i).ok().and_then(|i| branches.get(i))
                            else {
                                return Err(Error::Invalid {
                                    offset: self.pos,
                                    block: None,
                                    message: format!("union index {i} out of range"),
                                });
                            };
                            self.pos += l;
                            self.pending = Some(bt);
                            units(self, 1 + COMPOSITE_EXTRA)?;
                            continue;
                        }
                        None => false,
                    },
                    // A record charges its zero-size parts as the decoder
                    // does (unless an enclosing record paid for it); one
                    // that encodes in no bytes is not walked at all.
                    Type::Record(r) if r.fields.is_empty() => {
                        if self.stack.len() >= opts.max_depth {
                            return Err(Error::DepthLimitExceeded {
                                offset: self.pos,
                                block: None,
                            });
                        }
                        true
                    }
                    Type::Record(_) if schema.min_size(ty) == 0 => {
                        if self.stack.len() >= opts.max_depth {
                            return Err(Error::DepthLimitExceeded {
                                offset: self.pos,
                                block: None,
                            });
                        }
                        // Prepaid when it is a record's field.
                        if !matches!(self.stack.last(), Some(SFrame::Record { .. })) {
                            self.charge(schema.zero_size_part(ty), opts)?;
                        }
                        true
                    }
                    Type::Record(_) | Type::Array(_) | Type::Map(_) => {
                        if matches!(schema.get(ty), Type::Record(_)) {
                            self.charge(schema.zero_size_part(ty), opts)?;
                        }
                        if self.stack.len() >= opts.max_depth {
                            return Err(Error::DepthLimitExceeded {
                                offset: self.pos,
                                block: None,
                            });
                        }
                        self.stack.push(match schema.get(ty) {
                            Type::Array(items) => SFrame::Array {
                                items: *items,
                                left: 0,
                            },
                            Type::Map(values) => SFrame::Map {
                                values: *values,
                                left: 0,
                            },
                            _ => SFrame::Record { ty, next: 0 },
                        });
                        true
                    }
                };
                if !done {
                    return Ok(None);
                }
                // The value's units, now that it is complete (or entered).
                let n = match schema.get(ty) {
                    Type::Bytes | Type::String | Type::Fixed(_) => 1 + WORK_ALLOC,
                    Type::Record(_) if schema.min_size(ty) == 0 => schema.zero_size_work(ty),
                    Type::Record(_) | Type::Array(_) | Type::Map(_) => 1 + COMPOSITE_EXTRA,
                    _ => 1,
                };
                units(self, n)?;
                self.pending = None;
            }
            // The next value of the top frame.
            let Some(top) = self.stack.last_mut() else {
                return Ok(Some(self.pos));
            };
            match top {
                SFrame::Record { ty, next } => {
                    let Type::Record(r) = schema.get(*ty) else {
                        return Ok(Some(self.pos));
                    };
                    match r.fields.get(*next) {
                        Some(f) => {
                            *next += 1;
                            self.pending = Some(f.ty);
                        }
                        None => {
                            self.stack.pop();
                        }
                    }
                }
                SFrame::Array { items, left }
                | SFrame::Map {
                    values: items,
                    left,
                } => {
                    if *left > 0 {
                        *left -= 1;
                        self.key = matches!(self.stack.last(), Some(SFrame::Map { .. }));
                        self.pending = self.stack.last().map(|f| match f {
                            SFrame::Array { items, .. } | SFrame::Map { values: items, .. } => {
                                *items
                            }
                            SFrame::Record { ty, .. } => *ty,
                        });
                        continue;
                    }
                    let item = *items;
                    let is_map = matches!(self.stack.last(), Some(SFrame::Map { .. }));
                    let Some((c, l)) = varint(b, self.pos)? else {
                        return Ok(None);
                    };
                    let mut used = l;
                    if c < 0 {
                        let Some((_, l2)) = varint(b, self.pos + l)? else {
                            return Ok(None);
                        };
                        used += l2;
                    }
                    let count_at = self.pos;
                    self.pos += used;
                    let count = c.unsigned_abs();
                    if count == 0 {
                        self.stack.pop();
                    } else if !is_map && schema.min_size(item) == 0 {
                        // Items that encode in zero bytes: the whole block.
                        let per = crate::decode::zero_size_item_charge(schema, item);
                        self.charge_at(per.saturating_mul(count), opts, count_at)?;
                        units(self, schema.zero_size_work(item).saturating_mul(count))?;
                    } else if let Some(SFrame::Array { left, .. } | SFrame::Map { left, .. }) =
                        self.stack.last_mut()
                    {
                        *left = count;
                    }
                }
            }
        }
    }
}

/// The error for a message that needs more than `limit` units of work.
fn too_much_work(offset: usize, limit: u64) -> Error {
    Error::LimitExceeded {
        offset,
        block: None,
        message: format!("a single-object message takes more than {limit} units of work"),
    }
}

/// The default limit on the work of one message
/// ([`SingleObjectCodec::max_message_work`],
/// [`SingleObjectFrameCodec::max_message_work`]): 2^20 units.
///
/// A unit is one value, three more per record, array, map or union, and
/// three more per `string`, `bytes` or `fixed` value or map key (values
/// that allocate). Encoding, scanning and decoding count exactly the same
/// units for a message, only for completed values, so a message the
/// encoder accepts is found and decoded within the same limit however its
/// bytes arrive. (Async container polls spend the same weights within
/// `POLL_WORK`, plus one unit per 64 bytes.) The message length alone does
/// not bound the work: a schema can wrap each byte's value in many records.
///
/// Worst decode call measured at the default (release build, Apple
/// M-series; scanning included; encoding and framing are faster):
///
/// | message | decode |
/// |---|---|
/// | 1,048,560 `int`s (1 MiB) | 7.9 ms |
/// | 262,000 one-character strings | 8.2 ms |
/// | 262,000 map entries with one-character keys | 7.5 ms |
/// | 10,000 `int`s each in 24 records | 7.0 ms |
/// | 1,048,000 `null`s | 6.1 ms |
/// | 262,000 one-byte `fixed`s | 5.0 ms |
pub const DEFAULT_MAX_MESSAGE_WORK: u64 = 1 << 20;

/// The default limit on the bytes of one message
/// ([`SingleObjectCodec::max_message_len`],
/// [`SingleObjectFrameCodec::max_message_len`]): 1 MiB.
///
/// `tokio_util` decoders and encoders are synchronous: one message is
/// found, decoded or encoded within one call (one poll of a `FramedRead` /
/// `FramedWrite`). This limit bounds that call: a 1 MiB message is decoded
/// in a few milliseconds in an optimised build (about 6 ms for a million
/// `int`s), and the zero-size budget
/// ([`DecodeOptions::max_zero_size_items`]) bounds values decoded from no
/// bytes. Raising it raises the work of one call in proportion.
pub const DEFAULT_MAX_MESSAGE_LEN: usize = 1 << 20;

/// One raw single-object message, as found by [`SingleObjectFrameCodec`]:
/// the marker, the schema fingerprint and the encoded body, not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleObjectFrame {
    fingerprint: u64,
    message: bytes::Bytes,
}

impl SingleObjectFrame {
    /// The fingerprint (CRC-64-AVRO) of the schema the body was written
    /// with. O(1).
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// The whole message: marker, fingerprint and body. O(1).
    pub fn message(&self) -> &[u8] {
        &self.message
    }

    /// The encoded value after the 10-byte marker and fingerprint. O(1).
    pub fn body(&self) -> &[u8] {
        &self.message[10..]
    }

    /// The whole message, without copying. O(1).
    pub fn into_message(self) -> bytes::Bytes {
        self.message
    }
}

/// Finds single-object messages of known schemas in a byte stream without
/// decoding them: a frame-only `tokio_util` codec yielding
/// [`SingleObjectFrame`]s (marker, fingerprint and body bytes), and writing
/// them back verbatim.
///
/// Single-object messages carry no length, so the end of each body is found
/// by stepping over its encoding with the schema (a resumable scan that
/// never re-reads bytes); the values are not built. Decode a frame later,
/// or elsewhere, with [`decode_single_object`](crate::decode_single_object)
/// or [`decode_datum_exact`](crate::decode_datum_exact).
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_avro::{codec::SingleObjectFrameCodec, Datum, Schema};
///
/// let schema = Schema::parse(r#""string""#)?;
/// let mut buf = BytesMut::from(&utilify_avro::encode_single_object(
///     &schema,
///     &Datum::String("hi".into()),
///     &utilify_avro::EncodeOptions::SPEC,
/// )?[..]);
/// let mut c = SingleObjectFrameCodec::new(schema)?;
/// let frame = c.decode(&mut buf)?.unwrap();
/// assert_eq!(frame.body(), b"\x04hi");
/// let mut out = BytesMut::new();
/// c.encode(&frame, &mut out)?;
/// assert_eq!(&out[..], frame.message());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct SingleObjectFrameCodec {
    schemas: Vec<(u64, Schema)>,
    decode: DecodeOptions,
    max_message_len: usize,
    max_message_work: u64,
    scan: Scan,
}

impl SingleObjectFrameCodec {
    /// A frame codec for one schema.
    ///
    /// Cost: the schema's fingerprint ([`Schema::fingerprint64`]).
    pub fn new(schema: Schema) -> Result<Self, Error> {
        Self::with_schemas([schema])
    }

    /// A frame codec for messages of any of `schemas`. Fails
    /// ([`Error::Custom`]) for an empty list.
    ///
    /// Cost: one fingerprint per schema.
    pub fn with_schemas(schemas: impl IntoIterator<Item = Schema>) -> Result<Self, Error> {
        let mut v = Vec::new();
        for s in schemas {
            v.push((s.fingerprint64().map_err(Error::Schema)?, s));
        }
        if v.is_empty() {
            return Err(Error::Custom("a single-object codec needs a schema".into()));
        }
        Ok(SingleObjectFrameCodec {
            schemas: v,
            decode: DecodeOptions::SPEC,
            max_message_len: DEFAULT_MAX_MESSAGE_LEN,
            max_message_work: DEFAULT_MAX_MESSAGE_WORK,
            scan: Scan::default(),
        })
    }

    /// Limits used while scanning (depth, zero-size values). O(1).
    #[must_use]
    pub fn decode_options(mut self, options: DecodeOptions) -> Self {
        self.decode = options;
        self
    }

    /// Limit on the bytes of one message, marker and fingerprint included
    /// (default [`DEFAULT_MAX_MESSAGE_LEN`], 1 MiB): a message longer than
    /// it is [`Error::LimitExceeded`] as soon as that many bytes are
    /// buffered. One call scans at most this many bytes.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_message_len(mut self, bytes: usize) -> Self {
        self.max_message_len = bytes;
        self
    }

    /// Limit on the work of finding one message (default
    /// [`DEFAULT_MAX_MESSAGE_WORK`], in the units described there): a
    /// message that needs more is [`Error::LimitExceeded`]. It bounds one
    /// call together with [`max_message_len`](Self::max_message_len).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_message_work(mut self, units: u64) -> Self {
        self.max_message_work = units;
        self
    }

    /// The schema with a fingerprint. O(schemas).
    pub fn schema(&self, fingerprint: u64) -> Option<&Schema> {
        self.schemas
            .iter()
            .find(|(f, _)| *f == fingerprint)
            .map(|(_, s)| s)
    }

    /// Finds one complete message at the start of `buf`: the index of its
    /// schema and its length (marker and fingerprint included).
    ///
    /// Cost: linear in the bytes not scanned before, at most
    /// `max_message_len`.
    fn find(&mut self, buf: &[u8], eof: bool) -> Result<Option<(usize, usize)>, Error> {
        if buf.len() >= 2 && buf[..2] != SINGLE_OBJECT_MARKER {
            return Err(Error::BadMagic);
        }
        if buf.len() < 10 {
            if eof && !buf.is_empty() {
                return Err(Error::UnexpectedEof {
                    offset: buf.len(),
                    block: None,
                });
            }
            return Ok(None);
        }
        let mut fp = [0u8; 8];
        fp.copy_from_slice(&buf[2..10]);
        let found = u64::from_le_bytes(fp);
        let Some(i) = self.schemas.iter().position(|(f, _)| *f == found) else {
            return Err(Error::FingerprintMismatch {
                found,
                expected: self.schemas[0].0,
            });
        };
        let schema = &self.schemas[i].1;
        self.scan.begin(schema.root());
        // A limit below the header length admits no message.
        let end = buf.len().min(self.max_message_len).max(10);
        let body = &buf[10..end];
        let r = self
            .scan
            .advance(body, schema, &self.decode, self.max_message_work);
        let too_long = |n: usize| Error::LimitExceeded {
            offset: n,
            block: None,
            message: format!("a single-object message is longer than {n} bytes"),
        };
        let len = match r {
            Ok(Some(len)) if 10 + len > self.max_message_len => {
                self.scan = Scan::default();
                return Err(too_long(self.max_message_len));
            }
            Ok(Some(len)) => len,
            Ok(None) if buf.len() >= self.max_message_len.max(10) => {
                self.scan = Scan::default();
                return Err(too_long(self.max_message_len));
            }
            Ok(None) if eof => {
                self.scan = Scan::default();
                return Err(Error::UnexpectedEof {
                    offset: buf.len(),
                    block: None,
                });
            }
            Ok(None) => return Ok(None),
            Err(e) => {
                self.scan = Scan::default();
                return Err(e.shifted(10));
            }
        };
        self.scan = Scan::default();
        Ok(Some((i, 10 + len)))
    }
}

impl tokio_util::codec::Decoder for SingleObjectFrameCodec {
    type Item = SingleObjectFrame;
    type Error = Error;

    /// One frame per call, found by scanning at most
    /// [`SingleObjectFrameCodec::max_message_len`] bytes.
    fn decode(&mut self, buf: &mut BytesMut) -> Result<Option<SingleObjectFrame>, Error> {
        self.frame(buf, false)
    }

    fn decode_eof(&mut self, buf: &mut BytesMut) -> Result<Option<SingleObjectFrame>, Error> {
        if buf.is_empty() {
            return Ok(None);
        }
        self.frame(buf, true)
    }
}

impl SingleObjectFrameCodec {
    fn frame(&mut self, buf: &mut BytesMut, eof: bool) -> Result<Option<SingleObjectFrame>, Error> {
        let Some((i, len)) = self.find(buf, eof)? else {
            return Ok(None);
        };
        Ok(Some(SingleObjectFrame {
            fingerprint: self.schemas[i].0,
            message: buf.split_to(len).freeze(),
        }))
    }
}

impl tokio_util::codec::Encoder<&SingleObjectFrame> for SingleObjectFrameCodec {
    type Error = Error;

    /// Writes the message verbatim; one longer than
    /// [`SingleObjectFrameCodec::max_message_len`] fails with
    /// [`Error::OutputLimitExceeded`]. O(message length).
    fn encode(&mut self, item: &SingleObjectFrame, dst: &mut BytesMut) -> Result<(), Error> {
        if item.message.len() > self.max_message_len {
            return Err(Error::OutputLimitExceeded {
                limit: self.max_message_len,
            });
        }
        dst.extend_from_slice(&item.message);
        Ok(())
    }
}

impl tokio_util::codec::Encoder<SingleObjectFrame> for SingleObjectFrameCodec {
    type Error = Error;

    fn encode(&mut self, item: SingleObjectFrame, dst: &mut BytesMut) -> Result<(), Error> {
        tokio_util::codec::Encoder::<&SingleObjectFrame>::encode(self, &item, dst)
    }
}

/// Encodes [`Datum`]s as single-object messages of a schema, and decodes
/// messages of any of its schemas (looked up by fingerprint).
///
/// `tokio_util` codecs are synchronous: each `decode` call finds and
/// decodes one whole message, and each `encode` call encodes one, so a call
/// is bounded by [`max_message_len`](Self::max_message_len) (default 1 MiB)
/// and [`max_message_work`](Self::max_message_work) (default 2^20 units,
/// about 8 ms; see [`DEFAULT_MAX_MESSAGE_WORK`]).
/// For larger messages without that cost per poll, use
/// [`SingleObjectFrameCodec`] (raw frames) and decode elsewhere, e.g. in
/// `spawn_blocking`.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_avro::{codec::SingleObjectCodec, Datum, Schema};
///
/// let mut c = SingleObjectCodec::new(Schema::parse(r#""string""#)?)?;
/// let mut buf = BytesMut::new();
/// c.encode(&Datum::String("hi".into()), &mut buf)?;
/// c.encode(&Datum::String("there".into()), &mut buf)?;
/// assert_eq!(c.decode(&mut buf)?, Some(Datum::String("hi".into())));
/// assert_eq!(c.decode(&mut buf)?, Some(Datum::String("there".into())));
/// assert_eq!(c.decode(&mut buf)?, None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct SingleObjectCodec {
    frames: SingleObjectFrameCodec,
    encode: EncodeOptions,
    last: Option<u64>,
}

impl SingleObjectCodec {
    /// A codec for one schema.
    ///
    /// Cost: the schema's fingerprint ([`Schema::fingerprint64`]).
    pub fn new(schema: Schema) -> Result<Self, Error> {
        Self::with_schemas([schema])
    }

    /// A codec that decodes messages of any of `schemas` and encodes with
    /// the first. Fails ([`Error::Custom`]) for an empty list.
    ///
    /// Cost: one fingerprint per schema.
    pub fn with_schemas(schemas: impl IntoIterator<Item = Schema>) -> Result<Self, Error> {
        Ok(SingleObjectCodec {
            frames: SingleObjectFrameCodec::with_schemas(schemas)?,
            encode: EncodeOptions::SPEC,
            last: None,
        })
    }

    /// Decoding options (limits and leniency).
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn decode_options(mut self, options: DecodeOptions) -> Self {
        self.frames.decode = options;
        self
    }

    /// Encoding options.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn encode_options(mut self, options: EncodeOptions) -> Self {
        self.encode = options;
        self
    }

    /// Limit on the bytes of one message, marker and fingerprint included
    /// (default [`DEFAULT_MAX_MESSAGE_LEN`], 1 MiB): an incomplete message
    /// buffered beyond it is [`Error::LimitExceeded`], and encoding a longer
    /// one fails. It bounds the work of one `decode` or `encode` call.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_message_len(mut self, bytes: usize) -> Self {
        self.frames.max_message_len = bytes;
        self
    }

    /// Limit on the work of one message (default
    /// [`DEFAULT_MAX_MESSAGE_WORK`], 2^20 units): finding it, decoding it
    /// and encoding a value each count the same units and are limited to
    /// this many; a message or value that needs more is
    /// [`Error::LimitExceeded`], whatever the chunking of the input. Together with
    /// [`max_message_len`](Self::max_message_len) it bounds one call.
    ///
    /// Cost: O(1).
    #[must_use]
    pub fn max_message_work(mut self, units: u64) -> Self {
        self.frames.max_message_work = units;
        self
    }

    /// The fingerprint of the last message decoded. O(1).
    pub fn last_fingerprint(&self) -> Option<u64> {
        self.last
    }

    /// The schema with a fingerprint. O(schemas).
    pub fn schema(&self, fingerprint: u64) -> Option<&Schema> {
        self.frames.schema(fingerprint)
    }

    /// Decodes one message from the start of `buf`, if complete.
    fn attempt(&mut self, buf: &mut BytesMut, eof: bool) -> Result<Option<Datum>, Error> {
        let Some((i, len)) = self.frames.find(buf, eof)? else {
            return Ok(None);
        };
        let (found, schema) = (self.frames.schemas[i].0, &self.frames.schemas[i].1);
        let limit = self.frames.max_message_work;
        let (d, used) =
            crate::decode::decode_within(schema, &buf[10..len], &self.frames.decode, limit)
                .map_err(|e| e.shifted(10))?;
        buf.advance(10 + used);
        self.last = Some(found);
        Ok(Some(d))
    }
}

impl tokio_util::codec::Decoder for SingleObjectCodec {
    type Item = Datum;
    type Error = Error;

    /// One whole message per call (found, then decoded), at most
    /// [`SingleObjectCodec::max_message_len`] bytes.
    fn decode(&mut self, buf: &mut BytesMut) -> Result<Option<Datum>, Error> {
        self.attempt(buf, false)
    }

    fn decode_eof(&mut self, buf: &mut BytesMut) -> Result<Option<Datum>, Error> {
        if buf.is_empty() {
            return Ok(None);
        }
        self.attempt(buf, true)
    }
}

impl tokio_util::codec::Encoder<&Datum> for SingleObjectCodec {
    type Error = Error;

    /// Encodes one message; one longer than
    /// [`SingleObjectCodec::max_message_len`] (which the decoder would
    /// reject) fails with [`Error::OutputLimitExceeded`] while it is being
    /// encoded, before `dst` is touched.
    fn encode(&mut self, item: &Datum, dst: &mut BytesMut) -> Result<(), Error> {
        let max = self.frames.max_message_len;
        let Some(body) = max.checked_sub(10) else {
            return Err(Error::OutputLimitExceeded { limit: max });
        };
        // Nothing its decoder would reject: its depth and zero-size limits
        // are applied while encoding, before anything is written to `dst`.
        let (fp, schema) = (self.frames.schemas[0].0, &self.frames.schemas[0].1);
        let decode = &self.frames.decode;
        let opts = self
            .encode
            .max_output_len(body.min(self.encode.max_output_len))
            .max_depth(self.encode.max_depth.min(decode.max_depth));
        let mut value = Vec::new();
        let limit = self.frames.max_message_work;
        let mut work = u64::MAX;
        let mut job = crate::encode::EncodeJob::new(schema.root(), item);
        job.max_units = limit;
        let done = crate::encode::encode_step(
            &mut value,
            schema,
            &mut job,
            &opts,
            0,
            decode.max_zero_size_items,
            &mut work,
        )
        .map_err(|e| match e {
            Error::OutputLimitExceeded { .. } => Error::OutputLimitExceeded { limit: max },
            e => e,
        })?;
        if !done {
            return Err(too_much_work(0, limit));
        }
        let mut out = Vec::with_capacity(value.len() + 10);
        out.extend_from_slice(&SINGLE_OBJECT_MARKER);
        out.extend_from_slice(&fp.to_le_bytes());
        out.extend_from_slice(&value);
        dst.extend_from_slice(&out);
        Ok(())
    }
}

impl tokio_util::codec::Encoder<Datum> for SingleObjectCodec {
    type Error = Error;

    fn encode(&mut self, item: Datum, dst: &mut BytesMut) -> Result<(), Error> {
        tokio_util::codec::Encoder::<&Datum>::encode(self, &item, dst)
    }
}
