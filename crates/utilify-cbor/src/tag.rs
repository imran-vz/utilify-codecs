//! Tag numbers and the tag extension point (RFC 8949 §3.4, §5.3.2, §9.2).
//!
//! The constants name the tags this crate interprets: the tags of RFC 8949
//! §3.4 and the typed arrays of RFC 8746. With
//! [`DecodeOptions::STRICT`](crate::DecodeOptions::STRICT) the decoder
//! checks their content (§5.3.2). Applications add checks for their own tags
//! with a [`TagValidator`], for example a [`TagRegistry`].

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use crate::value::Value;

/// Standard date/time string, RFC 3339 (§3.4.1).
pub const DATE_TIME: u64 = 0;
/// Epoch-based date/time: seconds since 1970-01-01T00:00Z (§3.4.2).
pub const EPOCH_DATE_TIME: u64 = 1;
/// Unsigned bignum (§3.4.3).
pub const POSITIVE_BIGNUM: u64 = 2;
/// Negative bignum (§3.4.3).
pub const NEGATIVE_BIGNUM: u64 = 3;
/// Decimal fraction `[exponent, mantissa]` (§3.4.4).
pub const DECIMAL_FRACTION: u64 = 4;
/// Bigfloat `[exponent, mantissa]` (§3.4.4).
pub const BIGFLOAT: u64 = 5;
/// Expected conversion to base64url (§3.4.5.2).
pub const EXPECTED_BASE64URL: u64 = 21;
/// Expected conversion to base64 (§3.4.5.2).
pub const EXPECTED_BASE64: u64 = 22;
/// Expected conversion to base16 (§3.4.5.2).
pub const EXPECTED_BASE16: u64 = 23;
/// Encoded CBOR data item (§3.4.5.1).
pub const ENCODED_CBOR: u64 = 24;
/// URI, RFC 3986 (§3.4.5.3).
pub const URI: u64 = 32;
/// base64url-encoded text (§3.4.5.3).
pub const BASE64URL: u64 = 33;
/// base64-encoded text (§3.4.5.3).
pub const BASE64: u64 = 34;
/// Regular expression (§3.4.5.3; registered, not part of RFC 8949's core
/// set but listed in §3.4 as tag 35).
pub const REGEX: u64 = 35;
/// MIME message (§3.4.5.3; listed in §3.4 as tag 36).
pub const MIME_MESSAGE: u64 = 36;
/// Multi-dimensional array, row-major order (RFC 8746 §3.1.1).
pub const MULTI_DIMENSIONAL_ARRAY: u64 = 40;
/// Homogeneous array (RFC 8746 §3.2).
pub const HOMOGENEOUS_ARRAY: u64 = 41;
/// Multi-dimensional array, column-major order (RFC 8746 §3.1.2).
pub const MULTI_DIMENSIONAL_ARRAY_COLUMN_MAJOR: u64 = 1040;
/// Self-described CBOR (§3.4.6): `0xd9d9f7` before a data item.
pub const SELF_DESCRIBED: u64 = 55799;

/// The element type of an RFC 8746 typed array tag (64..=87, except the
/// reserved 76).
///
/// ```
/// use utilify_cbor::tag::TypedArray;
///
/// let t = TypedArray::from_tag(85).unwrap(); // float32, little endian
/// assert_eq!((t.element_size(), t.is_float(), t.is_little_endian()), (4, true, true));
/// assert!(TypedArray::from_tag(76).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypedArray(u8);

impl TypedArray {
    /// The typed array described by `tag` (RFC 8746 §2.1), if it is one.
    pub const fn from_tag(tag: u64) -> Option<TypedArray> {
        if tag < 64 || tag > 87 || tag == 76 {
            return None;
        }
        Some(TypedArray(tag as u8))
    }

    /// The tag number.
    pub const fn tag(self) -> u64 {
        self.0 as u64
    }

    /// Whether the elements are IEEE 754 floats (`f` bit).
    pub const fn is_float(self) -> bool {
        self.0 & 0x10 != 0
    }

    /// Whether the elements are signed integers (`s` bit, integers only).
    pub const fn is_signed(self) -> bool {
        !self.is_float() && self.0 & 0x08 != 0
    }

    /// Whether multi-byte elements are little endian (`e` bit).
    pub const fn is_little_endian(self) -> bool {
        self.0 & 0x04 != 0 && self.element_size() > 1
    }

