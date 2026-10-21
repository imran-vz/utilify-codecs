//! Decoder and encoder options.

use crate::ExternalizableRegistry;

/// Default nesting limit of the value decoders ([`DecodeOptions::max_depth`]).
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// Default nesting limit of the serde serialisers and deserialisers
/// ([`DecodeOptions::serde_max_depth`], [`EncodeOptions::serde_max_depth`]).
pub const DEFAULT_SERDE_MAX_DEPTH: usize = 64;

/// Default for [`DecodeOptions::max_expanded_values`].
pub const DEFAULT_MAX_EXPANDED_VALUES: usize = 1 << 24;

/// Default for [`DecodeOptions::max_value_nodes`] (2^20).
pub const DEFAULT_MAX_VALUE_NODES: usize = 1 << 20;

/// Default for [`DecodeOptions::max_value_bytes`] (64 MiB).
pub const DEFAULT_MAX_VALUE_BYTES: usize = 1 << 26;

/// Default for [`DecodeOptions::max_message_len`] (64 MiB).
pub const DEFAULT_MAX_MESSAGE_LEN: usize = 1 << 26;

/// Default for [`EncodeOptions::max_reference_entries`] (2^14).
pub const DEFAULT_MAX_REFERENCE_ENTRIES: usize = 1 << 14;

/// Default for [`EncodeOptions::max_buffered_bytes`] (64 MiB).
pub const DEFAULT_MAX_BUFFERED_BYTES: usize = 1 << 26;

/// Default for [`DecodeOptions::max_expanded_bytes`] (128 MiB).
pub const DEFAULT_MAX_EXPANDED_BYTES: usize = 1 << 27;

/// Options for the AMF 0 and AMF 3 decoders and deserialisers.
///
/// ```
/// use utilify_amf::{amf3, DecodeOptions};
///
/// let options = DecodeOptions::FLEX.max_depth(64).lossy_utf8(true);
/// assert_eq!(amf3::decode_with(b"\x06\x05\xFFa", &options)?, amf3::Value::from("\u{FFFD}a"));
/// # Ok::<(), utilify_amf::Error>(())
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DecodeOptions {
    pub(crate) max_depth: usize,
    pub(crate) serde_max_depth: usize,
    pub(crate) lossy_utf8: bool,
    pub(crate) externalizable: ExternalizableRegistry,
    pub(crate) max_expanded_values: usize,
    pub(crate) max_expanded_bytes: usize,
    pub(crate) check_packet_lengths: bool,
    pub(crate) max_message_len: usize,
    pub(crate) max_value_nodes: usize,
    pub(crate) max_value_bytes: usize,
}

