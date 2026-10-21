//! Errors.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

/// What went wrong; see [`Error::kind`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Sequences and mappings are nested more deeply than
    /// [`Options::max_depth`](crate::Options::max_depth) allows.
    DepthLimitExceeded {
        /// The configured limit.
        limit: usize,
    },
    /// The indentation width is outside `1..=`[`MAX_INDENT`](crate::MAX_INDENT).
    InvalidIndent {
        /// The configured width.
        indent: usize,
    },
    /// UTF-16 input holds a lone surrogate and
    /// [`LoneSurrogates::Reject`](crate::LoneSurrogates::Reject) is set.
    LoneSurrogate {
        /// The unpaired UTF-16 code unit.
        unit: u16,
    },
    /// An anchor or alias name is empty or holds a character that is not
    /// an `ns-anchor-char` (YAML 1.2.2 §6.9.2): white space, a flow
    /// indicator `,[]{}`, or a character that would need an escape. With
    /// [`Schema::Yaml11Safe`](crate::Schema::Yaml11Safe), any character
    /// other than ASCII letters, digits, `-` and `_`.
    InvalidAnchor,
    /// A tag is empty where a name is required, or a verbatim tag is
    /// neither a local tag (`!name`) nor a URI (§6.8.1, Example 6.25).
    InvalidTag,
    /// An alias names no anchor defined earlier in the same document
    /// (§7.1).
    UndefinedAlias,
    /// A mapping has two equal scalar keys (§3.2.1.1); see
    /// [`Options::unique_keys`](crate::Options::unique_keys).
    DuplicateKey,
    /// The serde `Serializer` is nested more deeply
    /// than [`Options::recursion_limit`](crate::Options::recursion_limit)
    /// allows.
    RecursionLimitExceeded {
        /// The configured limit.
        limit: usize,
    },
    /// An event's text (scalar, anchor and tag) is longer than
    /// [`Options::max_event_len`](crate::Options::max_event_len) bytes.
    EventTooLarge {
        /// The configured limit.
        limit: usize,
    },
    /// A scalar's written form would be longer than
    /// [`Options::max_rendered_len`](crate::Options::max_rendered_len)
    /// bytes (block scalars repeat their indentation on every line).
    RenderedTooLarge {
        /// The configured limit.
        limit: usize,
    },
    /// A key is too long to canonicalise for duplicate detection (turn off
    /// [`Options::unique_keys`](crate::Options::unique_keys) to write it):
    /// a decimal integer key with more than 10,000 digits, or a typed key
    /// (`int`, `float`, `null`, `bool`, explicit or resolved) of more than
    /// 16 Ki characters. String keys of any length are compared.
    KeyTooLarge {
        /// The limit that was exceeded.
        limit: usize,
        /// What `limit` counts.
        measure: KeyMeasure,
    },
    /// An anchor, alias or tag name is longer than
    /// [`Options::max_name_len`](crate::Options::max_name_len) bytes.
    NameTooLong {
        /// The configured limit.
        limit: usize,
    },
    /// Keeping the keys of open mappings and the anchors of the document
    /// would take more than
    /// [`Options::max_tracked`](crate::Options::max_tracked) bytes.
    TrackingLimitExceeded {
        /// The configured limit.
        limit: usize,
    },
    /// The event does not fit where it was emitted (for example a
    /// `MappingEnd` after a key, a `SequenceEnd` closing a mapping, or a
    /// document left without its root node).
    UnexpectedEvent,
    /// The [`core::fmt::Write`] sink returned an error.
    Write,
    /// The [`std::io::Write`] sink failed; the [`std::io::Error`] is the
    /// [`source`](core::error::Error::source).
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    Io(std::io::ErrorKind),
    /// Output kept after an earlier I/O error still could not be written,
    /// so the event was refused (not taken): emit it again once
    /// [`flush`](crate::Emitter::flush) succeeds. The `std::io::Error` is
    /// the source.
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    OutputPending(std::io::ErrorKind),
    /// A `Serialize` implementation reported an error
    /// (`serde::ser::Error::custom`).
    Custom,
}

/// What the limit of [`ErrorKind::KeyTooLarge`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyMeasure {
    /// Decimal digits of an integer key (converting decimal to binary takes
    /// time quadratic in the length).
    DecimalDigits,
    /// Characters of a typed (`int`, `float`, `null`, `bool`) key.
    Characters,
}

/// An error while emitting YAML.
///
/// Emission has no input text, so errors carry no line and column; those
/// about a node carry the offending value (`limit`, `unit`, ...) in the
/// [`ErrorKind`] and a description in the message.
#[derive(Clone)]
pub struct Error {
    kind: ErrorKind,
    message: Option<Box<str>>,
    #[cfg(feature = "std")]
    source: Option<std::sync::Arc<std::io::Error>>,
}

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

impl Error {
    pub(crate) fn new(kind: ErrorKind) -> Error {
        Error {
            kind,
            message: None,
            #[cfg(feature = "std")]
            source: None,
        }
    }

