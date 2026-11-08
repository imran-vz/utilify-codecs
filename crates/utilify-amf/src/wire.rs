//! A wire-level reader: AMF 0 and AMF 3 as encoded, not as resolved
//! values.
//!
//! [`Reader`] walks one value (or a sequence of values) and returns an
//! [`Event`] per token in wire order: each value's offset, byte range, type
//! marker and nesting depth, and for AMF 3 the raw U29 header of every
//! value, string and traits, whether it is inline or a reference (with the
//! index, unresolved), the table index an inline entry receives, traits as
//! encoded (inline traits or a traits reference, class name, dynamic and
//! externalizable flags, sealed member names in order), and every count as
//! declared. Nothing is copied: strings and byte arrays borrow the input.
//!
//! It is meant for inspectors, debuggers and protocol analysers; use
//! [`amf0::decode`](crate::amf0::decode) or
//! [`amf3::decode`](crate::amf3::decode) for values.
//!
//! ```
//! use utilify_amf::wire::{Amf3Event, Amf3String, EventKind, Reader};
//! use utilify_amf::DecodeOptions;
//!
//! // AMF 3 §3.11: a dense array of "x" and a reference to it.
//! let bytes = b"\x09\x05\x01\x06\x03x\x06\x00";
//! let events: Vec<_> = Reader::amf3(bytes, &DecodeOptions::STRICT).collect::<Result<_, _>>()?;
//! let EventKind::Amf3(Amf3Event::ArrayStart { header, dense_count, .. }) = &events[0].kind else { panic!() };
//! assert_eq!((*header, *dense_count, events[0].marker), (0x05, 2, Some(0x09)));
//! assert!(matches!(events[1].kind, EventKind::Amf3(Amf3Event::KeyListEnd)));
//! let EventKind::Amf3(Amf3Event::String(last)) = &events[3].kind else { panic!() };
//! assert_eq!((last.offset, last.header, last.reference()), (7, 0x00, Some(0)));
//! assert_eq!(events[3].depth, 1);
//! # Ok::<(), utilify_amf::Error>(())
//! ```
//!
//! ## Event order
//!
//! A value is one event, except containers: a start event (`ObjectStart`,
//! `ArrayStart`, …) at the container's depth, its contents one level
//! deeper, and an `End` event back at the container's depth. Contents, in
//! wire order:
//!
//! - AMF 0 objects, typed objects and ECMA arrays (§2.5, §2.10, §2.18): a
//!   [`Amf0Event::Key`] before each value; `End` covers the empty name and
//!   object-end marker (`00 00 09`).
//! - AMF 0 strict arrays (§2.12): the values; `End` is empty (at the
//!   offset after the last value).
//! - AMF 0 AVM+ switch (§3.1): [`Amf0Event::AvmPlus`], then one AMF 3
//!   value at the same depth.
//! - AMF 3 arrays (§3.11): associative part as [`Amf3Event::Key`] + value
//!   pairs, the [`Amf3Event::KeyListEnd`] empty string, the dense values,
//!   an empty `End`.
//! - AMF 3 objects (§3.12): first the sealed member values, one per name of
//!   [`Traits::sealed_names`] (in order; inline traits have their names in
//!   the start event's `traits`, a traits reference refers to the traits
//!   defined earlier), then for dynamic traits `Key` + value pairs and
//!   `KeyListEnd`, then an empty `End`.
//! - Externalizable objects (§3.12): with a handler registered in
//!   [`DecodeOptions::externalizable`](crate::DecodeOptions::externalizable),
//!   the body as [`Amf3Event::ExternalBytes`] and values in the order the
//!   handler gives (it sees `Part::Value(None)` for values), then `End`.
//!   Without one, the body's format is unknown: the reader returns
//!   [`Amf3Event::OpaqueExternalizable`] (class name and the rest of the
//!   input) and stops; see [`Reader::is_stopped`].
//! - AMF 3 vectors (§3.15): `Vector.<int>`, `<uint>`, `<Number>` as one
//!   `IntElement` / `UintElement` / `DoubleElement` event per element;
//!   `Vector.<T>` as values; then an empty `End`.
//! - AMF 3 dictionaries (§3.16): key, value, key, value, …, an empty `End`.
//!
//! ## Checks and limits
//!
//! The reader checks the structure as strictly as the value decoders:
//! unknown or reserved markers, invalid UTF-8 (unless
//! [`lossy_utf8`](crate::DecodeOptions::lossy_utf8), then [`Text`] holds
//! the raw bytes), flag bytes other than 0 or 1, references to table
//! entries that do not exist yet, object references whose marker differs
//! from their target's, and truncated input are errors carrying the byte
//! offset; after an error the reader returns `None`. It tracks the
//! reference tables only to check references and to know the layout of
//! objects sent with a traits reference (the strings it records borrow
//! the input), so its memory is linear in the input read; containers
//! nest at most [`max_depth`](crate::DecodeOptions::max_depth) deep (as
//! for the value decoders, numeric vectors and the AVM+ switch are not a
//! level). It never recurses and never reserves memory from a declared
//! count. Each event consumes at least one byte of input except `End`,
//! so the number of events is at most twice the input length.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::iter::FusedIterator;

