//! AMF 3 decoder: a resumable state machine (nesting never grows the call
//! stack, and input can arrive in pieces).

use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{
    Array, DecodeOptions, Dictionary, ExternalPart, Object, ObjectVector, Traits, Value, Vector,
};
use crate::collections::Map;
use crate::externalizable::{Handler, Parts};
use crate::read::{Cursor, LONG_PAYLOAD, PayloadKind, Piece, Quota, Short, Step, initial_capacity};
use crate::{Error, ErrorKind, PartKind, Result, TableKind};

/// Decodes one AMF 3 value that spans all of `input`, with
/// [`DecodeOptions::STRICT`].
///
/// ```
/// use utilify_amf::amf3::{decode, Value};
///
/// // 0x06 string marker, U29 0x07 = literal of 3 bytes (AMF 3 §3.8).
/// assert_eq!(decode(b"\x06\x07abc")?, Value::String("abc".into()));
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn decode(input: &[u8]) -> Result<Value> {
    decode_with(input, &DecodeOptions::STRICT)
}

/// Decodes one AMF 3 value that spans all of `input`.
pub fn decode_with(input: &[u8], options: &DecodeOptions) -> Result<Value> {
    let (value, used) = decode_prefix(input, options)?;
    if used != input.len() {
        return Err(Error::at(ErrorKind::TrailingBytes, used as u64));
    }
    Ok(value)
}

/// Decodes one AMF 3 value from the start of `input`, returning it and the
/// number of bytes it took. The reference tables (AMF 3 §2.2) are local to
/// the call.
pub fn decode_prefix(input: &[u8], options: &DecodeOptions) -> Result<(Value, usize)> {
    let mut machine = Machine::new(options.clone());
    let mut cur = Cursor::new(input, 0);
    let value = machine.run(&mut cur).map_err(Short::into_error)?;
    Ok((value, cur.pos()))
}

/// The reference tables of one AMF 3 decoding context (AMF 3 §2.2).
///
/// Strings and traits are shared ([`Arc`]) between the table and every
/// value that refers to them, so references never copy their target.
pub(crate) struct Tables {
    lossy: bool,
    registry: crate::ExternalizableRegistry,
    strings: Vec<Arc<str>>,
    traits: Vec<Arc<Traits>>,
    /// The type marker of each object-table entry, so a reference can be
    /// checked against the type of the value it points to.
    objects: Vec<u8>,
    /// The empty string (never in the string table), shared.
    empty: Arc<str>,
    /// Handlers of class-name strings already found in the registry, by
    /// address. Decoded strings stay alive in `strings` (or are `empty`)
    /// until the tables are reset, so an address names one string; entries
    /// are only added at the end of a token, so a rolled-back token never
    /// leaves one behind.
    classes: Map<usize, Handler>,
    /// When framing for serde: each externalizable object's part
    /// decisions, in the order the objects start, so the deserialiser can
    /// reuse them instead of asking the handlers again.
    pub(crate) decisions: Option<Vec<Vec<PartKind>>>,
    /// A long payload partly read.
    piece: Option<Piece>,
    /// What the current value may still take (shared with an enclosing
    /// AMF 0 value).
    pub(crate) quota: Quota,
    /// Bytes of class names compared against the registry (test hook).
    #[cfg(test)]
    pub(crate) class_bytes_compared: usize,
}

const fn larger(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}

/// Bytes charged for each value: the largest slot a value can occupy (a
/// value, a member, half a dictionary entry, an externalizable part) and
/// its externalizable decision.
pub(crate) const VALUE_SLOT: usize = larger(
    larger(
        core::mem::size_of::<Value>(),
        core::mem::size_of::<ExternalPart>(),
    ),
    core::mem::size_of::<(Arc<str>, Value)>(),
) + core::mem::size_of::<PartKind>();

/// Bytes charged for a string-table entry (besides its text).
const TABLE_SLOT: usize = core::mem::size_of::<Arc<str>>();

/// Bytes charged for a traits-table entry (besides its names).
const TRAITS_SLOT: usize = core::mem::size_of::<Traits>() + core::mem::size_of::<Arc<Traits>>();

/// Tokens one [`Machine::run_some`] call processes at most.
pub(crate) const WORK_PER_RUN: usize = 1024;

/// A resumable AMF 3 decoder for one value at a time.
pub(crate) struct Machine {
    max_depth: usize,
    /// Nesting depth around the value (for an AMF 0 AVM+ switch).
    base_depth: usize,
    pub(crate) tables: Tables,
    stack: Vec<Frame>,
    phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The next token starts a value.
    Start,
    /// The top frame decides what comes next.
    Advance,
}

