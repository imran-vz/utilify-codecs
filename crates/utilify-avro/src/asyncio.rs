//! Async container readers and writers (features `tokio` and
//! `futures-io`). They mirror [`ContainerReader`](crate::ContainerReader)
//! and [`ContainerWriter`](crate::ContainerWriter) name for name, with the
//! same options, limits and errors: all of them drive the same sans-IO
//! core. Nothing here spawns tasks or depends on a runtime beyond the I/O
//! traits.
//!
//! Every operation is a `poll_*` function (the `async fn`s are thin
//! wrappers) that does a bounded amount of work per poll: at most
//! [`POLL_BUDGET`] inner reads, writes and core steps (a decoded record, a
//! loaded or empty block), charged for every call including short reads,
//! one-byte writes and `Interrupted`; when it is spent the task is woken
//! and `Pending` returned. All progress (input buffered, output accepted)
//! is kept in the reader or writer, never in a future, so dropping a
//! future between polls loses and duplicates nothing.

/// Inner calls and core steps one poll may do before yielding.
pub const POLL_BUDGET: usize = 128;

/// CPU work one poll may do before yielding, in units: a value decoded,
/// encoded or resolved, or 64 bytes copied, is one unit; codec work is
/// weighted per codec and level (see the crate documentation's latency
/// table). About 10 ms of work in an optimised build.
pub const POLL_WORK: u64 = crate::compress::POLL_WORK;

/// Bytes handed to the wrapped writer per write call: 64 KiB, so at most
/// `POLL_BUDGET × 64 KiB` (8 MiB) are offered per poll.
pub(crate) const WRITE_CHUNK: usize = 64 << 10;

