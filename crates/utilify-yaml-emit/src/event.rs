//! The events an [`Emitter`](crate::Emitter) consumes.
//!
//! The event model follows the YAML 1.2.2 serialization tree (§3.2.2):
//! documents hold one root node; nodes are scalars, sequences, mappings or
//! aliases; nodes may carry an anchor (§6.9.2) and a tag (§6.8.1).
//! Presentation details are requests ([`ScalarStyle`], [`Chomping`],
//! [`CollectionStyle`]) that the emitter honours whenever doing so cannot
//! change what is read back; with [`StyleMode::Require`] or
//! [`StyleMode::Trusted`] a scalar request that cannot be honoured is an
//! error instead.

/// One step of a YAML serialization.
///
/// ```
/// use utilify_yaml_emit::{Collection, Emitter, Event, Scalar};
///
/// let mut e = Emitter::new(String::new());
/// e.emit(Event::MappingStart(Collection::new()))?;
/// e.emit(Scalar::str("name"))?;
/// e.emit(Scalar::str("Ada"))?;
/// e.emit(Event::MappingEnd)?;
/// assert_eq!(e.finish()?, "name: Ada\n");
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Event<'a> {
    /// Begins a document. Optional: a node event outside a document begins
    /// one. Whether `---` is written depends on the options and on what
    /// the document needs.
    DocumentStart,
    /// Ends the current document. Optional: the next document, and
    /// [`Emitter::finish`](crate::Emitter::finish), end it. A document
    /// started with `DocumentStart` and ended before any node is an empty
    /// document (`---` alone, which reads as `null`).
    DocumentEnd,
    /// Begins a sequence.
    SequenceStart(Collection<'a>),
    /// Ends the innermost sequence.
    SequenceEnd,
    /// Begins a mapping; its children alternate key, value.
    MappingStart(Collection<'a>),
    /// Ends the innermost mapping (after a value, not after a key).
    MappingEnd,
    /// A scalar node.
    Scalar(Scalar<'a>),
    /// An alias node `*name` (§7.1), referring to an earlier anchor. The
    /// emitter checks the name's characters and that an anchor of that name
    /// was defined earlier in the same document
    /// ([`ErrorKind::UndefinedAlias`](crate::ErrorKind::UndefinedAlias)).
    Alias(&'a str),
}

impl<'a> From<Scalar<'a>> for Event<'a> {
    fn from(s: Scalar<'a>) -> Event<'a> {
        Event::Scalar(s)
    }
}

/// A requested scalar presentation.
///
/// A request is honoured when the scalar, written that way at that place,
/// reads back as the same value; otherwise the emitter uses its automatic
/// choice, or fails, depending on the scalar's [`StyleMode`]. Plain `true` would read back as a boolean, so it is quoted; a
/// block scalar cannot appear in a flow collection or as an implicit key;
/// single quotes cannot hold characters that need escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ScalarStyle {
    /// Let the emitter choose (see the crate documentation).
    #[default]
    Any,
    /// Plain (§7.3.3).
    Plain,
    /// Single-quoted (§7.3.2).
    SingleQuoted,
    /// Double-quoted (§7.3.1).
    DoubleQuoted,
    /// Literal block scalar `|` (§8.1.2).
    Literal,
    /// Folded block scalar `>` (§8.1.3).
    Folded,
}

/// How strictly a scalar's requested [`ScalarStyle`] (and [`Chomping`]) is
/// applied.
///
/// ```
/// use utilify_yaml_emit::{Emitter, ErrorKind, Scalar, ScalarStyle, StyleMode, StyleRefusal};
///
/// // `Prefer` (the default) falls back to a safe style; `Require` fails.
/// let mut e = Emitter::new(String::new());
/// e.emit(Scalar::str("true").style(ScalarStyle::Plain))?;
/// assert_eq!(e.finish()?, "'true'\n");
///
/// let mut e = Emitter::new(String::new());
/// let err = e.emit(Scalar::str("true").style(ScalarStyle::Plain).style_mode(StyleMode::Require));
/// assert!(matches!(
///     err.unwrap_err().kind(),
///     ErrorKind::StyleNotAllowed { reason: StyleRefusal::Resolves, .. }
/// ));
///
/// // `Trusted`: the caller vouches for how the plain text resolves.
/// let mut e = Emitter::new(String::new());
/// e.emit(Scalar::str("1.e+21").style(ScalarStyle::Plain).style_mode(StyleMode::Trusted))?;
/// assert_eq!(e.finish()?, "1.e+21\n"); // a float to a core-schema parser
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum StyleMode {
    /// The request is a preference: it is used when the scalar, written
    /// that way at that place, reads back as the same value, and replaced
    /// by the automatic choice otherwise. Never fails.
    #[default]
    Prefer,
    /// The request is written exactly, or the event fails with
    /// [`ErrorKind::StyleNotAllowed`](crate::ErrorKind::StyleNotAllowed)
    /// (nothing is written for it). The accepted (text, style, place)
    /// combinations are exactly those [`StyleMode::Prefer`] honours, so
    /// the round-trip guarantee is unchanged. One refinement: a plain
    /// scalar with a tag other than `!` is not refused for
    /// [`StyleRefusal::Resolves`](crate::StyleRefusal::Resolves), since an
    /// explicit tag, not the schema, decides its type (§3.3.2, §6.8.1).
    /// [`ScalarStyle::Any`] still means the automatic choice.
    Require,
    /// Like [`StyleMode::Require`], but a plain scalar is written even
    /// when the schema would resolve it to another type: the caller takes
    /// responsibility for what the text means to the reader (`1.e+21` as
    /// a float, `yes` or `2001-12-14` plain under the YAML 1.2 core
    /// schema, `~` as null). The round-trip guarantee then covers the text
    /// and style, not a string type. Everything that would make the
    /// document unparseable, or change the text a parser reads, is still
    /// refused: the plain grammar (§7.3.3), document markers (§9.1.2) and
    /// this crate's portability rules for flow collections. Duplicate-key
    /// detection compares such keys by the core-schema value of the text.
    Trusted,
}

/// The requested chomping indicator of a literal or folded block scalar
/// (YAML 1.2.2 §8.1.1.2). It is used only when the scalar is written as a
/// block scalar.
///
/// Chomping decides how a parser treats the final line break and trailing
/// empty lines, so it must agree with the text's trailing line breaks:
///
/// | Chomping | Header | Trailing line breaks in the text |
/// |---|---|---|
/// | `Strip` | `\|-` | none |
/// | `Clip` | `\|` | exactly one |
/// | `Keep` | `\|+` | one or more |
///
/// Any other combination cannot be written without changing the value: it
/// falls back to `Auto` under [`StyleMode::Prefer`] and fails with
/// [`StyleRefusal::Chomping`](crate::StyleRefusal::Chomping) otherwise. A
/// document ending in a keep-chomped scalar gets a `...` marker (§9.1.2),
/// so nothing after it is read as its trailing lines.
///
/// ```
/// use utilify_yaml_emit::{Chomping, Collection, Emitter, Event, Scalar, ScalarStyle, StyleMode};
///
/// // YAML 1.2.2 Example 8.4, "Chomping Final Line Break".
/// let mut e = Emitter::new(String::new());
/// e.emit(Event::MappingStart(Collection::new()))?;
/// for (key, text, chomping) in [
///     ("strip", "text", Chomping::Strip),
///     ("clip", "text\n", Chomping::Clip),
///     ("keep", "text\n", Chomping::Keep),
/// ] {
///     e.emit(Scalar::str(key))?;
///     e.emit(Scalar::str(text).style(ScalarStyle::Literal).chomping(chomping).style_mode(StyleMode::Require))?;
/// }
/// e.emit(Event::MappingEnd)?;
/// assert_eq!(e.finish()?, "strip: |-\n  text\nclip: |\n  text\nkeep: |+\n  text\n...\n");
/// # Ok::<(), utilify_yaml_emit::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Chomping {
    /// Chosen from the text: `-` for no trailing line break, none for
    /// one, `+` for two or more.
    #[default]
    Auto,
    /// `-`: the final line break and trailing empty lines are dropped.
    Strip,
    /// No indicator: the final line break is kept, trailing empty lines
    /// are dropped.
    Clip,
    /// `+`: the final line break and trailing empty lines are kept.
    Keep,
}

/// A requested collection presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum CollectionStyle {
    /// Block style unless [`Options::flow_level`](crate::Options::flow_level)
    /// says otherwise or the collection is inside a flow collection.
    #[default]
    Any,
    /// Block style (§8.2), except inside a flow collection, where only
    /// flow style exists.
    Block,
    /// Flow style (§7.4).
    Flow,
}

