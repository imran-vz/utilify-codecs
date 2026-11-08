//! The streaming reader over `std::io::Read`.

use std::io;

use alloc::boxed::Box;

use crate::engine::Core;
use crate::error::{Error, Position, Result};
use crate::read::ReadOptions;
use crate::record::{ByteRecord, StringRecord};
use crate::slice::Headers;

/// The size of the readers' input buffer.
pub(crate) const BUFFER_LEN: usize = 8 << 10;

/// The input side shared by the sync and async readers: the state machine,
/// an input buffer, the header, the record being read, and a sticky data
/// error.
///
/// The record being read lives here, not in the caller's record or a
/// future's locals, so an I/O error (`WouldBlock` included) or a cancelled
/// async read loses nothing: the next read carries on where this one
/// stopped.
#[derive(Debug)]
pub(crate) struct Buffered {
    pub(crate) core: Core,
    pub(crate) buf: Box<[u8]>,
    pub(crate) pos: usize,
    pub(crate) len: usize,
    pub(crate) eof: bool,
    /// The end of the input was reached and the last record delivered.
    finished: bool,
    /// A data error after which no record can be read; returned again by
    /// every later read.
    failed: Option<Error>,
    pub(crate) headers: Headers,
    /// The record being read.
    partial: ByteRecord,
    in_progress: bool,
    /// The record just read, being converted to text.
    converting: Option<crate::record::TextBuild>,
}

/// What the buffered reader needs next.
pub(crate) enum Step {
    /// More input: fill `buf` and call [`Buffered::filled`].
    Fill,
    /// The read is over: a record (in the partial record), the end, or an
    /// error.
    Done(Result<bool>),
}

impl Buffered {
    pub(crate) fn new(opts: &ReadOptions) -> Result<Buffered> {
        opts.validate()?;
        Ok(Buffered::unchecked(opts))
    }

    /// The default options, which need no validation.
    pub(crate) fn rfc4180() -> Buffered {
        Buffered::unchecked(&ReadOptions::RFC4180)
    }

    fn unchecked(opts: &ReadOptions) -> Buffered {
        Buffered {
            core: Core::new(opts),
            buf: alloc::vec![0; BUFFER_LEN].into_boxed_slice(),
            pos: 0,
            len: 0,
            eof: false,
            finished: false,
            failed: None,
            headers: Headers::new(opts),
            partial: ByteRecord::new(),
            in_progress: false,
            converting: None,
        }
    }

    /// Starts reading a record, unless one is already being read (after an
    /// I/O error or a cancelled read), which then continues.
    pub(crate) fn begin(&mut self, strict: bool) {
        if !self.in_progress {
            self.partial.clear();
            self.core.strict_utf8 = strict;
            self.in_progress = true;
        }
    }

    /// Consumes buffered input; `Fill` when it runs out.
    pub(crate) fn step(&mut self) -> Step {
        loop {
            if let Some(e) = &self.failed {
                self.in_progress = false;
                return Step::Done(Err(e.clone()));
            }
            if self.finished {
                self.in_progress = false;
                return Step::Done(Ok(false));
            }
            if self.pos == self.len {
                if !self.eof {
                    return Step::Fill;
                }
                self.finished = true;
                let r = self.core.finish(&mut self.partial);
                return Step::Done(self.end(r));
            }
            let fed = self
                .core
                .feed(&self.buf[self.pos..self.len], &mut self.partial);
            self.pos += fed.used;
            match fed.result {
                Ok(false) => {}
                r => return Step::Done(self.end(r)),
            }
        }
    }

    fn end(&mut self, r: Result<bool>) -> Result<bool> {
        self.in_progress = false;
        if let Err(e) = &r {
            if !e.is_recoverable() {
                self.failed = Some(e.clone());
            }
        }
        r
    }

    /// Records the result of filling the buffer. An I/O error is returned
    /// and nothing is lost: the next read retries.
    pub(crate) fn filled(&mut self, result: io::Result<usize>) -> Result<()> {
        match result {
            Ok(0) => {
                self.eof = true;
                Ok(())
            }
            Ok(n) => {
                self.pos = 0;
                self.len = n.min(self.buf.len());
                Ok(())
            }
            Err(e) => Err(Error::from(e).with_position(self.core.position())),
        }
    }

    /// Moves the record just read into `rec` (whose buffers are reused).
    pub(crate) fn take(&mut self, rec: &mut ByteRecord) {
        core::mem::swap(rec, &mut self.partial);
        self.partial.clear();
    }

    /// Whether a record read for text is being converted.
    pub(crate) fn converting(&self) -> bool {
        self.converting.is_some()
    }

