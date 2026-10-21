//! Emitter options and presets.

/// Which tag-resolution rules the emitter guards against when it decides
/// whether a string may be written as a plain scalar.
///
/// A plain scalar such as `true` or `0777` is not a string to a YAML
/// parser: the schema resolves it to another type. The emitter quotes every
/// string that the selected schema(s) would resolve to something else, so
/// the output loads back as the same value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Schema {
    /// The YAML 1.2 core schema (YAML 1.2.2 §10.3): `null`, `~`, booleans
    /// `true`/`false` (three casings), integers in decimal, `0o` octal and
    /// `0x` hex, and floats including `.inf` and `.nan`. Also the JSON schema
    /// (§10.2), which is a subset.
    Core,
    /// The core schema plus the YAML 1.1 types (yaml.org/type): booleans
    /// such as `yes`, `No`, `on`, `y`; `0777`-style octal, `0b` binary,
    /// `1_000` and sexagesimal `1:20` integers and floats; timestamps such
    /// as `2001-12-14`; the merge key `<<` and the value key `=`. Because
    /// YAML 1.1 loaders match numbers more loosely than yaml.org's patterns
    /// (ruamel.yaml reads `1_e3` as 1000.0), any string made only of digits,
    /// `_`, `.`, signs and `e`/`E` that holds a digit, `_` or `.` is quoted
    /// too, as are `0o`-octal, `0x` and `0b` forms with `_` separators (even
    /// underscore-only ones such as `0o_`).
    /// Output quoted this way reads back correctly with YAML 1.1 parsers as
    /// well (checked with PyYAML, ruamel.yaml and js-yaml).
    ///
    /// Anchor and alias names are limited to ASCII letters, digits, `-` and
    /// `_` (what libyaml and PyYAML accept); others fail with
    /// [`ErrorKind::InvalidAnchor`](crate::ErrorKind::InvalidAnchor).
    Yaml11Safe,
}

/// What to do with a lone surrogate (an unpaired UTF-16 code unit
/// `U+D800..=U+DFFF`) in UTF-16 input
/// ([`ScalarValue::Utf16`](crate::ScalarValue::Utf16)).
///
/// A YAML stream is Unicode text (§5.1): a lone surrogate is not a
/// character, so it can only be written as a `\uD800` escape, which parsers
/// treat differently (JavaScript-based ones read it back; parsers producing
/// Unicode strings reject it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoneSurrogates {
    /// Write it as a `\uXXXX` escape in double quotes (lossless for loaders
    /// with UTF-16 strings).
    Escape,
    /// Fail with [`ErrorKind::LoneSurrogate`](crate::ErrorKind::LoneSurrogate),
    /// so that all output is valid Unicode.
    Reject,
}

/// The order in which the members of a [`utilify_js_json::Value`] object are
/// written.
#[cfg(feature = "utilify-js-json")]
#[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyOrder {
    /// The order the keys were inserted (source order after parsing).
    Insertion,
    /// ECMAScript property order (ECMA-262 `OrdinaryOwnPropertyKeys`):
    /// array-index keys (`"0"`, `"1"`, ...) first, ascending, then the
    /// others in insertion order. This is the order a JavaScript program
    /// sees when it iterates the object.
    EcmaScript,
}

/// The quote style used when a string cannot be written plain but needs no
/// escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QuoteStyle {
    /// `'single-quoted'` (YAML 1.2.2 §7.3.2); `'` is written `''`.
    Single,
    /// `"double-quoted"` (YAML 1.2.2 §7.3.1).
    Double,
}

/// How the serde `Serializer` writes byte arrays
/// (`serialize_bytes`).
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BytesFormat {
    /// A sequence of integers `0..=255`, the form serde deserializers of
    /// other self-describing formats accept for bytes.
    Sequence,
    /// A `!!binary` scalar holding the bytes in base64 (RFC 4648 §4), the
    /// YAML 1.1 binary type (<https://yaml.org/type/binary.html>).
    Binary,
}

/// How the serde `Serializer` writes enum variants.
/// A unit variant is always its name as a string.
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EnumFormat {
    /// A mapping with one entry, `{Variant: value}` (the serde convention,
    /// "externally tagged"; readable by any YAML parser).
    Map,
    /// A local tag on the value, `!Variant value` (YAML 1.2.2 §6.8.1). A
    /// variant directly inside another tagged variant falls back to the
    /// mapping form, since a node has at most one tag.
    Tag,
}

