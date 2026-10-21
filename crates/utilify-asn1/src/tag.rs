//! Tags: class, form and number (ITU-T X.690 8.1.2, X.680 8.4).

use core::fmt;

/// Tag class (X.690 8.1.2.2 Table 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// Universal (bits 8–7 = `00`).
    Universal,
    /// Application (bits 8–7 = `01`).
    Application,
    /// Context-specific (bits 8–7 = `10`).
    ContextSpecific,
    /// Private (bits 8–7 = `11`).
    Private,
}

impl Class {
    /// The class from bits 8–7 of the first identifier octet.
    #[must_use]
    pub const fn from_bits(octet: u8) -> Class {
        match octet >> 6 {
            0 => Class::Universal,
            1 => Class::Application,
            2 => Class::ContextSpecific,
            _ => Class::Private,
        }
    }

    /// Bits 8–7 of the first identifier octet for this class.
    #[must_use]
    pub const fn bits(self) -> u8 {
        match self {
            Class::Universal => 0x00,
            Class::Application => 0x40,
            Class::ContextSpecific => 0x80,
            Class::Private => 0xc0,
        }
    }
}

/// An identifier: class, primitive/constructed form and tag number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag {
    /// The class.
    pub class: Class,
    /// `true` for the constructed form (bit 6 set, X.690 8.1.2.5).
    pub constructed: bool,
    /// The tag number (any size up to `u64::MAX`, X.690 8.1.2.4).
    pub number: u64,
}

/// Universal tag numbers assigned by X.680 8.4 Table 1.
pub mod universal {
    /// End-of-contents (X.690 8.1.5).
    pub const END_OF_CONTENTS: u64 = 0;
    /// BOOLEAN.
    pub const BOOLEAN: u64 = 1;
    /// INTEGER.
    pub const INTEGER: u64 = 2;
    /// BIT STRING.
    pub const BIT_STRING: u64 = 3;
    /// OCTET STRING.
    pub const OCTET_STRING: u64 = 4;
    /// NULL.
    pub const NULL: u64 = 5;
    /// OBJECT IDENTIFIER.
    pub const OBJECT_IDENTIFIER: u64 = 6;
    /// ObjectDescriptor.
    pub const OBJECT_DESCRIPTOR: u64 = 7;
    /// EXTERNAL / INSTANCE OF.
    pub const EXTERNAL: u64 = 8;
    /// REAL.
    pub const REAL: u64 = 9;
    /// ENUMERATED.
    pub const ENUMERATED: u64 = 10;
    /// EMBEDDED PDV.
    pub const EMBEDDED_PDV: u64 = 11;
    /// UTF8String.
    pub const UTF8_STRING: u64 = 12;
    /// RELATIVE-OID.
    pub const RELATIVE_OID: u64 = 13;
    /// TIME.
    pub const TIME: u64 = 14;
    /// SEQUENCE and SEQUENCE OF.
    pub const SEQUENCE: u64 = 16;
    /// SET and SET OF.
    pub const SET: u64 = 17;
    /// NumericString.
    pub const NUMERIC_STRING: u64 = 18;
    /// PrintableString.
    pub const PRINTABLE_STRING: u64 = 19;
    /// TeletexString (T61String).
    pub const TELETEX_STRING: u64 = 20;
    /// VideotexString.
    pub const VIDEOTEX_STRING: u64 = 21;
    /// IA5String.
    pub const IA5_STRING: u64 = 22;
    /// UTCTime.
    pub const UTC_TIME: u64 = 23;
    /// GeneralizedTime.
    pub const GENERALIZED_TIME: u64 = 24;
    /// GraphicString.
    pub const GRAPHIC_STRING: u64 = 25;
    /// VisibleString (ISO646String).
    pub const VISIBLE_STRING: u64 = 26;
    /// GeneralString.
    pub const GENERAL_STRING: u64 = 27;
    /// UniversalString.
    pub const UNIVERSAL_STRING: u64 = 28;
    /// CHARACTER STRING.
    pub const CHARACTER_STRING: u64 = 29;
    /// BMPString.
    pub const BMP_STRING: u64 = 30;
    /// DATE.
    pub const DATE: u64 = 31;
    /// TIME-OF-DAY.
    pub const TIME_OF_DAY: u64 = 32;
    /// DATE-TIME.
    pub const DATE_TIME: u64 = 33;
    /// DURATION.
    pub const DURATION: u64 = 34;
    /// OID-IRI (OID internationalized resource identifier).
    pub const OID_IRI: u64 = 35;
    /// RELATIVE-OID-IRI.
    pub const RELATIVE_OID_IRI: u64 = 36;
}

