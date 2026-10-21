//! Records: one buffer of field text and the end offset of each field, so
//! reading a record into a reused record allocates nothing once the
//! buffers have grown, and fields are borrowed `&[u8]` / `&str` slices.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::Range;

use crate::error::{Error, ErrorKind, Position, Result};

/// A record of byte fields, as read by
/// `Reader::read_byte_record`: any
/// bytes, so text in another ASCII-compatible encoding passes through.
///
/// Equality and hashing look at the fields only, not at the
/// [`position`](Self::position).
///
/// ```
/// use utilify_csv::ByteRecord;
///
/// let mut r = ByteRecord::new();
/// r.push_field(b"a");
/// r.push_field(b"\xff");
/// assert_eq!(r.len(), 2);
/// assert_eq!(r.get(1), Some(&b"\xff"[..]));
/// assert_eq!(r, ByteRecord::from(vec!["a".as_bytes(), b"\xff"]));
/// ```
#[derive(Clone, Default)]
pub struct ByteRecord {
    pub(crate) data: Vec<u8>,
    pub(crate) ends: Vec<usize>,
    pub(crate) position: Option<Position>,
    /// Where the first byte that is not UTF-8 was read, if any.
    pub(crate) invalid_at: Option<Position>,
}

impl ByteRecord {
    /// An empty record.
    #[must_use]
    pub const fn new() -> ByteRecord {
        ByteRecord {
            data: Vec::new(),
            ends: Vec::new(),
            position: None,
            invalid_at: None,
        }
    }

    /// An empty record with room for `bytes` of field text and `fields`
    /// fields.
    #[must_use]
    pub fn with_capacity(bytes: usize, fields: usize) -> ByteRecord {
        ByteRecord {
            data: Vec::with_capacity(bytes),
            ends: Vec::with_capacity(fields),
            position: None,
            invalid_at: None,
        }
    }

    /// The number of fields.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether the record has no fields.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    fn range(&self, i: usize) -> Option<Range<usize>> {
        let end = *self.ends.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        Some(start..end)
    }

    /// Field `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&[u8]> {
        self.range(i).map(|r| &self.data[r])
    }

    /// The fields, in order.
    #[must_use]
    pub fn iter(&self) -> ByteRecordIter<'_> {
        ByteRecordIter {
            data: &self.data,
            ends: &self.ends,
            front: 0,
            back: self.ends.len(),
        }
    }

    /// Appends a field.
    pub fn push_field(&mut self, field: &[u8]) {
        self.data.extend_from_slice(field);
        self.ends.push(self.data.len());
    }

    /// Removes every field (keeping the buffers' capacity) and the position.
    pub fn clear(&mut self) {
        self.data.clear();
        self.ends.clear();
        self.position = None;
        self.invalid_at = None;
    }

    /// Keeps the first `n` fields.
    pub fn truncate(&mut self, n: usize) {
        if n < self.ends.len() {
            self.ends.truncate(n);
            self.data.truncate(self.ends.last().copied().unwrap_or(0));
            self.invalid_at = None;
        }
    }

    /// The text of every field, concatenated.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.data
    }

    /// Where the record starts in the input it was read from (`field` is
    /// 0), or `None` for a record built by hand.
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.position
    }

    /// Sets the record's position.
    pub fn set_position(&mut self, position: Option<Position>) {
        self.position = position;
    }

    /// Deserializes the record into `T`: by header name when `headers` is
    /// given and `T` is a struct or map, otherwise by position (see the
    /// [crate documentation](crate#serde)). Fields deserialized as strings
    /// must be UTF-8 ([`ErrorKind::InvalidUtf8`]). Time O(record).
    ///
    /// ```
    /// use utilify_csv::ByteRecord;
    ///
    /// let r = ByteRecord::from(vec!["7", "x"]);
    /// let (n, s): (u8, &str) = r.deserialize(None)?;
    /// assert_eq!((n, s), (7, "x"));
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize<'de, T: serde::Deserialize<'de>>(
        &'de self,
        headers: Option<&'de ByteRecord>,
    ) -> Result<T> {
        crate::de::deserialize_record(
            crate::de::Fields::bytes(self),
            headers.map(crate::de::Fields::bytes),
            self.position,
        )
    }
}

