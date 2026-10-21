//! Typed universal values (ITU-T X.690 clause 8).

use alloc::borrow::Cow;

use crate::tag::{Class, Tag, universal};
use crate::types::bitstring::BitString;
use crate::types::integer::Integer;
use crate::types::oid::Oid;
use crate::types::real::Real;
use crate::types::strings::StringType;
use crate::types::time::{Time, TimeKind};

/// A decoded universal primitive value, borrowing the input where it can.
///
/// Values come from [`Element::value`](crate::Element::value) and
/// [`Event::value`](crate::Event::value). Contents are assumed to have been
/// checked by the decoder; under [`Rules::Ber`](crate::Rules::Ber) a
/// character string whose contents do not decode is
/// [`Value::InvalidString`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Value<'a> {
    /// BOOLEAN (8.2): any non-zero octet is TRUE.
    Boolean(bool),
    /// INTEGER (8.3).
    Integer(Integer<'a>),
    /// ENUMERATED (8.4).
    Enumerated(Integer<'a>),
    /// REAL (8.5).
    Real(Real<'a>),
    /// BIT STRING (8.6).
    BitString(BitString<'a>),
    /// OCTET STRING (8.7).
    OctetString(Cow<'a, [u8]>),
    /// NULL (8.8).
    Null,
    /// OBJECT IDENTIFIER (8.19).
    ObjectIdentifier(Oid<'a>),
    /// RELATIVE-OID (8.20).
    RelativeOid(Oid<'a>),
    /// A character string (8.23) whose contents decode in the type's
    /// character set. The text is the decoded string.
    String(StringType, Cow<'a, str>),
    /// A character string whose contents do not decode (only possible
    /// under BER, which does not check string contents).
    InvalidString(StringType, Cow<'a, [u8]>),
    /// UTCTime or GeneralizedTime (8.25), as the raw characters. Use
    /// [`Time::parse`] for the fields.
    Time(Time<'a>),
}

impl<'a> Value<'a> {
    /// The value of a universal primitive element from its tag and
    /// contents. `None` for other classes, constructed tags, universal
    /// types that are not interpreted, and contents too malformed to view
    /// (which a decoder would have rejected).
    #[must_use]
    pub fn from_primitive(tag: Tag, c: &'a [u8]) -> Option<Value<'a>> {
        if tag.class != Class::Universal || tag.constructed {
            return None;
        }
        Value::from_contents(tag.number, Cow::Borrowed(c))
    }

    /// The value of universal type `number` from (possibly concatenated)
    /// contents.
    pub(crate) fn from_contents(number: u64, c: Cow<'a, [u8]>) -> Option<Value<'a>> {
        use universal::*;
        Some(match number {
            BOOLEAN => Value::Boolean(c.first().is_some_and(|&b| b != 0)),
            INTEGER => Value::Integer(Integer::new(c).ok()?),
            ENUMERATED => Value::Enumerated(Integer::new(c).ok()?),
            REAL => Value::Real(Real::new(c).ok()?),
            BIT_STRING => {
                if c.is_empty() {
                    return None;
                }
                Value::BitString(match c {
                    Cow::Borrowed(b) => BitString::split(b),
                    Cow::Owned(v) => BitString::split(&v).into_owned(),
                })
            }
            OCTET_STRING => Value::OctetString(c),
            NULL => Value::Null,
            OBJECT_IDENTIFIER => Value::ObjectIdentifier(Oid::new(c).ok()?),
            RELATIVE_OID => Value::RelativeOid(Oid::new_relative(c).ok()?),
            UTC_TIME => Value::Time(Time {
                kind: TimeKind::UtcTime,
                raw: c,
            }),
            GENERALIZED_TIME => Value::Time(Time {
                kind: TimeKind::GeneralizedTime,
                raw: c,
            }),
            n => {
                let t = StringType::from_tag_number(n)?;
                let text = match &c {
                    Cow::Borrowed(b) => t.decode(b),
                    Cow::Owned(v) => t.decode(v).map(|s| Cow::Owned(s.into_owned())),
                };
                match text {
                    Some(s) => Value::String(t, s),
                    None => Value::InvalidString(t, c),
                }
            }
        })
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> Value<'static> {
        match self {
            Value::Boolean(b) => Value::Boolean(b),
            Value::Integer(i) => Value::Integer(i.into_owned()),
            Value::Enumerated(i) => Value::Enumerated(i.into_owned()),
            Value::Real(r) => Value::Real(r.into_owned()),
            Value::BitString(b) => Value::BitString(b.into_owned()),
            Value::OctetString(b) => Value::OctetString(Cow::Owned(b.into_owned())),
            Value::Null => Value::Null,
            Value::ObjectIdentifier(o) => Value::ObjectIdentifier(o.into_owned()),
            Value::RelativeOid(o) => Value::RelativeOid(o.into_owned()),
            Value::String(t, s) => Value::String(t, Cow::Owned(s.into_owned())),
            Value::InvalidString(t, b) => Value::InvalidString(t, Cow::Owned(b.into_owned())),
            Value::Time(t) => Value::Time(t.into_owned()),
        }
    }
}