    /// Starts converting the record just read to text, into `rec`'s
    /// buffers (which the conversion holds until it is done).
    pub(crate) fn start_text(&mut self, rec: &mut StringRecord) {
        self.converting = Some(StringRecord::build_into(&self.partial, rec));
    }

    /// Converts about `budget` more bytes of the record just read to text
    /// (each field checked); `Ok(true)` when done. A field that is not
    /// UTF-8 is a sticky error, like a framing error.
    pub(crate) fn text_step(&mut self, budget: usize) -> Result<bool> {
        let Some(build) = self.converting.as_mut() else {
            return Ok(true);
        };
        match build.step(&self.partial, budget) {
            Ok(done) => Ok(done),
            Err(e) => {
                self.converting = None;
                self.partial.clear();
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    /// Abandons a conversion (the record is wanted as bytes after all).
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    pub(crate) fn drop_text(&mut self) {
        self.converting = None;
    }

    /// Moves the converted record into `rec`.
    pub(crate) fn finish_text(&mut self, rec: &mut StringRecord) {
        if let Some(build) = self.converting.take() {
            *rec = build.finish();
        }
        self.partial.clear();
    }

    /// The record just read, borrowed.
    #[cfg(feature = "serde")]
    pub(crate) fn record(&self) -> &ByteRecord {
        &self.partial
    }

    /// Whether reading is over (the end of the input, or a data error).
    pub(crate) fn is_done(&self) -> bool {
        self.finished || self.failed.is_some()
    }
}

/// A streaming CSV reader over any `std::io::Read`.
///
/// It reads through an 8 KiB buffer and holds one record at a time, so its
/// memory is bounded by [`ReadOptions::max_record_len`] whatever the input
/// length. Records are read into caller-owned [`StringRecord`]s or
/// [`ByteRecord`]s (reused without allocating once grown), or through the
/// iterators [`records`](Self::records), [`byte_records`](Self::byte_records)
/// and (with `serde`) `deserialize`.
///
/// With [`Terminator::Any`](crate::Terminator::Any) (or a terminator set
/// holding CR and LF), a record ending in a
/// lone CR is returned once the next byte arrives or the input ends (the
/// reader waits to see whether an LF follows): on a live stream it waits
/// for more input. Use [`Terminator::CrLf`](crate::Terminator::CrLf) or a
/// custom terminator when that latency matters.
///
/// With [`ReadOptions::has_headers`] (the default) the first record is the
/// header: [`headers`](Self::headers) returns it and the record methods
/// skip it.
///
/// Time O(n + d log d) for `n` bytes and `d` delimiters.
///
/// Memory, with `L` = [`ReadOptions::max_record_len`] and `F` =
/// [`ReadOptions::max_fields`] (each buffer keeps its largest size, and
/// may hold up to twice that in capacity):
///
/// * the 8 KiB input buffer;
/// * the record being read: at most `L` bytes and 8 bytes per field;
/// * for a text read, its text in the caller's record (reused): another
///   `L` bytes and 8 bytes per field;
/// * the header, kept as bytes (`L` + 8 per field) and, once asked for as
///   text, as text too (the same again).
///
/// In all at most 8 KiB + 4 × (`L` + 8 × `F`) bytes of content.
///
/// ```
/// use utilify_csv::{Reader, StringRecord};
///
/// let input = "city,pop\r\nOslo,709037\r\n\"Rio de Janeiro\",6211223\r\n";
/// let mut reader = Reader::from_reader(input.as_bytes());
/// assert_eq!(reader.headers()?.unwrap(), &["city", "pop"]);
/// let mut record = StringRecord::new();
/// let mut total = 0u64;
/// while reader.read_record(&mut record)? {
///     total += record.get(1).unwrap().parse::<u64>().unwrap();
/// }
/// assert_eq!(total, 6_920_260);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug)]
pub struct Reader<R> {
    inner: R,
    state: Buffered,
}

impl<R: io::Read> Reader<R> {
    /// A reader with `opts` (checked with [`ReadOptions::validate`]).
    pub fn new(inner: R, opts: &ReadOptions) -> Result<Reader<R>> {
        Ok(Reader {
            inner,
            state: Buffered::new(opts)?,
        })
    }

    /// A reader with the default options ([`ReadOptions::RFC4180`]).
    pub fn from_reader(inner: R) -> Reader<R> {
        Reader {
            inner,
            state: Buffered::rfc4180(),
        }
    }

    fn next_raw(&mut self, strict: bool) -> Result<bool> {
        self.state.begin(strict);
        loop {
            match self.state.step() {
                Step::Done(r) => return r,
                Step::Fill => {
                    let r = loop {
                        match self.inner.read(&mut self.state.buf) {
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                            other => break other,
                        }
                    };
                    self.state.filled(r)?;
                }
            }
        }
    }

    fn ensure_headers(&mut self) -> Result<()> {
        if self.state.headers.pending() {
            if self.next_raw(false)? {
                let mut h = ByteRecord::new();
                self.state.take(&mut h);
                self.state.headers.set(Some(h));
            } else {
                self.state.headers.set(None);
            }
        }
        Ok(())
    }

    /// The header record as text, read first if needed; `None` when
    /// [`has_headers`](ReadOptions::has_headers) is off or the input is
    /// empty. A header that is not UTF-8 is
    /// [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8) (see
    /// [`byte_headers`](Self::byte_headers)).
    pub fn headers(&mut self) -> Result<Option<&StringRecord>> {
        self.ensure_headers()?;
        self.state.headers.text()
    }

    /// The header record as bytes, read first if needed.
    pub fn byte_headers(&mut self) -> Result<Option<&ByteRecord>> {
        self.ensure_headers()?;
        Ok(self.state.headers.bytes())
    }

    /// Reads the next record into `rec`; `Ok(false)` at the end of the
    /// input. Invalid UTF-8 is [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8)
    /// at its position. Errors:
    ///
    /// * [`ErrorKind::FieldCount`](crate::ErrorKind::FieldCount) concerns
    ///   one record: the next read goes on with the next one.
    /// * Any other error in the data is sticky: every later read returns it
    ///   again.
    /// * An I/O error from the inner reader (`WouldBlock` included) loses
    ///   nothing: the record being read is kept in the reader, and the next
    ///   read retries and carries on.
    pub fn read_record(&mut self, rec: &mut StringRecord) -> Result<bool> {
        self.ensure_headers()?;
        // Text reads need a text header.
        self.state.headers.text()?;
        if !self.state.converting() {
            if !self.next_raw(true)? {
                rec.clear();
                return Ok(false);
            }
            self.state.start_text(rec);
        }
        self.state.text_step(usize::MAX)?;
        self.state.finish_text(rec);
        Ok(true)
    }

    /// Reads the next record into `rec` as bytes (invalid UTF-8 is data).
    pub fn read_byte_record(&mut self, rec: &mut ByteRecord) -> Result<bool> {
        self.ensure_headers()?;
        if self.next_raw(false)? {
            self.state.take(rec);
            Ok(true)
        } else {
            rec.clear();
            Ok(false)
        }
    }

    /// The records as text.
    pub fn records(&mut self) -> StringRecords<'_, R> {
        StringRecords {
            reader: self,
            stopped: false,
        }
    }

    /// The records as bytes.
    pub fn byte_records(&mut self) -> ByteRecords<'_, R> {
        ByteRecords {
            reader: self,
            stopped: false,
        }
    }

    /// The records deserialized into `T` (by header name or position, see
    /// the [crate documentation](crate#serde)). A record that fails to
    /// deserialize gives an error and the iteration goes on; a read error
    /// ends it.
    ///
    /// ```
    /// use utilify_csv::Reader;
    ///
    /// #[derive(serde::Deserialize)]
    /// struct Row {
    ///     city: String,
    ///     pop: u64,
    /// }
    /// let input = "city,pop\r\nOslo,709037\r\n";
    /// let mut reader = Reader::from_reader(input.as_bytes());
    /// for row in reader.deserialize::<Row>() {
    ///     let row = row?;
    ///     assert_eq!((row.city.as_str(), row.pop), ("Oslo", 709_037));
    /// }
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize<T: serde::de::DeserializeOwned>(&mut self) -> DeserializeRecords<'_, R, T> {
        DeserializeRecords {
            reader: self,
            failed: false,
            _t: core::marker::PhantomData,
        }
    }

