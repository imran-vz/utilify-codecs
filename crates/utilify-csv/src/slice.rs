//! The reader over an input held in memory, and the header handling every
//! reader shares.

use crate::engine::Core;
use crate::error::{Position, Result};
use crate::read::ReadOptions;
use crate::record::{ByteRecord, StringRecord};

/// The header record of a reader: read on first need, kept as bytes and,
/// on request, as text.
#[derive(Debug, Clone)]
pub(crate) struct Headers {
    wanted: bool,
    read: bool,
    bytes: Option<ByteRecord>,
    text: Option<StringRecord>,
    /// Why the header is not text (cached: text reads fail with it).
    text_error: Option<crate::Error>,
    /// The header's conversion to text, in progress.
    building: Option<crate::record::TextBuild>,
}

impl Headers {
    pub(crate) fn new(opts: &ReadOptions) -> Headers {
        Headers {
            wanted: opts.has_headers,
            read: false,
            bytes: None,
            text: None,
            text_error: None,
            building: None,
        }
    }

    /// Whether the header still has to be read before the next record.
    pub(crate) fn pending(&self) -> bool {
        self.wanted && !self.read
    }

    /// Stores the header just read (`None`: the input had no records).
    pub(crate) fn set(&mut self, header: Option<ByteRecord>) {
        self.read = true;
        self.bytes = header;
    }

    pub(crate) fn bytes(&self) -> Option<&ByteRecord> {
        self.bytes.as_ref()
    }

    /// The header as text, converted on first use (O(header)); a header
    /// that is not text gives the same error every time.
    pub(crate) fn text(&mut self) -> Result<Option<&StringRecord>> {
        self.text_step(usize::MAX)?;
        Ok(self.text.as_ref())
    }

    /// Converts about `budget` more bytes of the header to text; `Ok(true)`
    /// once the conversion is over (or there is no header). The progress
    /// is kept here, so an async reader can spread it over polls.
    pub(crate) fn text_step(&mut self, budget: usize) -> Result<bool> {
        if let Some(e) = &self.text_error {
            return Err(e.clone());
        }
        if self.text.is_some() {
            return Ok(true);
        }
        let Some(bytes) = &self.bytes else {
            return Ok(true);
        };
        let build = self
            .building
            .get_or_insert_with(|| StringRecord::build(bytes));
        match build.step(bytes, budget) {
            Ok(false) => Ok(false),
            Ok(true) => {
                if let Some(b) = self.building.take() {
                    self.text = Some(b.finish());
                }
                Ok(true)
            }
            Err(e) => {
                self.building = None;
                self.text_error = Some(e.clone());
                Err(e)
            }
        }
    }

    /// Whether the header is known not to be text (text reads cannot go
    /// on).
    pub(crate) fn text_failed(&self) -> bool {
        self.text_error.is_some()
    }

    /// The text header, if it was already converted or is ASCII-checked
    /// now; `None` without a header.
    #[cfg(feature = "serde")]
    pub(crate) fn text_ref(&self) -> Option<&StringRecord> {
        self.text.as_ref()
    }
}

/// A reader over CSV held in memory (`&'a [u8]` or `&'a str`), with the
/// same records and errors as `Reader` and no input
/// buffer. Deserializing with it borrows: a string or bytes field of the
/// target type may be `&'a str` / `&'a [u8]` whenever the field's text is
/// one run of the input (not a quoted field with doubled quotes).
///
/// Cost: time O(n + d log d). Memory, with `L` =
/// [`max_record_len`](ReadOptions::max_record_len): the record being read
/// (`L` bytes, 8 bytes per field, and 16 more per field for the borrowing
/// spans), the header as bytes and, once asked for as text, as text (with
/// its spans), and for a text read the caller's reused record (`L` + 8
/// bytes per field); each buffer keeps its largest size, with up to twice
/// that in capacity.
///
/// ```
/// use utilify_csv::{ReadOptions, SliceReader, StringRecord};
///
/// let mut r = SliceReader::from_str("name,qty\r\nWidget,3\r\n", &ReadOptions::RFC4180)?;
/// assert_eq!(r.headers()?.unwrap(), &["name", "qty"]);
/// let mut rec = StringRecord::new();
/// assert!(r.read_record(&mut rec)?);
/// assert_eq!(rec, ["Widget", "3"]);
/// assert!(!r.read_record(&mut rec)?);
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct SliceReader<'a> {
    input: &'a [u8],
    pos: usize,
    core: Core,
    headers: Headers,
    done: bool,
    /// A data error that ends reading, returned by every later read.
    failed: Option<crate::Error>,
    /// Where each header field starts in the input, if contiguous.
    #[cfg(feature = "serde")]
    header_spans: alloc::vec::Vec<Option<u64>>,
    #[cfg(feature = "serde")]
    scratch: ByteRecord,
}