/// Default nesting limit for sequences and mappings.
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// Default limit on how deeply the serde `Serializer`
/// may recurse (every `Some`, newtype, variant, element, key and value is
/// a level). Each level costs stack: measured with nested
/// `serde_json::Value` arrays and objects, about 1.3 KiB in unoptimised
/// builds and about 0.2 KiB in optimised ones, so 128 levels stay under
/// 200 KiB, well inside a 512 KiB thread stack either way. The same
/// default as `serde_json`'s parser.
pub const DEFAULT_RECURSION_LIMIT: usize = 128;

/// Default for [`Options::max_event_len`]: 8 MiB.
pub const DEFAULT_MAX_EVENT_LEN: usize = 8 * 1024 * 1024;

/// Default for [`Options::max_rendered_len`]: 32 MiB.
pub const DEFAULT_MAX_RENDERED_LEN: usize = 32 * 1024 * 1024;

/// Default for [`Options::max_name_len`]: 64 KiB.
pub const DEFAULT_MAX_NAME_LEN: usize = 64 * 1024;

/// Default for [`Options::max_tracked`]: 8 MiB.
pub const DEFAULT_MAX_TRACKED: usize = 8 * 1024 * 1024;

/// The largest accepted indentation width (spaces per level).
pub const MAX_INDENT: usize = 64;

/// Emitter options. Build them from a preset with the `const` builder
/// methods:
///
/// ```
/// use utilify_yaml_emit::{Options, Schema};
///
/// const MINE: Options = Options::YAML_1_2.indent(4).line_width(Some(100)).schema(Schema::Yaml11Safe);
/// assert_eq!(MINE.get_indent(), 4);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Options {
    pub(crate) indent: usize,
    pub(crate) line_width: Option<usize>,
    pub(crate) flow_level: Option<usize>,
    pub(crate) schema: Schema,
    #[cfg(feature = "utilify-js-json")]
    pub(crate) key_order: KeyOrder,
    pub(crate) quote_style: QuoteStyle,
    pub(crate) block_scalars: bool,
    pub(crate) max_depth: usize,
    pub(crate) lone_surrogates: LoneSurrogates,
    pub(crate) unique_keys: bool,
    pub(crate) max_event_len: usize,
    pub(crate) max_tracked: usize,
    pub(crate) max_rendered_len: usize,
    pub(crate) max_name_len: usize,
    pub(crate) recursion_limit: usize,
    pub(crate) explicit_start: bool,
    pub(crate) explicit_end: bool,
    pub(crate) version_directive: bool,
    #[cfg(feature = "serde")]
    pub(crate) bytes: BytesFormat,
    #[cfg(feature = "serde")]
    pub(crate) enums: EnumFormat,
}

impl Default for Options {
    fn default() -> Self {
        Options::YAML_1_2
    }
}

impl Options {
    /// The default: YAML 1.2.2 output that loads back to the same value
    /// under the core schema. Indent 2, folding at 80 columns, block style,
    /// no document markers unless needed.
    pub const YAML_1_2: Options = Options {
        indent: 2,
        line_width: Some(80),
        flow_level: None,
        schema: Schema::Core,
        #[cfg(feature = "utilify-js-json")]
        key_order: KeyOrder::Insertion,
        quote_style: QuoteStyle::Single,
        block_scalars: true,
        max_depth: DEFAULT_MAX_DEPTH,
        lone_surrogates: LoneSurrogates::Escape,
        unique_keys: true,
        max_event_len: DEFAULT_MAX_EVENT_LEN,
        max_tracked: DEFAULT_MAX_TRACKED,
        max_rendered_len: DEFAULT_MAX_RENDERED_LEN,
        max_name_len: DEFAULT_MAX_NAME_LEN,
        recursion_limit: DEFAULT_RECURSION_LIMIT,
        explicit_start: false,
        explicit_end: false,
        version_directive: false,
        #[cfg(feature = "serde")]
        bytes: BytesFormat::Sequence,
        #[cfg(feature = "serde")]
        enums: EnumFormat::Map,
    };

