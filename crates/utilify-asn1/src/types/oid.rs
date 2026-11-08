//! OBJECT IDENTIFIER and RELATIVE-OID values (X.690 8.19, 8.20).

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;

use crate::error::{Error, ErrorKind, Result};
use crate::types::integer::bytes_to_decimal;

/// An OBJECT IDENTIFIER or RELATIVE-OID value, as its contents octets
/// (X.690 8.19, 8.20). Arcs may be of any size.
///
/// ```
/// use utilify_asn1::Oid;
/// // X.690 8.19.5 example: {2 999 3}
/// let oid: Oid = "2.999.3".parse()?;
/// assert_eq!(oid.as_bytes(), &[0x88, 0x37, 0x03]);
/// assert_eq!(oid.to_string(), "2.999.3");
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Oid<'a> {
    bytes: Cow<'a, [u8]>,
    relative: bool,
}

/// One OID arc.
///
/// Converting a number to decimal takes time quadratic in its size, so arcs
/// wider than [`Arc::MAX_DECIMAL_BITS`] are given in hexadecimal instead;
/// every conversion is then linear in the arc's encoded size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Arc {
    /// An arc that fits in `u128`.
    Small(u128),
    /// A larger arc of at most [`Arc::MAX_DECIMAL_BITS`] bits, in decimal.
    Big(String),
    /// An arc wider than [`Arc::MAX_DECIMAL_BITS`] bits, as lowercase hex
    /// digits without leading zeros or prefix. Displayed with a `0x` prefix.
    Hex(String),
}

impl Arc {
    /// Arcs up to this many bits are rendered in decimal.
    pub const MAX_DECIMAL_BITS: usize = 1024;

    /// The arc from its big-endian unsigned value.
    fn from_be(bytes: &[u8]) -> Arc {
        use core::fmt::Write as _;
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
        let bytes = &bytes[start..];
        let Some(&first) = bytes.first() else {
            return Arc::Small(0);
        };
        let bits = (bytes.len() - 1) * 8 + (8 - first.leading_zeros() as usize);
        if bits <= 128 {
            Arc::Small(bytes.iter().fold(0u128, |n, &b| (n << 8) | u128::from(b)))
        } else if bits <= Arc::MAX_DECIMAL_BITS {
            Arc::Big(bytes_to_decimal(bytes))
        } else {
            let mut hex = alloc::format!("{first:x}");
            for b in &bytes[1..] {
                let _ = write!(hex, "{b:02x}");
            }
            Arc::Hex(hex)
        }
    }
}

impl fmt::Display for Arc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Arc::Small(n) => write!(f, "{n}"),
            Arc::Big(s) => f.write_str(s),
            Arc::Hex(s) => write!(f, "0x{s}"),
        }
    }
}

fn invalid_input(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, None, reason)
}