    pub(crate) fn with_message(kind: ErrorKind, message: impl Into<String>) -> Error {
        let mut e = Error::new(kind);
        e.message = Some(message.into().into_boxed_str());
        e
    }

    #[cfg(feature = "std")]
    pub(crate) fn io(error: std::io::Error) -> Error {
        let mut e = Error::new(ErrorKind::Io(error.kind()));
        e.source = Some(std::sync::Arc::new(error));
        e
    }

    /// Output from an earlier event is still waiting and could not be
    /// written: the new event was not taken.
    #[cfg(feature = "std")]
    pub(crate) fn pending(error: std::io::Error) -> Error {
        let mut e = Error::new(ErrorKind::OutputPending(error.kind()));
        e.source = Some(std::sync::Arc::new(error));
        e
    }

    /// What went wrong.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    /// The detail message, if any (the text of a
    /// [`ErrorKind::Custom`] error, or which rule an event broke).
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Whether the error came from the output sink rather than from the
    /// value being written.
    #[must_use]
    pub fn is_io(&self) -> bool {
        match self.kind {
            ErrorKind::Write => true,
            #[cfg(feature = "std")]
            ErrorKind::Io(_) | ErrorKind::OutputPending(_) => true,
            _ => false,
        }
    }
}

impl PartialEq for Error {
    /// Errors are equal when their kinds and messages are (an I/O source
    /// is compared by its kind only).
    fn eq(&self, other: &Error) -> bool {
        self.kind == other.kind && self.message == other.message
    }
}

impl Eq for Error {}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Error {
        Error::new(kind)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("kind", &self.kind);
        if let Some(m) = &self.message {
            d.field("message", m);
        }
        #[cfg(feature = "std")]
        if let Some(s) = &self.source {
            d.field("source", s);
        }
        d.finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::DepthLimitExceeded { limit } => {
                write!(f, "value is nested more than {limit} levels deep")?;
            }
            ErrorKind::InvalidIndent { indent } => write!(
                f,
                "indentation width {indent} is outside 1..={}",
                crate::MAX_INDENT
            )?,
            ErrorKind::LoneSurrogate { unit } => {
                write!(f, "string contains a lone surrogate U+{unit:04X}")?;
            }
            ErrorKind::InvalidAnchor => f.write_str("invalid anchor name")?,
            ErrorKind::InvalidTag => f.write_str("invalid tag")?,
            ErrorKind::UndefinedAlias => f.write_str("alias to an undefined anchor")?,
            ErrorKind::DuplicateKey => f.write_str("duplicate mapping key")?,
            ErrorKind::RecursionLimitExceeded { limit } => {
                write!(f, "serialization recursed more than {limit} levels deep")?;
            }
            ErrorKind::EventTooLarge { limit } => {
                write!(f, "event text is longer than {limit} bytes")?;
            }
            ErrorKind::RenderedTooLarge { limit } => {
                write!(f, "the written scalar would be longer than {limit} bytes")?;
            }
            ErrorKind::KeyTooLarge { limit, measure } => match measure {
                KeyMeasure::DecimalDigits => {
                    write!(f, "integer key with more than {limit} decimal digits")?;
                }
                KeyMeasure::Characters => {
                    write!(f, "typed key longer than {limit} characters")?;
                }
            },
            ErrorKind::NameTooLong { limit } => {
                write!(f, "anchor, alias or tag name longer than {limit} bytes")?;
            }
            ErrorKind::TrackingLimitExceeded { limit } => {
                write!(f, "tracked keys and anchors exceed {limit} bytes")?;
            }
            ErrorKind::UnexpectedEvent => f.write_str("unexpected event")?,
            ErrorKind::Write => f.write_str("the output sink failed")?,
            #[cfg(feature = "std")]
            ErrorKind::Io(kind) => write!(f, "I/O error: {kind}")?,
            #[cfg(feature = "std")]
            ErrorKind::OutputPending(kind) => write!(
                f,
                "earlier output could not be written ({kind}); the event was not taken"
            )?,
            ErrorKind::Custom => {}
        }
        match (&self.kind, &self.message) {
            (ErrorKind::Custom, Some(m)) => f.write_str(m),
            (ErrorKind::Custom, None) => f.write_str("serialization error"),
            (_, Some(m)) => write!(f, ": {m}"),
            (_, None) => Ok(()),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        #[cfg(feature = "std")]
        if let Some(s) = &self.source {
            return Some(&**s);
        }
        None
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    /// I/O errors keep their kind; the others become
    /// [`std::io::ErrorKind::InvalidInput`].
    fn from(e: Error) -> std::io::Error {
        let kind = match e.kind {
            ErrorKind::Io(kind) | ErrorKind::OutputPending(kind) => kind,
            _ => std::io::ErrorKind::InvalidInput,
        };
        std::io::Error::new(kind, e)
    }
}

#[cfg(feature = "serde")]
impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error {
        Error::with_message(ErrorKind::Custom, alloc::format!("{msg}"))
    }
}