    /// Like [`Options::YAML_1_2`], but also quotes strings that a YAML 1.1
    /// parser would read as another type (`yes`, `on`, `0777`, `1:20`,
    /// `2001-12-14`, `<<`, ...), and writes JSON numbers in exponent form
    /// with a `.` (`1.0e+21`), which the YAML 1.1 float pattern requires.
    pub const YAML_1_1_SAFE: Options = Options::YAML_1_2.schema(Schema::Yaml11Safe);

    /// The default options ([`Options::YAML_1_2`]).
    #[must_use]
    pub const fn new() -> Options {
        Options::YAML_1_2
    }

    /// Spaces per indentation level, `1..=`[`MAX_INDENT`] (default 2).
    /// Other values make emission fail with
    /// [`ErrorKind::InvalidIndent`](crate::ErrorKind::InvalidIndent).
    ///
    /// A block scalar's indentation indicator is a single digit (§8.1.1.1),
    /// so with an indent above 9, strings whose first line starts with a
    /// space are quoted instead.
    #[must_use]
    pub const fn indent(mut self, spaces: usize) -> Options {
        self.indent = spaces;
        self
    }

    /// Preferred maximum line width for block scalars; `None` disables
    /// folding. Lines that cannot be broken may be longer. The width
    /// available to a scalar never drops below `min(width, 40)` however
    /// deep it is nested.
    #[must_use]
    pub const fn line_width(mut self, width: Option<usize>) -> Options {
        self.line_width = width;
        self
    }

    /// Nesting level from which collections are written in flow style
    /// (`[a, b]`, `{a: 1}`): `Some(0)` writes the whole document in flow
    /// style, `None` (the default) never switches. Empty collections are
    /// always `[]` and `{}`. A [`CollectionStyle`](crate::CollectionStyle)
    /// request on an event takes precedence.
    #[must_use]
    pub const fn flow_level(mut self, level: Option<usize>) -> Options {
        self.flow_level = level;
        self
    }

    /// The schema whose implicit types plain strings must not collide with.
    #[must_use]
    pub const fn schema(mut self, schema: Schema) -> Options {
        self.schema = schema;
        self
    }

    /// Member order for [`utilify_js_json::Value`] objects (default
    /// [`KeyOrder::Insertion`]). Other inputs are written in the order the
    /// caller produces them.
    #[cfg(feature = "utilify-js-json")]
    #[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
    #[must_use]
    pub const fn key_order(mut self, order: KeyOrder) -> Options {
        self.key_order = order;
        self
    }

    /// Quotes to use for strings that cannot be plain and need no escapes.
    #[must_use]
    pub const fn quote_style(mut self, style: QuoteStyle) -> Options {
        self.quote_style = style;
        self
    }

    /// Whether the automatic style choice may use literal (`|`) and folded
    /// (`>`) block scalars for multi-line and long strings (default
    /// `true`). When `false` they are quoted. An explicit
    /// [`ScalarStyle`](crate::ScalarStyle) request is still honoured.
    #[must_use]
    pub const fn block_scalars(mut self, yes: bool) -> Options {
        self.block_scalars = yes;
        self
    }

    /// Maximum nesting depth of sequences and mappings (default 1024),
    /// empty ones included. Deeper input fails with
    /// [`ErrorKind::DepthLimitExceeded`](crate::ErrorKind::DepthLimitExceeded).
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Options {
        self.max_depth = depth;
        self
    }

    /// What to do with lone surrogates in UTF-16 input (default
    /// [`LoneSurrogates::Escape`]).
    #[must_use]
    pub const fn lone_surrogates(mut self, policy: LoneSurrogates) -> Options {
        self.lone_surrogates = policy;
        self
    }

    /// Reject a mapping whose scalar keys repeat (default `true`), with
    /// [`ErrorKind::DuplicateKey`](crate::ErrorKind::DuplicateKey). Keys
    /// compare by the value a core-schema parser reads, with their tags;
    /// all NaNs are one key; collection and alias keys are not compared.
    /// The check keeps
    /// every scalar key of each open mapping, so memory grows with the
    /// widest mapping; turn it off to stream very wide mappings in bounded
    /// memory when the keys are known to be unique.
    #[must_use]
    pub const fn unique_keys(mut self, yes: bool) -> Options {
        self.unique_keys = yes;
        self
    }

