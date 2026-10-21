//! Incremental contents validation for the types whose contents can be
//! long: the character strings (X.690 8.23, X.680 41) and OBJECT IDENTIFIER /
//! RELATIVE-OID (8.19, 8.20). The decoder feeds contents in bounded slices,
//! so no single step scans more than a fixed amount, and a constructed
//! string is checked over its segments without holding them.

use crate::check::Violation;
use crate::options::DecodeOptions;
use crate::tag::universal;
use crate::types::strings::{Conform, StringType, ascii_ok};

/// Bytes validated per decoder step.
pub(crate) const VALIDATE_CHUNK: usize = 64 * 1024;

const BAD_STRING: Violation =
    Violation::invalid("character string contents not valid for its type (8.23, X.680 41)");

#[derive(Clone, Debug)]
pub(crate) enum Validator {
    Ascii(StringType),
    Utf8 {
        carry: [u8; 4],
        have: u8,
        need: u8,
        conform: Conform,
    },
    Bmp {
        carry: Option<u8>,
        conform: Conform,
    },
    Universal {
        carry: [u8; 4],
        have: u8,
        conform: Conform,
    },
    /// An ISO 2022 type under CER / DER without `allow_unvalidated_strings`:
    /// any contents are refused (8.23.5, 11.4).
    Iso2022Refused,
    Oid {
        empty: bool,
        at_start: bool,
        last: u8,
    },
}

impl Validator {
    /// `true` for the types checked incrementally.
    pub(crate) fn is_incremental(number: u64) -> bool {
        number == universal::OBJECT_IDENTIFIER
            || number == universal::RELATIVE_OID
            || StringType::from_tag_number(number).is_some()
    }

    /// The validator for universal type `number`, if its contents are
    /// checked incrementally under `opts`.
    pub(crate) fn for_type(number: u64, opts: &DecodeOptions) -> Option<Validator> {
        if number == universal::OBJECT_IDENTIFIER || number == universal::RELATIVE_OID {
            return Some(Validator::Oid {
                empty: true,
                at_start: true,
                last: 0,
            });
        }
        let kind = StringType::from_tag_number(number)?;
        if !kind.checks_contents() {
            let refuse = opts.rules.is_canonical() && !opts.allow_unvalidated_strings;
            return refuse.then_some(Validator::Iso2022Refused);
        }
        if !opts.checks_string_validity() {
            return None;
        }
        Some(match kind {
            StringType::Utf8 => Validator::Utf8 {
                carry: [0; 4],
                have: 0,
                need: 0,
                conform: Conform::new(false),
            },
            StringType::Bmp => Validator::Bmp {
                carry: None,
                conform: Conform::new(true),
            },
            StringType::Universal => Validator::Universal {
                carry: [0; 4],
                have: 0,
                conform: Conform::new(true),
            },
            k => Validator::Ascii(k),
        })
    }

    /// Check the next contents bytes.
    pub(crate) fn feed(&mut self, mut bytes: &[u8]) -> Result<(), Violation> {
        match self {
            Validator::Ascii(kind) => {
                if bytes.iter().all(|&b| ascii_ok(*kind, b)) {
                    Ok(())
                } else {
                    Err(BAD_STRING)
                }
            }
            Validator::Utf8 {
                carry,
                have,
                need,
                conform,
            } => {
                // Finish a character split across feeds.
                while *have > 0 && !bytes.is_empty() {
                    carry[usize::from(*have)] = bytes[0];
                    *have += 1;
                    bytes = &bytes[1..];
                    if have == need {
                        let s = core::str::from_utf8(&carry[..usize::from(*need)])
                            .map_err(|_| BAD_STRING)?;
                        for c in s.chars() {
                            if !conform.push(c) {
                                return Err(BAD_STRING);
                            }
                        }
                        *have = 0;
                    }
                }
                if *have > 0 {
                    return Ok(());
                }
                let (valid, tail) = match core::str::from_utf8(bytes) {
                    Ok(s) => (s, &[][..]),
                    Err(e) if e.error_len().is_none() => {
                        let (ok, tail) = bytes.split_at(e.valid_up_to());
                        (core::str::from_utf8(ok).map_err(|_| BAD_STRING)?, tail)
                    }
                    Err(_) => return Err(BAD_STRING),
                };
                for c in valid.chars() {
                    if !conform.push(c) {
                        return Err(BAD_STRING);
                    }
                }
                if let Some(&lead) = tail.first() {
                    let width = match lead {
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf7 => 4,
                        _ => return Err(BAD_STRING),
                    };
                    carry[..tail.len()].copy_from_slice(tail);
                    *have = tail.len() as u8;
                    *need = width;
                }
                Ok(())
            }
            Validator::Bmp { carry, conform } => {
                if let Some(hi) = carry.take() {
                    let Some((&lo, rest)) = bytes.split_first() else {
                        *carry = Some(hi);
                        return Ok(());
                    };
                    unit(u32::from(u16::from_be_bytes([hi, lo])), conform)?;
                    bytes = rest;
                }
                let mut it = bytes.chunks_exact(2);
                for p in it.by_ref() {
                    unit(u32::from(u16::from_be_bytes([p[0], p[1]])), conform)?;
                }
                if let [b] = it.remainder() {
                    *carry = Some(*b);
                }
                Ok(())
            }
            Validator::Universal {
                carry,
                have,
                conform,
            } => {
                while *have > 0 && !bytes.is_empty() {
                    carry[usize::from(*have)] = bytes[0];
                    *have += 1;
                    bytes = &bytes[1..];
                    if *have == 4 {
                        unit(u32::from_be_bytes(*carry), conform)?;
                        *have = 0;
                    }
                }
                if *have > 0 {
                    // Still inside a character: keep the carry.
                    return Ok(());
                }
                let mut it = bytes.chunks_exact(4);
                for p in it.by_ref() {
                    unit(u32::from_be_bytes([p[0], p[1], p[2], p[3]]), conform)?;
                }
                let rem = it.remainder();
                carry[..rem.len()].copy_from_slice(rem);
                *have = rem.len() as u8;
                Ok(())
            }
            Validator::Iso2022Refused => {
                if bytes.is_empty() {
                    Ok(())
                } else {
                    Err(Violation::not_canonical(
                        "ISO 2022 string contents are not validated (8.23.5, 11.4); set DecodeOptions::allow_unvalidated_strings to accept them",
                    ))
                }
            }
            Validator::Oid {
                empty,
                at_start,
                last,
            } => {
                for &b in bytes {
                    if *at_start && b == 0x80 {
                        return Err(Violation::invalid(
                            "subidentifier not encoded in the fewest octets (8.19.2)",
                        ));
                    }
                    *at_start = b & 0x80 == 0;
                    *last = b;
                    *empty = false;
                }
                Ok(())
            }
        }
    }