impl fmt::Debug for ByteRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ByteRecord(")?;
        f.debug_list()
            .entries(
                self.iter()
                    .map(|b| alloc::string::String::from_utf8_lossy(b)),
            )
            .finish()?;
        f.write_str(")")
    }
}

impl PartialEq for ByteRecord {
    fn eq(&self, other: &ByteRecord) -> bool {
        self.data == other.data && self.ends == other.ends
    }
}

impl Eq for ByteRecord {}

impl Hash for ByteRecord {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
        self.ends.hash(state);
    }
}

impl<T: AsRef<[u8]>> From<Vec<T>> for ByteRecord {
    fn from(fields: Vec<T>) -> ByteRecord {
        fields.iter().collect()
    }
}

impl<T: AsRef<[u8]>> From<&[T]> for ByteRecord {
    fn from(fields: &[T]) -> ByteRecord {
        fields.iter().collect()
    }
}

impl From<StringRecord> for ByteRecord {
    fn from(r: StringRecord) -> ByteRecord {
        r.into_byte_record()
    }
}

impl<T: AsRef<[u8]>> FromIterator<T> for ByteRecord {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> ByteRecord {
        let mut r = ByteRecord::new();
        r.extend(iter);
        r
    }
}

impl<T: AsRef<[u8]>> Extend<T> for ByteRecord {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for f in iter {
            self.push_field(f.as_ref());
        }
    }
}

impl<'a> IntoIterator for &'a ByteRecord {
    type Item = &'a [u8];
    type IntoIter = ByteRecordIter<'a>;
    fn into_iter(self) -> ByteRecordIter<'a> {
        self.iter()
    }
}

/// An iterator over the fields of a [`ByteRecord`].
#[derive(Debug, Clone)]
pub struct ByteRecordIter<'a> {
    data: &'a [u8],
    ends: &'a [usize],
    front: usize,
    back: usize,
}

impl<'a> ByteRecordIter<'a> {
    fn field(&self, i: usize) -> &'a [u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.data[start..self.ends[i]]
    }
}

impl<'a> Iterator for ByteRecordIter<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<&'a [u8]> {
        if self.front == self.back {
            return None;
        }
        let f = self.field(self.front);
        self.front += 1;
        Some(f)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }
}

impl DoubleEndedIterator for ByteRecordIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(self.field(self.back))
    }
}

impl ExactSizeIterator for ByteRecordIter<'_> {}
impl core::iter::FusedIterator for ByteRecordIter<'_> {}

/// A record of UTF-8 fields, as read by
/// `Reader::read_record`; fields are `&str`
/// slices of one buffer.
///
/// Equality and hashing look at the fields only, not at the
/// [`position`](Self::position).
///
/// ```
/// use utilify_csv::StringRecord;
///
/// let r = StringRecord::from(vec!["name", "qty"]);
/// assert_eq!(r.get(1), Some("qty"));
/// assert_eq!(r.iter().collect::<Vec<_>>(), ["name", "qty"]);
/// assert_eq!(r, ["name", "qty"]);
/// ```
#[derive(Clone, Default)]
pub struct StringRecord {
    data: String,
    ends: Vec<usize>,
    position: Option<Position>,
}

impl StringRecord {
    /// An empty record.
    #[must_use]
    pub const fn new() -> StringRecord {
        StringRecord {
            data: String::new(),
            ends: Vec::new(),
            position: None,
        }
    }

    /// An empty record with room for `bytes` of field text and `fields`
    /// fields.
    #[must_use]
    pub fn with_capacity(bytes: usize, fields: usize) -> StringRecord {
        StringRecord {
            data: String::with_capacity(bytes),
            ends: Vec::with_capacity(fields),
            position: None,
        }
    }