use crate::externalizable::{Handler, Parts};
use crate::{DecodeOptions, Error, ErrorKind, Format, PartKind, Result, TableKind};

/// A string as it is on the wire: its bytes, UTF-8 unless the reader was
/// created with [`lossy_utf8`](crate::DecodeOptions::lossy_utf8).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Text<'a> {
    bytes: &'a [u8],
}

impl<'a> Text<'a> {
    /// The bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The text, when it is valid UTF-8 (always, unless lossy).
    #[must_use]
    pub fn to_str(&self) -> Option<&'a str> {
        core::str::from_utf8(self.bytes).ok()
    }

    /// The text, invalid sequences replaced with U+FFFD.
    #[must_use]
    pub fn to_string_lossy(&self) -> Cow<'a, str> {
        String::from_utf8_lossy(self.bytes)
    }

    /// The length in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the string is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string_lossy(), f)
    }
}

/// An AMF 3 `UTF-8-vr` string (§1.3.2) as encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Amf3String<'a> {
    /// Offset of its U29 header.
    pub offset: usize,
    /// The raw U29 header: `length << 1 | 1` inline, `index << 1` for a
    /// reference.
    pub header: u32,
    /// What the header says.
    pub value: StringValue<'a>,
}

/// An inline string or a string reference (AMF 3 §1.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StringValue<'a> {
    /// The text follows the header.
    Inline {
        /// The text.
        text: Text<'a>,
        /// The string-table index it receives; `None` for the empty string,
        /// which is never added to the table.
        index: Option<u32>,
    },
    /// A reference to string-table entry `index` (not resolved; see
    /// [`Reader::string`]).
    Reference(u32),
}

impl<'a> Amf3String<'a> {
    /// The inline text.
    #[must_use]
    pub fn inline_text(&self) -> Option<Text<'a>> {
        match self.value {
            StringValue::Inline { text, .. } => Some(text),
            StringValue::Reference(_) => None,
        }
    }

    /// The string-table index, for a reference.
    #[must_use]
    pub fn reference(&self) -> Option<u32> {
        match self.value {
            StringValue::Reference(i) => Some(i),
            StringValue::Inline { .. } => None,
        }
    }
}

/// How an AMF 3 object's traits are sent (§3.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TraitsRef {
    /// Inline traits (`U29O-traits` or `U29O-traits-ext`), entering the
    /// traits table at `index`.
    Inline {
        /// The traits-table index they receive.
        index: u32,
    },
    /// A traits reference (`U29O-traits-ref`) to entry `index`.
    Reference {
        /// The traits-table index.
        index: u32,
    },
}

/// AMF 3 traits as they were encoded inline (§3.12).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Traits<'a> {
    /// Offset of the object's U29O header that defined them.
    pub offset: usize,
    /// That raw U29O header.
    pub header: u32,
    /// The class name, as encoded there (possibly a string reference); the
    /// empty string for an anonymous object.
    pub class_name: Amf3String<'a>,
    /// Whether dynamic members follow the sealed ones.
    pub dynamic: bool,
    /// Whether the class is externalizable (`U29O-traits-ext`; the other
    /// header bits are not significant then).
    pub externalizable: bool,
    /// The sealed member names, in order.
    pub sealed_names: Vec<Amf3String<'a>>,
}

/// The element type of an AMF 3 vector (§3.15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorKind {
    /// `Vector.<int>` (marker 0x0D).
    Int,
    /// `Vector.<uint>` (marker 0x0E).
    Uint,
    /// `Vector.<Number>` (marker 0x0F).
    Double,
    /// `Vector.<T>` of objects (marker 0x10).
    Object,
}

/// One token, at its position.
#[derive(Debug, Clone, PartialEq)]
pub struct Event<'a> {
    /// Offset of its first byte in the input.
    pub offset: usize,
    /// Offset after its last byte: the value for a leaf, the header (up to
    /// the first member) for a container start; equal to `offset` for an
    /// `End` event without bytes of its own.
    pub end: usize,
    /// Nesting depth: 0 for a top-level value, one more inside each
    /// container.
    pub depth: usize,
    /// The type marker, for an event that starts a value (the byte at
    /// `offset`).
    pub marker: Option<u8>,
    /// What it is.
    pub kind: EventKind<'a>,
}