    /// The longest text one event may carry, in bytes: a scalar's UTF-8
    /// text (UTF-16 input counts its UTF-8 length) plus its anchor
    /// and tag (default [`DEFAULT_MAX_EVENT_LEN`], 8 MiB). Longer events
    /// fail with [`ErrorKind::EventTooLarge`](crate::ErrorKind::EventTooLarge)
    /// before anything is allocated for them. A scalar is analysed and
    /// rendered whole (its style depends on all of its text), so emitting
    /// one takes 4 bytes per character for the analysis plus its written
    /// form, which [`max_rendered_len`](Options::max_rendered_len) bounds.
    #[must_use]
    pub const fn max_event_len(mut self, bytes: usize) -> Options {
        self.max_event_len = bytes;
        self
    }

    /// The longest written form of one scalar node, in bytes: its
    /// properties (tag, anchor), indicators and text, for every kind of
    /// scalar, as a key or a value alike (default
    /// [`DEFAULT_MAX_RENDERED_LEN`], 32 MiB). Escapes can make a scalar 4
    /// times longer than its text, `%`-escaping a tag 3 times, and a block
    /// scalar repeats its indentation (up to `max_depth` × `indent`
    /// columns) on every line. Every append is checked before it is made,
    /// and properties are measured before they are rendered, so the
    /// emitter fails with
    /// [`ErrorKind::RenderedTooLarge`](crate::ErrorKind::RenderedTooLarge)
    /// without allocating output past the limit (plus a few bytes of
    /// indicators). Collection properties are held to the same limit. With
    /// the defaults, one event needs at most about 32 MiB of analysis
    /// (8 MiB of text) plus 32 MiB of output.
    #[must_use]
    pub const fn max_rendered_len(mut self, bytes: usize) -> Options {
        self.max_rendered_len = bytes;
        self
    }

    /// The longest anchor, alias or tag name, in bytes (default
    /// [`DEFAULT_MAX_NAME_LEN`], 64 KiB); longer names fail with
    /// [`ErrorKind::NameTooLong`](crate::ErrorKind::NameTooLong). Names are
    /// checked, escaped and compared whole, so this bounds that work per
    /// event (the async emitters do it within one poll).
    #[must_use]
    pub const fn max_name_len(mut self, bytes: usize) -> Options {
        self.max_name_len = bytes;
        self
    }

    /// The most memory, in bytes, the emitter may use to remember the
    /// scalar keys of open mappings (for
    /// [`unique_keys`](Options::unique_keys)) and the anchors of the
    /// current document (for aliases): each entry costs its text plus 32
    /// bytes (default [`DEFAULT_MAX_TRACKED`], 8 MiB). More fails with
    /// [`ErrorKind::TrackingLimitExceeded`](crate::ErrorKind::TrackingLimitExceeded).
    /// Keys are released when their mapping ends, anchors when the
    /// document ends.
    #[must_use]
    pub const fn max_tracked(mut self, bytes: usize) -> Options {
        self.max_tracked = bytes;
        self
    }

    /// How deeply the serde `Serializer` may recurse
    /// (default [`DEFAULT_RECURSION_LIMIT`], 128), counting every nested
    /// `serialize` call; deeper values fail with
    /// [`ErrorKind::RecursionLimitExceeded`](crate::ErrorKind::RecursionLimitExceeded).
    /// This bounds stack use (see [`DEFAULT_RECURSION_LIMIT`] for the
    /// measured cost per level); [`max_depth`](Options::max_depth) still
    /// applies to collections.
    #[must_use]
    pub const fn recursion_limit(mut self, levels: usize) -> Options {
        self.recursion_limit = levels;
        self
    }

    /// Start every document with `---` (§9.1.3). By default only documents
    /// that need it get the marker: every document after the first, empty
    /// documents, documents with a `%YAML` directive and documents whose
    /// root is a block collection with a tag or anchor.
    #[must_use]
    pub const fn explicit_start(mut self, yes: bool) -> Options {
        self.explicit_start = yes;
        self
    }