/// A node tag (§6.8.1).
///
/// The emitter writes it in shorthand or verbatim form and
/// percent-encodes (as UTF-8, §5.6) every character that the form does not
/// allow, `%` itself, and `#` (which PyYAML and ruamel.yaml do not accept
/// in tags), so any text can be used. A tag on a scalar does not change how
/// the scalar is quoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Tag<'a> {
    /// The non-specific tag `!`, which forces a scalar to be read as a
    /// string (§6.8.1 "Non-Specific Tags").
    NonSpecific,
    /// A local tag `!name` (primary handle).
    Local(&'a str),
    /// A tag in the `tag:yaml.org,2002:` namespace, `!!name` (secondary
    /// handle), such as `!!binary` or `!!set`.
    Yaml(&'a str),
    /// A verbatim tag `!<uri>`, such as `!<tag:example.com,2026:point>`.
    Verbatim(&'a str),
}

/// The properties and style of a sequence or mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Collection<'a> {
    /// The anchor (§6.9.2), without `&`.
    pub anchor: Option<&'a str>,
    /// The tag.
    pub tag: Option<Tag<'a>>,
    /// The requested style.
    pub style: CollectionStyle,
}

impl<'a> Collection<'a> {
    /// No anchor, no tag, automatic style.
    #[must_use]
    pub const fn new() -> Collection<'a> {
        Collection {
            anchor: None,
            tag: None,
            style: CollectionStyle::Any,
        }
    }

    /// Sets the anchor.
    #[must_use]
    pub const fn anchor(mut self, name: &'a str) -> Collection<'a> {
        self.anchor = Some(name);
        self
    }

    /// Sets the tag.
    #[must_use]
    pub const fn tag(mut self, tag: Tag<'a>) -> Collection<'a> {
        self.tag = Some(tag);
        self
    }

    /// Sets the requested style.
    #[must_use]
    pub const fn style(mut self, style: CollectionStyle) -> Collection<'a> {
        self.style = style;
        self
    }
}

/// The content of a scalar node.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ScalarValue<'a> {
    /// `null` (core schema null).
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// A signed integer, in decimal.
    Int(i128),
    /// An unsigned integer, in decimal.
    UInt(u128),
    /// A floating-point value written so that it reads back as a float
    /// under the core and YAML 1.1 schemas: shortest round-trip digits
    /// with a `.` (`1.0`, `0.1`, `1.0e+21`), `-0.0`, `.nan`, `.inf`,
    /// `-.inf`.
    Float(f64),
    /// An `f32`, written like [`ScalarValue::Float`] with the shortest
    /// digits that read back as the same `f32` (`0.1`, not
    /// `0.10000000149011612`).
    Float32(f32),
    /// A JSON number (one numeric type): written in the ECMAScript
    /// `Number::toString` form (`1`, `0.5`, `1e+21`), so integral values
    /// read back as integers; `-0.0`, `.nan`, `.inf`, `-.inf`. With
    /// [`Schema::Yaml11Safe`](crate::Schema::Yaml11Safe) an exponent form
    /// gets a `.` (`1.0e+21`).
    Number(f64),
    /// A string.
    Str(&'a str),
    /// A string as UTF-16 code units, which may hold lone surrogates (see
    /// [`LoneSurrogates`](crate::LoneSurrogates)).
    Utf16(&'a [u16]),
}

/// A scalar node: content, properties and requested style.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Scalar<'a> {
    /// The content.
    pub value: ScalarValue<'a>,
    /// The anchor (§6.9.2), without `&`.
    pub anchor: Option<&'a str>,
    /// The tag.
    pub tag: Option<Tag<'a>>,
    /// The requested style; only strings have a choice of style.
    pub style: ScalarStyle,
    /// How strictly `style` and `chomping` are applied.
    pub style_mode: StyleMode,
    /// The requested chomping indicator, for literal and folded scalars.
    pub chomping: Chomping,
}

impl<'a> Scalar<'a> {
    /// A scalar with no anchor or tag and automatic style.
    #[must_use]
    pub const fn new(value: ScalarValue<'a>) -> Scalar<'a> {
        Scalar {
            value,
            anchor: None,
            tag: None,
            style: ScalarStyle::Any,
            style_mode: StyleMode::Prefer,
            chomping: Chomping::Auto,
        }
    }

    /// A string scalar.
    #[must_use]
    pub const fn str(s: &'a str) -> Scalar<'a> {
        Scalar::new(ScalarValue::Str(s))
    }

    /// `null`.
    #[must_use]
    pub const fn null() -> Scalar<'a> {
        Scalar::new(ScalarValue::Null)
    }

    /// A boolean.
    #[must_use]
    pub const fn bool(b: bool) -> Scalar<'a> {
        Scalar::new(ScalarValue::Bool(b))
    }

    /// A signed integer.
    #[must_use]
    pub const fn int(i: i128) -> Scalar<'a> {
        Scalar::new(ScalarValue::Int(i))
    }

    /// A float ([`ScalarValue::Float`]).
    #[must_use]
    pub const fn float(f: f64) -> Scalar<'a> {
        Scalar::new(ScalarValue::Float(f))
    }

    /// Sets the anchor.
    #[must_use]
    pub const fn anchor(mut self, name: &'a str) -> Scalar<'a> {
        self.anchor = Some(name);
        self
    }

    /// Sets the tag.
    #[must_use]
    pub const fn tag(mut self, tag: Tag<'a>) -> Scalar<'a> {
        self.tag = Some(tag);
        self
    }

    /// Sets the requested style.
    #[must_use]
    pub const fn style(mut self, style: ScalarStyle) -> Scalar<'a> {
        self.style = style;
        self
    }

    /// Sets how strictly the requested style and chomping are applied
    /// (default [`StyleMode::Prefer`]).
    #[must_use]
    pub const fn style_mode(mut self, mode: StyleMode) -> Scalar<'a> {
        self.style_mode = mode;
        self
    }

    /// Sets the requested chomping indicator for a literal or folded
    /// scalar (default [`Chomping::Auto`]).
    #[must_use]
    pub const fn chomping(mut self, chomping: Chomping) -> Scalar<'a> {
        self.chomping = chomping;
        self
    }
}