/// An AMF 0 or AMF 3 token.
#[derive(Debug, Clone, PartialEq)]
pub enum EventKind<'a> {
    /// An AMF 0 token.
    Amf0(Amf0Event<'a>),
    /// An AMF 3 token.
    Amf3(Amf3Event<'a>),
}

/// An AMF 0 token (AMF 0 §2).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Amf0Event<'a> {
    /// number-type (§2.2).
    Number(f64),
    /// boolean-type (§2.3): the raw byte (0 is false).
    Boolean(u8),
    /// string-type (§2.4).
    String(Text<'a>),
    /// long-string-type (§2.14).
    LongString(Text<'a>),
    /// XML document (§2.17).
    XmlDocument(Text<'a>),
    /// anonymous-object (§2.5), entering the object table at `index`.
    ObjectStart {
        /// The object-table index it receives.
        index: u32,
    },
    /// typed-object (§2.18), entering the object table at `index`.
    TypedObjectStart {
        /// The object-table index it receives.
        index: u32,
        /// The class name.
        class_name: Text<'a>,
    },
    /// ecma-array-type (§2.10), entering the object table at `index`.
    EcmaArrayStart {
        /// The object-table index it receives.
        index: u32,
        /// The `associative-count` as declared (readers do not rely on it:
        /// the properties end with the object-end marker).
        declared_count: u32,
    },
    /// strict-array-type (§2.12), entering the object table at `index`.
    StrictArrayStart {
        /// The object-table index it receives.
        index: u32,
        /// The `array-count`: the number of values that follow.
        count: u32,
    },
    /// A property name (`UTF-8`, §2.5); its value follows.
    Key(Text<'a>),
    /// null-marker (§2.7).
    Null,
    /// undefined-marker (§2.8).
    Undefined,
    /// unsupported-marker (§2.15).
    Unsupported,
    /// reference-type (§2.9): an object-table index, not resolved.
    Reference(u16),
    /// date-type (§2.13).
    Date {
        /// Milliseconds since the epoch.
        millis: f64,
        /// The time-zone field (reserved, should be 0).
        time_zone: i16,
    },
    /// avmplus-object-marker (§3.1): one AMF 3 value follows, at the same
    /// depth.
    AvmPlus,
    /// The end of the container started last.
    End,
}

/// An AMF 3 token (AMF 3 §3).
///
/// Every complex value (XML document, date, array, object, XML, byte
/// array, vector, dictionary) starts with a U29 header that is either a
/// [`Reference`](Amf3Event::Reference) (with the marker in
/// [`Event::marker`]) or the inline value, whose event gives the raw
/// header and the object-table `index` it receives.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Amf3Event<'a> {
    /// undefined-marker (§3.2).
    Undefined,
    /// null-marker (§3.3).
    Null,
    /// false-marker (§3.4).
    False,
    /// true-marker (§3.5).
    True,
    /// integer-type (§3.6).
    Integer {
        /// The raw U29.
        raw: u32,
        /// Its value, sign-extended from 29 bits.
        value: i32,
    },
    /// double-type (§3.7).
    Double(f64),
    /// string-type (§3.8).
    String(Amf3String<'a>),
    /// An object reference (§2.2) for the complex type of
    /// [`Event::marker`]; the index is not resolved.
    Reference {
        /// The raw U29 header (`index << 1`).
        header: u32,
        /// The object-table index.
        index: u32,
    },
    /// xml-doc-type (§3.9).
    XmlDocument {
        /// The raw U29X header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The text.
        text: Text<'a>,
    },
    /// date-type (§3.10).
    Date {
        /// The raw U29D header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// Milliseconds since the epoch.
        millis: f64,
    },
    /// array-type (§3.11).
    ArrayStart {
        /// The raw U29A header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The number of dense values (after the associative part).
        dense_count: u32,
    },
    /// object-type (§3.12).
    ObjectStart {
        /// The raw U29O header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// Inline traits or a traits reference.
        traits_ref: TraitsRef,
        /// The traits: as encoded here when inline, as encoded at their
        /// definition for a reference.
        traits: Arc<Traits<'a>>,
    },
    /// xml-type (§3.13).
    Xml {
        /// The raw U29X header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The text.
        text: Text<'a>,
    },
    /// bytearray-type (§3.14).
    ByteArray {
        /// The raw U29B header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The bytes.
        bytes: &'a [u8],
    },
    /// vector-int-type, vector-uint-type, vector-double-type,
    /// vector-object-type (§3.15).
    VectorStart {
        /// The raw U29V header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The element type.
        kind: VectorKind,
        /// The number of elements.
        count: u32,
        /// The fixed-length flag.
        fixed: bool,
        /// The object type name (`"*"` for any), for
        /// [`VectorKind::Object`].
        type_name: Option<Amf3String<'a>>,
    },
    /// dictionary-type (§3.16).
    DictionaryStart {
        /// The raw U29Dict header.
        header: u32,
        /// The object-table index it receives.
        index: u32,
        /// The number of entries (each a key value and a value).
        count: u32,
        /// The weak-keys flag.
        weak_keys: bool,
    },
    /// An associative-array key or dynamic member name; its value follows.
    Key(Amf3String<'a>),
    /// The empty string (`0x01`) ending an associative part or the dynamic
    /// members.
    KeyListEnd,
    /// An element of a `Vector.<int>`.
    IntElement(i32),
    /// An element of a `Vector.<uint>`.
    UintElement(u32),
    /// An element of a `Vector.<Number>`.
    DoubleElement(f64),
    /// Raw bytes of an externalizable body, as its handler directs.
    ExternalBytes(&'a [u8]),
    /// An externalizable object whose class has no registered handler: its
    /// body's format is unknown, so nothing after it can be read. This is
    /// the reader's last event.
    OpaqueExternalizable {
        /// The class name, resolved.
        class_name: Text<'a>,
        /// The rest of the input, from the start of the body.
        rest: &'a [u8],
    },
    /// The end of the container started last.
    End,
}

/// A container being read.
enum Frame<'a> {
    /// An AMF 0 object, typed object or ECMA array: keys until object-end.
    Amf0Props,
    /// An AMF 0 strict array: values left.
    Amf0Strict { left: u32 },
    /// An AMF 3 array.
    Array { keys_done: bool, dense_left: u32 },
    /// An AMF 3 object.
    Object {
        sealed_left: usize,
        dynamic: bool,
        dynamic_done: bool,
    },
    /// An externalizable body read through its handler.
    External {
        handler: Handler,
        class_name: String,
        parts: Vec<Option<&'a [u8]>>,
        /// Offset of the object marker, for handler errors.
        at: usize,
    },
    /// A numeric vector: elements left.
    Numbers { kind: VectorKind, left: u32 },
    /// A vector of objects: values left.
    Values { left: u32 },
    /// A dictionary: values (keys and values) left.
    Dictionary { left: u64 },
}

impl Frame<'_> {
    fn format(&self) -> Format {
        match self {
            Frame::Amf0Props | Frame::Amf0Strict { .. } => Format::Amf0,
            _ => Format::Amf3,
        }
    }
}

/// The AMF 3 reference tables, as the reader needs them.
#[derive(Default)]
struct Tables<'a> {
    strings: Vec<Text<'a>>,
    traits: Vec<(Arc<Traits<'a>>, Option<Handler>)>,
    /// The marker of each object-table entry.
    objects: Vec<u8>,
}

/// A wire-level reader over a slice; see the [module docs](self).
///
/// It is an [`Iterator`] of `Result<Event>`: after an error, or after
/// [`Amf3Event::OpaqueExternalizable`], it returns `None`.
pub struct Reader<'a> {
    input: &'a [u8],
    pos: usize,
    format: Format,
    sequence: bool,
    max_depth: usize,
    lossy: bool,
    registry: crate::ExternalizableRegistry,
    stack: Vec<Frame<'a>>,
    /// The format of the value to read next, when one is due.
    pending: Option<Format>,
    /// Whether a top-level value has been started.
    started: bool,
    /// Error or end of input: no more events.
    done: bool,
    stopped: bool,
    /// An unreadable externalizable object was started: its class name and
    /// the depth of its body.
    opaque: Option<(Text<'a>, usize)>,
    amf0_objects: u32,
    tables: Tables<'a>,
}

impl fmt::Debug for Reader<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("format", &self.format)
            .field("position", &self.pos)
            .field("depth", &self.stack.len())
            .field("done", &self.done)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

type Step<T> = core::result::Result<T, Error>;

fn err<T>(kind: ErrorKind, at: usize) -> Step<T> {
    Err(Error::at(kind, at as u64))
}

impl<'a> Reader<'a> {
    /// A reader of one AMF 0 value at the start of `input`, with the
    /// depth limit, UTF-8 handling and externalizable registry of
    /// `options`.
    #[must_use]
    pub fn amf0(input: &'a [u8], options: &DecodeOptions) -> Self {
        Self::new(input, options, Format::Amf0)
    }

    /// A reader of one AMF 3 value at the start of `input`.
    #[must_use]
    pub fn amf3(input: &'a [u8], options: &DecodeOptions) -> Self {
        Self::new(input, options, Format::Amf3)
    }

    /// A reader of one value of `format`.
    #[must_use]
    pub fn new(input: &'a [u8], options: &DecodeOptions, format: Format) -> Self {
        Reader {
            input,
            pos: 0,
            format,
            sequence: false,
            max_depth: options.max_depth,
            lossy: options.lossy_utf8,
            registry: options.externalizable.clone(),
            stack: Vec::new(),
            pending: None,
            started: false,
            done: false,
            stopped: false,
            opaque: None,
            amf0_objects: 0,
            tables: Tables::default(),
        }
    }

    /// Reads top-level values until the input ends, instead of one (as a
    /// sequence of `decode_prefix` calls would, for example the several
    /// AMF 0 values of an RTMP command). Each top-level value has its own
    /// reference tables.
    #[must_use]
    pub fn sequence(mut self, yes: bool) -> Self {
        self.sequence = yes;
        self
    }

    /// The offset of the next unread byte. After the last event of a
    /// complete value, the length of the value (or sequence).
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// The number of open containers.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// Whether the reader stopped at an externalizable object it cannot
    /// read ([`Amf3Event::OpaqueExternalizable`]).
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Entry `index` of the current AMF 3 string table, to resolve a
    /// [`StringValue::Reference`] (the table belongs to the current
    /// top-level value).
    #[must_use]
    pub fn string(&self, index: u32) -> Option<Text<'a>> {
        self.tables.strings.get(index as usize).copied()
    }

    /// Entry `index` of the current AMF 3 traits table.
    #[must_use]
    pub fn traits(&self, index: u32) -> Option<&Arc<Traits<'a>>> {
        self.tables.traits.get(index as usize).map(|(t, _)| t)
    }

    /// The text of an AMF 3 string, resolving a reference through the
    /// current string table.
    #[must_use]
    pub fn resolve(&self, s: &Amf3String<'a>) -> Option<Text<'a>> {
        match s.value {
            StringValue::Inline { text, .. } => Some(text),
            StringValue::Reference(i) => self.string(i),
        }
    }

    /// The next event (the same as [`Iterator::next`]).
    pub fn next_event(&mut self) -> Option<Result<Event<'a>>> {
        if self.done {
            return None;
        }
        match self.step() {
            Ok(Some(e)) => Some(Ok(e)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }

    // -----------------------------------------------------------------
    // Primitive reads (offsets in errors: where the field starts).

    fn bytes(&mut self, n: usize) -> Step<&'a [u8]> {
        let start = self.pos;
        match start
            .checked_add(n)
            .and_then(|end| self.input.get(start..end))
        {
            Some(b) => {
                self.pos += n;
                Ok(b)
            }
            None => err(ErrorKind::UnexpectedEof, start),
        }
    }

    fn array<const N: usize>(&mut self) -> Step<[u8; N]> {
        let b = self.bytes(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn u8(&mut self) -> Step<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn peek(&self) -> Step<u8> {
        match self.input.get(self.pos) {
            Some(&b) => Ok(b),
            None => err(ErrorKind::UnexpectedEof, self.pos),
        }
    }

    fn u16(&mut self) -> Step<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    fn u32(&mut self) -> Step<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn f64(&mut self) -> Step<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    /// AMF 3 §1.3.1 U29.
    fn u29(&mut self) -> Step<u32> {
        let mut value = 0u32;
        for _ in 0..3 {
            let b = self.u8()?;
            value = (value << 7) | u32::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        let b = self.u8()?;
        Ok((value << 8) | u32::from(b))
    }

    fn text(&mut self, len: usize) -> Step<Text<'a>> {
        let start = self.pos;
        let bytes = self.bytes(len)?;
        if !self.lossy {
            if let Err(e) = core::str::from_utf8(bytes) {
                return err(ErrorKind::InvalidUtf8, start + e.valid_up_to());
            }
        }
        Ok(Text { bytes })
    }

    /// `UTF-8-vr` (AMF 3 §1.3.2), registering an inline non-empty string.
    fn amf3_string(&mut self) -> Step<Amf3String<'a>> {
        let offset = self.pos;
        let header = self.u29()?;
        if header & 1 == 0 {
            let index = header >> 1;
            if index as usize >= self.tables.strings.len() {
                return err(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3String,
                        index,
                    },
                    offset,
                );
            }
            return Ok(Amf3String {
                offset,
                header,
                value: StringValue::Reference(index),
            });
        }
        let text = self.text((header >> 1) as usize)?;
        let index = if text.is_empty() {
            None
        } else {
            let i = self.tables.strings.len() as u32;
            self.tables.strings.push(text);
            Some(i)
        };
        Ok(Amf3String {
            offset,
            header,
            value: StringValue::Inline { text, index },
        })
    }

    fn is_empty_string(&self, s: &Amf3String<'a>) -> bool {
        self.resolve(s).is_some_and(|t| t.is_empty())
    }

    /// A complex value's U29 header: a checked reference (`Err`), or the
    /// value's table index and the header (`Ok`), registered as `marker`.
    fn amf3_header(&mut self, marker: u8) -> Step<core::result::Result<(u32, u32), Amf3Event<'a>>> {
        let at = self.pos;
        let header = self.u29()?;
        if header & 1 == 0 {
            return self.amf3_reference(marker, header, at).map(Err);
        }
        let index = self.tables.objects.len() as u32;
        self.tables.objects.push(marker);
        Ok(Ok((header, index)))
    }

    fn amf3_reference(&self, marker: u8, header: u32, at: usize) -> Step<Amf3Event<'a>> {
        let index = header >> 1;
        match self.tables.objects.get(index as usize) {
            Some(&target) if target == marker => Ok(Amf3Event::Reference { header, index }),
            Some(&target) => err(
                ErrorKind::ReferenceTypeMismatch {
                    marker,
                    target_marker: target,
                    index,
                },
                at,
            ),
            None => err(
                ErrorKind::InvalidReference {
                    table: TableKind::Amf3Object,
                    index,
                },
                at,
            ),
        }
    }

    fn flag(&mut self) -> Step<bool> {
        let at = self.pos;
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => err(ErrorKind::InvalidFlag { value }, at),
        }
    }

    // -----------------------------------------------------------------
    // The state machine.

    fn event(&self, offset: usize, marker: Option<u8>, kind: EventKind<'a>) -> Event<'a> {
        Event {
            offset,
            end: self.pos,
            depth: self.stack.len(),
            marker,
            kind,
        }
    }

    fn check_depth(&self, at: usize) -> Step<()> {
        if self.stack.len() >= self.max_depth {
            return err(
                ErrorKind::DepthLimitExceeded {
                    limit: self.max_depth,
                },
                at,
            );
        }
        Ok(())
    }

    fn open(&mut self, frame: Frame<'a>, at: usize, counted: bool) -> Step<()> {
        if counted {
            self.check_depth(at)?;
        }
        self.stack.push(frame);
        Ok(())
    }

    fn step(&mut self) -> Step<Option<Event<'a>>> {
        if self.stopped {
            return Ok(None);
        }
        if let Some((class_name, depth)) = self.opaque.take() {
            self.stopped = true;
            let rest = self.input.get(self.pos..).unwrap_or_default();
            return Ok(Some(Event {
                offset: self.pos,
                end: self.input.len(),
                depth,
                marker: None,
                kind: EventKind::Amf3(Amf3Event::OpaqueExternalizable { class_name, rest }),
            }));
        }
        loop {
            if let Some(format) = self.pending.take() {
                return match format {
                    Format::Amf0 => self.amf0_value().map(Some),
                    Format::Amf3 => self.amf3_value().map(Some),
                };
            }
            let Some(frame) = self.stack.last_mut() else {
                if !self.started || (self.sequence && self.pos < self.input.len()) {
                    self.started = true;
                    self.amf0_objects = 0;
                    self.tables = Tables::default();
                    self.pending = Some(self.format);
                    continue;
                }
                return Ok(None);
            };
            let format = frame.format();
            let start = self.pos;
            match frame {
                Frame::Amf0Props => {
                    // object-property = (UTF-8 value-type) | (UTF-8-empty object-end-marker)
                    let len = self.u16()?;
                    let key = self.text(len.into())?;
                    let marker_at = self.pos;
                    let marker = self.peek()?;
                    if marker == 0x09 {
                        if !key.is_empty() {
                            return err(ErrorKind::UnsupportedMarker { marker }, marker_at);
                        }
                        self.pos += 1;
                        return Ok(Some(self.end(start, Format::Amf0)));
                    }
                    self.pending = Some(Format::Amf0);
                    return Ok(Some(self.event(
                        start,
                        None,
                        EventKind::Amf0(Amf0Event::Key(key)),
                    )));
                }
                Frame::Amf0Strict { left }
                | Frame::Values { left }
                | Frame::Array {
                    keys_done: true,
                    dense_left: left,
                } => {
                    if *left == 0 {
                        return Ok(Some(self.end(start, format)));
                    }
                    *left -= 1;
                    self.pending = Some(format);
                }
                Frame::Dictionary { left } => {
                    if *left == 0 {
                        return Ok(Some(self.end(start, format)));
                    }
                    *left -= 1;
                    self.pending = Some(format);
                }
                Frame::Array {
                    keys_done: false, ..
                } => {
                    let key = self.amf3_string()?;
                    if self.is_empty_string(&key) {
                        if let Some(Frame::Array { keys_done, .. }) = self.stack.last_mut() {
                            *keys_done = true;
                        }
                        return Ok(Some(self.amf3_event(start, Amf3Event::KeyListEnd)));
                    }
                    self.pending = Some(Format::Amf3);
                    return Ok(Some(self.amf3_event(start, Amf3Event::Key(key))));
                }
                Frame::Object {
                    sealed_left,
                    dynamic,
                    dynamic_done,
                } => {
                    if *sealed_left > 0 {
                        *sealed_left -= 1;
                        self.pending = Some(Format::Amf3);
                        continue;
                    }
                    if !*dynamic || *dynamic_done {
                        return Ok(Some(self.end(start, Format::Amf3)));
                    }
                    let key = self.amf3_string()?;
                    if self.is_empty_string(&key) {
                        if let Some(Frame::Object { dynamic_done, .. }) = self.stack.last_mut() {
                            *dynamic_done = true;
                        }
                        return Ok(Some(self.amf3_event(start, Amf3Event::KeyListEnd)));
                    }
                    self.pending = Some(Format::Amf3);
                    return Ok(Some(self.amf3_event(start, Amf3Event::Key(key))));
                }
                Frame::External {
                    handler,
                    class_name,
                    parts,
                    at,
                } => {
                    let kind = handler
                        .next_part(class_name, &Parts::streamed(parts))
                        .map_err(|e| e.with_offset(*at as u64))?;
                    match kind {
                        PartKind::Bytes(n) => {
                            let bytes = self.bytes(n)?;
                            if let Some(Frame::External { parts, .. }) = self.stack.last_mut() {
                                parts.push(Some(bytes));
                            }
                            return Ok(Some(
                                self.amf3_event(start, Amf3Event::ExternalBytes(bytes)),
                            ));
                        }
                        PartKind::Value => {
                            parts.push(None);
                            self.pending = Some(Format::Amf3);
                        }
                        PartKind::End => return Ok(Some(self.end(start, Format::Amf3))),
                    }
                }
                Frame::Numbers { kind, left } => {
                    if *left == 0 {
                        return Ok(Some(self.end(start, Format::Amf3)));
                    }
                    *left -= 1;
                    let kind = *kind;
                    let e = match kind {
                        VectorKind::Int => Amf3Event::IntElement(i32::from_be_bytes(self.array()?)),
                        VectorKind::Uint => {
                            Amf3Event::UintElement(u32::from_be_bytes(self.array()?))
                        }
                        _ => Amf3Event::DoubleElement(self.f64()?),
                    };
                    return Ok(Some(self.amf3_event(start, e)));
                }
            }
        }
    }

    fn amf3_event(&self, start: usize, e: Amf3Event<'a>) -> Event<'a> {
        self.event(start, None, EventKind::Amf3(e))
    }

    /// Pops the top frame and returns its `End` event.
    fn end(&mut self, start: usize, format: Format) -> Event<'a> {
        self.stack.pop();
        let kind = match format {
            Format::Amf0 => EventKind::Amf0(Amf0Event::End),
            Format::Amf3 => EventKind::Amf3(Amf3Event::End),
        };
        self.event(start, None, kind)
    }

    fn amf0_value(&mut self) -> Step<Event<'a>> {
        let at = self.pos;
        let depth = self.stack.len();
        let marker = self.u8()?;
        let e = match marker {
            0x00 => Amf0Event::Number(self.f64()?),
            0x01 => Amf0Event::Boolean(self.u8()?),
            0x02 => {
                let len = self.u16()?;
                Amf0Event::String(self.text(len.into())?)
            }
            0x03 | 0x08 | 0x0A | 0x10 => {
                let index = self.amf0_objects;
                let (e, frame) = match marker {
                    0x03 => (Amf0Event::ObjectStart { index }, Frame::Amf0Props),
                    0x10 => {
                        let len = self.u16()?;
                        let class_name = self.text(len.into())?;
                        (
                            Amf0Event::TypedObjectStart { index, class_name },
                            Frame::Amf0Props,
                        )
                    }
                    0x08 => (
                        Amf0Event::EcmaArrayStart {
                            index,
                            declared_count: self.u32()?,
                        },
                        Frame::Amf0Props,
                    ),
                    _ => {
                        let count = self.u32()?;
                        (
                            Amf0Event::StrictArrayStart { index, count },
                            Frame::Amf0Strict { left: count },
                        )
                    }
                };
                self.amf0_objects = self.amf0_objects.saturating_add(1);
                let end = self.pos;
                self.open(frame, at, true)?;
                return Ok(Event {
                    offset: at,
                    end,
                    depth,
                    marker: Some(marker),
                    kind: EventKind::Amf0(e),
                });
            }
            0x05 => Amf0Event::Null,
            0x06 => Amf0Event::Undefined,
            0x07 => {
                let index = self.u16()?;
                if u32::from(index) >= self.amf0_objects {
                    return err(
                        ErrorKind::InvalidReference {
                            table: TableKind::Amf0Object,
                            index: index.into(),
                        },
                        at + 1,
                    );
                }
                Amf0Event::Reference(index)
            }
            0x0B => Amf0Event::Date {
                millis: self.f64()?,
                time_zone: i16::from_be_bytes(self.array()?),
            },
            0x0C | 0x0F => {
                let len = self.u32()? as usize;
                let text = self.text(len)?;
                if marker == 0x0C {
                    Amf0Event::LongString(text)
                } else {
                    Amf0Event::XmlDocument(text)
                }
            }
            0x0D => Amf0Event::Unsupported,
            0x11 => {
                self.pending = Some(Format::Amf3);
                Amf0Event::AvmPlus
            }
            0x04 | 0x09 | 0x0E => return err(ErrorKind::UnsupportedMarker { marker }, at),
            _ => return err(ErrorKind::UnknownMarker { marker }, at),
        };
        Ok(self.event(at, Some(marker), EventKind::Amf0(e)))
    }

    fn amf3_value(&mut self) -> Step<Event<'a>> {
        let at = self.pos;
        let depth = self.stack.len();
        let marker = self.u8()?;
        let mut opened: Option<(Frame<'a>, bool)> = None;
        let e = match marker {
            0x00 => Amf3Event::Undefined,
            0x01 => Amf3Event::Null,
            0x02 => Amf3Event::False,
            0x03 => Amf3Event::True,
            0x04 => {
                let raw = self.u29()?;
                // §3.6: sign-extend the 29-bit value.
                Amf3Event::Integer {
                    raw,
                    value: ((raw as i32) << 3) >> 3,
                }
            }
            0x05 => Amf3Event::Double(self.f64()?),
            0x06 => Amf3Event::String(self.amf3_string()?),
            0x07 | 0x0B | 0x0C => match self.amf3_header(marker)? {
                Err(reference) => reference,
                Ok((header, index)) => {
                    let len = (header >> 1) as usize;
                    match marker {
                        0x0C => Amf3Event::ByteArray {
                            header,
                            index,
                            bytes: self.bytes(len)?,
                        },
                        0x07 => Amf3Event::XmlDocument {
                            header,
                            index,
                            text: self.text(len)?,
                        },
                        _ => Amf3Event::Xml {
                            header,
                            index,
                            text: self.text(len)?,
                        },
                    }
                }
            },
            0x08 => match self.amf3_header(marker)? {
                Err(reference) => reference,
                Ok((header, index)) => Amf3Event::Date {
                    header,
                    index,
                    millis: self.f64()?,
                },
            },
            0x09 => match self.amf3_header(marker)? {
                Err(reference) => reference,
                Ok((header, index)) => {
                    let dense_count = header >> 1;
                    opened = Some((
                        Frame::Array {
                            keys_done: false,
                            dense_left: dense_count,
                        },
                        true,
                    ));
                    Amf3Event::ArrayStart {
                        header,
                        index,
                        dense_count,
                    }
                }
            },
            0x0A => {
                let (e, frame) = self.amf3_object(at)?;
                opened = frame.map(|f| (f, true));
                e
            }
            0x0D..=0x10 => match self.amf3_header(marker)? {
                Err(reference) => reference,
                Ok((header, index)) => {
                    let count = header >> 1;
                    let fixed = self.flag()?;
                    let (kind, type_name) = match marker {
                        0x0D => (VectorKind::Int, None),
                        0x0E => (VectorKind::Uint, None),
                        0x0F => (VectorKind::Double, None),
                        _ => (VectorKind::Object, Some(self.amf3_string()?)),
                    };
                    opened = Some(if kind == VectorKind::Object {
                        (Frame::Values { left: count }, true)
                    } else {
                        // Not a nesting level (as in the value decoders).
                        (Frame::Numbers { kind, left: count }, false)
                    });
                    Amf3Event::VectorStart {
                        header,
                        index,
                        kind,
                        count,
                        fixed,
                        type_name,
                    }
                }
            },
            0x11 => match self.amf3_header(marker)? {
                Err(reference) => reference,
                Ok((header, index)) => {
                    let count = header >> 1;
                    let weak_keys = self.flag()?;
                    opened = Some((
                        Frame::Dictionary {
                            left: u64::from(count) * 2,
                        },
                        true,
                    ));
                    Amf3Event::DictionaryStart {
                        header,
                        index,
                        count,
                        weak_keys,
                    }
                }
            },
            _ => return err(ErrorKind::UnknownMarker { marker }, at),
        };
        let end = self.pos;
        if let Amf3Event::ObjectStart { traits, .. } = &e {
            if traits.externalizable && opened.is_none() {
                // The next call returns the opaque body, and the last event.
                let class_name = self
                    .resolve(&traits.class_name)
                    .unwrap_or(Text { bytes: &[] });
                self.opaque = Some((class_name, depth + 1));
            }
        }
        if let Some((frame, counted)) = opened {
            self.open(frame, at, counted)?;
        }
        Ok(Event {
            offset: at,
            end,
            depth,
            marker: Some(marker),
            kind: EventKind::Amf3(e),
        })
    }

    /// `object-type` (§3.12) after the marker: the start event and, unless
    /// it is an object reference or an unreadable externalizable object,
    /// its frame.
    fn amf3_object(&mut self, at: usize) -> Step<(Amf3Event<'a>, Option<Frame<'a>>)> {
        let h_at = self.pos;
        let header = self.u29()?;
        if header & 1 == 0 {
            return Ok((self.amf3_reference(0x0A, header, h_at)?, None));
        }
        let (traits_ref, traits, handler) = if header & 2 == 0 {
            // U29O-traits-ref
            let index = header >> 2;
            let Some((traits, handler)) = self.tables.traits.get(index as usize).cloned() else {
                return err(
                    ErrorKind::InvalidReference {
                        table: TableKind::Amf3Traits,
                        index,
                    },
                    h_at,
                );
            };
            (TraitsRef::Reference { index }, traits, handler)
        } else {
            let externalizable = header & 4 != 0;
            let class_name = self.amf3_string()?;
            let mut sealed_names = Vec::new();
            if !externalizable {
                // The object is a level; checked before its names, as the
                // value decoders do.
                self.check_depth(at)?;
                // U29O-traits: the sealed names follow (never reserved
                // from the count; each takes at least one byte).
                for _ in 0..header >> 4 {
                    sealed_names.push(self.amf3_string()?);
                }
            }
            let traits = Arc::new(Traits {
                offset: h_at,
                header,
                class_name,
                dynamic: !externalizable && header & 8 != 0,
                externalizable,
                sealed_names,
            });
            let handler = if externalizable {
                let name = self.resolve(&class_name).map(|t| t.to_string_lossy());
                name.and_then(|n| self.registry.handler(&n))
            } else {
                None
            };
            let index = self.tables.traits.len() as u32;
            self.tables.traits.push((traits.clone(), handler.clone()));
            (TraitsRef::Inline { index }, traits, handler)
        };
        let index = self.tables.objects.len() as u32;
        self.tables.objects.push(0x0A);
        let frame = if !traits.externalizable {
            Some(Frame::Object {
                sealed_left: traits.sealed_names.len(),
                dynamic: traits.dynamic,
                dynamic_done: false,
            })
        } else {
            handler.map(|handler| Frame::External {
                handler,
                class_name: self
                    .resolve(&traits.class_name)
                    .map(|t| t.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                parts: Vec::new(),
                at,
            })
        };
        Ok((
            Amf3Event::ObjectStart {
                header,
                index,
                traits_ref,
                traits,
            },
            frame,
        ))
    }
}

impl<'a> Iterator for Reader<'a> {
    type Item = Result<Event<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_event()
    }
}

impl FusedIterator for Reader<'_> {}