    /// End every document with `...` (§9.1.2). By default only a document
    /// whose last scalar keeps trailing line breaks (`|+`) gets it, and a
    /// document followed by one with a `%YAML` directive.
    #[must_use]
    pub const fn explicit_end(mut self, yes: bool) -> Options {
        self.explicit_end = yes;
        self
    }

    /// Begin every document with a `%YAML 1.2` directive (§6.8.1); implies
    /// `---`. YAML 1.1 parsers may warn about or reject the directive.
    #[must_use]
    pub const fn version_directive(mut self, yes: bool) -> Options {
        self.version_directive = yes;
        self
    }

    /// How the serde serializer writes byte arrays (default
    /// [`BytesFormat::Sequence`]).
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    #[must_use]
    pub const fn bytes(mut self, format: BytesFormat) -> Options {
        self.bytes = format;
        self
    }

    /// How the serde serializer writes enum variants (default
    /// [`EnumFormat::Map`]).
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    #[must_use]
    pub const fn enums(mut self, format: EnumFormat) -> Options {
        self.enums = format;
        self
    }

    /// Spaces per indentation level.
    #[must_use]
    pub const fn get_indent(&self) -> usize {
        self.indent
    }

    /// Preferred line width (`None`: unlimited).
    #[must_use]
    pub const fn get_line_width(&self) -> Option<usize> {
        self.line_width
    }

    /// Level from which collections use flow style.
    #[must_use]
    pub const fn get_flow_level(&self) -> Option<usize> {
        self.flow_level
    }

    /// The quoting schema.
    #[must_use]
    pub const fn get_schema(&self) -> Schema {
        self.schema
    }

    /// The key order for [`utilify_js_json::Value`] objects.
    #[cfg(feature = "utilify-js-json")]
    #[cfg_attr(docsrs, doc(cfg(feature = "utilify-js-json")))]
    #[must_use]
    pub const fn get_key_order(&self) -> KeyOrder {
        self.key_order
    }

    /// The preferred quote style.
    #[must_use]
    pub const fn get_quote_style(&self) -> QuoteStyle {
        self.quote_style
    }

    /// Whether the automatic style choice may use block scalars.
    #[must_use]
    pub const fn get_block_scalars(&self) -> bool {
        self.block_scalars
    }

    /// The nesting limit.
    #[must_use]
    pub const fn get_max_depth(&self) -> usize {
        self.max_depth
    }

    /// The lone-surrogate policy.
    #[must_use]
    pub const fn get_lone_surrogates(&self) -> LoneSurrogates {
        self.lone_surrogates
    }

    /// Whether duplicate scalar keys are rejected.
    #[must_use]
    pub const fn get_unique_keys(&self) -> bool {
        self.unique_keys
    }

    /// The longest event text, in bytes.
    #[must_use]
    pub const fn get_max_event_len(&self) -> usize {
        self.max_event_len
    }

    /// The longest written form of one scalar, in bytes.
    #[must_use]
    pub const fn get_max_rendered_len(&self) -> usize {
        self.max_rendered_len
    }

    /// The longest anchor, alias or tag name, in bytes.
    #[must_use]
    pub const fn get_max_name_len(&self) -> usize {
        self.max_name_len
    }

    /// The key and anchor tracking budget, in bytes.
    #[must_use]
    pub const fn get_max_tracked(&self) -> usize {
        self.max_tracked
    }

    /// The serde recursion limit.
    #[must_use]
    pub const fn get_recursion_limit(&self) -> usize {
        self.recursion_limit
    }

    /// Whether every document starts with `---`.
    #[must_use]
    pub const fn get_explicit_start(&self) -> bool {
        self.explicit_start
    }

    /// Whether every document ends with `...`.
    #[must_use]
    pub const fn get_explicit_end(&self) -> bool {
        self.explicit_end
    }

    /// Whether documents get a `%YAML 1.2` directive.
    #[must_use]
    pub const fn get_version_directive(&self) -> bool {
        self.version_directive
    }

    /// The serde byte-array format.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    #[must_use]
    pub const fn get_bytes(&self) -> BytesFormat {
        self.bytes
    }

    /// The serde enum format.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    #[must_use]
    pub const fn get_enums(&self) -> EnumFormat {
        self.enums
    }
}