impl DecodeOptions {
    /// Strict decoding: invalid UTF-8 is an error, no externalizable classes
    /// are known, nesting depth at most [`DEFAULT_MAX_DEPTH`]
    /// ([`DEFAULT_SERDE_MAX_DEPTH`] for serde), reference expansion within
    /// [`DEFAULT_MAX_EXPANDED_VALUES`] and [`DEFAULT_MAX_EXPANDED_BYTES`],
    /// packet lengths checked, at most [`DEFAULT_MAX_VALUE_NODES`] steps and
    /// [`DEFAULT_MAX_VALUE_BYTES`] retained bytes per value, and
    /// [`DEFAULT_MAX_MESSAGE_LEN`] buffered bytes per message.
    pub const STRICT: DecodeOptions = DecodeOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        serde_max_depth: DEFAULT_SERDE_MAX_DEPTH,
        lossy_utf8: false,
        externalizable: ExternalizableRegistry::EMPTY,
        max_expanded_values: DEFAULT_MAX_EXPANDED_VALUES,
        max_expanded_bytes: DEFAULT_MAX_EXPANDED_BYTES,
        check_packet_lengths: true,
        max_message_len: DEFAULT_MAX_MESSAGE_LEN,
        max_value_nodes: DEFAULT_MAX_VALUE_NODES,
        max_value_bytes: DEFAULT_MAX_VALUE_BYTES,
    };

    /// [`DecodeOptions::STRICT`] that also reads the Flex externalizable
    /// classes ([`ExternalizableRegistry::FLEX`]).
    pub const FLEX: DecodeOptions = DecodeOptions {
        max_depth: DEFAULT_MAX_DEPTH,
        serde_max_depth: DEFAULT_SERDE_MAX_DEPTH,
        lossy_utf8: false,
        externalizable: ExternalizableRegistry::FLEX,
        max_expanded_values: DEFAULT_MAX_EXPANDED_VALUES,
        max_expanded_bytes: DEFAULT_MAX_EXPANDED_BYTES,
        check_packet_lengths: true,
        max_message_len: DEFAULT_MAX_MESSAGE_LEN,
        max_value_nodes: DEFAULT_MAX_VALUE_NODES,
        max_value_bytes: DEFAULT_MAX_VALUE_BYTES,
    };

    /// The maximum nesting depth of containers (objects, arrays, vectors,
    /// dictionaries, externalizable bodies) for the value decoders; a value
    /// at the limit decodes, one level deeper is
    /// [`ErrorKind::DepthLimitExceeded`](crate::ErrorKind::DepthLimitExceeded).
    /// The specifications set no limit; the decoders are iterative, so any
    /// limit is safe for the stack.
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// The maximum nesting depth while deserialising with serde. serde
    /// recursion uses the call stack (through the target types), so keep
    /// this small for small stacks. The default, 64, is safe on a 512 KiB
    /// stack in debug builds with a margin: the deepest-using path measured
    /// (objects into this crate's `amf3::Value`) overflowed such a stack at
    /// 107 levels; target types with larger frames need a lower limit.
    #[must_use]
    pub const fn serde_max_depth(mut self, depth: usize) -> Self {
        self.serde_max_depth = depth;
        self
    }

    /// Replace invalid UTF-8 with U+FFFD instead of failing (relaxes AMF 0
    /// §1.3.1 and AMF 3 §1.3.2, which require UTF-8).
    #[must_use]
    pub const fn lossy_utf8(mut self, yes: bool) -> Self {
        self.lossy_utf8 = yes;
        self
    }

    /// The externalizable classes (AMF 3 §3.12) the decoders can read.
    /// Objects of other externalizable classes are an
    /// [`ErrorKind::Externalizable`](crate::ErrorKind::Externalizable) error.
    #[must_use]
    pub fn externalizable(mut self, registry: ExternalizableRegistry) -> Self {
        self.externalizable = registry;
        self
    }

    /// The externalizable classes.
    #[must_use]
    pub fn registry(&self) -> &ExternalizableRegistry {
        &self.externalizable
    }

    /// While deserialising with serde, the maximum number of values that
    /// may be produced by re-reading values through object references. A
    /// reference stands for a copy of the value it points to, so a small
    /// input can expand to a huge one; past the limit deserialisation fails
    /// with [`ErrorKind::ExpansionLimitExceeded`](crate::ErrorKind::ExpansionLimitExceeded).
    #[must_use]
    pub const fn max_expanded_values(mut self, n: usize) -> Self {
        self.max_expanded_values = n;
        self
    }

    /// While deserialising with serde, the maximum number of bytes of
    /// strings, byte arrays and member names delivered through references
    /// (string, traits and object references); past the limit
    /// deserialisation fails with
    /// [`ErrorKind::StringExpansionLimitExceeded`](crate::ErrorKind::StringExpansionLimitExceeded).
    #[must_use]
    pub const fn max_expanded_bytes(mut self, n: usize) -> Self {
        self.max_expanded_bytes = n;
        self
    }

    /// The longest message a stream reader buffers whole: serde's
    /// `from_reader`, and the async readers' `deserialize` and
    /// `read_message`, read one value's bytes into memory (serde
    /// deserialisation cannot pause), and fail with
    /// [`ErrorKind::MessageTooLong`](crate::ErrorKind::MessageTooLong) as
    /// soon as it would pass this length. (`read_value` builds the value as
    /// bytes arrive and does not hold the bytes.)
    #[must_use]
    pub const fn max_message_len(mut self, n: usize) -> Self {
        self.max_message_len = n;
        self
    }

    /// The most decoding steps one value may take (default 2^20): each
    /// value counts one, and each step inside a container one more (an
    /// element or member slot, a member or sealed-trait name, an
    /// externalizable part, an empty byte part included since it consumes
    /// no input, a block of 1024 numeric-vector elements counted by
    /// element index so the verdict never depends on how the input
    /// arrives, the end),
    /// so a container of `n` children counts about `2n`. Past it decoding
    /// fails with [`ErrorKind::NodeLimitExceeded`](crate::ErrorKind::NodeLimitExceeded)
    /// before the step starts. This bounds the work of decoding and of
    /// freeing a value; [`max_value_bytes`](Self::max_value_bytes) bounds
    /// its memory.
    ///
    /// It applies to every decoder: slices, `std::io` and async readers,
    /// codecs, packets, the framing behind serde's `from_reader` and the
    /// async readers, and the bookkeeping of serde slice deserialisation
    /// (externalizable parts and decisions). An AMF 0 value and its AVM+
    /// values share one count. `max_depth` bounds nesting only; AMF 3
    /// counts (dense array lengths, vector lengths, sealed member counts)
    /// are at most 2^28 − 1 by their U29 encoding (§1.3.1), but the
    /// associative part of an array, dynamic members and externalizable
    /// bodies have no count.
    #[must_use]
    pub const fn max_value_nodes(mut self, n: usize) -> Self {
        self.max_value_nodes = n;
        self
    }

    /// The most bytes one value may retain while it is decoded (default
    /// 64 MiB), partial values included (a failed or cancelled
    /// `read_value`, which has no message length limit): string, XML and
    /// byte-array payloads and numeric-vector elements at their declared
    /// lengths, checked before any of them is read; a fixed slot per value
    /// (the largest of the value, member, dictionary-half and
    /// externalizable-part slots, plus its externalizable decision);
    /// reference-table entries; externalizable byte parts. Past it decoding
    /// fails with [`ErrorKind::ValueSizeLimitExceeded`](crate::ErrorKind::ValueSizeLimitExceeded).
    ///
    /// The value tree's memory is then about this budget (allocator
    /// overhead and vector growth aside) plus `max_value_nodes` × 16 bytes
    /// of step bookkeeping. serde slice deserialisation builds no value
    /// tree; its externalizable bookkeeping is charged the same way.
    #[must_use]
    pub const fn max_value_bytes(mut self, n: usize) -> Self {
        self.max_value_bytes = n;
        self
    }

    /// Whether the length fields of AMF packet headers and messages (AMF 0
    /// §4) must match the values (`0xFFFFFFFF`, "unknown", always passes).
    /// `false` ignores them.
    #[must_use]
    pub const fn check_packet_lengths(mut self, yes: bool) -> Self {
        self.check_packet_lengths = yes;
        self
    }
}

