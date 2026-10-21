//! Type-specific rules for universal types (X.690 clauses 8, 9, 10, 11),
//! shared by every decoder, the encoder and typed decoding.

use crate::error::{Error, ErrorKind};
use crate::options::{DecodeOptions, Rules};
use crate::tag::{Class, Tag, universal};
use crate::types::{oid, real, strings, time};

/// A broken rule: the kind of error and the reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) kind: ErrorKind,
    pub(crate) reason: &'static str,
}

impl Violation {
    pub(crate) const fn invalid(reason: &'static str) -> Violation {
        Violation {
            kind: ErrorKind::InvalidValue,
            reason,
        }
    }

    pub(crate) const fn not_canonical(reason: &'static str) -> Violation {
        Violation {
            kind: ErrorKind::NotCanonical,
            reason,
        }
    }

    pub(crate) fn at(self, offset: u64) -> Error {
        Error::at(self.kind, offset, self.reason)
    }
}

pub(crate) type Check = Result<(), Violation>;

/// The universal types whose encoding is "as if" an OCTET STRING, segmented
/// by OCTET STRING segments in a constructed encoding (8.7.3, 8.23.3, 8.25).
pub(crate) fn is_string_type(number: u64) -> bool {
    use universal::*;
    matches!(
        number,
        OCTET_STRING
            | OBJECT_DESCRIPTOR
            | UTF8_STRING
            | NUMERIC_STRING
            | PRINTABLE_STRING
            | TELETEX_STRING
            | VIDEOTEX_STRING
            | IA5_STRING
            | UTC_TIME
            | GENERALIZED_TIME
            | GRAPHIC_STRING
            | VISIBLE_STRING
            | GENERAL_STRING
            | UNIVERSAL_STRING
            | BMP_STRING
    )
}

/// String types plus BIT STRING: the types that may be constructed in BER
/// and are fragmented by CER (9.2).
pub(crate) fn is_segmentable(number: u64) -> bool {
    number == universal::BIT_STRING || is_string_type(number)
}

/// Universal primitive types whose contents are checked as a whole (and so
/// must be buffered by the streaming readers). OCTET STRING has no contents
/// rule; BIT STRING is checked incrementally.
pub(crate) fn needs_whole_contents(tag: Tag) -> bool {
    use universal::*;
    tag.class == Class::Universal
        && !tag.constructed
        && matches!(
            tag.number,
            BOOLEAN
                | INTEGER
                | ENUMERATED
                | NULL
                | OBJECT_IDENTIFIER
                | RELATIVE_OID
                | REAL
                | OBJECT_DESCRIPTOR
                | UTF8_STRING
                | NUMERIC_STRING
                | PRINTABLE_STRING
                | TELETEX_STRING
                | VIDEOTEX_STRING
                | IA5_STRING
                | UTC_TIME
                | GENERALIZED_TIME
                | GRAPHIC_STRING
                | VISIBLE_STRING
                | GENERAL_STRING
                | UNIVERSAL_STRING
                | BMP_STRING
        )
}

/// Fixed primitive/constructed forms for every assigned universal tag of
/// X.680 (02/2021) Table 1. Strings (3, 4, 7, 12, 18-30 except 29) and the
/// useful times 23-24 may use either form in BER (8.6.1, 8.7.1, 8.23.3,
/// 8.25.1); tag 0 is handled by the decoder (8.1.5); 15 and 37+ are
/// reserved and left uninterpreted.
pub(crate) fn check_form(tag: Tag) -> Check {
    use universal::*;
    if tag.class != Class::Universal {
        return Ok(());
    }
    let constructed = tag.constructed;
    match tag.number {
        BOOLEAN | INTEGER | ENUMERATED | NULL | OBJECT_IDENTIFIER | RELATIVE_OID | REAL
            if constructed =>
        {
            Err(Violation::invalid(
                "this type must use the primitive encoding (8.2.1, 8.3.1, 8.4, 8.5.1, 8.8.1, 8.19.1, 8.20.1)",
            ))
        }
        // X.690 8.21.1: "The encoding of an OID internationalized resource
        // identifier value shall be primitive."; 8.22.1 the same for the
        // relative OID-IRI.
        OID_IRI | RELATIVE_OID_IRI if constructed => Err(Violation::invalid(
            "OID-IRI and RELATIVE-OID-IRI must use the primitive encoding (8.21.1, 8.22.1)",
        )),
        // X.690 8.26.1.1: "The encoding of the TIME type shall be
        // primitive."; 8.26.2.1-8.26.5.1 say the same of DATE, TIME-OF-DAY,
        // DATE-TIME and DURATION.
        TIME | DATE | TIME_OF_DAY | DATE_TIME | DURATION if constructed => Err(Violation::invalid(
            "TIME, DATE, TIME-OF-DAY, DATE-TIME and DURATION must use the primitive encoding (8.26.1.1-8.26.5.1)",
        )),
        SEQUENCE | SET if !constructed => Err(Violation::invalid(
            "SEQUENCE and SET must use the constructed encoding (8.9.1, 8.11.1)",
        )),
        // X.690 8.18.1: EXTERNAL (and INSTANCE OF, 8.16, also
        // [UNIVERSAL 8]) is "the BER encoding of the following sequence type
        // ... [UNIVERSAL 8] IMPLICIT SEQUENCE"; 8.17.1 (EMBEDDED PDV) and
        // 8.24.1 (CHARACTER STRING) are "the BER encoding of the type as
        // defined in" X.680 36.5 / 44.5, both SEQUENCE types. 8.9.1: "The
        // encoding of a sequence value shall be constructed."
        EXTERNAL | EMBEDDED_PDV | CHARACTER_STRING if !constructed => Err(Violation::invalid(
            "EXTERNAL, EMBEDDED PDV and CHARACTER STRING are SEQUENCE types and must use the constructed encoding (8.18.1, 8.17.1, 8.24.1, 8.9.1)",
        )),
        _ => Ok(()),
    }
}