macro_rules! async_container {
    ($read_trait:path, $write_trait:path, $poll_read:path, $poll_write:path, $poll_flush:path) => {
        use core::future::poll_fn;

        use crate::asyncio::{POLL_BUDGET, POLL_WORK, WRITE_CHUNK};
        use crate::container::{
            Event, Feed, FinishError, HeaderScan, InBuf, ReadOptions, WriteCore, WriterOptions,
            metadata_value, parse_header,
        };
        use crate::prelude::*;
        use crate::{Codec, Datum, Error, Schema};

        /// One poll's work budget.
        struct Budget(usize);

        impl Budget {
            /// Charges one step; `false` (after waking the task) when spent.
            fn take(&mut self, cx: &mut Context<'_>) -> bool {
                if self.0 == 0 {
                    cx.waker().wake_by_ref();
                    return false;
                }
                self.0 -= 1;
                true
            }
        }

        /// Reads into `b` until it holds `need` bytes or the input ends.
        /// Bytes are committed only once a read completes.
        fn poll_fill<R: $read_trait + Unpin>(
            r: &mut R,
            b: &mut InBuf,
            need: usize,
            cx: &mut Context<'_>,
            budget: &mut Budget,
        ) -> Poll<Result<(), Error>> {
            while !b.eof && b.avail().len() < need {
                if !budget.take(cx) {
                    return Poll::Pending;
                }
                match $poll_read(r, cx, b.scratch()) {
                    Poll::Ready(Ok(n)) => b.commit(n),
                    Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e.into())),
                    Poll::Pending => return Poll::Pending,
                }
            }
            Poll::Ready(Ok(()))
        }

        /// The async counterpart of
        /// [`ContainerReader`](crate::ContainerReader).
        ///
        /// Errors: an error about the data ends the reader; an I/O error
        /// from the wrapped reader does not (the next call retries).
        ///
        /// # Cost
        ///
        /// As the sync reader: memory is the header, then one block as
        /// stored (buffered as it arrives) and decompressed; the limits of
        /// [`read_container`](crate::read_container) apply cumulatively.
        /// Each poll does at most [`POLL_BUDGET`] steps.
        pub struct ContainerReader<R> {
            inner: R,
            buf: InBuf,
            feed: Feed,
        }

        impl<R: $read_trait + Unpin> ContainerReader<R> {
            /// Reads the header. `options` is
            /// [`DecodeOptions`](crate::DecodeOptions) or [`ReadOptions`].
            ///
            /// Not cancel-safe: dropping the future drops the wrapped reader
            /// and what it has read.
            ///
            /// Cost: the header, as in [`read_container`](crate::read_container),
            /// at most the smaller of `max_header_size` and
            /// [`max_async_header_size`](crate::DecodeOptions::max_async_header_size)
            /// (default 256 KiB) bytes. The schema is parsed and validated in
            /// one step, inside one poll: about 8 ms for the costliest
            /// 256 KiB headers measured in an optimised build (see
            /// [`max_async_header_size`](crate::DecodeOptions::max_async_header_size)).
            pub async fn new(inner: R, options: impl Into<ReadOptions>) -> Result<Self, Error> {
                let options = options.into();
                // The header is parsed in one step: async readers bound it
                // by `max_async_header_size` too.
                let mut limits = options.decode;
                limits.max_header_size = limits.max_header_size.min(limits.max_async_header_size);
                let mut inner = inner;
                let mut buf = InBuf::default();
                let mut scan = HeaderScan::default();
                poll_fn(|cx| {
                    let mut budget = Budget(POLL_BUDGET);
                    loop {
                        let need = match scan.advance(buf.avail(), &limits) {
                            Ok(Some(n)) if !buf.eof => n,
                            Ok(_) => return Poll::Ready(Ok(())),
                            Err(e) => return Poll::Ready(Err(e)),
                        };
                        match poll_fill(&mut inner, &mut buf, need, cx, &mut budget) {
                            Poll::Ready(Ok(())) => {}
                            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                })
                .await?;
                let (header, len) = parse_header(buf.avail(), &limits, &options.codecs)?;
                buf.consume(len);
                let feed = Feed::new(header, len, &options)?;
                Ok(ContainerReader { inner, buf, feed })
            }

            /// Polls for the next record: `Ready(None)` after the last (or
            /// after an error about the data).
            ///
            /// Cost: at most [`POLL_BUDGET`] steps per poll.
            pub fn poll_next_record(
                &mut self,
                cx: &mut Context<'_>,
            ) -> Poll<Option<Result<Datum, Error>>> {
                let mut budget = Budget(POLL_BUDGET);
                // CPU work per poll: values decoded or resolved, bytes
                // copied or decompressed (see `POLL_WORK`).
                let mut work = POLL_WORK;
                loop {
                    if !budget.take(cx) {
                        return Poll::Pending;
                    }
                    match self.feed.next(self.buf.avail(), self.buf.eof, &mut work) {
                        Ok((event, used)) => {
                            self.buf.consume(used);
                            match event {
                                Event::Record(d) => return Poll::Ready(Some(Ok(d))),
                                Event::Progress => {}
                                Event::Yield => {
                                    cx.waker().wake_by_ref();
                                    return Poll::Pending;
                                }
                                Event::End => return Poll::Ready(None),
                                Event::Need(n) => {
                                    match poll_fill(
                                        &mut self.inner,
                                        &mut self.buf,
                                        n,
                                        cx,
                                        &mut budget,
                                    ) {
                                        Poll::Ready(Ok(())) => {}
                                        Poll::Ready(Err(e)) => return Poll::Ready(Some(Err(e))),
                                        Poll::Pending => return Poll::Pending,
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            // A data error ends the reader: its input is
                            // not needed any more.
                            self.buf = InBuf::default();
                            return Poll::Ready(Some(Err(e)));
                        }
                    }
                }
            }

            /// The next record, `None` after the last (or after an error
            /// about the data).
            ///
            /// Cancel-safe: input already read stays in the reader.
            ///
            /// Cost: as [`ContainerReader::poll_next_record`].
            pub async fn next_record(&mut self) -> Option<Result<Datum, Error>> {
                poll_fn(|cx| self.poll_next_record(cx)).await
            }
        }

        impl<R> ContainerReader<R> {
            /// The writer's schema (from `avro.schema`). O(1).
            pub fn writer_schema(&self) -> &Schema {
                &self.feed.header.schema
            }

            /// The schema of the records produced. O(1).
            pub fn schema(&self) -> &Schema {
                self.feed.record_schema()
            }

            /// The block codec. O(1).
            pub fn codec(&self) -> Codec {
                self.feed.header.codec
            }

            /// All header metadata entries in file order. O(1).
            pub fn metadata(&self) -> &[(String, Vec<u8>)] {
                &self.feed.header.metadata
            }

            /// The value of a metadata key. O(number of entries).
            pub fn metadata_value(&self, key: &str) -> Option<&[u8]> {
                metadata_value(&self.feed.header.metadata, key)
            }

            /// The sync marker. O(1).
            pub fn sync_marker(&self) -> [u8; 16] {
                self.feed.header.sync
            }

            /// Complete blocks read so far. O(1).
            pub fn blocks(&self) -> usize {
                self.feed.blocks()
            }

            /// Whether the input ended inside a block (with
            /// `allow_truncated`). O(1).
            pub fn truncated(&self) -> bool {
                self.feed.truncated
            }

            /// The underlying reader (buffered input is dropped). O(1).
            pub fn into_inner(self) -> R {
                self.inner
            }
        }

        /// The async counterpart of
        /// [`ContainerWriter`](crate::ContainerWriter), with the same
        /// contract: nothing is written on creation; outstanding bytes are
        /// kept until the wrapped writer accepts them; `append` returning
        /// `Err` did not accept the record; I/O errors are retryable and a
        /// retry resumes exactly; compression failures are sticky. Call
        /// [`ContainerWriter::finish`]: an async writer cannot write when
        /// dropped.
        ///
        /// Every method taking `&mut self` is cancel-safe: dropping its
        /// future between polls keeps what the wrapped writer accepted and
        /// what is outstanding; a record is accepted only when `append`
        /// returns `Ok`. Finish with [`ContainerWriter::close`] (then
        /// [`ContainerWriter::into_inner`]); `finish(self)` is a
        /// convenience that is not cancel-safe.
        ///
        /// # Cost
        ///
        /// As the sync writer: memory is one framed block and the block
        /// being filled. Each poll does at most [`POLL_BUDGET`] writes.
        pub struct ContainerWriter<W> {
            inner: W,
            core: WriteCore,
        }

        impl<W> core::fmt::Debug for ContainerWriter<W> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct("ContainerWriter")
                    .field("pending", &self.core.pending())
                    .field("outstanding", &self.core.outstanding_len())
                    .finish_non_exhaustive()
            }
        }

        impl<W: $write_trait + Unpin> ContainerWriter<W> {
            /// Checks the options; writes nothing yet.
            ///
            /// Cost: linear in the schema text and metadata.
            pub fn new(inner: W, schema: &Schema, options: &WriterOptions) -> Result<Self, Error> {
                Ok(ContainerWriter {
                    inner,
                    core: WriteCore::new(schema, options)?,
                })
            }

            fn poll_deliver(
                &mut self,
                cx: &mut Context<'_>,
                budget: &mut Budget,
            ) -> Poll<Result<(), Error>> {
                while !self.core.outstanding().is_empty() {
                    if !budget.take(cx) {
                        return Poll::Pending;
                    }
                    // At most `WRITE_CHUNK` bytes per write, so a sink
                    // that copies (an in-memory buffer) copies a bounded
                    // amount per poll.
                    let piece = self.core.outstanding();
                    let piece = &piece[..piece.len().min(WRITE_CHUNK)];
                    match $poll_write(&mut self.inner, cx, piece) {
                        Poll::Ready(Ok(0)) => {
                            return Poll::Ready(Err(std::io::Error::from(
                                std::io::ErrorKind::WriteZero,
                            )
                            .into()));
                        }
                        Poll::Ready(Ok(n)) => self.core.accepted(n),
                        Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Poll::Ready(Err(e)) => return Poll::Ready(Err(e.into())),
                        Poll::Pending => return Poll::Pending,
                    }
                }
                Poll::Ready(Ok(()))
            }

            /// Polls writing the outstanding bytes (the header and full
            /// blocks), so that the next record can be accepted.
            ///
            /// Cost: at most [`POLL_BUDGET`] writes per poll.
            pub fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
                self.poll_drain(false, cx)
            }

            /// Compresses and writes what is outstanding (with `finishing`,
            /// also the block being filled), within one poll's budgets.
            fn poll_drain(
                &mut self,
                finishing: bool,
                cx: &mut Context<'_>,
            ) -> Poll<Result<(), Error>> {
                let mut budget = Budget(POLL_BUDGET);
                let mut work = POLL_WORK;
                loop {
                    let idle = match self.core.ready_step(finishing, &mut work) {
                        Ok(idle) => idle,
                        Err(e) => return Poll::Ready(Err(e)),
                    };
                    match self.poll_deliver(cx, &mut budget) {
                        Poll::Ready(Ok(())) => {}
                        other => return other,
                    }
                    if idle {
                        return Poll::Ready(Ok(()));
                    }
                    if work == 0 {
                        cx.waker().wake_by_ref();
                        return Poll::Pending;
                    }
                }
            }

            /// Polls framing the pending block, writing everything and
            /// flushing the wrapped writer.
            ///
            /// Cost: compression in steps of 64 KiB (a whole block for
            /// snappy and application codecs); at most [`POLL_BUDGET`]
            /// writes and [`POLL_WORK`] work per poll.
            pub fn poll_flush(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
                match self.poll_drain(true, cx) {
                    Poll::Ready(Ok(())) => {}
                    other => return other,
                }
                match $poll_flush(&mut self.inner, cx) {
                    Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
                    Poll::Ready(Err(e)) => Poll::Ready(Err(e.into())),
                    Poll::Pending => Poll::Pending,
                }
            }

            /// Appends a record (checked against the schema), after writing
            /// what is outstanding. `Err`: the record was not accepted.
            ///
            /// Cancel-safe: the record is accepted only when this returns
            /// `Ok`; a cancelled append's partial encoding is undone by the
            /// next call.
            ///
            /// Cost: the record's encoding in steps of [`POLL_WORK`] per
            /// poll; a full block's compression and the outstanding bytes'
            /// writes, also in steps.
            pub async fn append(&mut self, record: &Datum) -> Result<(), Error> {
                poll_fn(|cx| self.poll_ready(cx)).await?;
                let mut job = self.core.append_begin(record)?;
                poll_fn(|cx| {
                    let mut work = POLL_WORK;
                    loop {
                        match self.core.append_step(&mut job, &mut work) {
                            Ok(true) => return Poll::Ready(Ok(())),
                            Ok(false) if work == 0 => {
                                cx.waker().wake_by_ref();
                                return Poll::Pending;
                            }
                            // A new block was started for the record.
                            Ok(false) => {}
                            Err(e) => return Poll::Ready(Err(e)),
                        }
                    }
                })
                .await
            }

            /// Appends a record already in the writer schema's binary
            /// encoding (checked as the sync writer's `append_encoded`).
            ///
            /// Cancel-safe as [`ContainerWriter::append`].
            ///
            /// Cost: as [`ContainerWriter::append`]; the bytes are copied in
            /// 64 KiB pieces within [`POLL_WORK`] per poll.
            pub async fn append_encoded(&mut self, bytes: &[u8]) -> Result<(), Error> {
                poll_fn(|cx| self.poll_ready(cx)).await?;
                let mut job = self.core.append_encoded_begin(bytes)?;
                poll_fn(|cx| {
                    let mut work = POLL_WORK;
                    match self.core.append_encoded_step(&mut job, &mut work) {
                        Ok(true) => Poll::Ready(Ok(())),
                        Ok(false) => {
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        }
                        Err(e) => Poll::Ready(Err(e)),
                    }
                })
                .await
            }

            /// Writes the pending block and flushes. Retry after an I/O
            /// error.
            ///
            /// Cost: as [`ContainerWriter::poll_flush`].
            pub async fn flush(&mut self) -> Result<(), Error> {
                poll_fn(|cx| self.poll_flush(cx)).await
            }

            /// Polls finishing the container: frames the pending block,
            /// writes everything and flushes the wrapped writer (an object
            /// container has no trailer). The writer stays usable; take the
            /// wrapped writer afterwards with [`ContainerWriter::into_inner`].
            ///
            /// Cost: as [`ContainerWriter::poll_flush`].
            pub fn poll_close(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
                self.poll_flush(cx)
            }

            /// Finishes the container (see [`ContainerWriter::poll_close`]).
            ///
            /// Cancel-safe: everything not yet written stays in the writer,
            /// and calling `close` again resumes.
            ///
            /// Cost: as [`ContainerWriter::poll_flush`].
            pub async fn close(&mut self) -> Result<(), Error> {
                poll_fn(|cx| self.poll_close(cx)).await
            }

            /// The wrapped writer. Bytes not yet written (see
            /// [`ContainerWriter::close`]) are dropped. O(1).
            pub fn into_inner(self) -> W {
                self.inner
            }

            /// [`ContainerWriter::close`], then the wrapped writer; on
            /// failure the writer comes back in the [`FinishError`].
            ///
            /// **Not cancel-safe**: the future owns the writer, so dropping
            /// it while pending loses the unwritten records. Use
            /// [`ContainerWriter::close`] and [`ContainerWriter::into_inner`]
            /// where the future may be cancelled.
            ///
            /// Cost: as [`ContainerWriter::flush`].
            pub async fn finish(mut self) -> Result<W, FinishError<Self>> {
                match self.flush().await {
                    Ok(()) => Ok(self.inner),
                    Err(e) => Err(FinishError::new(self, e)),
                }
            }

            /// The writer's schema. O(1).
            pub fn schema(&self) -> &Schema {
                &self.core.schema
            }

            /// Records not yet framed in a block. O(1).
            pub fn pending(&self) -> u64 {
                self.core.pending()
            }
        }
    };
}