impl Tag {
    /// BOOLEAN (primitive).
    pub const BOOLEAN: Tag = Tag::universal(universal::BOOLEAN, false);
    /// INTEGER (primitive).
    pub const INTEGER: Tag = Tag::universal(universal::INTEGER, false);
    /// BIT STRING (primitive form).
    pub const BIT_STRING: Tag = Tag::universal(universal::BIT_STRING, false);
    /// OCTET STRING (primitive form).
    pub const OCTET_STRING: Tag = Tag::universal(universal::OCTET_STRING, false);
    /// NULL.
    pub const NULL: Tag = Tag::universal(universal::NULL, false);
    /// OBJECT IDENTIFIER.
    pub const OBJECT_IDENTIFIER: Tag = Tag::universal(universal::OBJECT_IDENTIFIER, false);
    /// REAL.
    pub const REAL: Tag = Tag::universal(universal::REAL, false);
    /// ENUMERATED.
    pub const ENUMERATED: Tag = Tag::universal(universal::ENUMERATED, false);
    /// UTF8String (primitive form).
    pub const UTF8_STRING: Tag = Tag::universal(universal::UTF8_STRING, false);
    /// RELATIVE-OID.
    pub const RELATIVE_OID: Tag = Tag::universal(universal::RELATIVE_OID, false);
    /// SEQUENCE and SEQUENCE OF (constructed).
    pub const SEQUENCE: Tag = Tag::universal(universal::SEQUENCE, true);
    /// SET and SET OF (constructed).
    pub const SET: Tag = Tag::universal(universal::SET, true);
    /// PrintableString (primitive form).
    pub const PRINTABLE_STRING: Tag = Tag::universal(universal::PRINTABLE_STRING, false);
    /// IA5String (primitive form).
    pub const IA5_STRING: Tag = Tag::universal(universal::IA5_STRING, false);
    /// UTCTime (primitive form).
    pub const UTC_TIME: Tag = Tag::universal(universal::UTC_TIME, false);
    /// GeneralizedTime (primitive form).
    pub const GENERALIZED_TIME: Tag = Tag::universal(universal::GENERALIZED_TIME, false);

    /// A tag from its parts.
    #[must_use]
    pub const fn new(class: Class, constructed: bool, number: u64) -> Tag {
        Tag {
            class,
            constructed,
            number,
        }
    }

    /// A universal-class tag.
    #[must_use]
    pub const fn universal(number: u64, constructed: bool) -> Tag {
        Tag::new(Class::Universal, constructed, number)
    }

    /// An application-class tag (`[APPLICATION number]`).
    #[must_use]
    pub const fn application(number: u64, constructed: bool) -> Tag {
        Tag::new(Class::Application, constructed, number)
    }

    /// A context-specific tag (`[number]`).
    #[must_use]
    pub const fn context(number: u64, constructed: bool) -> Tag {
        Tag::new(Class::ContextSpecific, constructed, number)
    }

    /// A private-class tag (`[PRIVATE number]`).
    #[must_use]
    pub const fn private(number: u64, constructed: bool) -> Tag {
        Tag::new(Class::Private, constructed, number)
    }

    /// The same class and number with the given form.
    #[must_use]
    pub const fn with_constructed(self, constructed: bool) -> Tag {
        Tag::new(self.class, constructed, self.number)
    }

    /// The canonical order of tags (X.680 8.6): universal, application,
    /// context-specific, private, then by number. The form is ignored.
    #[must_use]
    pub fn canonical_cmp(&self, other: &Tag) -> core::cmp::Ordering {
        (self.class, self.number).cmp(&(other.class, other.number))
    }