/// Header-level rules for a universal string type under the canonical
/// rules: DER strings are primitive (10.2); CER strings of more than 1000
/// contents octets are constructed (9.2).
pub(crate) fn check_string_form(tag: Tag, len: Option<usize>, rules: Rules) -> Check {
    if tag.class != Class::Universal || !is_segmentable(tag.number) {
        return Ok(());
    }
    match rules {
        Rules::Der if tag.constructed => Err(Violation::not_canonical(
            "constructed encoding of a string type (10.2)",
        )),
        Rules::Cer if !tag.constructed && len.is_some_and(|n| n > CER_FRAGMENT) => {
            Err(Violation::not_canonical(
                "string of more than 1000 contents octets not in the constructed form (9.2)",
            ))
        }
        _ => Ok(()),
    }
}

/// CER string fragment size (X.690 9.2).
pub(crate) const CER_FRAGMENT: usize = 1000;

/// Contents rules for a universal primitive type, `number`, under `opts`.
/// For BIT STRING see [`check_bit_string`].
pub(crate) fn check_primitive(number: u64, c: &[u8], opts: &DecodeOptions) -> Check {
    use universal::*;
    let canonical = opts.rules.is_canonical();
    match number {
        BOOLEAN => {
            if c.len() != 1 {
                return Err(Violation::invalid(
                    "BOOLEAN contents must be one octet (8.2.1)",
                ));
            }
            if canonical && c[0] != 0 && c[0] != 0xff {
                return Err(Violation::not_canonical(
                    "BOOLEAN TRUE must be encoded as 0xFF (11.1)",
                ));
            }
            Ok(())
        }
        INTEGER | ENUMERATED => check_integer(c),
        NULL => {
            if !c.is_empty() {
                return Err(Violation::invalid(
                    "NULL must have no contents octets (8.8.2)",
                ));
            }
            Ok(())
        }
        OBJECT_IDENTIFIER | RELATIVE_OID => {
            oid::check_subidentifiers(c).map_err(Violation::invalid)
        }
        REAL => real::check_real(c, canonical).map_err(|(malformed, reason)| {
            if malformed {
                Violation::invalid(reason)
            } else {
                Violation::not_canonical(reason)
            }
        }),
        BIT_STRING => check_bit_string(c, canonical),
        UTF8_STRING | NUMERIC_STRING | PRINTABLE_STRING | TELETEX_STRING | VIDEOTEX_STRING
        | IA5_STRING | GRAPHIC_STRING | VISIBLE_STRING | GENERAL_STRING | UNIVERSAL_STRING
        | BMP_STRING | UTC_TIME | GENERALIZED_TIME | OBJECT_DESCRIPTOR => {
            check_string_value(number, c, opts)
        }
        _ => Ok(()),
    }
}

/// Character string and time contents (also used for the concatenated
/// contents of a constructed encoding): validity under every rule set
/// unless [`DecodeOptions::allow_invalid_strings`] relaxes it under BER,
/// and the canonical restrictions under CER and DER.
pub(crate) fn check_string_value(number: u64, c: &[u8], opts: &DecodeOptions) -> Check {
    use universal::*;
    let canonical = opts.rules.is_canonical();
    if opts.checks_string_validity() {
        if number == UTC_TIME || number == GENERALIZED_TIME {
            let kind = if number == UTC_TIME {
                time::TimeKind::UtcTime
            } else {
                time::TimeKind::GeneralizedTime
            };
            if time::check(kind, c).is_none() {
                return Err(Violation::invalid("malformed time value (X.680 46, 47)"));
            }
        } else if let Some(t) = strings::StringType::from_tag_number(number) {
            if !t.is_valid(c) {
                return Err(Violation::invalid(
                    "character string contents not valid for its type (8.23, X.680 41)",
                ));
            }
        }
    }
    if canonical {
        check_string_contents(number, c).map_err(Violation::not_canonical)?;
        let unchecked =
            strings::StringType::from_tag_number(number).is_some_and(|t| !t.checks_contents());
        if unchecked && !c.is_empty() && !opts.allow_unvalidated_strings {
            return Err(Violation::not_canonical(
                "ISO 2022 string contents are not validated (8.23.5, 11.4); set DecodeOptions::allow_unvalidated_strings to accept them",
            ));
        }
    }
    Ok(())
}