    /// Reads and deserializes the next record; `Ok(None)` at the end.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize_next<T: serde::de::DeserializeOwned>(&mut self) -> Result<Option<T>> {
        self.deserialize_into(core::marker::PhantomData::<T>)
    }

    #[cfg(feature = "serde")]
    pub(crate) fn deserialize_seed<'de, S: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>> {
        self.deserialize_into(seed)
    }

    #[cfg(feature = "serde")]
    fn deserialize_into<'de, S: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>> {
        self.ensure_headers()?;
        self.state.headers.text()?;
        if !self.next_raw(false)? {
            return Ok(None);
        }
        let state = &mut self.state;
        let headers = state.headers.text_ref();
        let rec = state.record();
        crate::de::deserialize_record_seed(
            seed,
            crate::de::Fields::transient(rec),
            headers.map(crate::de::Fields::transient_strs),
            rec.position,
        )
        .map(Some)
    }

    /// The position of the next byte to be read.
    #[must_use]
    pub fn position(&self) -> Position {
        self.state.core.position()
    }

    /// Whether the end of the input (or an error that ends reading) was
    /// reached.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.state.is_done()
    }

    /// The underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The underlying reader. Reading from it directly skips input.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The underlying reader; buffered input not yet parsed is lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

/// The records of a [`Reader`] as [`StringRecord`]s.
#[derive(Debug)]
pub struct StringRecords<'r, R> {
    reader: &'r mut Reader<R>,
    stopped: bool,
}