impl<'a> Oid<'a> {
    /// An OBJECT IDENTIFIER from contents octets, checked (8.19.2).
    pub fn new(contents: impl Into<Cow<'a, [u8]>>) -> Result<Oid<'a>> {
        let bytes = contents.into();
        check_subidentifiers(&bytes).map_err(|r| Error::new(ErrorKind::InvalidValue, None, r))?;
        Ok(Oid {
            bytes,
            relative: false,
        })
    }

    /// A RELATIVE-OID from contents octets, checked (8.20.2).
    pub fn new_relative(contents: impl Into<Cow<'a, [u8]>>) -> Result<Oid<'a>> {
        let mut oid = Oid::new(contents)?;
        oid.relative = true;
        Ok(oid)
    }

    pub(crate) fn from_validated(bytes: &'a [u8], relative: bool) -> Oid<'a> {
        Oid {
            bytes: Cow::Borrowed(bytes),
            relative,
        }
    }

    /// An OBJECT IDENTIFIER from contents octets, not checked. Arcs of a
    /// trailing incomplete subidentifier are ignored.
    #[must_use]
    pub fn from_contents(bytes: &'a [u8]) -> Oid<'a> {
        Oid::from_validated(bytes, false)
    }

    /// An OBJECT IDENTIFIER from its arcs (X.690 8.19.4: the first two are
    /// combined as `X*40 + Y`; X is 0, 1 or 2, and Y at most 39 when X < 2).
    pub fn from_arcs(arcs: &[u128]) -> Result<Oid<'static>> {
        if arcs.len() < 2 {
            return Err(invalid_input(
                "an OBJECT IDENTIFIER has at least two arcs (8.19.4)",
            ));
        }
        if arcs[0] > 2 || (arcs[0] < 2 && arcs[1] > 39) {
            return Err(invalid_input(
                "first arc must be 0, 1 or 2, and the second at most 39 under 0 and 1 (8.19.4)",
            ));
        }
        let first = arcs[1].checked_add(arcs[0] * 40).ok_or(invalid_input(
            "first subidentifier does not fit in 128 bits",
        ))?;
        let mut out = Vec::new();
        for n in core::iter::once(first).chain(arcs[2..].iter().copied()) {
            push_base128(&mut out, n);
        }
        Ok(Oid {
            bytes: Cow::Owned(out),
            relative: false,
        })
    }

    /// A RELATIVE-OID from its arcs (at least one, 8.20.2).
    pub fn relative_from_arcs(arcs: &[u128]) -> Result<Oid<'static>> {
        if arcs.is_empty() {
            return Err(invalid_input("a RELATIVE-OID has at least one arc"));
        }
        let mut out = Vec::new();
        for &n in arcs {
            push_base128(&mut out, n);
        }
        Ok(Oid {
            bytes: Cow::Owned(out),
            relative: true,
        })
    }

    /// A RELATIVE-OID from dotted text such as `"8571.3.2"` (arcs of any
    /// size, as for [`FromStr`]).
    pub fn parse_relative(dotted: &str) -> Result<Oid<'static>> {
        let mut out = Vec::new();
        for a in dotted.split('.') {
            push_base128_be(&mut out, &arc_value(a)?);
        }
        Ok(Oid {
            bytes: Cow::Owned(out),
            relative: true,
        })
    }

    /// The longest decimal arc text accepted by [`FromStr`] and
    /// [`Oid::parse_relative`].
    pub const MAX_DECIMAL_DIGITS: usize = 1024;

    /// `true` for a RELATIVE-OID.
    #[must_use]
    pub fn is_relative(&self) -> bool {
        self.relative
    }

    /// The contents octets.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// An owned copy.
    #[must_use]
    pub fn into_owned(self) -> Oid<'static> {
        Oid {
            bytes: Cow::Owned(self.bytes.into_owned()),
            relative: self.relative,
        }
    }

    /// The arcs. For an OBJECT IDENTIFIER the first subidentifier is split
    /// into the first two arcs per X.690 8.19.4 (`X*40 + Y`, with X = 2 for
    /// values of 80 and above). A trailing incomplete subidentifier is
    /// ignored (it cannot occur in validated input). Linear in the length of
    /// the contents (see [`Arc`]).
    #[must_use]
    pub fn arcs(&self) -> Vec<Arc> {
        let mut out = Vec::new();
        for (i, groups) in subidentifiers(&self.bytes).enumerate() {
            if i == 0 && !self.relative {
                match small_value(groups) {
                    Some(n) if n < 80 => {
                        out.push(Arc::Small(n / 40));
                        out.push(Arc::Small(n % 40));
                    }
                    Some(n) => {
                        out.push(Arc::Small(2));
                        out.push(Arc::Small(n - 80));
                    }
                    None => {
                        out.push(Arc::Small(2));
                        let mut be = groups_to_be(groups);
                        sub_small(&mut be, 80);
                        out.push(Arc::from_be(&be));
                    }
                }
            } else {
                out.push(match small_value(groups) {
                    Some(n) => Arc::Small(n),
                    None => Arc::from_be(&groups_to_be(groups)),
                });
            }
        }
        out
    }

    /// The subidentifiers as encoded (X.690 8.19.2, 8.20.2), without
    /// splitting the first one into two arcs (8.19.4): for callers that
    /// interpret the first subidentifier themselves, or for RELATIVE-OID
    /// contents. Same as [`arcs`](Oid::arcs) for a RELATIVE-OID.
    ///
    /// Leading `0x80` padding octets (forbidden by 8.19.2) are accepted and
    /// add nothing to the value; a trailing incomplete subidentifier (last
    /// octet with bit 8 set) is ignored, so check
    /// `contents.last().is_some_and(|b| b & 0x80 != 0)` to detect one.
    /// Linear in the length of the contents (see [`Arc`]); write an arc
    /// with `Display` for its decimal form.
    ///
    /// ```
    /// use utilify_asn1::{Arc, Oid};
    /// // X.690 8.19.5 example {2 999 3}: subidentifiers 1079 and 3.
    /// let oid = Oid::from_contents(&[0x88, 0x37, 0x03]);
    /// assert_eq!(oid.subidentifiers(), [Arc::Small(1079), Arc::Small(3)]);
    /// // Padded and unvalidated contents are read as they are.
    /// let padded = Oid::from_contents(&[0x80, 0x81, 0x00]);
    /// assert_eq!(padded.subidentifiers(), [Arc::Small(128)]);
    /// ```
    #[must_use]
    pub fn subidentifiers(&self) -> Vec<Arc> {
        subidentifiers(&self.bytes)
            .map(|groups| match small_value(groups) {
                Some(n) => Arc::Small(n),
                None => Arc::from_be(&groups_to_be(groups)),
            })
            .collect()
    }

