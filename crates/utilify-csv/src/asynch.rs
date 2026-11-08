//! The async reader and writer, written once and instantiated for tokio
//! and futures-io. Each module provides `poll_read_into`, `poll_write_from`,
//! `poll_flush_out` and `poll_close_out` for its traits.
//!
//! Cooperation: every public method charges one unit of a per-poll budget
//! for each inner `poll_read` / `poll_write` call (whatever its result,
//! `Interrupted` and short transfers included) and for each piece of
//! output encoded; when the budget is spent the task is woken and the
//! method returns `Pending`, keeping its progress in the adapter. The
//! budget starts afresh whenever the method returns `Pending`, so it
//! bounds the work of each poll.

use core::future::poll_fn;
use core::task::Poll;

/// Units of work per poll (inner I/O calls and encoded pieces of up to
/// 8 KiB).
pub(crate) const BUDGET: u32 = 32;

/// Bytes converted per budgeted step.
pub(crate) const STEP: usize = 8 << 10;

/// The per-poll work budget.
pub(crate) struct Budget(u32);

impl Budget {
    pub(crate) fn new() -> Budget {
        Budget(BUDGET)
    }

    /// The method is about to return `Pending` on its own: a new poll
    /// starts with a full budget.
    pub(crate) fn reset(&mut self) {
        self.0 = BUDGET;
    }