    /// Whether this is tag 68, uint8 with clamped arithmetic.
    pub const fn is_clamped(self) -> bool {
        self.0 == 68
    }

    /// The size of one element in bytes (1, 2, 4, 8 or 16).
    pub const fn element_size(self) -> usize {
        let ll = (self.0 & 0x03) as usize;
        if self.is_float() { 2 << ll } else { 1 << ll }
    }
}

/// An application's validity check for tags (RFC 8949 §5.3.2), the
/// extension point for tags this crate does not know.
///
/// The decoder calls it with the tag number and the decoded content of every
/// tag, after its own checks; an `Err` reason fails decoding with
/// [`ErrorKind::InvalidTagContent`](crate::ErrorKind::InvalidTagContent).
/// Closures and functions `Fn(u64, &Value) -> Result<(), &'static str>`
/// implement it; [`TagRegistry`] dispatches by tag number.
pub trait TagValidator: Send + Sync {
    /// Checks the content of tag `tag`.
    fn validate(&self, tag: u64, content: &Value) -> Result<(), &'static str>;
}

impl<F> TagValidator for F
where
    F: Fn(u64, &Value) -> Result<(), &'static str> + Send + Sync,
{
    fn validate(&self, tag: u64, content: &Value) -> Result<(), &'static str> {
        self(tag, content)
    }
}

type Check = Arc<dyn Fn(&Value) -> Result<(), &'static str> + Send + Sync>;

/// Validity checks for application tags, by tag number.
///
/// ```
/// use utilify_cbor::{DecodeOptions, ErrorKind, TagRegistry, Value};
///
/// let tags = TagRegistry::new()
///     // UUID (tag 37): 16 bytes.
///     .with(37, |v: &Value| match v.as_bytes() {
///         Some(b) if b.len() == 16 => Ok(()),
///         _ => Err("expected 16 bytes"),
///     })
///     // Set (tag 258): an array.
///     .with(258, |v: &Value| v.as_array().map(drop).ok_or("expected an array"));
/// let opts = DecodeOptions::STRICT.tag_validator(tags);
/// let e = opts.decode(&[0xd8, 0x25, 0x41, 0x00]).unwrap_err();
/// assert!(matches!(e.kind(), ErrorKind::InvalidTagContent { tag: 37, .. }));
/// assert!(opts.decode(&[0xd9, 0x01, 0x02, 0x80]).is_ok());
/// ```
#[derive(Clone, Default)]
pub struct TagRegistry {
    /// Sorted by tag number, one check per number.
    checks: Vec<(u64, Check)>,
}

impl TagRegistry {
    /// An empty registry.
    pub const fn new() -> Self {
        TagRegistry { checks: Vec::new() }
    }

    /// Adds (or replaces) the check for `tag`.
    #[must_use]
    pub fn with(
        mut self,
        tag: u64,
        check: impl Fn(&Value) -> Result<(), &'static str> + Send + Sync + 'static,
    ) -> Self {
        self.insert(tag, check);
        self
    }

    /// Adds (or replaces) the check for `tag`.
    pub fn insert(
        &mut self,
        tag: u64,
        check: impl Fn(&Value) -> Result<(), &'static str> + Send + Sync + 'static,
    ) {
        let check: Check = Arc::new(check);
        match self.checks.binary_search_by_key(&tag, |(n, _)| *n) {
            Ok(i) => self.checks[i].1 = check,
            Err(i) => self.checks.insert(i, (tag, check)),
        }
    }

    /// Whether a check is registered for `tag`.
    pub fn contains(&self, tag: u64) -> bool {
        self.checks.binary_search_by_key(&tag, |(n, _)| *n).is_ok()
    }

    /// The registered tag numbers, in increasing order.
    pub fn tags(&self) -> impl Iterator<Item = u64> + '_ {
        self.checks.iter().map(|(n, _)| *n)
    }
}

impl TagValidator for TagRegistry {
    fn validate(&self, tag: u64, content: &Value) -> Result<(), &'static str> {
        match self.checks.binary_search_by_key(&tag, |(n, _)| *n) {
            Ok(i) => (self.checks[i].1)(content),
            Err(_) => Ok(()),
        }
    }
}

impl fmt::Debug for TagRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TagRegistry")
            .field("tags", &self.tags().collect::<Vec<_>>())
            .finish()
    }
}
