//! The streaming writer.

use alloc::vec::Vec;

use crate::error::{Error, Result};
use crate::record::{ByteRecord, StringRecord};
use crate::write::{WriteOptions, WriterCore};

/// The buffered output is sent on once it reaches this length, and a field
/// is encoded in pieces of about this size.
pub(crate) const FLUSH_LEN: usize = 8 << 10;

mod sealed {
    pub trait Sealed {}
}

/// Where a [`Writer`] writes: any `std::io::Write` (with `std`), or a
/// `Vec<u8>` (without `std`). This trait is sealed.
pub trait Output: sealed::Sealed {
    /// Writes some of `bytes`, returning how many were accepted (an error
    /// means none of them was).
    fn write_some(&mut self, bytes: &[u8]) -> Result<usize>;
    /// Flushes the output.
    fn flush_output(&mut self) -> Result<()>;
}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> sealed::Sealed for W {}

#[cfg(feature = "std")]
impl<W: std::io::Write + ?Sized> Output for W {
    fn write_some(&mut self, bytes: &[u8]) -> Result<usize> {
        loop {
            match self.write(bytes) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
                Ok(n) => return Ok(n),
            }
        }
    }
    fn flush_output(&mut self) -> Result<()> {
        Ok(self.flush()?)
    }
}

#[cfg(not(feature = "std"))]
impl sealed::Sealed for Vec<u8> {}