    /// The identifier octets (X.690 8.1.2): at most 11 octets.
    #[must_use]
    pub fn to_bytes(&self) -> TagBytes {
        let first = self.class.bits() | if self.constructed { 0x20 } else { 0 };
        let mut buf = [0u8; 11];
        if self.number < 31 {
            buf[0] = first | self.number as u8;
            return TagBytes { buf, len: 1 };
        }
        buf[0] = first | 0x1f;
        let mut groups = [0u8; 10];
        let mut i = groups.len();
        let mut n = self.number;
        loop {
            i -= 1;
            groups[i] = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                break;
            }
        }
        let count = groups.len() - i;
        for (j, g) in groups[i..].iter().enumerate() {
            buf[1 + j] = if j + 1 == count { *g } else { *g | 0x80 };
        }
        TagBytes {
            buf,
            len: 1 + count,
        }
    }

    /// Number of identifier octets.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        self.to_bytes().len
    }

    /// `true` if this is the universal tag `number` (either form).
    #[must_use]
    pub const fn is_universal(&self, number: u64) -> bool {
        matches!(self.class, Class::Universal) && self.number == number
    }

    /// The X.680 name of a universal tag number, e.g. `"OBJECT IDENTIFIER"`.
    #[must_use]
    pub fn universal_name(number: u64) -> Option<&'static str> {
        use universal::*;
        Some(match number {
            END_OF_CONTENTS => "END OF CONTENTS",
            BOOLEAN => "BOOLEAN",
            INTEGER => "INTEGER",
            BIT_STRING => "BIT STRING",
            OCTET_STRING => "OCTET STRING",
            NULL => "NULL",
            OBJECT_IDENTIFIER => "OBJECT IDENTIFIER",
            OBJECT_DESCRIPTOR => "ObjectDescriptor",
            EXTERNAL => "EXTERNAL",
            REAL => "REAL",
            ENUMERATED => "ENUMERATED",
            EMBEDDED_PDV => "EMBEDDED PDV",
            UTF8_STRING => "UTF8String",
            RELATIVE_OID => "RELATIVE-OID",
            TIME => "TIME",
            SEQUENCE => "SEQUENCE",
            SET => "SET",
            NUMERIC_STRING => "NumericString",
            PRINTABLE_STRING => "PrintableString",
            TELETEX_STRING => "TeletexString",
            VIDEOTEX_STRING => "VideotexString",
            IA5_STRING => "IA5String",
            UTC_TIME => "UTCTime",
            GENERALIZED_TIME => "GeneralizedTime",
            GRAPHIC_STRING => "GraphicString",
            VISIBLE_STRING => "VisibleString",
            GENERAL_STRING => "GeneralString",
            UNIVERSAL_STRING => "UniversalString",
            CHARACTER_STRING => "CHARACTER STRING",
            BMP_STRING => "BMPString",
            DATE => "DATE",
            TIME_OF_DAY => "TIME-OF-DAY",
            DATE_TIME => "DATE-TIME",
            DURATION => "DURATION",
            OID_IRI => "OID-IRI",
            RELATIVE_OID_IRI => "RELATIVE-OID-IRI",
            _ => return None,
        })
    }

    /// Append the identifier octets (X.690 8.1.2) to `out`.
    #[cfg(feature = "alloc")]
    pub fn encode_into(&self, out: &mut alloc::vec::Vec<u8>) {
        out.extend_from_slice(self.to_bytes().as_ref());
    }
}

/// Encoded identifier octets, returned by [`Tag::to_bytes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TagBytes {
    buf: [u8; 11],
    len: usize,
}

impl AsRef<[u8]> for TagBytes {
    fn as_ref(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl core::ops::Deref for TagBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl fmt::Display for Tag {
    /// `SEQUENCE`, `[0]`, `[APPLICATION 3]`, `[PRIVATE 1]` or
    /// `[UNIVERSAL 99]` for unassigned universal numbers.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.class {
            Class::Universal => match Tag::universal_name(self.number) {
                Some(name) => f.write_str(name),
                None => write!(f, "[UNIVERSAL {}]", self.number),
            },
            Class::Application => write!(f, "[APPLICATION {}]", self.number),
            Class::ContextSpecific => write!(f, "[{}]", self.number),
            Class::Private => write!(f, "[PRIVATE {}]", self.number),
        }
    }
}