impl<R: io::Read> Iterator for StringRecords<'_, R> {
    type Item = Result<StringRecord>;
    fn next(&mut self) -> Option<Result<StringRecord>> {
        if self.stopped {
            return None;
        }
        let mut rec = StringRecord::new();
        match self.reader.read_record(&mut rec) {
            Ok(true) => Some(Ok(rec)),
            Ok(false) => None,
            Err(e) => {
                // A sticky error, or a header that is not text, is reported
                // once.
                self.stopped = self.reader.is_done() || self.reader.state.headers.text_failed();
                Some(Err(e))
            }
        }
    }
}

/// The records of a [`Reader`] as [`ByteRecord`]s.
#[derive(Debug)]
pub struct ByteRecords<'r, R> {
    reader: &'r mut Reader<R>,
    stopped: bool,
}

impl<R: io::Read> Iterator for ByteRecords<'_, R> {
    type Item = Result<ByteRecord>;
    fn next(&mut self) -> Option<Result<ByteRecord>> {
        if self.stopped {
            return None;
        }
        let mut rec = ByteRecord::new();
        match self.reader.read_byte_record(&mut rec) {
            Ok(true) => Some(Ok(rec)),
            Ok(false) => None,
            Err(e) => {
                // A sticky error is reported once.
                self.stopped = self.reader.is_done();
                Some(Err(e))
            }
        }
    }
}

/// The records of a [`Reader`] deserialized into `T`.
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub struct DeserializeRecords<'r, R, T> {
    reader: &'r mut Reader<R>,
    failed: bool,
    _t: core::marker::PhantomData<fn() -> T>,
}

#[cfg(feature = "serde")]
impl<R: core::fmt::Debug, T> core::fmt::Debug for DeserializeRecords<'_, R, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeserializeRecords")
            .field("reader", &self.reader)
            .finish()
    }
}

#[cfg(feature = "serde")]
impl<R: io::Read, T: serde::de::DeserializeOwned> Iterator for DeserializeRecords<'_, R, T> {
    type Item = Result<T>;
    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        match self.reader.deserialize_into(core::marker::PhantomData::<T>) {
            Ok(Some(v)) => Some(Ok(v)),
            Ok(None) => None,
            Err(e) => {
                if self.reader.is_done() || self.reader.state.headers.text_failed() {
                    self.failed = true;
                }
                Some(Err(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)] // test code

    use std::vec::Vec;

    use super::Reader;
    use crate::read::ReadOptions;
    use crate::record::{ByteRecord, StringRecord};

    /// Reading text or byte records into one record reuses its buffers
    /// and the reader's own once they have grown: no allocation per
    /// record after warm-up (checked by the buffers' addresses, as the
    /// crate forbids the `unsafe` a counting allocator needs).
    #[test]
    fn records_reuse_buffers() {
        let mut input = Vec::new();
        for _ in 0..1000 {
            input.extend_from_slice(b"alpha,beta,gamma\r\n");
        }
        let opts = ReadOptions::RFC4180.has_headers(false);
        let mut r = Reader::new(&input[..], &opts).unwrap();
        let mut rec = StringRecord::new();
        assert!(r.read_record(&mut rec).unwrap());
        let text = rec.as_str().as_ptr();
        let ends = rec.ends_ptr();
        let partial = r.state.partial.data.as_ptr();
        let mut n = 1;
        while r.read_record(&mut rec).unwrap() {
            assert_eq!(rec, ["alpha", "beta", "gamma"]);
            assert_eq!(
                rec.as_str().as_ptr(),
                text,
                "record {n}: text buffer reallocated"
            );
            assert_eq!(rec.ends_ptr(), ends, "record {n}: field ends reallocated");
            assert_eq!(
                r.state.partial.data.as_ptr(),
                partial,
                "record {n}: reader buffer"
            );
            n += 1;
        }
        assert_eq!(n, 1000);

        let mut r = Reader::new(&input[..], &opts).unwrap();
        let mut rec = ByteRecord::new();
        assert!(r.read_byte_record(&mut rec).unwrap());
        assert!(r.read_byte_record(&mut rec).unwrap());
        let a = rec.data.as_ptr();
        let b = r.state.partial.data.as_ptr();
        while r.read_byte_record(&mut rec).unwrap() {
            // The two buffers swap: each record lands in one of them.
            let p = rec.data.as_ptr();
            assert!(p == a || p == b);
        }
    }
}