    /// Converts a byte record whose fields are each UTF-8. Time
    /// O(record), no copy. A field that is not UTF-8 on its own (even if
    /// the fields joined would be) is [`ErrorKind::InvalidUtf8`]: for a
    /// record a reader read, at the input position of the first invalid
    /// byte; otherwise at the record's position with that field's index.
    pub fn from_byte_record(r: ByteRecord) -> Result<StringRecord> {
        let mut start = 0;
        for (i, &end) in r.ends.iter().enumerate() {
            if core::str::from_utf8(&r.data[start..end]).is_err() {
                // Where the reader saw the first invalid byte, if it was
                // read; else the record's start with the field's index.
                let at = match r.invalid_at {
                    Some(at) => at,
                    None => {
                        let mut at = r.position.unwrap_or_default();
                        at.field = i as u64;
                        at
                    }
                };
                return Err(Error::at(ErrorKind::InvalidUtf8, at));
            }
            start = end;
        }
        match String::from_utf8(r.data) {
            Ok(data) => Ok(StringRecord {
                data,
                ends: r.ends,
                position: r.position,
            }),
            // Every field is valid, so their concatenation is.
            Err(_) => Err(Error::at(
                ErrorKind::InvalidUtf8,
                r.position.unwrap_or_default(),
            )),
        }
    }

    /// Starts converting `r` to text in steps ([`TextBuild`]).
    pub(crate) fn build(r: &ByteRecord) -> TextBuild {
        TextBuild {
            text: String::new(),
            ends: Vec::new(),
            field: 0,
            at: 0,
            position: r.position,
        }
    }

    /// Starts converting `r` to text into `reuse`'s buffers (taken, cleared,
    /// and given back by [`TextBuild::finish`]), so reading text records
    /// into the same record allocates nothing once its buffers have grown.
    #[cfg(feature = "std")]
    pub(crate) fn build_into(r: &ByteRecord, reuse: &mut StringRecord) -> TextBuild {
        let mut text = core::mem::take(&mut reuse.data);
        let mut ends = core::mem::take(&mut reuse.ends);
        text.clear();
        ends.clear();
        reuse.position = None;
        TextBuild {
            text,
            ends,
            field: 0,
            at: 0,
            position: r.position,
        }
    }

    /// The record as a byte record. No copy.
    #[must_use]
    pub fn into_byte_record(self) -> ByteRecord {
        ByteRecord {
            data: self.data.into_bytes(),
            ends: self.ends,
            position: self.position,
            invalid_at: None,
        }
    }

    /// Hands the buffers to a byte read (which keeps them UTF-8).
    pub(crate) fn take_bytes(&mut self) -> ByteRecord {
        let mut r = ByteRecord {
            data: core::mem::take(&mut self.data).into_bytes(),
            ends: core::mem::take(&mut self.ends),
            position: None,
            invalid_at: None,
        };
        r.clear();
        r
    }

    /// Takes the buffers back after a strict (UTF-8 checked) read. One
    /// linear validation pass; the core only ever appends whole characters.
    pub(crate) fn restore(&mut self, r: ByteRecord) {
        self.data = match String::from_utf8(r.data) {
            Ok(s) => s,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        };
        self.ends = r.ends;
        self.position = r.position;
        // A lossy repair could move field ends: keep them in range.
        let len = self.data.len();
        if self.ends.last().is_some_and(|&e| e > len) {
            self.ends.clear();
        }
    }