enum Frame {
    /// Reading the associative part (`dense` is the dense count to read
    /// afterwards), then the dense part.
    Array {
        array: Array,
        key: Option<Arc<str>>,
        in_dense: bool,
        dense: usize,
    },
    /// Reading the sealed member names of inline traits (one name per
    /// token); becomes an `Object` frame.
    Traits {
        class_name: Arc<str>,
        count: usize,
        names: Vec<Arc<str>>,
        dynamic: bool,
    },
    Object {
        object: Object,
        key: Option<Arc<str>>,
        dynamic_done: bool,
    },
    /// An externalizable object's body, read part by part as its handler
    /// directs.
    External {
        object: Object,
        handler: Handler,
        /// Offset of the object marker, for handler errors.
        at: u64,
        /// The handler's answer for the part being read, kept until the
        /// part completes, so it is asked once per part however the input
        /// arrives.
        next: Option<PartKind>,
        /// Where its decisions are recorded, when recording.
        slot: Option<usize>,
    },
    Vector {
        vector: ObjectVector,
        count: usize,
    },
    /// A numeric vector (§3.15), read in pieces.
    Numbers {
        items: Numbers,
        fixed: bool,
        count: usize,
    },
    Dictionary {
        dictionary: Dictionary,
        key: Option<Value>,
        count: usize,
    },
}

enum Start {
    Leaf(Value),
    Open(Frame),
    /// A leaf read in pieces through a frame (no nesting level).
    Leafy(Frame),
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl crate::trash::Shed for Frame {
    fn shed(self, trash: &mut crate::trash::Trash) {
        match self {
            Frame::Array { array, .. } => trash.value3(Value::Array(array)),
            Frame::Traits { names, .. } => trash.pile(names),
            Frame::Object { object, .. } | Frame::External { object, .. } => {
                trash.object3(object);
            }
            Frame::Vector { vector, .. } => trash.value3(Value::VectorObject(vector)),
            Frame::Numbers { .. } => {}
            Frame::Dictionary {
                dictionary, key, ..
            } => {
                trash.value3(Value::Dictionary(dictionary));
                if let Some(k) = key {
                    trash.value3(k);
                }
            }
        }
    }
}

/// The elements of a numeric vector decoded so far.
enum Numbers {
    I32(Vec<i32>),
    U32(Vec<u32>),
    F64(Vec<f64>),
}

impl Numbers {
    fn len(&self) -> usize {
        match self {
            Numbers::I32(v) => v.len(),
            Numbers::U32(v) => v.len(),
            Numbers::F64(v) => v.len(),
        }
    }

    fn size(&self) -> usize {
        if matches!(self, Numbers::F64(_)) {
            8
        } else {
            4
        }
    }
}

/// Elements of a numeric vector one token converts at most.
const NUMBERS_PER_TOKEN: usize = 1024;

enum Next {
    /// A child value follows.
    Child,
    /// The frame made progress; ask it again.
    Again,
    /// The frame is complete.
    Done,
}

impl Tables {
    fn new(options: &DecodeOptions) -> Self {
        Tables {
            lossy: options.lossy_utf8,
            registry: options.externalizable.clone(),
            strings: Vec::new(),
            traits: Vec::new(),
            objects: Vec::new(),
            empty: Arc::from(""),
            classes: Map::new(),
            decisions: None,
            piece: None,
            quota: Quota::new(options),
            #[cfg(test)]
            class_bytes_compared: 0,
        }
    }

    fn clear(&mut self) {
        self.strings.clear();
        self.traits.clear();
        self.objects.clear();
        self.classes.clear();
        self.piece = None;
        self.quota.clear();
    }

    /// An object reference read with `marker`: the entry must exist and
    /// have been read with the same marker (AMF 3 §2.2: the reference stands
    /// for that value, and each type of §3.9–§3.16 is sent with its own
    /// marker).
    fn reference(&self, marker: u8, index: u32, offset: u64) -> Step<Value> {
        match self.objects.get(index as usize) {
            Some(&target) if target == marker => Ok(Value::Reference(index)),
            Some(&target) => Err(Error::at(
                ErrorKind::ReferenceTypeMismatch {
                    marker,
                    target_marker: target,
                    index,
                },
                offset,
            )
            .into()),
            None => Err(Error::at(
                ErrorKind::InvalidReference {
                    table: TableKind::Amf3Object,
                    index,
                },
                offset,
            )
            .into()),
        }
    }

    /// Reads a U29 header that is either an object reference (low bit 0) or
    /// a value header; for a value header, registers a new object of type
    /// `marker` and returns the remaining bits.
    fn header(
        &mut self,
        cur: &mut Cursor<'_>,
        marker: u8,
    ) -> Step<core::result::Result<usize, Value>> {
        let at = cur.offset();
        let h = cur.u29()?;
        if h & 1 == 0 {
            return self.reference(marker, h >> 1, at).map(Err);
        }
        self.objects.push(marker);
        Ok(Ok((h >> 1) as usize))
    }

    /// The handler of an externalizable class; a shared class name is
    /// looked up in the registry once. Must be the last step of a token.
    fn handler(&mut self, class_name: &Arc<str>) -> Option<Handler> {
        let addr = class_name.as_ptr() as usize;
        if let Some(h) = self.classes.get(&addr) {
            return Some(h.clone());
        }
        // No registered class has a longer name: unknown, in constant work.
        if class_name.len() > self.registry.longest() {
            return None;
        }
        #[cfg(test)]
        {
            self.class_bytes_compared += class_name.len();
        }
        let handler = self.registry.handler(class_name)?;
        self.classes.insert(addr, handler.clone());
        Some(handler)
    }