impl Default for DecodeOptions {
    fn default() -> Self {
        DecodeOptions::STRICT
    }
}

/// Options for the encoders and serialisers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    pub(crate) string_references: bool,
    pub(crate) traits_references: bool,
    pub(crate) struct_class_names: bool,
    pub(crate) avm_plus: bool,
    pub(crate) serde_max_depth: usize,
    pub(crate) max_buffered_bytes: usize,
    pub(crate) max_reference_entries: usize,
}

impl EncodeOptions {
    /// Send repeated AMF 3 strings and traits by reference (as Flash Player
    /// does), anonymous objects for structs, plain AMF 0.
    pub const DEFAULT: EncodeOptions = EncodeOptions {
        string_references: true,
        traits_references: true,
        struct_class_names: false,
        avm_plus: false,
        serde_max_depth: DEFAULT_SERDE_MAX_DEPTH,
        max_buffered_bytes: DEFAULT_MAX_BUFFERED_BYTES,
        max_reference_entries: DEFAULT_MAX_REFERENCE_ENTRIES,
    };

    /// Send repeated non-empty AMF 3 strings as string-table references
    /// (AMF 3 §1.3.2); `false` sends every string inline, which the
    /// specification also allows. A repeat of the same string allocation
    /// is always found (by address); equal content in another allocation
    /// is found only for strings of at most 256 bytes, so the encoder never
    /// hashes a long string (longer ones then go inline).
    #[must_use]
    pub const fn string_references(mut self, yes: bool) -> Self {
        self.string_references = yes;
        self
    }

    /// The most entries each of the AMF 3 value encoder's lookup tables
    /// (strings by address and by content, traits by address and by
    /// content) keeps, per value (default 2^14). Past it, new strings and
    /// traits are sent inline (they still take their table index, so
    /// earlier references stay right), which AMF 3 §1.3.2 and §3.12 allow.
    /// Nothing is kept per string or traits past the cap, so this bounds
    /// the encoder's memory (besides one byte per complex value, its
    /// object-table marker) and the work of one table growth
    /// (every entry is rehashed then; at the default about a millisecond
    /// at most); entries hold no allocations of their own, so dropping the
    /// tables is constant work.
    #[must_use]
    pub const fn max_reference_entries(mut self, n: usize) -> Self {
        self.max_reference_entries = n;
        self
    }

    /// Send repeated AMF 3 traits as traits-table references (§3.12). The
    /// same `Traits` value repeated is always found (by address); equal
    /// traits in another allocation are found only when they have at most
    /// 256 sealed names (larger ones then go inline again).
    #[must_use]
    pub const fn traits_references(mut self, yes: bool) -> Self {
        self.traits_references = yes;
        self
    }

    /// serde: write structs as typed objects (AMF 0 §2.18, AMF 3 §3.12)
    /// whose class name is the struct's serde name (use
    /// `#[serde(rename = "com.example.Point")]` to choose it), instead of
    /// anonymous objects.
    #[must_use]
    pub const fn struct_class_names(mut self, yes: bool) -> Self {
        self.struct_class_names = yes;
        self
    }

    /// serde, AMF 0: write the value as an AMF 3 value after the AVM+ marker
    /// (AMF 0 §3.1), as Flash Player 9 and later do with
    /// `ObjectEncoding.AMF3`.
    #[must_use]
    pub const fn avm_plus(mut self, yes: bool) -> Self {
        self.avm_plus = yes;
        self
    }

    /// The most bytes serde serialisation holds in memory: the temporary
    /// buffers of sequences and maps of unknown length and of structs
    /// written without probing, together, and the async writers'
    /// `serialize` (serde cannot pause for an async writer, so it
    /// serialises into memory first). Past it serialisation fails with
    /// [`ErrorKind::Unencodable`](crate::ErrorKind::Unencodable) before the
    /// buffer grows. (`write_value` streams in pieces and needs no such
    /// limit.)
    #[must_use]
    pub const fn max_buffered_bytes(mut self, n: usize) -> Self {
        self.max_buffered_bytes = n;
        self
    }

    /// The maximum nesting depth while serialising with serde (and of the
    /// value types' `Serialize` implementations, which recurse).
    #[must_use]
    pub const fn serde_max_depth(mut self, depth: usize) -> Self {
        self.serde_max_depth = depth;
        self
    }
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions::DEFAULT
    }
}