    /// The dotted form, e.g. `1.2.840.113549.1.1.1`.
    #[must_use]
    pub fn to_dotted(&self) -> String {
        let arcs: Vec<String> = self.arcs().iter().map(Arc::to_string).collect();
        arcs.join(".")
    }

    /// The name of this OID in the crate's RFC-derived table, if any.
    #[must_use]
    pub fn name(&self) -> Option<&'static str> {
        if self.relative || self.bytes.len() > crate::oid_names::MAX_CONTENTS_LEN {
            return None;
        }
        crate::oid_names::lookup(&self.to_dotted())
    }
}

impl fmt::Display for Oid<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_dotted())
    }
}

impl FromStr for Oid<'static> {
    type Err = Error;
    /// Dotted arcs of any size (X.680 32.3 number form), as [`Display`](fmt::Display)
    /// writes them: decimal, or `0x` hexadecimal for arcs wider than
    /// [`Arc::MAX_DECIMAL_BITS`] (decimal arcs are limited to
    /// [`Oid::MAX_DECIMAL_DIGITS`] digits, since their conversion is
    /// quadratic).
    fn from_str(s: &str) -> Result<Oid<'static>> {
        let arcs = s
            .split('.')
            .map(arc_value)
            .collect::<Result<Vec<Vec<u8>>>>()?;
        if arcs.len() < 2 {
            return Err(invalid_input(
                "an OBJECT IDENTIFIER has at least two arcs (8.19.4)",
            ));
        }
        let first = small_be(&arcs[0]);
        let second_small = small_be(&arcs[1]);
        let ok = match first {
            Some(0 | 1) => second_small.is_some_and(|v| v <= 39),
            Some(2) => true,
            _ => false,
        };
        if !ok {
            return Err(invalid_input(
                "first arc must be 0, 1 or 2, and the second at most 39 under 0 and 1 (8.19.4)",
            ));
        }
        // X*40 + Y: add 0, 40 or 80 to the second arc.
        let mut sub0 = arcs[1].clone();
        add_small(&mut sub0, (first.unwrap_or(0) * 40) as u8);
        let mut out = Vec::new();
        push_base128_be(&mut out, &sub0);
        for a in &arcs[2..] {
            push_base128_be(&mut out, a);
        }
        Ok(Oid {
            bytes: Cow::Owned(out),
            relative: false,
        })
    }
}