    fn text_kind(&self) -> PayloadKind {
        if self.lossy {
            PayloadKind::LossyText
        } else {
            PayloadKind::Text
        }
    }

    fn flag(cur: &mut Cursor<'_>) -> Step<bool> {
        let at = cur.offset();
        match cur.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(Error::at(ErrorKind::InvalidFlag { value }, at).into()),
        }
    }

    /// `UTF-8-vr` (AMF 3 §1.3.2).
    pub(crate) fn read_string(&mut self, cur: &mut Cursor<'_>) -> Step<Arc<str>> {
        let at = cur.offset();
        let h = cur.u29()?;
        if h & 1 == 0 {
            let index = h >> 1;
            return match self.strings.get(index as usize) {
                Some(s) => Ok(s.clone()),
                None => Err(Error::at(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3String,
                        index,
                    },
                    at,
                )
                .into()),
            };
        }
        let len = (h >> 1) as usize;
        if len == 0 {
            return Ok(self.empty.clone());
        }
        // The text and its table entry, before reading it.
        self.quota.bytes(len.saturating_add(TABLE_SLOT), at)?;
        let s: Arc<str> = if len > LONG_PAYLOAD {
            Arc::from(
                cur.payload(len, self.text_kind(), &mut self.piece)?
                    .into_text(),
            )
        } else {
            Arc::from(&*cur.utf8(len, self.lossy)?)
        };
        self.strings.push(s.clone());
        Ok(s)
    }

    fn read_start(&mut self, cur: &mut Cursor<'_>) -> Step<Start> {
        let at = cur.offset();
        let marker = cur.u8()?;
        let leaf = match marker {
            0x00 => Value::Undefined,
            0x01 => Value::Null,
            0x02 => Value::Boolean(false),
            0x03 => Value::Boolean(true),
            0x04 => {
                // §3.6: sign-extend the 29-bit value.
                let v = cur.u29()? as i32;
                Value::Integer((v << 3) >> 3)
            }
            0x05 => Value::Double(cur.f64()?),
            0x06 => Value::String(self.read_string(cur)?),
            0x07 | 0x0B => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(len) => {
                    self.quota.bytes(len, at)?;
                    let kind = self.text_kind();
                    let s = cur.payload(len, kind, &mut self.piece)?.into_text();
                    if marker == 0x07 {
                        Value::XmlDocument(s)
                    } else {
                        Value::Xml(s)
                    }
                }
            },
            0x08 => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(_) => Value::Date(cur.f64()?),
            },
            0x09 => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(dense) => {
                    return Ok(Start::Open(Frame::Array {
                        array: Array::default(),
                        key: None,
                        in_dense: false,
                        dense,
                    }));
                }
            },
            0x0A => return self.read_object(cur, at),
            0x0C => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(len) => {
                    self.quota.bytes(len, at)?;
                    Value::ByteArray(
                        cur.payload(len, PayloadKind::Bytes, &mut self.piece)?
                            .into_bytes(),
                    )
                }
            },
            0x0D..=0x0F => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(count) => {
                    let fixed = Self::flag(cur)?;
                    let size = if marker == 0x0F { 8 } else { 4 };
                    let Some(total) = count.checked_mul(size) else {
                        return Err(Error::at(ErrorKind::UnexpectedEof, cur.offset()).into());
                    };
                    // All the elements, before any is read.
                    self.quota.bytes(total, at)?;
                    let items = match marker {
                        0x0D => Numbers::I32(Vec::new()),
                        0x0E => Numbers::U32(Vec::new()),
                        _ => Numbers::F64(Vec::new()),
                    };
                    // Converted in pieces (bounded work per token); not a
                    // nesting level.
                    return Ok(Start::Leafy(Frame::Numbers {
                        items,
                        fixed,
                        count,
                    }));
                }
            },
            0x10 => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(count) => {
                    let fixed = Self::flag(cur)?;
                    let type_name = self.read_string(cur)?;
                    return Ok(Start::Open(Frame::Vector {
                        vector: ObjectVector {
                            fixed,
                            type_name,
                            items: Vec::with_capacity(initial_capacity(count)),
                        },
                        count,
                    }));
                }
            },
            0x11 => match self.header(cur, marker)? {
                Err(reference) => reference,
                Ok(count) => {
                    let weak_keys = Self::flag(cur)?;
                    return Ok(Start::Open(Frame::Dictionary {
                        dictionary: Dictionary {
                            weak_keys,
                            entries: Vec::with_capacity(initial_capacity(count)),
                        },
                        key: None,
                        count,
                    }));
                }
            },
            _ => return Err(Error::at(ErrorKind::UnknownMarker { marker }, at).into()),
        };
        Ok(Start::Leaf(leaf))
    }

    /// `object-type` (AMF 3 §3.12), up to the traits.
    fn read_object(&mut self, cur: &mut Cursor<'_>, at: u64) -> Step<Start> {
        let h_at = cur.offset();
        let h = cur.u29()?;
        if h & 1 == 0 {
            return self.reference(0x0A, h >> 1, h_at).map(Start::Leaf);
        }
        if h & 2 == 0 {
            // U29O-traits-ref
            let index = h >> 2;
            let Some(traits) = self.traits.get(index as usize).cloned() else {
                return Err(Error::at(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3Traits,
                        index,
                    },
                    h_at,
                )
                .into());
            };
            self.objects.push(0x0A);
            return Ok(Start::Open(self.object_frame(traits, at)?));
        }
        if h & 4 != 0 {
            // U29O-traits-ext. Only registered classes enter the traits
            // table (any other ends decoding), so traits references find
            // their handler by the class name's address.
            let class_name = self.read_string(cur)?;
            let traits = Arc::new(Traits {
                class_name,
                sealed_names: Vec::new(),
                dynamic: false,
                externalizable: true,
            });
            self.quota.bytes(TRAITS_SLOT, at)?;
            let frame = self.object_frame(traits.clone(), at)?;
            self.traits.push(traits);
            self.objects.push(0x0A);
            return Ok(Start::Open(frame));
        }
        // U29O-traits: the sealed names follow, one token each.
        let count = (h >> 4) as usize;
        let class_name = self.read_string(cur)?;
        Ok(Start::Open(Frame::Traits {
            class_name,
            count,
            names: Vec::with_capacity(initial_capacity(count)),
            dynamic: h & 8 != 0,
        }))
    }

    /// The frame of an object with these traits (a handler lookup for an
    /// externalizable class, which must be the last step of the token).
    fn object_frame(&mut self, traits: Arc<Traits>, at: u64) -> Step<Frame> {
        if !traits.externalizable {
            let sealed = Vec::with_capacity(initial_capacity(traits.sealed_names.len()));
            return Ok(Frame::Object {
                object: Object {
                    traits,
                    sealed,
                    dynamic: Vec::new(),
                    external: None,
                },
                key: None,
                dynamic_done: false,
            });
        }
        let Some(handler) = self.handler(&traits.class_name) else {
            return Err(Error::at(
                ErrorKind::Externalizable {
                    class_name: traits.class_name.to_string(),
                },
                at,
            )
            .into());
        };
        Ok(Frame::External {
            object: Object {
                traits,
                sealed: Vec::new(),
                dynamic: Vec::new(),
                external: Some(Vec::new()),
            },
            handler,
            at,
            next: None,
            slot: self.decisions.as_mut().map(|d| {
                d.push(Vec::new());
                d.len() - 1
            }),
        })
    }

    /// Prepares `frame` for its next child.
    fn advance(&mut self, cur: &mut Cursor<'_>, frame: &mut Frame) -> Step<Next> {
        Ok(match frame {
            Frame::Array {
                array,
                key,
                in_dense,
                dense,
            } => {
                if !*in_dense {
                    let k = self.read_string(cur)?;
                    if k.is_empty() {
                        *in_dense = true;
                        array.dense.reserve(initial_capacity(*dense));
                    } else {
                        *key = Some(k);
                    }
                }
                if key.is_some() || array.dense.len() < *dense {
                    Next::Child
                } else {
                    Next::Done
                }
            }
            Frame::Traits {
                class_name,
                count,
                names,
                dynamic,
            } => {
                if names.len() < *count {
                    let at = cur.offset();
                    let name = self.read_string(cur)?;
                    // The name's slot (an empty name has no text to charge).
                    self.quota.bytes(TABLE_SLOT, at)?;
                    names.push(name);
                    return Ok(Next::Again);
                }
                // Charged before the names leave the frame, so on failure
                // they stay there for the budgeted cleanup.
                self.quota.bytes(TRAITS_SLOT, cur.offset())?;
                let traits = Arc::new(Traits {
                    class_name: class_name.clone(),
                    sealed_names: core::mem::take(names),
                    dynamic: *dynamic,
                    externalizable: false,
                });
                self.traits.push(traits.clone());
                self.objects.push(0x0A);
                // Not externalizable: no lookup, cannot fail.
                *frame = self.object_frame(traits, 0)?;
                Next::Again
            }
            Frame::Object {
                object,
                key,
                dynamic_done,
            } => {
                if object.sealed.len() < object.traits.sealed_names.len() {
                    Next::Child
                } else if object.traits.dynamic && !*dynamic_done {
                    let k = self.read_string(cur)?;
                    if k.is_empty() {
                        *dynamic_done = true;
                        Next::Done
                    } else {
                        *key = Some(k);
                        Next::Child
                    }
                } else {
                    Next::Done
                }
            }
            Frame::External {
                object,
                handler,
                at,
                next,
                slot,
            } => {
                let parts = object.external.get_or_insert_with(Vec::new);
                let kind = match *next {
                    Some(kind) => kind,
                    None => {
                        let kind = handler
                            .next_part(&object.traits.class_name, &Parts::decoded(parts))
                            .map_err(|e| e.with_offset(*at))?;
                        *next = Some(kind);
                        if let (Some(log), Some(slot)) = (&mut self.decisions, *slot) {
                            if let Some(d) = log.get_mut(slot) {
                                d.push(kind);
                            }
                        }
                        kind
                    }
                };
                match kind {
                    PartKind::Bytes(n) => {
                        // The part, its slot and its decision, before any of
                        // it is read.
                        self.quota
                            .bytes(n.saturating_add(VALUE_SLOT), cur.offset())?;
                        let bytes = cur
                            .payload(n, PayloadKind::Bytes, &mut self.piece)?
                            .into_bytes();
                        parts.push(ExternalPart::Bytes(bytes));
                        *next = None;
                        Next::Again
                    }
                    // Cleared when the value is attached.
                    PartKind::Value => Next::Child,
                    PartKind::End => Next::Done,
                }
            }
            Frame::Vector { vector, count } => {
                if vector.items.len() < *count {
                    Next::Child
                } else {
                    Next::Done
                }
            }
            Frame::Numbers { items, count, .. } => {
                let done = items.len();
                let left = *count - done;
                if left == 0 {
                    // The end step.
                    self.quota.node(cur.offset())?;
                    return Ok(Next::Done);
                }
                let size = items.size();
                // Work per token is bounded by `NUMBERS_PER_TOKEN` (the
                // cooperative budget); the node quota is charged one step
                // per block of `NUMBERS_PER_TOKEN` elements, by index, so
                // the verdict does not depend on how the input arrives.
                // Before the first element of each block is converted.
                let n = left
                    .min(NUMBERS_PER_TOKEN - done % NUMBERS_PER_TOKEN)
                    .min(cur.remaining() / size);
                if n > 0 && done % NUMBERS_PER_TOKEN == 0 {
                    self.quota.node(cur.offset())?;
                }
                if n == 0 {
                    // Ask for the rest of the vector, up to a piece: it is
                    // all needed, so a stream never reads past the value.
                    let want = (left * size).min(crate::stream_piece());
                    return Err(Short::More {
                        at: cur.offset(),
                        need: want - cur.remaining(),
                    });
                }
                let data = cur.bytes(n * size)?;
                match items {
                    Numbers::I32(v) => v.extend(
                        data.chunks_exact(4)
                            .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]])),
                    ),
                    Numbers::U32(v) => v.extend(
                        data.chunks_exact(4)
                            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])),
                    ),
                    Numbers::F64(v) => v.extend(data.chunks_exact(8).map(|c| {
                        f64::from_be_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]])
                    })),
                }
                Next::Again
            }
            Frame::Dictionary {
                dictionary,
                key,
                count,
            } => {
                if key.is_some() || dictionary.entries.len() < *count {
                    Next::Child
                } else {
                    Next::Done
                }
            }
        })
    }
}