    /// The end of the contents.
    pub(crate) fn finish(&self) -> Result<(), Violation> {
        match self {
            Validator::Utf8 { have, .. } | Validator::Universal { have, .. } if *have > 0 => {
                Err(BAD_STRING)
            }
            Validator::Bmp { carry: Some(_), .. } => Err(BAD_STRING),
            Validator::Oid { empty: true, .. } => Err(Violation::invalid(
                "OBJECT IDENTIFIER contents must not be empty (8.19.2)",
            )),
            Validator::Oid { last, .. } if last & 0x80 != 0 => Err(Violation::invalid(
                "last subidentifier is incomplete (8.19.2)",
            )),
            _ => Ok(()),
        }
    }
}

/// One UCS-2 / UCS-4 code unit.
fn unit(u: u32, conform: &mut Conform) -> Result<(), Violation> {
    match char::from_u32(u) {
        Some(c) if conform.push(c) => Ok(()),
        _ => Err(BAD_STRING),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn run(kind: StringType, parts: &[&[u8]]) -> bool {
        let opts = DecodeOptions::ber();
        let Some(mut v) = Validator::for_type(kind.tag_number(), &opts) else {
            return true;
        };
        parts.iter().all(|p| v.feed(p).is_ok()) && v.finish().is_ok()
    }

    /// Every split into two and three feeds agrees with the whole value.
    #[test]
    fn every_split_agrees() {
        let samples: Vec<(StringType, Vec<u8>)> = alloc::vec![
            (StringType::Utf8, "aé€😀".as_bytes().to_vec()),
            (StringType::Utf8, alloc::vec![0x61, 0xc3]),
            (StringType::Utf8, alloc::vec![0xe2, 0x82, 0x28]),
            (StringType::Utf8, alloc::vec![0xf0, 0x9f, 0x98, 0x80, 0x1b]),
            (StringType::Bmp, alloc::vec![0, 0x41, 0x20, 0xac]),
            (StringType::Bmp, alloc::vec![0, 0x41, 0xd8]),
            (StringType::Bmp, alloc::vec![0xd8, 0, 0, 0x41]),
            (
                StringType::Bmp,
                alloc::vec![0, 0x9b, 0, 0x31, 0, 0x20, 0, 0x6d]
            ),
            (
                StringType::Universal,
                alloc::vec![0, 0, 0, 0x41, 0, 1, 0xf6, 0]
            ),
            (StringType::Universal, alloc::vec![0, 0, 0, 0x41, 0, 0]),
            (StringType::Universal, alloc::vec![0, 0x11, 0, 0]),
            (StringType::Universal, alloc::vec![0, 0, 0, 0x1b]),
            (StringType::Printable, b"Ab c".to_vec()),
            (StringType::Printable, b"a@".to_vec()),
        ];
        for (kind, bytes) in &samples {
            let whole = kind.is_valid(bytes);
            assert_eq!(run(*kind, &[bytes]), whole, "{kind:?} {bytes:02x?}");
            for i in 0..=bytes.len() {
                assert_eq!(
                    run(*kind, &[&bytes[..i], &bytes[i..]]),
                    whole,
                    "{kind:?} {i}"
                );
                for j in i..=bytes.len() {
                    let parts = [&bytes[..i], &bytes[i..j], &bytes[j..]];
                    assert_eq!(run(*kind, &parts), whole, "{kind:?} {i} {j}");
                }
            }
            // One byte per feed.
            let singles: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(run(*kind, &singles), whole, "{kind:?} bytewise");
        }
    }
}