impl<'a> SliceReader<'a> {
    /// A reader over `input` with `opts` (checked with
    /// [`ReadOptions::validate`]).
    pub fn new(input: &'a [u8], opts: &ReadOptions) -> Result<SliceReader<'a>> {
        opts.validate()?;
        let mut core = Core::new(opts);
        core.track_spans();
        Ok(SliceReader {
            input,
            pos: 0,
            core,
            headers: Headers::new(opts),
            done: false,
            failed: None,
            #[cfg(feature = "serde")]
            header_spans: alloc::vec::Vec::new(),
            #[cfg(feature = "serde")]
            scratch: ByteRecord::new(),
        })
    }

    /// A reader over text.
    #[allow(clippy::should_implement_trait)] // a constructor with options, not `FromStr`
    pub fn from_str(input: &'a str, opts: &ReadOptions) -> Result<SliceReader<'a>> {
        SliceReader::new(input.as_bytes(), opts)
    }

    /// The next record, header handling aside; `strict` checks UTF-8.
    fn next_raw(&mut self, rec: &mut ByteRecord, strict: bool) -> Result<bool> {
        rec.clear();
        self.core.spans.clear();
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.done {
            return Ok(false);
        }
        self.core.strict_utf8 = strict;
        let rest = self.input.get(self.pos..).unwrap_or(&[]);
        let fed = self.core.feed(rest, rec);
        self.pos += fed.used;
        match fed.result {
            Ok(true) => Ok(true),
            Ok(false) => {
                self.done = true;
                let r = self.core.finish(rec);
                if let Err(e) = &r {
                    if !e.is_recoverable() {
                        self.failed = Some(e.clone());
                    }
                }
                r
            }
            Err(e) => {
                if !e.is_recoverable() {
                    self.done = true;
                    self.failed = Some(e.clone());
                }
                Err(e)
            }
        }
    }

    fn ensure_headers(&mut self) -> Result<()> {
        if self.headers.pending() {
            let mut h = ByteRecord::new();
            let got = self.next_raw(&mut h, false)?;
            self.headers.set(None);
            if got {
                self.headers.set(Some(h));
                #[cfg(feature = "serde")]
                self.header_spans.clone_from(&self.core.spans);
            }
        }
        Ok(())
    }

    /// The header record as text, read first if needed; `None` when
    /// [`has_headers`](ReadOptions::has_headers) is off or the input is
    /// empty. A header that is not UTF-8 is [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8)
    /// (see [`byte_headers`](Self::byte_headers)).
    pub fn headers(&mut self) -> Result<Option<&StringRecord>> {
        self.ensure_headers()?;
        self.headers.text()
    }

    /// The header record as bytes, read first if needed.
    pub fn byte_headers(&mut self) -> Result<Option<&ByteRecord>> {
        self.ensure_headers()?;
        Ok(self.headers.bytes())
    }

    /// Reads the next record into `rec`; `Ok(false)` at the end of the
    /// input. Invalid UTF-8 is [`ErrorKind::InvalidUtf8`](crate::ErrorKind::InvalidUtf8)
    /// at its position. [`ErrorKind::FieldCount`](crate::ErrorKind::FieldCount)
    /// concerns one record (the next read goes on); any other error is
    /// sticky: every later read returns it again. A header that is not
    /// UTF-8 is an error here too.
    pub fn read_record(&mut self, rec: &mut StringRecord) -> Result<bool> {
        self.ensure_headers()?;
        self.headers.text()?;
        let mut bytes = rec.take_bytes();
        let r = self.next_raw(&mut bytes, true);
        rec.restore(bytes);
        r
    }

    /// Reads the next record into `rec` as bytes (invalid UTF-8 is data).
    pub fn read_byte_record(&mut self, rec: &mut ByteRecord) -> Result<bool> {
        self.ensure_headers()?;
        self.next_raw(rec, false)
    }

    /// The position of the next byte to be read.
    #[must_use]
    pub fn position(&self) -> Position {
        self.core.position()
    }

    /// Whether the end of the input (or an error that ends reading) was
    /// reached.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The records as text.
    pub fn records(&mut self) -> SliceRecords<'_, 'a> {
        SliceRecords {
            reader: self,
            stopped: false,
        }
    }

    /// The records as bytes.
    pub fn byte_records(&mut self) -> SliceByteRecords<'_, 'a> {
        SliceByteRecords {
            reader: self,
            stopped: false,
        }
    }

    /// The records deserialized into `T`, by header name or position (see
    /// the [crate documentation](crate#serde)); `T` may borrow from the
    /// input. A record that fails to deserialize gives an error and the
    /// iteration goes on; a read error ends it.
    ///
    /// ```
    /// use utilify_csv::{ReadOptions, SliceReader};
    ///
    /// #[derive(serde::Deserialize)]
    /// struct Row<'a> {
    ///     name: &'a str,
    ///     qty: u32,
    /// }
    /// let text = "name,qty\r\nWidget,3\r\n\"Gadget, XL\",4\r\n";
    /// let mut r = SliceReader::from_str(text, &ReadOptions::RFC4180)?;
    /// let rows: Vec<Row> = r.deserialize().collect::<Result<_, _>>()?;
    /// assert_eq!(rows[0].name, "Widget");
    /// assert_eq!(rows[1].qty, 4);
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize<T: serde::Deserialize<'a>>(&mut self) -> SliceDeserializeIter<'_, 'a, T> {
        SliceDeserializeIter {
            reader: self,
            failed: false,
            _t: core::marker::PhantomData,
        }
    }

    /// Reads and deserializes the next record; `Ok(None)` at the end.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize_next<T: serde::Deserialize<'a>>(&mut self) -> Result<Option<T>> {
        self.deserialize_seed(core::marker::PhantomData::<T>)
    }