    /// Charges one unit; when the budget is spent, yields (wakes the task
    /// and returns `Pending` once) and starts afresh.
    pub(crate) async fn charge(&mut self) {
        self.0 = self.0.saturating_sub(1);
        if self.0 == 0 {
            let mut yielded = false;
            poll_fn(|cx| {
                if yielded {
                    Poll::Ready(())
                } else {
                    yielded = true;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            })
            .await;
            self.reset();
        }
    }
}

macro_rules! async_io {
    ($read:path, $write:path, $runtime:literal) => {
        use alloc::vec::Vec;
        use core::future::poll_fn;
        use core::pin::Pin;
        use std::io;

        use crate::asynch::{Budget, STEP};
        use crate::error::{Error, ErrorKind, Position, Result};
        use crate::read::ReadOptions;
        use crate::reader::{Buffered, Step};
        use crate::record::{ByteRecord, StringRecord};
        use crate::write::{WriteOptions, WriterCore};
        use crate::writer::FLUSH_LEN;

        #[doc = concat!("An async CSV reader over ", $runtime, "'s `AsyncRead`, mirroring")]
        /// `Reader` name for name, with the same options, limits, records
        /// and errors.
        ///
        /// It reads through an 8 KiB buffer, holds one record at a time,
        /// spawns no task, and each poll does a bounded amount of work (see
        /// the module documentation). Memory is that of `Reader`: with `L`
        /// = [`ReadOptions::max_record_len`] and `F` =
        /// [`ReadOptions::max_fields`], the input buffer, the record being
        /// read (`L` + 8 bytes per field), its text during a text read (the
        /// same again, in the caller's reused record), and the header as
        /// bytes and as text (twice that): at most 8 KiB + 4 × (`L` + 8 ×
        /// `F`) bytes of content, each buffer with up to twice its size in
        /// capacity.
        ///
        /// **Cancellation:** every method is cancel-safe. The record being
        /// read and all consumed input live in the reader, not in the
        /// future: dropping a `read_record` (or any other) future loses and
        /// duplicates nothing, and the next call carries on with the same
        /// record.
        ///
        /// With [`Terminator::Any`](crate::Terminator::Any) (or a terminator
        /// set holding CR and LF), a record
        /// ending in a lone CR is returned once the next byte arrives or
        /// the input ends (the reader waits to see whether an LF follows):
        /// on a live stream it stays pending until then. Use
        /// [`Terminator::CrLf`](crate::Terminator::CrLf) or a custom
        /// terminator when that latency matters.
        ///
        /// The iterators of the sync reader have no counterpart: loop on
        /// [`read_record`](Self::read_record) or `deserialize_next`.
        #[derive(Debug)]
        pub struct AsyncReader<R> {
            inner: R,
            state: Buffered,
        }

        impl<R: $read + Unpin> AsyncReader<R> {
            /// A reader with `opts` (checked with [`ReadOptions::validate`]).
            pub fn new(inner: R, opts: &ReadOptions) -> Result<Self> {
                Ok(AsyncReader {
                    inner,
                    state: Buffered::new(opts)?,
                })
            }

            /// A reader with the default options ([`ReadOptions::RFC4180`]).
            pub fn from_reader(inner: R) -> Self {
                AsyncReader {
                    inner,
                    state: Buffered::rfc4180(),
                }
            }

            async fn next_raw(&mut self, strict: bool, budget: &mut Budget) -> Result<bool> {
                self.state.begin(strict);
                loop {
                    match self.state.step() {
                        Step::Done(r) => return r,
                        Step::Fill => {
                            budget.charge().await;
                            let inner = &mut self.inner;
                            let buf = &mut self.state.buf[..];
                            let budget_ref = &mut *budget;
                            let r = poll_fn(|cx| {
                                match poll_read_into(Pin::new(&mut *inner), cx, buf) {
                                    Poll::Pending => {
                                        budget_ref.reset();
                                        Poll::Pending
                                    }
                                    ready => ready,
                                }
                            })
                            .await;
                            match r {
                                // Charged on the next turn.
                                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                                other => self.state.filled(other)?,
                            }
                        }
                    }
                }
            }

            async fn ensure_headers(&mut self, budget: &mut Budget) -> Result<()> {
                if self.state.headers.pending() {
                    if self.next_raw(false, budget).await? {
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
            /// [`has_headers`](ReadOptions::has_headers) is off or the input
            /// is empty. Cancel-safe.
            pub async fn headers(&mut self) -> Result<Option<&StringRecord>> {
                let mut budget = Budget::new();
                self.ensure_headers(&mut budget).await?;
                self.header_text(&mut budget).await?;
                self.state.headers.text()
            }

            /// Converts the header to text in budgeted steps.
            async fn header_text(&mut self, budget: &mut Budget) -> Result<()> {
                while !self.state.headers.text_step(STEP)? {
                    budget.charge().await;
                }
                Ok(())
            }

            /// The header record as bytes, read first if needed.
            /// Cancel-safe.
            pub async fn byte_headers(&mut self) -> Result<Option<&ByteRecord>> {
                let mut budget = Budget::new();
                self.ensure_headers(&mut budget).await?;
                Ok(self.state.headers.bytes())
            }

            /// Reads the next record into `rec`; `Ok(false)` at the end. As
            /// `Reader::read_record`: field-count errors concern one record,
            /// other data errors are sticky, I/O errors are retried by the
            /// next call. `rec`'s buffers are reused. Cancel-safe: the record
            /// being read (and, once framed, its conversion to text in
            /// `rec`'s buffers) is kept in the reader, so a dropped future
            /// loses nothing; `rec` is left empty until a later call
            /// completes.
            pub async fn read_record(&mut self, rec: &mut StringRecord) -> Result<bool> {
                let mut budget = Budget::new();
                self.ensure_headers(&mut budget).await?;
                self.header_text(&mut budget).await?;
                if !self.state.converting() {
                    if !self.next_raw(true, &mut budget).await? {
                        rec.clear();
                        return Ok(false);
                    }
                    self.state.start_text(rec);
                }
                // The conversion to text, in budgeted steps kept in the
                // reader.
                while !self.state.text_step(STEP)? {
                    budget.charge().await;
                }
                self.state.finish_text(rec);
                Ok(true)
            }

            /// Reads the next record into `rec` as bytes. Cancel-safe.
            pub async fn read_byte_record(&mut self, rec: &mut ByteRecord) -> Result<bool> {
                let mut budget = Budget::new();
                self.ensure_headers(&mut budget).await?;
                if self.state.converting() {
                    // A text read was cancelled after framing: deliver that
                    // record's bytes.
                    self.state.drop_text();
                    self.state.take(rec);
                    return Ok(true);
                }
                if self.next_raw(false, &mut budget).await? {
                    self.state.take(rec);
                    Ok(true)
                } else {
                    rec.clear();
                    Ok(false)
                }
            }

            /// Reads and deserializes the next record; `Ok(None)` at the end.
            /// As `Reader::deserialize_next`. Cancel-safe.
            ///
            /// Framing (and checking the header is text) is cooperative;
            /// the deserialization itself, into the caller's type, runs in
            /// one step once the record is framed, bounded by
            /// [`ReadOptions::max_record_len`] and
            /// [`ReadOptions::max_fields`]. To run it elsewhere (for example
            /// on a blocking thread), read with
            /// [`read_byte_record`](Self::read_byte_record), which is
            /// cooperative throughout, and deserialize with
            /// `ByteRecord::deserialize`.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub async fn deserialize_next<T: serde::de::DeserializeOwned>(
                &mut self,
            ) -> Result<Option<T>> {
                let mut budget = Budget::new();
                self.ensure_headers(&mut budget).await?;
                self.header_text(&mut budget).await?;
                if self.state.converting() {
                    self.state.drop_text();
                } else if !self.next_raw(false, &mut budget).await? {
                    return Ok(None);
                }
                let state = &self.state;
                let rec = state.record();
                crate::de::deserialize_record(
                    crate::de::Fields::transient(rec),
                    state
                        .headers
                        .text_ref()
                        .map(crate::de::Fields::transient_strs),
                    rec.position,
                )
                .map(Some)
            }

            /// The position of the next byte to be read.
            #[must_use]
            pub fn position(&self) -> Position {
                self.state.core.position()
            }

            /// Whether the end of the input (or a data error, which is
            /// sticky) was reached.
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

        #[doc = concat!("An async CSV writer over ", $runtime, "'s `AsyncWrite`, mirroring")]
        /// `Writer` name for name, with the same options, checks and error
        /// rules (data errors sticky, I/O errors retried by the next call
        /// with nothing lost).
        ///
        /// It streams: each field is encoded in pieces into an 8 KiB buffer
        /// that is sent on as it fills. Memory is that of `Writer`: at most
        /// 8 KiB + 6 × `L` + 24 × `N` bytes of content (`L` =
        /// [`WriteOptions::max_record_len`], `N` the fields of a serialized
        /// header), each buffer holding at most twice its content in
        /// capacity; see `Writer` for the buffers this covers. Each
        /// poll does a bounded amount of work (see the module
        /// documentation).
        ///
        /// **Cancellation:** [`flush`](Self::flush),
        /// [`shutdown`](Self::shutdown), [`end_record`](Self::end_record)
        /// and [`ready`](Self::ready) are cancel-safe: what was
        /// accepted stays buffered with its send offset in the writer, and
        /// the next call carries on. [`write_field`](Self::write_field)
        /// and the `write_*_record` methods are cancel-safe until they
        /// start encoding (while they wait for room in the buffer); a
        /// future dropped after that leaves a partial field or record, and
        /// every later call returns [`ErrorKind::Cancelled`] rather than
        /// write on after it.
        ///
        /// [`into_inner`](Self::into_inner) is not cancel-safe (it takes the
        /// writer); flush first. There is no async drop: call
        /// [`flush`](Self::flush) before dropping the writer, or buffered
        /// output is lost.
        #[derive(Debug)]
        pub struct AsyncWriter<W> {
            inner: W,
            core: WriterCore,
            buf: Vec<u8>,
            /// Bytes of `buf` the inner writer already accepted.
            sent: usize,
            /// A write that may have been cancelled part-way is running.
            busy: bool,
        }

        impl<W: $write + Unpin> AsyncWriter<W> {
            /// A writer with `opts` (checked with [`WriteOptions::validate`]).
            pub fn new(inner: W, opts: &WriteOptions) -> Result<Self> {
                opts.validate()?;
                Ok(AsyncWriter::unchecked(inner, *opts))
            }

            /// A writer with the default options ([`WriteOptions::RFC4180`]).
            pub fn from_writer(inner: W) -> Self {
                AsyncWriter::unchecked(inner, WriteOptions::RFC4180)
            }

            fn unchecked(inner: W, opts: WriteOptions) -> Self {
                AsyncWriter {
                    inner,
                    core: WriterCore::new(opts),
                    buf: Vec::new(),
                    sent: 0,
                    busy: false,
                }
            }

            fn check_cancelled(&self) -> Result<()> {
                if self.busy {
                    return Err(Error::new(ErrorKind::Cancelled));
                }
                Ok(())
            }

            /// Sends the buffer, keeping the offset in the writer
            /// (cancel-safe; on error the unsent part stays).
            async fn send(&mut self, budget: &mut Budget) -> Result<()> {
                while self.sent < self.buf.len() {
                    budget.charge().await;
                    let inner = &mut self.inner;
                    // At most 8 KiB per inner call.
                    let end = self.buf.len().min(self.sent + FLUSH_LEN);
                    let rest = &self.buf[self.sent..end];
                    let budget_ref = &mut *budget;
                    let r = poll_fn(
                        |cx| match poll_write_from(Pin::new(&mut *inner), cx, rest) {
                            Poll::Pending => {
                                budget_ref.reset();
                                Poll::Pending
                            }
                            ready => ready,
                        },
                    )
                    .await;
                    match r {
                        Ok(0) => {
                            return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                        }
                        Ok(n) => self.sent += n.min(self.buf.len() - self.sent),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                self.buf.clear();
                self.sent = 0;
                Ok(())
            }

            /// Before something is accepted: the stored data error first (a
            /// poisoned writer accepts nothing, whatever the output's state),
            /// then room in the buffer.
            async fn make_room(&mut self, budget: &mut Budget) -> Result<()> {
                self.core.check()?;
                if self.sent > 0 || self.buf.len() >= FLUSH_LEN {
                    self.send(budget).await?;
                }
                Ok(())
            }

            /// Encodes the field begun in the core in pieces, sending as the
            /// buffer fills. On an I/O error the rest of the field is
            /// encoded into the buffer first (in budgeted pieces, within
            /// the record limit), so nothing is lost.
            async fn stream_field(&mut self, field: &[u8], budget: &mut Budget) -> Result<()> {
                loop {
                    budget.charge().await;
                    let room = FLUSH_LEN.saturating_sub(self.buf.len()).max(1);
                    if self.core.field_part(&mut self.buf, field, room) {
                        return Ok(());
                    }
                    if let Err(e) = self.send(budget).await {
                        loop {
                            budget.charge().await;
                            if self.core.field_part(&mut self.buf, field, FLUSH_LEN) {
                                return Err(e);
                            }
                        }
                    }
                }
            }

            /// Checks `field` (its length first, then a scan in budgeted
            /// 8 KiB pieces), then streams it. Returns whether encoding
            /// started.
            async fn field(&mut self, field: &[u8], budget: &mut Budget) -> Result<()> {
                self.core.precheck(field.len())?;
                let opts = self.core.opts;
                let mut scan = opts.scan();
                for piece in crate::write::scan_pieces(field, FLUSH_LEN) {
                    scan.feed(piece);
                    budget.charge().await;
                }
                self.core.begin_scanned(&mut self.buf, field, &scan)?;
                self.busy = true;
                self.stream_field(field, budget).await
            }

            /// Writes one field of the current record. As
            /// `Writer::write_field`. Cancel-safe only until encoding
            /// starts (see the type's documentation).
            pub async fn write_field(&mut self, field: impl AsRef<[u8]>) -> Result<()> {
                self.check_cancelled()?;
                let mut budget = Budget::new();
                self.make_room(&mut budget).await?;
                // `field` marks the writer busy once encoding starts.
                let r = self.field(field.as_ref(), &mut budget).await;
                self.busy = false;
                r
            }

            /// Ends the current record. As `Writer::end_record`.
            /// Cancel-safe.
            pub async fn end_record(&mut self) -> Result<()> {
                self.check_cancelled()?;
                let mut budget = Budget::new();
                self.make_room(&mut budget).await?;
                self.core.end_record(&mut self.buf)
            }

            /// Writes a whole record. As `Writer::write_record`. Cancel-safe
            /// only until encoding starts.
            pub async fn write_record<I, T>(&mut self, record: I) -> Result<()>
            where
                I: IntoIterator<Item = T>,
                T: AsRef<[u8]>,
            {
                self.check_cancelled()?;
                let mut budget = Budget::new();
                self.make_room(&mut budget).await?;
                // `field` marks the writer busy once encoding starts; it
                // stays busy until the record is ended.
                let mut delivery: Option<Error> = None;
                for f in record {
                    let f = f.as_ref();
                    let r = if delivery.is_some() {
                        self.accept_field(f, &mut budget).await
                    } else {
                        self.field(f, &mut budget).await
                    };
                    match r {
                        Ok(()) => {}
                        Err(e) if e.is_io() && self.core.in_field_or_record() => {
                            // Accepted; finish the record, then report.
                            delivery = Some(e);
                        }
                        Err(e) => {
                            self.busy = false;
                            return Err(e);
                        }
                    }
                    if delivery.is_none() && self.buf.len() >= FLUSH_LEN {
                        if let Err(e) = self.send(&mut budget).await {
                            delivery = Some(e);
                        }
                    }
                }
                let r = self.core.end_record(&mut self.buf);
                self.busy = false;
                r?;
                match delivery {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            }

            /// Checks and encodes a whole field into the buffer, without
            /// sending (after a delivery error), in budgeted pieces.
            async fn accept_field(&mut self, field: &[u8], budget: &mut Budget) -> Result<()> {
                self.core.precheck(field.len())?;
                let opts = self.core.opts;
                let mut scan = opts.scan();
                for piece in crate::write::scan_pieces(field, FLUSH_LEN) {
                    scan.feed(piece);
                    budget.charge().await;
                }
                self.core.begin_scanned(&mut self.buf, field, &scan)?;
                self.busy = true;
                loop {
                    budget.charge().await;
                    if self.core.field_part(&mut self.buf, field, FLUSH_LEN) {
                        return Ok(());
                    }
                }
            }

            /// Writes a [`ByteRecord`].
            pub async fn write_byte_record(&mut self, record: &ByteRecord) -> Result<()> {
                self.write_record(record).await
            }

            /// Writes a [`StringRecord`].
            pub async fn write_string_record(&mut self, record: &StringRecord) -> Result<()> {
                self.write_record(record).await
            }

            /// Waits until the buffer has room for another record: sends
            /// buffered output while 8 KiB or more of it is unsent (or an
            /// earlier I/O error left some). Cancel-safe. Call it before
            /// `serialize`.
            pub async fn ready(&mut self) -> Result<()> {
                self.check_cancelled()?;
                // A poisoned writer is never "ready".
                self.core.check()?;
                let mut budget = Budget::new();
                self.make_room(&mut budget).await
            }

            /// Serializes `record` as one record into the writer's buffer, as
            /// `Writer::serialize` does. This is a synchronous step, not an
            /// `async` one: the caller's `Serialize` cannot be suspended, so
            /// it runs at once. [`WriteOptions::max_record_len`] and
            /// [`WriteOptions::max_fields`] bound what the writer accepts
            /// (checked before each field is added), not the work the
            /// caller's `Serialize` does to produce it, which is unbounded
            /// by this writer; run it on a blocking thread if that can be
            /// large. It sends nothing: await [`ready`](Self::ready) before
            /// it (or [`flush`](Self::flush) after it). While 8 KiB or more
            /// of earlier output is unsent it accepts nothing and returns
            /// `ErrorKind::Io(WouldBlock)`, so the buffer never holds more
            /// than 8 KiB plus one record.
            ///
            /// Usage: `w.ready().await?; w.serialize(&row)?;` per record, then
            /// `w.flush().await?`.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub fn serialize<T: serde::Serialize + ?Sized>(&mut self, record: &T) -> Result<()> {
                self.check_cancelled()?;
                // The sticky data error first, then backpressure.
                self.core.check()?;
                if self.sent > 0 || self.buf.len() >= FLUSH_LEN {
                    return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
                }
                crate::ser::serialize_record(&mut self.core, &mut self.buf, record)
            }

            /// Sends buffered output on and flushes the inner writer. A
            /// sticky data error is returned again after that. Cancel-safe.
            pub async fn flush(&mut self) -> Result<()> {
                let mut budget = Budget::new();
                self.send(&mut budget).await?;
                let inner = &mut self.inner;
                poll_fn(|cx| poll_flush_out(Pin::new(&mut *inner), cx)).await?;
                self.check_cancelled()?;
                self.core.check()
            }

            /// Flushes, then shuts the inner writer down. If the flush fails
            /// (an I/O error, or a sticky data error), the error is returned
            /// and the inner writer is left open, so a retry can deliver the
            /// rest. Cancel-safe.
            pub async fn shutdown(&mut self) -> Result<()> {
                self.flush().await?;
                let inner = &mut self.inner;
                poll_fn(|cx| poll_close_out(Pin::new(&mut *inner), cx)).await?;
                Ok(())
            }

            /// Bytes written so far (buffered ones included).
            #[must_use]
            pub fn bytes_written(&self) -> u64 {
                self.core.written()
            }

            /// The underlying writer (buffered output not yet sent is not in
            /// it).
            pub fn get_ref(&self) -> &W {
                &self.inner
            }

            /// Flushes and returns the underlying writer. On an error the
            /// writer comes back in the [`IntoInnerError`](crate::IntoInnerError)
            /// with its unsent output, to retry or inspect.
            ///
            /// **Not cancel-safe:** the writer moves into the future, so
            /// dropping the future drops what is still buffered. Call
            /// [`flush`](Self::flush) (cancel-safe, borrowed) first; then
            /// nothing is left to lose.
            pub async fn into_inner(
                mut self,
            ) -> core::result::Result<W, crate::IntoInnerError<Self>> {
                match self.flush().await {
                    Ok(()) => Ok(self.inner),
                    Err(e) => Err(crate::IntoInnerError::new(self, e)),
                }
            }
        }
    };
}

pub(crate) use async_io;