impl AsRef<[u8]> for Oid<'_> {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// One arc's value as big-endian bytes: decimal, or `0x` hex.
fn arc_value(a: &str) -> Result<Vec<u8>> {
    let bad = || invalid_input("OID arcs are decimal numbers (or 0x hex) separated by '.'");
    if let Some(hex) = a.strip_prefix("0x") {
        if hex.is_empty() {
            return Err(bad());
        }
        let digits: Vec<u8> = hex
            .bytes()
            .map(|c| (c as char).to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()
            .ok_or_else(bad)?;
        let odd = digits.len() % 2;
        let mut out = Vec::with_capacity(digits.len() / 2 + 1);
        if odd == 1 {
            out.push(digits[0]);
        }
        for p in digits[odd..].chunks(2) {
            out.push((p[0] << 4) | p[1]);
        }
        return Ok(out);
    }
    if a.is_empty() || !a.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    if a.len() > Oid::MAX_DECIMAL_DIGITS {
        return Err(Error::new(
            ErrorKind::LengthLimit,
            None,
            "decimal OID arc too long (quadratic conversion)",
        ));
    }
    let mut le: Vec<u8> = Vec::new();
    for d in a.bytes() {
        let mut carry = u32::from(d - b'0');
        for b in le.iter_mut() {
            let v = u32::from(*b) * 10 + carry;
            *b = v as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            le.push(carry as u8);
            carry >>= 8;
        }
    }
    le.reverse();
    Ok(le)
}

/// The value of big-endian bytes if it fits in `u128`.
fn small_be(b: &[u8]) -> Option<u128> {
    let start = b.iter().position(|&x| x != 0).unwrap_or(b.len());
    let b = &b[start..];
    (b.len() <= 16).then(|| b.iter().fold(0u128, |v, &x| (v << 8) | u128::from(x)))
}

/// Add a small value to a big-endian number.
fn add_small(be: &mut Vec<u8>, n: u8) {
    let mut carry = u16::from(n);
    for b in be.iter_mut().rev() {
        let v = u16::from(*b) + carry;
        *b = v as u8;
        carry = v >> 8;
        if carry == 0 {
            return;
        }
    }
    if carry > 0 {
        be.insert(0, carry as u8);
    }
}

/// Append a big-endian number as base-128 subidentifier groups.
fn push_base128_be(out: &mut Vec<u8>, be: &[u8]) {
    let start = be.iter().position(|&x| x != 0).unwrap_or(be.len());
    let be = &be[start..];
    if be.is_empty() {
        out.push(0);
        return;
    }
    let mut groups = Vec::with_capacity(be.len() * 8 / 7 + 1);
    let (mut acc, mut nbits) = (0u32, 0u32);
    for &b in be.iter().rev() {
        acc |= u32::from(b) << nbits;
        nbits += 8;
        while nbits >= 7 {
            groups.push((acc & 0x7f) as u8);
            acc >>= 7;
            nbits -= 7;
        }
    }
    if acc > 0 {
        groups.push(acc as u8);
    }
    while groups.len() > 1 && groups.last() == Some(&0) {
        groups.pop();
    }
    let n = groups.len();
    for (i, g) in groups.iter().rev().enumerate() {
        out.push(if i + 1 == n { *g } else { *g | 0x80 });
    }
}

/// Iterate the base-128 groups of each complete subidentifier.
fn subidentifiers(bytes: &[u8]) -> impl Iterator<Item = &[u8]> + '_ {
    let mut pos = 0;
    core::iter::from_fn(move || {
        let start = pos;
        let end = start + bytes[start..].iter().position(|b| b & 0x80 == 0)? + 1;
        pos = end;
        Some(&bytes[start..end])
    })
}

/// The value of a subidentifier if it fits in 126 bits.
fn small_value(groups: &[u8]) -> Option<u128> {
    // Skip 0x80 padding (never present in validated input).
    let start = groups
        .iter()
        .position(|&b| b & 0x7f != 0)
        .unwrap_or(groups.len());
    let groups = &groups[start..];
    if groups.len() * 7 > 126 {
        return None;
    }
    Some(
        groups
            .iter()
            .fold(0u128, |n, &b| (n << 7) | u128::from(b & 0x7f)),
    )
}

/// Base-128 groups (continuation bits ignored) to big-endian bytes.
fn groups_to_be(groups: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(groups.len() * 7 / 8 + 1);
    let (mut acc, mut nbits) = (0u32, 0u32);
    for &g in groups.iter().rev() {
        acc |= u32::from(g & 0x7f) << nbits;
        nbits += 7;
        while nbits >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            nbits -= 8;
        }
    }
    if nbits > 0 {
        out.push(acc as u8);
    }
    out.reverse();
    out
}

/// Subtract a small value from a big-endian number that is at least as
/// large.
fn sub_small(be: &mut [u8], mut n: u8) {
    for b in be.iter_mut().rev() {
        let (v, borrow) = b.overflowing_sub(n);
        *b = v;
        if !borrow {
            break;
        }
        n = 1;
    }
}

/// X.690 8.19.2 / 8.20.2 checks on OID contents.
pub(crate) fn check_subidentifiers(c: &[u8]) -> core::result::Result<(), &'static str> {
    if c.is_empty() {
        return Err("OBJECT IDENTIFIER contents must not be empty (8.19.2)");
    }
    if c[c.len() - 1] & 0x80 != 0 {
        return Err("last subidentifier is incomplete (8.19.2)");
    }
    let mut at_start = true;
    for &b in c {
        if at_start && b == 0x80 {
            return Err("subidentifier not encoded in the fewest octets (8.19.2)");
        }
        at_start = b & 0x80 == 0;
    }
    Ok(())
}

fn push_base128(out: &mut Vec<u8>, mut n: u128) {
    let mut tmp = [0u8; 19];
    let mut i = tmp.len();
    loop {
        i -= 1;
        tmp[i] = (n & 0x7f) as u8 | if i == tmp.len() - 1 { 0 } else { 0x80 };
        n >>= 7;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&tmp[i..]);
}