    #[cfg(feature = "serde")]
    pub(crate) fn deserialize_seed<S: serde::de::DeserializeSeed<'a>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>> {
        self.ensure_headers()?;
        // Header names must be text, records or not (as for every reader).
        self.headers.text()?;
        let mut rec = core::mem::take(&mut self.scratch);
        let got = self.next_raw(&mut rec, false);
        let r = match got {
            Ok(true) => {
                let fields = crate::de::Fields::slice(&rec, &self.core.spans, self.input);
                let headers = self
                    .headers
                    .text_ref()
                    .map(|h| crate::de::Fields::slice_text(h, &self.header_spans, self.input));
                crate::de::deserialize_record_seed(seed, fields, headers, rec.position).map(Some)
            }
            Ok(false) => Ok(None),
            Err(e) => Err(e),
        };
        self.scratch = rec;
        r
    }
}

/// The records of a [`SliceReader`] as [`StringRecord`]s.
#[derive(Debug)]
pub struct SliceRecords<'r, 'a> {
    reader: &'r mut SliceReader<'a>,
    stopped: bool,
}

impl Iterator for SliceRecords<'_, '_> {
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
                // Sticky errors, and a header that is not text, are
                // reported once.
                self.stopped = self.reader.is_done() || self.reader.headers.text_failed();
                Some(Err(e))
            }
        }
    }
}

/// The records of a [`SliceReader`] as [`ByteRecord`]s.
#[derive(Debug)]
pub struct SliceByteRecords<'r, 'a> {
    reader: &'r mut SliceReader<'a>,
    stopped: bool,
}

impl Iterator for SliceByteRecords<'_, '_> {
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
                self.stopped = self.reader.is_done();
                Some(Err(e))
            }
        }
    }
}

/// The records of a [`SliceReader`] deserialized into `T`.
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub struct SliceDeserializeIter<'r, 'a, T> {
    reader: &'r mut SliceReader<'a>,
    failed: bool,
    _t: core::marker::PhantomData<fn() -> T>,
}

#[cfg(feature = "serde")]
impl<T> core::fmt::Debug for SliceDeserializeIter<'_, '_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SliceDeserializeIter")
            .field("reader", &self.reader)
            .finish()
    }
}

#[cfg(feature = "serde")]
impl<'a, T: serde::Deserialize<'a>> Iterator for SliceDeserializeIter<'_, 'a, T> {
    type Item = Result<T>;
    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        match self.reader.deserialize_next() {
            Ok(Some(v)) => Some(Ok(v)),
            Ok(None) => None,
            Err(e) => {
                // Read errors end the iteration (but a field-count error
                // concerns one record), and so does a header that is not
                // text; deserialization errors do not.
                if self.reader.is_done() || self.reader.headers.text_failed() {
                    self.failed = true;
                }
                Some(Err(e))
            }
        }
    }
}