impl Machine {
    pub(crate) fn new(options: DecodeOptions) -> Self {
        Machine {
            max_depth: options.max_depth,
            base_depth: 0,
            tables: Tables::new(&options),
            stack: Vec::new(),
            phase: Phase::Start,
        }
    }

    /// Forgets the tables and any partial value (a new message).
    pub(crate) fn reset(&mut self) {
        self.tables.clear();
        self.stack.clear();
        self.phase = Phase::Start;
    }

    /// Like [`reset`](Self::reset), moving the tables and any partial value
    /// to `trash` to be freed in budgeted pieces.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    pub(crate) fn discard(&mut self, trash: &mut crate::trash::Trash) {
        let t = &mut self.tables;
        trash.pile(core::mem::take(&mut t.strings));
        trash.traits(core::mem::take(&mut t.traits));
        trash.map(core::mem::take(&mut t.classes));
        t.objects = Vec::new();
        t.piece = None;
        if let Some(d) = &mut t.decisions {
            trash.pile(core::mem::take(d));
        }
        // Constant work: the frames are taken apart by the trash.
        trash.frames(core::mem::take(&mut self.stack));
        t.quota.clear();
        self.phase = Phase::Start;
    }

    /// Records externalizable decisions from now on (for serde framing).
    #[cfg_attr(
        not(any(
            all(feature = "serde", feature = "std"),
            feature = "tokio",
            feature = "futures-io"
        )),
        allow(dead_code)
    )]
    pub(crate) fn record_decisions(&mut self, on: bool) {
        self.tables.decisions = on.then(Vec::new);
    }

    /// The decisions recorded since the last call.
    #[cfg_attr(
        not(any(
            all(feature = "serde", feature = "std"),
            feature = "tokio",
            feature = "futures-io"
        )),
        allow(dead_code)
    )]
    pub(crate) fn take_decisions(&mut self) -> Vec<Vec<PartKind>> {
        match &mut self.tables.decisions {
            Some(d) => core::mem::take(d),
            None => Vec::new(),
        }
    }

    /// Whether a value is partly read.
    #[cfg_attr(not(feature = "tokio-util"), allow(dead_code))]
    pub(crate) fn in_value(&self) -> bool {
        !self.stack.is_empty() || self.phase != Phase::Start
    }

    /// Sets the nesting depth around the next value (AMF 0 containers
    /// around an AVM+ value).
    pub(crate) fn set_base_depth(&mut self, depth: usize) {
        self.base_depth = depth;
    }

    /// Runs `f` as one token: if it runs out of input, the cursor and the
    /// tables are put back as they were before it.
    fn token<T>(
        tables: &mut Tables,
        cur: &mut Cursor<'_>,
        f: impl FnOnce(&mut Tables, &mut Cursor<'_>) -> Step<T>,
    ) -> Step<T> {
        let snapshot = (
            cur.pos(),
            tables.strings.len(),
            tables.traits.len(),
            tables.objects.len(),
            tables.quota,
        );
        let result = f(tables, cur);
        if let Err(Short::More { .. }) = result {
            cur.set_pos(snapshot.0);
            tables.quota = snapshot.4;
            tables.strings.truncate(snapshot.1);
            tables.traits.truncate(snapshot.2);
            tables.objects.truncate(snapshot.3);
        }
        result
    }

    /// Reads tokens until the value is complete or the input runs out
    /// (then call again with more input, starting where the cursor
    /// stopped).
    pub(crate) fn run(&mut self, cur: &mut Cursor<'_>) -> Step<Value> {
        loop {
            match self.run_some(cur) {
                Err(Short::Pause) => {}
                r => return r,
            }
        }
    }

    /// Like [`run`](Self::run), but returns [`Short::Pause`] after a
    /// bounded amount of work (for cooperative async readers).
    pub(crate) fn run_some(&mut self, cur: &mut Cursor<'_>) -> Step<Value> {
        let mut work = 0usize;
        loop {
            work += 1;
            if work > WORK_PER_RUN {
                return Err(Short::Pause);
            }
            match self.phase {
                Phase::Start => {
                    let start = cur.offset();
                    // The step and the value's slot are charged before any
                    // of it is read.
                    let token = Self::token(&mut self.tables, cur, |t, c| {
                        t.quota.node(start)?;
                        t.quota.bytes(VALUE_SLOT, start)?;
                        t.read_start(c)
                    })?;
                    match token {
                        Start::Leaf(v) => {
                            if let Some(done) = self.attach(v) {
                                return Ok(done);
                            }
                        }
                        Start::Leafy(frame) => {
                            self.stack.push(frame);
                            self.phase = Phase::Advance;
                        }
                        Start::Open(frame) => {
                            if self.base_depth + self.stack.len() >= self.max_depth {
                                return Err(Error::at(
                                    ErrorKind::DepthLimitExceeded {
                                        limit: self.max_depth,
                                    },
                                    start,
                                )
                                .into());
                            }
                            self.stack.push(frame);
                            self.phase = Phase::Advance;
                        }
                    }
                }
                Phase::Advance => {
                    let Some(frame) = self.stack.last_mut() else {
                        self.phase = Phase::Start;
                        continue;
                    };
                    let at = cur.offset();
                    let next = Self::token(&mut self.tables, cur, |t, c| {
                        // A numeric vector charges its steps by element
                        // index (see `advance`), never by how much input
                        // happens to be there.
                        if !matches!(frame, Frame::Numbers { .. }) {
                            t.quota.node(at)?;
                        }
                        t.advance(c, frame)
                    })?;
                    match next {
                        Next::Child => self.phase = Phase::Start,
                        Next::Again => {}
                        Next::Done => {
                            let Some(frame) = self.stack.pop() else {
                                continue;
                            };
                            if let Some(done) = self.attach(finish(frame)) {
                                return Ok(done);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Attaches a complete value to the open container, or returns it when
    /// it is the root.
    fn attach(&mut self, value: Value) -> Option<Value> {
        match self.stack.last_mut() {
            None => {
                self.phase = Phase::Start;
                Some(value)
            }
            Some(frame) => {
                attach(frame, value);
                self.phase = Phase::Advance;
                None
            }
        }
    }
}

fn attach(frame: &mut Frame, value: Value) {
    match frame {
        Frame::Array { array, key, .. } => match key.take() {
            Some(k) => array.associative.push((k, value)),
            None => array.dense.push(value),
        },
        Frame::Object { object, key, .. } => {
            if object.sealed.len() < object.traits.sealed_names.len() {
                object.sealed.push(value);
            } else if let Some(k) = key.take() {
                object.dynamic.push((k, value));
            }
        }
        Frame::External { object, next, .. } => {
            *next = None;
            object
                .external
                .get_or_insert_with(Vec::new)
                .push(ExternalPart::Value(value));
        }
        Frame::Vector { vector, .. } => vector.items.push(value),
        Frame::Dictionary {
            dictionary, key, ..
        } => match key.take() {
            Some(k) => dictionary.entries.push((k, value)),
            None => *key = Some(value),
        },
        Frame::Traits { .. } | Frame::Numbers { .. } => {}
    }
}

fn finish(frame: Frame) -> Value {
    match frame {
        Frame::Array { array, .. } => Value::Array(array),
        Frame::Object { object, .. } | Frame::External { object, .. } => Value::Object(object),
        Frame::Vector { vector, .. } => Value::VectorObject(vector),
        Frame::Dictionary { dictionary, .. } => Value::Dictionary(dictionary),
        Frame::Numbers { items, fixed, .. } => match items {
            Numbers::I32(items) => Value::VectorInt(Vector { fixed, items }),
            Numbers::U32(items) => Value::VectorUint(Vector { fixed, items }),
            Numbers::F64(items) => Value::VectorDouble(Vector { fixed, items }),
        },
        Frame::Traits { .. } => Value::Undefined,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::read::MAX_INITIAL_CAPACITY;
    use crate::write::write_u29;
    use alloc::vec;

    #[test]
    fn class_names_longer_than_any_registered_are_never_compared() {
        // An externalizable object whose class name (1 MiB) is longer than
        // every Flex class: unknown without reading the name again.
        let mut input = vec![0x0A, 0x07];
        let n = 1 << 20;
        write_u29(&mut input, ((n as u32) << 1) | 1);
        input.extend(core::iter::repeat_n(b'c', n));
        let mut m = Machine::new(DecodeOptions::FLEX);
        let mut cur = Cursor::new(&input, 0);
        let err = m.run(&mut cur).err().unwrap().into_error();
        assert!(matches!(err.kind(), ErrorKind::Externalizable { .. }));
        assert_eq!(m.tables.class_bytes_compared, 0);
        assert!(
            crate::ExternalizableRegistry::FLEX
                .get(&"c".repeat(n))
                .is_none()
        );
    }

    #[test]
    fn unpaid_traits_keep_their_names_in_the_frame() {
        // Inline traits with `n` sealed names, then the input ends.
        let n = 1000u32;
        let mut input = vec![0x0A];
        write_u29(&mut input, (n << 4) | 0b0011);
        input.push(0x01);
        input.extend(core::iter::repeat_n(0x01, n as usize));
        // Exactly enough for the object's slot and the names' slots: the
        // traits entry is the charge that fails.
        let budget = VALUE_SLOT + n as usize * TABLE_SLOT;
        let mut m = Machine::new(DecodeOptions::STRICT.max_value_bytes(budget));
        let mut cur = Cursor::new(&input, 0);
        let err = m.run(&mut cur).err().unwrap().into_error();
        assert!(matches!(
            err.kind(),
            ErrorKind::ValueSizeLimitExceeded { .. }
        ));
        // The names are still in the frame, for the budgeted cleanup.
        match m.stack.last() {
            Some(Frame::Traits { names, .. }) => assert_eq!(names.len(), n as usize),
            _ => panic!("the traits frame is gone"),
        }
        // With the entry and the first member's slot paid for, the input
        // runs out instead.
        let more = budget + TRAITS_SLOT + VALUE_SLOT;
        let mut m = Machine::new(DecodeOptions::STRICT.max_value_bytes(more));
        let mut cur = Cursor::new(&input, 0);
        assert!(matches!(m.run(&mut cur), Err(Short::More { .. })));
    }

    /// Elements reserved by the open containers.
    fn reserved(stack: &[Frame]) -> usize {
        stack
            .iter()
            .map(|f| match f {
                Frame::Array { array, .. } => array.dense.capacity() + array.associative.capacity(),
                Frame::Object { object, .. } | Frame::External { object, .. } => {
                    object.sealed.capacity()
                        + object.dynamic.capacity()
                        + object.traits.sealed_names.capacity()
                }
                Frame::Traits { names, .. } => names.capacity(),
                Frame::Vector { vector, .. } => vector.items.capacity(),
                Frame::Numbers { items, .. } => items.len(),
                Frame::Dictionary { dictionary, .. } => dictionary.entries.capacity(),
            })
            .sum()
    }

    /// Decodes `input` (expected to fail) and returns the machine.
    fn failed(input: &[u8]) -> (Error, Machine) {
        let mut m = Machine::new(DecodeOptions::STRICT);
        let mut cur = Cursor::new(input, 0);
        let err = m.run(&mut cur).err().unwrap().into_error();
        (err, m)
    }

    fn assert_bounded(prefix: &[u8], repeat: usize, tail: &[u8]) {
        let mut input = prefix.repeat(repeat);
        input.extend_from_slice(tail);
        let (err, m) = failed(&input);
        assert!(
            matches!(err.kind(), ErrorKind::UnknownMarker { marker: 0xFF }),
            "{err:?}"
        );
        assert_eq!(m.stack.len(), repeat);
        // Each frame holds at most the small initial capacity, whatever
        // count its header declares.
        assert!(reserved(&m.stack) <= repeat * MAX_INITIAL_CAPACITY);
    }

    #[test]
    fn nested_dense_arrays_reserve_bounded_capacity() {
        // Array with dense count 2^28 - 1, empty associative part; ×1024.
        assert_bounded(&[0x09, 0xFF, 0xFF, 0xFF, 0xFF, 0x01], 1024, &[0xFF]);
    }

    #[test]
    fn nested_object_vectors_reserve_bounded_capacity() {
        // Vector of 2^28 - 1 objects, not fixed, empty type name.
        assert_bounded(&[0x10, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x01], 1024, &[0xFF]);
    }

    #[test]
    fn nested_dictionaries_reserve_bounded_capacity() {
        assert_bounded(&[0x11, 0xFF, 0xFF, 0xFF, 0xFF, 0x00], 1024, &[0xFF]);
    }

    #[test]
    fn traits_with_huge_counts_reserve_bounded_capacity() {
        // Inline traits declaring 2^25 - 1 sealed names, then one name and
        // the end of the input.
        let mut input = vec![0x0A];
        write_u29(&mut input, (((1 << 25) - 1) << 4) | 0b0011);
        input.push(0x01); // class name ""
        input.push(0x01); // first sealed name ""
        let (err, m) = failed(&input);
        assert!(err.is_eof(), "{err:?}");
        assert!(reserved(&m.stack) <= MAX_INITIAL_CAPACITY);
    }

    #[test]
    fn nested_sealed_objects_reserve_bounded_capacity() {
        // First object: traits with 1000 sealed names (all empty strings),
        // its first sealed value is an object reusing those traits (traits
        // reference 0), and so on.
        let count = 1000u32;
        let mut first = vec![0x0A];
        write_u29(&mut first, (count << 4) | 0b0011);
        first.push(0x01); // class name ""
        first.extend(core::iter::repeat_n(0x01, count as usize));
        let mut input = first;
        let nested = [0x0A, 0x01]; // traits reference 0
        input.extend(nested.repeat(1023));
        input.push(0xFF);
        let (err, m) = failed(&input);
        assert!(
            matches!(err.kind(), ErrorKind::UnknownMarker { .. }),
            "{err:?}"
        );
        assert_eq!(m.stack.len(), 1024);
        let sealed: usize = m
            .stack
            .iter()
            .map(|f| match f {
                Frame::Object { object, .. } => object.sealed.capacity(),
                _ => panic!("not an object frame"),
            })
            .sum();
        assert!(sealed <= 1024 * MAX_INITIAL_CAPACITY);
    }

    #[test]
    fn containers_still_grow_to_their_real_size() {
        // [1, 2, ..., 100] with dense count 100.
        let mut input = vec![0x09];
        write_u29(&mut input, (100 << 1) | 1);
        input.push(0x01);
        for i in 0..100u8 {
            input.extend_from_slice(&[0x04, i]);
        }
        let Value::Array(a) = decode(&input).unwrap() else {
            panic!("not an array");
        };
        assert_eq!(a.dense.len(), 100);
    }

    #[test]
    fn shared_externalizable_class_name_is_checked_once() {
        const CLASS: &str = "flex.messaging.io.ArrayCollection";
        let n = 1000;
        // [ext CLASS body null, then n inline ext traits naming CLASS by
        // string reference 0, each with body null].
        let mut input = vec![0x09];
        write_u29(&mut input, ((n + 1) << 1) | 1);
        input.extend_from_slice(&[0x01, 0x0A, 0x07]);
        write_u29(&mut input, ((CLASS.len() as u32) << 1) | 1);
        input.extend_from_slice(CLASS.as_bytes());
        input.push(0x01);
        for _ in 0..n {
            input.extend_from_slice(&[0x0A, 0x07, 0x00, 0x01]);
        }
        let mut m = Machine::new(DecodeOptions::FLEX);
        let mut cur = Cursor::new(&input, 0);
        let v = m.run(&mut cur).unwrap();
        assert_eq!(cur.pos(), input.len());
        let Value::Array(a) = v else {
            panic!("not an array")
        };
        assert_eq!(a.dense.len(), n as usize + 1);
        assert_eq!(m.tables.class_bytes_compared, CLASS.len());
        // An unregistered class is still rejected.
        assert!(matches!(
            decode(&input).unwrap_err().kind(),
            ErrorKind::Externalizable { .. }
        ));
    }

    /// Feeds `input` one byte more at a time, as a stream decoder does,
    /// and checks every token is resumed correctly.
    fn byte_by_byte(input: &[u8], options: &DecodeOptions) -> Result<(Value, usize)> {
        let mut m = Machine::new(options.clone());
        let mut start = 0;
        let mut end = 0;
        loop {
            let mut cur = Cursor::new(&input[start..end], start as u64);
            match m.run(&mut cur) {
                Ok(v) => return Ok((v, start + cur.pos())),
                Err(Short::Fail(e)) => return Err(e),
                Err(Short::Pause) => unreachable!(),
                Err(Short::More { need, .. }) => {
                    start += cur.pos();
                    if end == input.len() {
                        return Err(Short::More { at: 0, need }.into_error());
                    }
                    assert!(need >= 1);
                    end += 1;
                }
            }
        }
    }

    #[test]
    fn resumes_at_every_byte() {
        let samples: [&[u8]; 6] = [
            b"\x09\x07\x01\x06\x0Dabcdef\x06\x00\x06\x00",
            b"\x09\x05\x01\x0A\x13\x03C\x03a\x01\x0A\x01\x01",
            b"\x09\x05\x01\x0A\x0B\x01\x07key\x04\x01\x01\x0A\x01\x00\x04\x02\x01",
            b"\x11\x05\x00\x04\x01\x06\x03x\x0C\x03\x01\x0C\x02",
            b"\x0D\x05\x01\x00\x00\x00\x01\xFF\xFF\xFF\xFF",
            b"\x0A\x07\x43flex.messaging.io.ArrayCollection\x09\x03\x01\x04\x07",
        ];
        for input in samples {
            let whole = decode_prefix(input, &DecodeOptions::FLEX).unwrap();
            assert_eq!(byte_by_byte(input, &DecodeOptions::FLEX).unwrap(), whole);
        }
    }
}