/// X.690 8.3.1 / 8.3.2: at least one octet, two's complement in the fewest
/// octets.
pub(crate) fn check_integer(c: &[u8]) -> Check {
    if c.is_empty() {
        return Err(Violation::invalid(
            "INTEGER contents must be at least one octet (8.3.1)",
        ));
    }
    if c.len() > 1 && ((c[0] == 0 && c[1] & 0x80 == 0) || (c[0] == 0xff && c[1] & 0x80 != 0)) {
        return Err(Violation::invalid(
            "INTEGER not encoded in the fewest octets (8.3.2)",
        ));
    }
    Ok(())
}

/// The first contents octet of a primitive BIT STRING (8.6.2), given the
/// total contents length.
pub(crate) fn check_bit_string_initial(first: Option<u8>, len: usize) -> Check {
    let Some(unused) = first else {
        return Err(Violation::invalid(
            "BIT STRING contents must start with the unused-bits octet (8.6.2)",
        ));
    };
    if unused > 7 {
        return Err(Violation::invalid(
            "BIT STRING unused-bits count above 7 (8.6.2.2)",
        ));
    }
    if len == 1 && unused != 0 {
        return Err(Violation::invalid(
            "empty BIT STRING with non-zero unused-bits count (8.6.2.3)",
        ));
    }
    Ok(())
}

/// The last contents octet of a primitive BIT STRING under the canonical
/// rules: unused bits are zero (11.2.1).
pub(crate) fn check_bit_string_final(unused: u8, last: u8, canonical: bool) -> Check {
    if canonical && unused > 0 && last & ((1u8 << unused) - 1) != 0 {
        return Err(Violation::not_canonical(
            "BIT STRING unused bits not zero (11.2.1)",
        ));
    }
    Ok(())
}

/// Primitive BIT STRING contents (8.6.2, 11.2.1).
pub(crate) fn check_bit_string(c: &[u8], canonical: bool) -> Check {
    check_bit_string_initial(c.first().copied(), c.len())?;
    if let (Some(&unused), Some(&last)) = (c.first(), c.last()) {
        check_bit_string_final(unused, last, canonical)?;
    }
    Ok(())
}

/// Canonical-mode contents check for string and time types.
pub(crate) fn check_string_contents(number: u64, bytes: &[u8]) -> Result<(), &'static str> {
    match number {
        universal::UTC_TIME | universal::GENERALIZED_TIME => {
            let kind = if number == universal::UTC_TIME {
                time::TimeKind::UtcTime
            } else {
                time::TimeKind::GeneralizedTime
            };
            match time::check(kind, bytes) {
                Some(true) => Ok(()),
                Some(false) => Err("time value not in DER form (11.7, 11.8)"),
                None => Err("malformed time value"),
            }
        }
        n => match strings::StringType::from_tag_number(n) {
            Some(t) if !t.is_valid(bytes) => {
                Err("character string contents not valid for its type (8.23)")
            }
            _ => Ok(()),
        },
    }
}

/// X.690 10.3 / 11.6 (and 9.3): SET components in canonical order, checked
/// pair by pair as components arrive.
///
/// Without the schema a SET cannot be told from a SET OF. A SET is ordered
/// by its components' tags (10.3, X.680 8.6: universal, application,
/// context-specific, private, then ascending number; in DER an untagged
/// CHOICE component sorts by the tag of the alternative actually encoded,
/// 10.3 note). A SET OF is ordered by the complete encodings (11.6). The
/// value is accepted if it satisfies either order. Components of a SET
/// always have distinct tags (X.680 clause 27), so with a repeated tag only
/// a SET OF is possible and the encoding order is required.
#[derive(Clone, Debug, Default)]
pub(crate) struct SetOrder {
    /// Every pair so far is in strictly increasing tag order.
    pub(crate) tags_broken: bool,
    /// Offset of the first component out of encoding order.
    pub(crate) encoding_broken_at: Option<u64>,
}

impl SetOrder {
    pub(crate) fn finish(&self) -> Result<(), Error> {
        match (self.tags_broken, self.encoding_broken_at) {
            (true, Some(offset)) => Err(Error::at(
                ErrorKind::NotCanonical,
                offset,
                "SET components in neither tag order (10.3) nor encoding order (11.6)",
            )),
            _ => Ok(()),
        }
    }
}

/// X.690 11.6: encodings compared as octet strings with the shorter padded
/// at its trailing end with zero octets (serde's `SetOf` check).
#[cfg_attr(not(feature = "serde"), allow(dead_code))]
pub(crate) fn padded_le(a: &[u8], b: &[u8]) -> bool {
    padded_cmp(a, b) != core::cmp::Ordering::Greater
}

/// Total order of 11.6 (ties between an encoding and its zero-padded
/// extension broken by length so that sorting is deterministic).
pub(crate) fn padded_cmp(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    core::cmp::Ordering::Equal
}