    /// The number of fields.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether the record has no fields.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Field `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&str> {
        let end = *self.ends.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        self.data.get(start..end)
    }

    /// The fields, in order.
    #[must_use]
    pub fn iter(&self) -> StringRecordIter<'_> {
        StringRecordIter {
            data: &self.data,
            ends: &self.ends,
            front: 0,
            back: self.ends.len(),
        }
    }

    /// Appends a field.
    pub fn push_field(&mut self, field: &str) {
        self.data.push_str(field);
        self.ends.push(self.data.len());
    }

    /// Removes every field (keeping the buffers' capacity) and the position.
    pub fn clear(&mut self) {
        self.data.clear();
        self.ends.clear();
        self.position = None;
    }

    /// Keeps the first `n` fields.
    pub fn truncate(&mut self, n: usize) {
        if n < self.ends.len() {
            self.ends.truncate(n);
            self.data.truncate(self.ends.last().copied().unwrap_or(0));
        }
    }

    /// The text of every field, concatenated.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.data
    }

    /// Where the record starts in the input it was read from (`field` is
    /// 0), or `None` for a record built by hand.
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.position
    }

    /// Sets the record's position.
    pub fn set_position(&mut self, position: Option<Position>) {
        self.position = position;
    }

    /// Deserializes the record into `T`: by header name when `headers` is
    /// given and `T` is a struct or map, otherwise by position (see the
    /// [crate documentation](crate#serde)). String fields of `T` may borrow
    /// from the record. Time O(record).
    ///
    /// ```
    /// use utilify_csv::StringRecord;
    ///
    /// #[derive(serde::Deserialize, Debug, PartialEq)]
    /// struct Row<'a> {
    ///     qty: u32,
    ///     name: &'a str,
    /// }
    /// let headers = StringRecord::from(vec!["name", "qty"]);
    /// let r = StringRecord::from(vec!["Widget", "3"]);
    /// assert_eq!(r.deserialize::<Row>(Some(&headers))?, Row { qty: 3, name: "Widget" });
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize<'de, T: serde::Deserialize<'de>>(
        &'de self,
        headers: Option<&'de StringRecord>,
    ) -> Result<T> {
        crate::de::deserialize_record(
            crate::de::Fields::strs(self),
            headers.map(crate::de::Fields::strs),
            self.position,
        )
    }

    /// The field-ends buffer's address, for buffer-reuse tests.
    #[cfg(all(test, feature = "std"))]
    pub(crate) fn ends_ptr(&self) -> *const usize {
        self.ends.as_ptr()
    }

    #[cfg(feature = "serde")]
    pub(crate) fn ends(&self) -> &[usize] {
        &self.ends
    }
}

impl fmt::Debug for StringRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StringRecord(")?;
        f.debug_list().entries(self.iter()).finish()?;
        f.write_str(")")
    }
}

impl PartialEq for StringRecord {
    fn eq(&self, other: &StringRecord) -> bool {
        self.data == other.data && self.ends == other.ends
    }
}

impl Eq for StringRecord {}

impl Hash for StringRecord {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
        self.ends.hash(state);
    }
}

impl<T: AsRef<str>> PartialEq<[T]> for StringRecord {
    fn eq(&self, other: &[T]) -> bool {
        self.len() == other.len() && self.iter().zip(other).all(|(a, b)| a == b.as_ref())
    }
}

impl<T: AsRef<str>, const N: usize> PartialEq<[T; N]> for StringRecord {
    fn eq(&self, other: &[T; N]) -> bool {
        *self == other[..]
    }
}

impl<T: AsRef<str>> PartialEq<Vec<T>> for StringRecord {
    fn eq(&self, other: &Vec<T>) -> bool {
        *self == other[..]
    }
}

impl<T: AsRef<str>> From<Vec<T>> for StringRecord {
    fn from(fields: Vec<T>) -> StringRecord {
        fields.iter().collect()
    }
}

impl<T: AsRef<str>> From<&[T]> for StringRecord {
    fn from(fields: &[T]) -> StringRecord {
        fields.iter().collect()
    }
}

impl TryFrom<ByteRecord> for StringRecord {
    type Error = Error;
    fn try_from(r: ByteRecord) -> Result<StringRecord> {
        StringRecord::from_byte_record(r)
    }
}

impl<T: AsRef<str>> FromIterator<T> for StringRecord {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> StringRecord {
        let mut r = StringRecord::new();
        r.extend(iter);
        r
    }
}

impl<T: AsRef<str>> Extend<T> for StringRecord {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for f in iter {
            self.push_field(f.as_ref());
        }
    }
}

impl<'a> IntoIterator for &'a StringRecord {
    type Item = &'a str;
    type IntoIter = StringRecordIter<'a>;
    fn into_iter(self) -> StringRecordIter<'a> {
        self.iter()
    }
}

/// An iterator over the fields of a [`StringRecord`].
#[derive(Debug, Clone)]
pub struct StringRecordIter<'a> {
    data: &'a str,
    ends: &'a [usize],
    front: usize,
    back: usize,
}

impl<'a> StringRecordIter<'a> {
    fn field(&self, i: usize) -> &'a str {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        self.data.get(start..self.ends[i]).unwrap_or("")
    }
}

impl<'a> Iterator for StringRecordIter<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        if self.front == self.back {
            return None;
        }
        let f = self.field(self.front);
        self.front += 1;
        Some(f)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }
}