#[cfg(not(feature = "std"))]
impl Output for Vec<u8> {
    fn write_some(&mut self, bytes: &[u8]) -> Result<usize> {
        self.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush_output(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A streaming CSV writer over an [`Output`] (any `std::io::Write`).
///
/// Fields are written one at a time ([`write_field`](Self::write_field) and
/// [`end_record`](Self::end_record)), as whole records
/// ([`write_record`](Self::write_record)), or (with `serde`) serialized from
/// structs (`serialize`). Each field is checked (control characters,
/// quoting, field counts, [`WriteOptions::max_record_len`] and
/// [`WriteOptions::max_fields`]) before anything of it is written, then
/// encoded in pieces into an 8 KiB buffer that is sent on whenever it
/// fills, on [`flush`](Self::flush), on [`into_inner`](Self::into_inner)
/// and (errors ignored) on drop.
///
/// Errors:
///
/// * A data error (a refused character, a wrong field count, a limit) is
///   sticky: the call fails without writing the field, and every later
///   call, `flush` included, fails with the same error, so a writer never
///   reports success for output its reader would refuse.
/// * An I/O error from the output loses nothing. If it happens while a
///   call delivers output left by an earlier error, before accepting
///   anything, the call did nothing (retry it). Otherwise the call's field
///   or record was accepted whole into the buffer (a field or record being
///   written is finished there first) and only its delivery failed:
///   [`flush`](Self::flush) retries, and returns `Ok` only once every byte
///   was accepted, like `std::io::BufWriter`. [`bytes_written`](Self::bytes_written)
///   tells the two apart.
///
/// Time O(output). Memory, with `L` = [`WriteOptions::max_record_len`]
/// and `N` the number of fields of a serialized header (at most
/// `min(max_fields, L)`: each field takes a byte of the record): **at most
/// 8 KiB + 6 × `L` + 24 × `N` bytes of content**, each buffer holding at
/// most twice its content in capacity. That covers every buffer that can
/// be live at once, for this writer, `AsyncWriter` and the document
/// `Serializer` (with `serde`):
///
/// * the output buffer: 8 KiB of earlier output (every accepting call
///   first delivers what an earlier error left), one accepted record (`L`)
///   and, for the first serialized struct or map, its header (`L`);
/// * the header names kept to check later records (`L` + 8 × `N`: the
///   text and one offset per name), and the names of the record being
///   serialized, gathered to compare (`L` + 8 × `N`);
/// * a document that is one struct or map: its fields, gathered before
///   they are written (`L` + 8 × `N`);
/// * a field formatted with `Display` (`collect_str`, numbers) while it is
///   checked and copied into the record (`L`).
///
/// ```
/// use utilify_csv::Writer;
///
/// let mut w = Writer::from_writer(Vec::new());
/// w.write_record(["name", "note"])?;
/// w.write_record(["Ada", "says \"hi\""])?;
/// w.write_field("Grace")?;
/// w.write_field("")?;
/// w.end_record()?;
/// let out = w.into_inner()?;
/// assert_eq!(out, b"name,note\r\nAda,\"says \"\"hi\"\"\"\r\nGrace,\r\n");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug)]
pub struct Writer<W: Output> {
    pub(crate) core: WriterCore,
    pub(crate) buf: Vec<u8>,
    /// Bytes of `buf` the output already accepted.
    sent: usize,
    out: Option<W>,
}

impl<W: Output> Writer<W> {
    /// A writer with `opts` (checked with [`WriteOptions::validate`]).
    pub fn new(out: W, opts: &WriteOptions) -> Result<Writer<W>> {
        opts.validate()?;
        Ok(Writer::unchecked(out, *opts))
    }

    /// A writer with the default options ([`WriteOptions::RFC4180`]).
    pub fn from_writer(out: W) -> Writer<W> {
        Writer::unchecked(out, WriteOptions::RFC4180)
    }

    fn unchecked(out: W, opts: WriteOptions) -> Writer<W> {
        Writer {
            core: WriterCore::new(opts),
            buf: Vec::new(),
            sent: 0,
            out: Some(out),
        }
    }

    /// Before a call accepts anything: delivers what an earlier I/O error
    /// left, or a full buffer. An error here means the call did nothing,
    /// so the buffer never holds more than 8 KiB plus one record.
    pub(crate) fn drain(&mut self) -> Result<()> {
        // The stored data error first: a poisoned writer accepts nothing,
        // whatever the output's state.
        self.core.check()?;
        if self.sent > 0 || self.buf.len() >= FLUSH_LEN {
            self.send()?;
        }
        Ok(())
    }

    /// Sends the buffer on if it is full.
    pub(crate) fn maybe_flush(&mut self) -> Result<()> {
        if self.buf.len() >= FLUSH_LEN {
            self.send()?;
        }
        Ok(())
    }

    /// Sends the whole buffer; on error the unsent part stays.
    fn send(&mut self) -> Result<()> {
        let Some(out) = self.out.as_mut() else {
            return Ok(());
        };
        while self.sent < self.buf.len() {
            let end = self.buf.len().min(self.sent + FLUSH_LEN);
            match out.write_some(&self.buf[self.sent..end])? {
                0 => return Err(write_zero()),
                n => self.sent += n.min(self.buf.len() - self.sent),
            }
        }
        self.buf.clear();
        self.sent = 0;
        Ok(())
    }

    /// Encodes the rest of the field begun in the core, sending as the
    /// buffer fills. On an I/O error the rest of the field is encoded into
    /// the buffer before the error is returned, so nothing is lost.
    fn stream_field(&mut self, field: &[u8]) -> Result<()> {
        loop {
            let room = FLUSH_LEN.saturating_sub(self.buf.len()).max(1);
            if self.core.field_part(&mut self.buf, field, room) {
                return self.maybe_flush();
            }
            if let Err(e) = self.send() {
                self.core.field_part(&mut self.buf, field, usize::MAX);
                return Err(e);
            }
        }
    }

    /// Writes one field of the current record. Nothing of it is written if
    /// a check fails (see the error rules above).
    pub fn write_field(&mut self, field: impl AsRef<[u8]>) -> Result<()> {
        self.drain()?;
        let field = field.as_ref();
        self.core.begin_field(&mut self.buf, field)?;
        self.stream_field(field)
    }

    /// Ends the current record. Fewer fields than the first record (without
    /// [`flexible`](WriteOptions::flexible)) is
    /// [`ErrorKind::FieldCount`](crate::ErrorKind::FieldCount), a sticky error.
    pub fn end_record(&mut self) -> Result<()> {
        self.drain()?;
        self.core.end_record(&mut self.buf)?;
        self.maybe_flush()
    }

    /// Writes a whole record (fields as `&str`, `String`, `&[u8]`, …). On a
    /// data error the fields before the failing one stay written and the
    /// error is sticky. On an I/O error once the record was started, the
    /// rest of the record is still accepted into the buffer (and the error
    /// returned), so a retry with [`flush`](Self::flush) delivers it whole.
    pub fn write_record<I, T>(&mut self, record: I) -> Result<()>
    where
        I: IntoIterator<Item = T>,
        T: AsRef<[u8]>,
    {
        // An error here means this call did nothing.
        self.drain()?;
        let mut delivery: Option<Error> = None;
        for f in record {
            let f = f.as_ref();
            self.core.begin_field(&mut self.buf, f)?;
            if delivery.is_some() {
                self.core.field_part(&mut self.buf, f, usize::MAX);
            } else if let Err(e) = self.stream_field(f) {
                delivery = Some(e);
            }
        }
        self.core.end_record(&mut self.buf)?;
        if let Some(e) = delivery {
            return Err(e);
        }
        self.maybe_flush()
    }

    /// Writes a [`ByteRecord`].
    pub fn write_byte_record(&mut self, record: &ByteRecord) -> Result<()> {
        self.write_record(record)
    }

    /// Writes a [`StringRecord`].
    pub fn write_string_record(&mut self, record: &StringRecord) -> Result<()> {
        self.write_record(record)
    }

    /// Serializes `record` as one record (see the
    /// [crate documentation](crate#serde)). With
    /// [`has_headers`](WriteOptions::has_headers), the first struct or map
    /// serialized writes its field names as a header record first, and
    /// every later one must have the same names in the same order.
    ///
    /// The caller's `Serialize` runs synchronously inside this call: the
    /// writer's limits bound what it accepts and emits, not the work that
    /// `Serialize` does.
    ///
    /// ```
    /// use utilify_csv::Writer;
    ///
    /// #[derive(serde::Serialize)]
    /// struct Row<'a> {
    ///     name: &'a str,
    ///     qty: Option<u32>,
    /// }
    /// let mut w = Writer::from_writer(Vec::new());
    /// w.serialize(&Row { name: "Widget", qty: Some(3) })?;
    /// w.serialize(&Row { name: "Gadget", qty: None })?;
    /// assert_eq!(w.into_inner()?, b"name,qty\r\nWidget,3\r\nGadget,\r\n");
    /// # Ok::<(), utilify_csv::Error>(())
    /// ```
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn serialize<T: serde::Serialize + ?Sized>(&mut self, record: &T) -> Result<()> {
        self.drain()?;
        crate::ser::serialize_record(&mut self.core, &mut self.buf, record)?;
        self.maybe_flush()
    }

    /// Sends buffered output on and flushes the output. A sticky data
    /// error is returned again (after the output is flushed).
    pub fn flush(&mut self) -> Result<()> {
        self.send()?;
        if let Some(out) = self.out.as_mut() {
            out.flush_output()?;
        }
        self.core.check()
    }

    /// Bytes written so far (buffered ones included).
    #[must_use]
    pub fn bytes_written(&self) -> u64 {
        self.core.written()
    }

    /// Flushes and returns the output (see [`flush`](Self::flush)). On an
    /// error the writer comes back in the [`IntoInnerError`], with its
    /// unsent output, to retry or inspect (like `std::io::BufWriter`).
    pub fn into_inner(mut self) -> core::result::Result<W, IntoInnerError<Writer<W>>> {
        if let Err(e) = self.flush() {
            return Err(IntoInnerError::new(self, e));
        }
        match self.out.take() {
            Some(out) => Ok(out),
            // `out` is only taken here, and `self` is consumed.
            None => {
                let e = Error::invalid_options("the writer has no output");
                Err(IntoInnerError::new(self, e))
            }
        }
    }
}

/// The error of an `into_inner` that could not flush, with the writer
/// (and its unsent output) given back.
pub struct IntoInnerError<W> {
    /// Boxed, so the error stays two pointers wide.
    writer: alloc::boxed::Box<W>,
    error: Error,
}

impl<W> IntoInnerError<W> {
    pub(crate) fn new(writer: W, error: Error) -> Self {
        IntoInnerError {
            writer: alloc::boxed::Box::new(writer),
            error,
        }
    }

    /// Why the flush failed.
    #[must_use]
    pub fn error(&self) -> &Error {
        &self.error
    }

    /// The writer, to retry (`flush`, then `into_inner` again).
    pub fn into_writer(self) -> W {
        *self.writer
    }

    /// The error, dropping the writer.
    pub fn into_error(self) -> Error {
        self.error
    }

    /// The error and the writer.
    pub fn into_parts(self) -> (Error, W) {
        (self.error, *self.writer)
    }
}

impl<W> core::fmt::Debug for IntoInnerError<W> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("IntoInnerError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl<W> core::fmt::Display for IntoInnerError<W> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.error, f)
    }
}

impl<W> core::error::Error for IntoInnerError<W> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl<W> From<IntoInnerError<W>> for Error {
    fn from(e: IntoInnerError<W>) -> Error {
        e.error
    }
}

/// The output accepted nothing.
fn write_zero() -> Error {
    #[cfg(feature = "std")]
    {
        Error::from(std::io::Error::from(std::io::ErrorKind::WriteZero))
    }
    #[cfg(not(feature = "std"))]
    {
        Error::new(crate::error::ErrorKind::Fmt)
    }
}

impl<W: Output> Drop for Writer<W> {
    fn drop(&mut self) {
        let _ = self.send();
        if let Some(out) = self.out.as_mut() {
            let _ = out.flush_output();
        }
    }
}