/// Async containers over `tokio::io` (feature `tokio`).
#[cfg(feature = "tokio")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio")))]
pub mod tokio {
    use core::pin::Pin;
    use core::task::{Context, Poll};

    fn poll_read<R: ::tokio::io::AsyncRead + Unpin>(
        r: &mut R,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        let mut rb = ::tokio::io::ReadBuf::new(buf);
        match Pin::new(r).poll_read(cx, &mut rb) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(rb.filled().len())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_write<W: ::tokio::io::AsyncWrite + Unpin>(
        w: &mut W,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(w).poll_write(cx, buf)
    }

    fn poll_flush<W: ::tokio::io::AsyncWrite + Unpin>(
        w: &mut W,
        cx: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(w).poll_flush(cx)
    }

    async_container!(
        ::tokio::io::AsyncRead,
        ::tokio::io::AsyncWrite,
        poll_read,
        poll_write,
        poll_flush
    );
}

/// Async containers over `futures_io` (feature `futures-io`;
/// runtime-agnostic).
#[cfg(feature = "futures-io")]
#[cfg_attr(docsrs, doc(cfg(feature = "futures-io")))]
pub mod futures_io {
    use core::pin::Pin;
    use core::task::{Context, Poll};

    fn poll_read<R: ::futures_io::AsyncRead + Unpin>(
        r: &mut R,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(r).poll_read(cx, buf)
    }

    fn poll_write<W: ::futures_io::AsyncWrite + Unpin>(
        w: &mut W,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(w).poll_write(cx, buf)
    }

    fn poll_flush<W: ::futures_io::AsyncWrite + Unpin>(
        w: &mut W,
        cx: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(w).poll_flush(cx)
    }

    async_container!(
        ::futures_io::AsyncRead,
        ::futures_io::AsyncWrite,
        poll_read,
        poll_write,
        poll_flush
    );
}