impl DoubleEndedIterator for StringRecordIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(self.field(self.back))
    }
}

impl ExactSizeIterator for StringRecordIter<'_> {}
impl core::iter::FusedIterator for StringRecordIter<'_> {}

/// A byte record converted to a [`StringRecord`] in bounded steps (each
/// field checked to be UTF-8 on its own, as
/// [`StringRecord::from_byte_record`] does), so an async reader can spread
/// the work over polls; the state lives in the reader.
#[derive(Debug, Clone)]
pub(crate) struct TextBuild {
    text: String,
    ends: Vec<usize>,
    /// The field being converted.
    field: usize,
    /// Bytes of that field converted so far.
    at: usize,
    position: Option<Position>,
}

impl TextBuild {
    /// Converts about `budget` more bytes of `src` (the record this build
    /// was started for). `Ok(true)` when the record is converted.
    pub(crate) fn step(&mut self, src: &ByteRecord, budget: usize) -> Result<bool> {
        // At least 5: one unit for the field, and 4 bytes (a whole
        // character), so every step makes progress.
        let mut left = budget.max(5);
        while self.field < src.ends.len() {
            // Each field costs at least one unit, so a record of many empty
            // fields is converted in steps too.
            if left == 0 {
                return Ok(false);
            }
            left -= 1;
            let start = if self.field == 0 {
                0
            } else {
                src.ends[self.field - 1]
            };
            let field = &src.data[start..src.ends[self.field]];
            while self.at < field.len() {
                if left == 0 {
                    return Ok(false);
                }
                let end = field.len().min(self.at + left);
                let chunk = &field[self.at..end];
                let n = match core::str::from_utf8(chunk) {
                    Ok(s) => {
                        self.text.push_str(s);
                        chunk.len()
                    }
                    // A character cut by the chunk's end: take the whole
                    // characters, the rest next time (a step reaching a field
                    // has at least 4 bytes of budget, so it always progresses).
                    Err(e) if e.error_len().is_none() && end < field.len() => {
                        let n = e.valid_up_to();
                        if n == 0 {
                            return Ok(false);
                        }
                        self.text
                            .push_str(core::str::from_utf8(&chunk[..n]).unwrap_or(""));
                        n
                    }
                    Err(_) => return Err(self.invalid(src)),
                };
                self.at += n;
                left = left.saturating_sub(n);
            }
            self.ends.push(self.text.len());
            self.field += 1;
            self.at = 0;
        }
        Ok(true)
    }

    fn invalid(&self, src: &ByteRecord) -> Error {
        let at = match src.invalid_at {
            Some(at) => at,
            None => {
                let mut at = self.position.unwrap_or_default();
                at.field = self.field as u64;
                at
            }
        };
        Error::at(ErrorKind::InvalidUtf8, at)
    }

    /// The converted record.
    pub(crate) fn finish(self) -> StringRecord {
        StringRecord {
            data: self.text,
            ends: self.ends,
            position: self.position,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)] // test code

    use proptest::prelude::*;

    use super::{ByteRecord, StringRecord};

    proptest! {
        /// Converting in steps of any size gives what the one-go
        /// conversion gives, error included.
        #[test]
        fn stepped_matches_whole(
            fields in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..12), 0..6),
            text in prop::collection::vec("[aé😀,]{0,6}", 0..6),
            budget in 0usize..12,
        ) {
            for r in [
                fields.iter().collect::<ByteRecord>(),
                text.iter().map(|s| s.as_bytes()).collect::<ByteRecord>(),
            ] {
                let whole = StringRecord::from_byte_record(r.clone());
                let mut b = StringRecord::build(&r);
                let mut steps = 0;
                let stepped = loop {
                    steps += 1;
                    prop_assert!(steps < 10_000);
                    match b.step(&r, budget) {
                        Ok(true) => break Ok(b.finish()),
                        Ok(false) => {}
                        Err(e) => break Err(e),
                    }
                };
                match (whole, stepped) {
                    (Ok(a), Ok(b)) => prop_assert_eq!(a, b),
                    (Err(a), Err(b)) => prop_assert_eq!(a.kind(), b.kind()),
                    (a, b) => prop_assert!(false, "{:?} vs {:?}", a, b),
                }
            }
        }
    }
}
