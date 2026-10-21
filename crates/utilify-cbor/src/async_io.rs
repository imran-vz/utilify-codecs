//! The async streaming API, written once for `tokio` and `futures-io`.
//!
//! Each module brings `AsyncRead`, `AsyncWrite`, `AsyncReadExt` and
//! `AsyncWriteExt` of its runtime into scope and invokes
//! `async_stream_api!`. The logic lives in the runtime-independent
//! [`Pump`](crate::framer::Pump) and value encoder, so both mirror
//! `crate::io` exactly.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

/// Inner I/O calls allowed before a future yields to the executor.
const BUDGET: u32 = 32;

/// Cooperative scheduling: every inner read or write call (successful,
/// short or `Interrupted`) is charged; when the budget is spent the future
/// wakes itself and returns `Pending` once, so an always-ready reader or a
/// writer that accepts one byte at a time cannot keep one poll running.
#[derive(Debug, Default)]
pub(crate) struct Budget(u32);

impl Budget {
    pub(crate) async fn charge(&mut self) {
        self.0 += 1;
        if self.0 >= BUDGET {
            self.0 = 0;
            YieldNow(false).await;
        }
    }
}

struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

/// What a cooperative read produces.
pub(crate) enum Got {
    Value(crate::Value),
    /// A validated frame, for one-step typed deserialisation.
    Typed(alloc::vec::Vec<u8>, u64),
    /// Leftover work finished; nothing to return.
    Nothing,
}

/// After dropping values in pieces.
enum After {
    Got(Got),
    Error(crate::Error),
    Discard,
}

enum Work {
    /// A complete frame being decoded (`validate`: only checked, for typed
    /// deserialisation).
    Decode {
        item: alloc::vec::Vec<u8>,
        at: u64,
        m: crate::decode::Machine,
        validate: bool,
    },
    /// The canonical error for a malformed or truncated frame.
    Fail {
        buf: alloc::vec::Vec<u8>,
        at: u64,
        m: crate::decode::Machine,
        fallback: crate::Error,
    },
    /// Values being dropped in pieces.
    Drop {
        junk: crate::decode::Junk,
        then: After,
    },
}

/// The cooperative part of async readers: decoding a framed item, producing
/// canonical errors and dropping values, a bounded amount at a time. Its
/// state lives in the reader, so dropped futures lose nothing.
#[derive(Default)]
pub(crate) struct Coop {
    work: Option<Work>,
}

impl core::fmt::Debug for Coop {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.work.is_some() {
            "Coop(busy)"
        } else {
            "Coop(idle)"
        })
    }
}

/// Encoder work units per async writer step (each step is charged).
pub(crate) const FILL: usize = 2048;

/// A sequence writer's crate-owned work on a serialized item (re-encoding
/// with options beyond plain preferred serialization), kept in the writer
/// so a cancelled call leaves it for the next call to finish or drop in
/// bounded steps.
#[derive(Default)]
#[cfg_attr(not(feature = "serde"), allow(dead_code))]
pub(crate) enum Post {
    #[default]
    Idle,
    /// Decoding the plain serialization back into a `Value`.
    Decode {
        plain: alloc::vec::Vec<u8>,
        m: alloc::boxed::Box<crate::decode::Machine>,
    },
    /// Re-encoding it.
    Encode(crate::Value),
    /// Dropping what is left.
    Drop(crate::decode::Junk),
}

impl core::fmt::Debug for Post {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Post::Idle => "Idle",
            Post::Decode { .. } => "Decode",
            Post::Encode(_) => "Encode",
            Post::Drop(_) => "Drop",
        })
    }
}

impl Post {
    /// Abandons any work: what is left becomes junk.
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    pub(crate) fn abandon(&mut self) {
        *self = match core::mem::take(self) {
            Post::Idle => Post::Idle,
            Post::Decode { m, .. } => Post::Drop((*m).into_junk()),
            Post::Encode(v) => Post::Drop(crate::decode::Junk::of(v)),
            Post::Drop(j) => Post::Drop(j),
        };
    }

    /// Drops about `FILL` units of junk; whether nothing is left.
    pub(crate) fn drop_some(&mut self) -> bool {
        self.abandon();
        match self {
            Post::Drop(j) => {
                if j.drop_some(FILL) {
                    *self = Post::Idle;
                    true
                } else {
                    false
                }
            }
            _ => true,
        }
    }
}

/// Work units per step between budget charges.
const STEP: usize = 1024;

impl Coop {
    pub(crate) fn busy(&self) -> bool {
        self.work.is_some()
    }

    /// The frame of a decode in progress (left by a cancelled read of
    /// another kind), in O(1): the partial work is left to be dropped in
    /// bounded steps by the next calls.
    pub(crate) fn take_frame(&mut self) -> Option<(alloc::vec::Vec<u8>, u64)> {
        match self.work.take() {
            Some(Work::Decode { item, at, m, .. }) => {
                self.work = Some(Work::Drop {
                    junk: m.into_junk(),
                    then: After::Discard,
                });
                Some((item, at))
            }
            other => {
                self.work = other;
                None
            }
        }
    }

    /// Where an item that is read but not yet returned starts (`None` when
    /// the work, if any, is only cleanup).
    pub(crate) fn unread_at(&self) -> Option<u64> {
        match &self.work {
            Some(Work::Decode { at, .. } | Work::Fail { at, .. }) => Some(*at),
            Some(Work::Drop {
                then: After::Got(Got::Typed(_, at)),
                ..
            }) => Some(*at),
            Some(Work::Drop {
                then: After::Error(e),
                ..
            }) => Some(e.offset().unwrap_or(0)),
            _ => None,
        }
    }

    /// Drops `v` in bounded steps, then fails with `e`.
    pub(crate) fn discard(&mut self, v: crate::Value, e: crate::Error) {
        self.work = Some(Work::Drop {
            junk: crate::decode::Junk::of(v),
            then: After::Error(e),
        });
    }

    /// Whether a decode in progress should only check the item.
    pub(crate) fn prefer(&mut self, want_validate: bool) {
        if let Some(Work::Decode { validate, .. }) = self.work.as_mut() {
            *validate = want_validate;
        }
    }

    pub(crate) fn decode(
        &mut self,
        opts: &crate::DecodeOptions,
        item: alloc::vec::Vec<u8>,
        at: u64,
        validate: bool,
    ) {
        self.work = Some(Work::Decode {
            item,
            at,
            m: crate::decode::Machine::new(opts, 0),
            validate,
        });
    }

    pub(crate) fn fail(
        &mut self,
        opts: &crate::DecodeOptions,
        buf: alloc::vec::Vec<u8>,
        at: u64,
        fallback: crate::Error,
    ) {
        self.work = Some(Work::Fail {
            buf,
            at,
            m: crate::decode::Machine::new(opts, 0),
            fallback,
        });
    }

    /// One bounded step; `Some` when the work is finished.
    pub(crate) fn step(
        &mut self,
        opts: &crate::DecodeOptions,
    ) -> Option<Result<Got, crate::Error>> {
        use crate::decode::Step;
        let work = self.work.take()?;
        let mut budget = STEP;
        let next = match work {
            Work::Decode {
                item,
                at,
                mut m,
                validate,
            } => match m.step(&item, opts, &mut budget) {
                Ok(Step::Pending) => Work::Decode {
                    item,
                    at,
                    m,
                    validate,
                },
                Ok(Step::Done(v, _)) if validate => Work::Drop {
                    junk: crate::decode::Junk::of(v),
                    then: After::Got(Got::Typed(item, at)),
                },
                Ok(Step::Done(v, _)) => return Some(Ok(Got::Value(v))),
                Err(e) => Work::Drop {
                    junk: m.into_junk(),
                    then: After::Error(e.shifted(at)),
                },
            },
            Work::Fail {
                buf,
                at,
                mut m,
                fallback,
            } => match m.step(&buf, opts, &mut budget) {
                Ok(Step::Pending) => Work::Fail {
                    buf,
                    at,
                    m,
                    fallback,
                },
                Ok(Step::Done(v, _)) => Work::Drop {
                    junk: crate::decode::Junk::of(v),
                    then: After::Error(fallback),
                },
                Err(e) => {
                    // The size limit is found from a head, before its
                    // payload arrives; an error earlier in the item comes
                    // first.
                    let e = if e.is_eof()
                        && matches!(fallback.kind(), crate::ErrorKind::ItemTooLarge { .. })
                    {
                        fallback
                    } else {
                        e.shifted(at)
                    };
                    Work::Drop {
                        junk: m.into_junk(),
                        then: After::Error(e),
                    }
                }
            },
            Work::Drop { mut junk, then } => {
                if junk.drop_some(STEP) {
                    return Some(match then {
                        After::Got(g) => Ok(g),
                        After::Error(e) => Err(e),
                        After::Discard => Ok(Got::Nothing),
                    });
                }
                Work::Drop { junk, then }
            }
        };
        self.work = Some(next);
        None
    }
}

macro_rules! async_stream_api {
    () => {
        use std::vec::Vec;

        use crate::async_io::Budget;
        use crate::decode::{DEFAULT_MAX_ITEM_SIZE, DecodeOptions};
        use crate::encode::{EncodeOptions, ValueEncoder};
        use crate::error::{Error, ErrorKind};
        use crate::framer::{Progress, Pump};
        use crate::value::Value;

        /// Reads until the pump has a complete frame; `Ok(None)` at a clean
        /// end of the stream. Frame-only: a framing error (or the end of
        /// the stream inside an item) leaves the bytes in `coop` to produce
        /// the canonical error cooperatively, and returns `Err(None)`.
        /// Cancel-safe: bytes are added to the pump only when a read
        /// completes.
        async fn next_frame<R: AsyncRead + Unpin + ?Sized>(
            reader: &mut R,
            pump: &mut Pump,
            scratch: &mut Vec<u8>,
            opts: &DecodeOptions,
            coop: &mut crate::async_io::Coop,
            budget: &mut Budget,
        ) -> Result<Option<(Vec<u8>, u64)>, Option<Error>> {
            loop {
                let mut units = crate::async_io::FILL;
                match pump.advance(&mut units) {
                    Ok(Progress::Done(n)) => return Ok(Some(pump.take(n))),
                    Ok(Progress::Pending) => budget.charge().await,
                    Err(e) => {
                        let at = pump.offset;
                        let (buf, _) = pump.take_all();
                        coop.fail(opts, buf, at, e.shifted(at));
                        return Err(None);
                    }
                    Ok(Progress::Need(need)) => {
                        let want = Pump::read_size(need);
                        if scratch.len() < want {
                            scratch.resize(want, 0);
                        }
                        match reader.read(&mut scratch[..want]).await {
                            Ok(0) => {
                                if pump.buf.is_empty() {
                                    return Ok(None);
                                }
                                let at = pump.offset;
                                let (buf, _) = pump.take_all();
                                let fallback = Error::new(ErrorKind::UnexpectedEof, at);
                                coop.fail(opts, buf, at, fallback);
                                return Err(None);
                            }
                            // Committed to the pump before yielding, so a
                            // dropped future loses nothing.
                            Ok(got) => pump.buf.extend_from_slice(&scratch[..got]),
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(e) => {
                                return Err(Some(
                                    Error::from(e).or_at(pump.offset + pump.buf.len() as u64),
                                ));
                            }
                        }
                        budget.charge().await;
                    }
                }
            }
        }

        /// Writes all of `buf`, charging every inner call.
        async fn write_charged<W: AsyncWrite + Unpin + ?Sized>(
            writer: &mut W,
            buf: &[u8],
            budget: &mut Budget,
        ) -> Result<(), Error> {
            let mut pos = 0;
            while pos < buf.len() {
                let r = writer.write(&buf[pos..]).await;
                budget.charge().await;
                match r {
                    Ok(0) => {
                        return Err(Error::from(std::io::Error::from(
                            std::io::ErrorKind::WriteZero,
                        )));
                    }
                    Ok(n) => pos += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(Error::from(e)),
                }
            }
            Ok(())
        }

        /// Encodes and writes `value` in pieces of at most 64 KiB.
        async fn stream_value<W: AsyncWrite + Unpin + ?Sized>(
            writer: &mut W,
            value: &Value,
            opts: &EncodeOptions,
            buf: &mut Vec<u8>,
            budget: &mut Budget,
        ) -> Result<(), Error> {
            let mut e = ValueEncoder::new(opts, value);
            let r = loop {
                buf.clear();
                let done = e.fill(buf, crate::async_io::FILL);
                if let Err(err) = write_charged(writer, buf, budget).await {
                    break Err(err);
                }
                // Every encoder step is charged, with output or not.
                budget.charge().await;
                if done {
                    break Ok(());
                }
            };
            // The encoder's captured keys are freed in bounded steps too.
            while !e.release_some(crate::async_io::FILL) {
                budget.charge().await;
            }
            r
        }

        /// Reads exactly one data item from `reader`, then requires the end
        /// of the stream (trailing bytes are [`ErrorKind::TrailingData`]).
        /// Not cancel-safe (the reader is consumed).
        pub async fn read_value<R: AsyncRead + Unpin>(
            reader: R,
            opts: &DecodeOptions,
        ) -> Result<Value, Error> {
            let mut r = SequenceReader::with_options(reader, opts.clone());
            // One budget for the item and the end-of-stream check.
            let mut budget = Budget::default();
            let Some(v) = r.read_value_with(&mut budget).await? else {
                return Err(Error::new(ErrorKind::UnexpectedEof, 0));
            };
            if let Err(e) = r.expect_end_with(&mut budget).await {
                // The value is dropped in bounded steps too.
                r.coop.discard(v, e);
                return r.finish_work(&mut budget).await.map(|_| Value::Null);
            }
            Ok(v)
        }

        /// Writes `value` to `writer` (without flushing), streaming: output
        /// is produced and written in pieces of at most 64 KiB. Not
        /// cancel-safe: if the future is dropped, part of the item may have
        /// been written.
        pub async fn write_value<W: AsyncWrite + Unpin>(
            mut writer: W,
            value: &Value,
            opts: &EncodeOptions,
        ) -> Result<(), Error> {
            let mut buf = Vec::new();
            stream_value(&mut writer, value, opts, &mut buf, &mut Budget::default()).await
        }

        /// Deserializes one data item read from `reader` with
        /// [`DecodeOptions::STRICT`], then requires the end of the stream.
        /// Not cancel-safe (the reader is consumed).
        #[cfg(feature = "serde")]
        #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
        pub async fn from_reader<T: serde::de::DeserializeOwned, R: AsyncRead + Unpin>(
            reader: R,
        ) -> Result<T, Error> {
            let mut r = SequenceReader::new(reader);
            let mut budget = Budget::default();
            let Some(v) = r.deserialize_with(&mut budget).await? else {
                return Err(Error::new(ErrorKind::UnexpectedEof, 0));
            };
            r.expect_end_with(&mut budget).await?;
            Ok(v)
        }

        /// Serializes `value` to `writer` in preferred serialization
        /// (without flushing). The serializer is synchronous, so the item
        /// is serialized into memory first, up to
        /// [`DEFAULT_MAX_ITEM_SIZE`] (larger items fail with
        /// [`ErrorKind::ItemTooLarge`] before anything is written). Not
        /// cancel-safe.
        ///
        /// `value`'s `Serialize` runs synchronously inside this call and its
        /// own work is not bounded here (only the bytes it emits are); for a
        /// [`Value`] use [`write_value`] or
        /// [`Value::serialize_with`](crate::Value::serialize_with), which
        /// are bounded.
        #[cfg(feature = "serde")]
        #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
        pub async fn to_writer<T: serde::Serialize + ?Sized, W: AsyncWrite + Unpin>(
            mut writer: W,
            value: &T,
        ) -> Result<(), Error> {
            let buf = crate::serde_impl::to_vec_limited(
                value,
                &EncodeOptions::PREFERRED,
                Vec::new(),
                DEFAULT_MAX_ITEM_SIZE,
            )?;
            write_charged(&mut writer, &buf, &mut Budget::default()).await
        }

        /// Reads a CBOR sequence (RFC 8742) item by item.
        ///
        /// The same limits and errors as the sync
        /// [`io::SequenceReader`](crate::io::SequenceReader), with stream
        /// offsets. The read methods are cancel-safe: if a future is
        /// dropped before it completes, no data is lost and the next call
        /// continues the item. They yield to the executor after a bounded
        /// number of inner reads.
        #[derive(Debug)]
        pub struct SequenceReader<R> {
            reader: R,
            opts: DecodeOptions,
            pump: Pump,
            scratch: Vec<u8>,
            coop: crate::async_io::Coop,
        }

        impl<R: AsyncRead + Unpin> SequenceReader<R> {
            /// A reader with [`DecodeOptions::STRICT`].
            pub fn new(reader: R) -> Self {
                SequenceReader::with_options(reader, DecodeOptions::STRICT)
            }

            /// A reader with `opts`.
            pub fn with_options(reader: R, opts: DecodeOptions) -> Self {
                let pump = Pump::new(&opts);
                SequenceReader {
                    reader,
                    opts,
                    pump,
                    scratch: Vec::new(),
                    coop: crate::async_io::Coop::default(),
                }
            }

            /// The bytes of the next data item, with its stream offset;
            /// `None` at the end of the stream (frame-only: the item is not
            /// decoded). Only well-formedness and the limits are checked;
            /// errors are those of slice decoding (see the module docs).
            /// Cancel-safe.
            pub async fn read_raw(&mut self) -> Result<Option<(Vec<u8>, u64)>, Error> {
                let mut budget = Budget::default();
                loop {
                    if let Some(frame) = self.coop.take_frame() {
                        return Ok(Some(frame));
                    }
                    if self.coop.busy() {
                        match self.finish_work(&mut budget).await? {
                            crate::async_io::Got::Typed(item, at) => return Ok(Some((item, at))),
                            // Not left by any method (values are returned
                            // as soon as they are complete).
                            crate::async_io::Got::Value(_) | crate::async_io::Got::Nothing => {
                                continue;
                            }
                        }
                    }
                    match next_frame(
                        &mut self.reader,
                        &mut self.pump,
                        &mut self.scratch,
                        &self.opts,
                        &mut self.coop,
                        &mut budget,
                    )
                    .await
                    {
                        Ok(frame) => return Ok(frame),
                        Err(Some(e)) => return Err(e),
                        Err(None) => {}
                    }
                }
            }

            /// Runs pending cooperative work to its end (an error, for
            /// `read_raw`).
            async fn finish_work(
                &mut self,
                budget: &mut Budget,
            ) -> Result<crate::async_io::Got, Error> {
                loop {
                    if let Some(r) = self.coop.step(&self.opts) {
                        return r;
                    }
                    budget.charge().await;
                }
            }

            /// Frames the next item and decodes (or, with `validate`, only
            /// checks) it cooperatively.
            async fn next_decoded(
                &mut self,
                validate: bool,
                budget: &mut Budget,
            ) -> Result<Option<crate::async_io::Got>, Error> {
                loop {
                    if !self.coop.busy() {
                        match next_frame(
                            &mut self.reader,
                            &mut self.pump,
                            &mut self.scratch,
                            &self.opts,
                            &mut self.coop,
                            budget,
                        )
                        .await
                        {
                            Ok(Some((item, at))) => {
                                self.coop.decode(&self.opts, item, at, validate)
                            }
                            Ok(None) => return Ok(None),
                            Err(Some(e)) => return Err(e),
                            Err(None) => {}
                        }
                    }
                    self.coop.prefer(validate);
                    match self.finish_work(budget).await? {
                        // Leftover work of a cancelled read of another kind.
                        crate::async_io::Got::Nothing => continue,
                        // Checked for a typed read that was cancelled:
                        // decode it now.
                        crate::async_io::Got::Typed(item, at) if !validate => {
                            self.coop.decode(&self.opts, item, at, false);
                        }
                        got => return Ok(Some(got)),
                    }
                }
            }

            /// The next data item, or `None` at the end of the stream.
            /// The value is built in bounded steps (yielding between them).
            /// Cancel-safe.
            pub async fn read_value(&mut self) -> Result<Option<Value>, Error> {
                self.read_value_with(&mut Budget::default()).await
            }

            async fn read_value_with(
                &mut self,
                budget: &mut Budget,
            ) -> Result<Option<Value>, Error> {
                match self.next_decoded(false, budget).await? {
                    Some(crate::async_io::Got::Value(v)) => Ok(Some(v)),
                    Some(crate::async_io::Got::Typed(..) | crate::async_io::Got::Nothing)
                    | None => Ok(None),
                }
            }

            /// The next data item deserialized as `T`, or `None` at the end
            /// of the stream.
            ///
            /// The item is framed and checked against the options in
            /// bounded steps; the deserialisation into `T` itself (serde
            /// visitors cannot be suspended) then runs in one step, over at
            /// most [`DecodeOptions::max_item_size`] bytes. To deserialise
            /// elsewhere (e.g. on a blocking thread), use
            /// [`read_raw`](Self::read_raw) and
            /// [`from_slice_with`](crate::from_slice_with). Cancel-safe.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub async fn deserialize<T: serde::de::DeserializeOwned>(
                &mut self,
            ) -> Result<Option<T>, Error> {
                self.deserialize_with(&mut Budget::default()).await
            }

            #[cfg(feature = "serde")]
            async fn deserialize_with<T: serde::de::DeserializeOwned>(
                &mut self,
                budget: &mut Budget,
            ) -> Result<Option<T>, Error> {
                match self.next_decoded(true, budget).await? {
                    Some(crate::async_io::Got::Typed(item, at)) => {
                        crate::serde_impl::from_slice_with(&item, &self.opts.prevalidated())
                            .map(Some)
                            .map_err(|e| e.shifted(at))
                    }
                    Some(crate::async_io::Got::Value(_) | crate::async_io::Got::Nothing) | None => {
                        Ok(None)
                    }
                }
            }

            /// Requires the end of the stream. Cancel-safe.
            pub async fn expect_end(&mut self) -> Result<(), Error> {
                self.expect_end_with(&mut Budget::default()).await
            }

            async fn expect_end_with(&mut self, budget: &mut Budget) -> Result<(), Error> {
                // An item read but not returned (a cancelled read), or bytes
                // already buffered, are trailing data; they stay for the
                // next read.
                if let Some(at) = self.coop.unread_at() {
                    return Err(Error::new(ErrorKind::TrailingData, at));
                }
                if self.coop.busy() {
                    // Only cleanup left: finish it first (bounded steps).
                    self.finish_work(budget).await?;
                }
                if !self.pump.buf.is_empty() {
                    return Err(Error::new(ErrorKind::TrailingData, self.pump.offset));
                }
                let mut b = [0u8; 1];
                loop {
                    match self.reader.read(&mut b).await {
                        Ok(0) => return Ok(()),
                        Ok(_) => {
                            // Kept for the next read.
                            self.pump.buf.push(b[0]);
                            return Err(Error::new(ErrorKind::TrailingData, self.pump.offset));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(Error::from(e).or_at(self.pump.offset)),
                    }
                    budget.charge().await;
                }
            }

            /// The stream offset of the next item.
            pub fn offset(&self) -> u64 {
                self.pump.offset
            }

            /// The options.
            pub fn options(&self) -> &DecodeOptions {
                &self.opts
            }

            /// The reader.
            pub fn get_ref(&self) -> &R {
                &self.reader
            }

            /// The reader. Reading from it directly desynchronizes the
            /// sequence.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.reader
            }

            /// The reader, positioned after the last complete item read.
            pub fn into_inner(self) -> R {
                self.reader
            }
        }

        /// Writes a CBOR sequence (RFC 8742) item by item.
        ///
        /// Values are encoded and written in pieces of at most 64 KiB.
        /// Serde items are serialized into memory first, up to
        /// [`max_item_size`](Self::max_item_size). The write methods are
        /// not cancel-safe: if a future is dropped (or the writer fails)
        /// before it completes, part of an item may have been written, and
        /// every later write fails with [`ErrorKind::Unsupported`] instead
        /// of continuing a corrupt sequence.
        #[derive(Debug)]
        pub struct SequenceWriter<W> {
            writer: W,
            opts: EncodeOptions,
            buf: Vec<u8>,
            max_item_size: usize,
            /// Work on a serialized item, left by a cancelled call.
            post: crate::async_io::Post,
            /// A write was cancelled part-way.
            poisoned: bool,
        }

        impl<W: AsyncWrite + Unpin> SequenceWriter<W> {
            /// A writer encoding with `opts`.
            pub fn new(writer: W, opts: EncodeOptions) -> Self {
                SequenceWriter {
                    writer,
                    opts,
                    buf: Vec::new(),
                    max_item_size: DEFAULT_MAX_ITEM_SIZE,
                    post: crate::async_io::Post::Idle,
                    poisoned: false,
                }
            }

            /// The limit on serde items, which are serialized into memory
            /// (default [`DEFAULT_MAX_ITEM_SIZE`]).
            #[must_use]
            pub fn max_item_size(mut self, bytes: usize) -> Self {
                self.max_item_size = bytes;
                self
            }

            /// Finishes dropping what a cancelled call left, in bounded
            /// steps, then fails if an earlier write was cancelled.
            async fn ready(&mut self, budget: &mut Budget) -> Result<(), Error> {
                while !self.post.drop_some() {
                    budget.charge().await;
                }
                if self.poisoned {
                    return Err(Error::without_offset(ErrorKind::Unsupported {
                        reason: "an earlier write was cancelled part-way",
                    }));
                }
                Ok(())
            }

            /// Writes one item. Not cancel-safe.
            pub async fn write_value(&mut self, value: &Value) -> Result<(), Error> {
                let mut budget = Budget::default();
                self.ready(&mut budget).await?;
                self.poisoned = true;
                stream_value(
                    &mut self.writer,
                    value,
                    &self.opts,
                    &mut self.buf,
                    &mut budget,
                )
                .await?;
                self.poisoned = false;
                Ok(())
            }

            /// Serializes one item (into memory, up to
            /// [`max_item_size`](Self::max_item_size), then written). Not
            /// cancel-safe.
            ///
            /// With options beyond plain preferred serialization (other
            /// than `self_described`, which only adds the tag head), the
            /// serialized item is then decoded and re-encoded with them in
            /// bounded steps that yield to the executor; that state is
            /// kept in the writer, so if the call is cancelled before
            /// anything is written, the next call drops it in bounded
            /// steps and continues.
            ///
            /// `value`'s `Serialize` runs synchronously inside this call and
            /// its own work is not bounded here (only the bytes it emits
            /// are); for a [`Value`] use [`write_value`](Self::write_value)
            /// or [`Value::serialize_with`](crate::Value::serialize_with),
            /// which are bounded.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub async fn serialize<T: serde::Serialize + ?Sized>(
                &mut self,
                value: &T,
            ) -> Result<(), Error> {
                let mut budget = Budget::default();
                self.ready(&mut budget).await?;
                let limit = self.max_item_size;
                let buf = core::mem::take(&mut self.buf);
                // The caller's serialization: synchronous.
                let plain = crate::serde_impl::to_vec_plain_limited(value, &self.opts, buf, limit)?;
                let tagged = self.opts.is_self_described();
                if self.opts.clone().self_described(false).is_plain_preferred() {
                    // Plain preferred serialization, maybe self-described:
                    // written as it is, after the tag head.
                    const TAG: [u8; 3] = [0xd9, 0xd9, 0xf7];
                    if tagged && plain.len() > limit.saturating_sub(TAG.len()) {
                        self.buf = plain;
                        return Err(Error::without_offset(ErrorKind::ItemTooLarge { limit }));
                    }
                    self.poisoned = true;
                    let r = async {
                        if tagged {
                            write_charged(&mut self.writer, &TAG, &mut budget).await?;
                        }
                        write_charged(&mut self.writer, &plain, &mut budget).await
                    }
                    .await;
                    self.buf = plain;
                    r?;
                    self.poisoned = false;
                    return Ok(());
                }
                // Otherwise the item is decoded back and re-encoded with
                // the options, in bounded steps; the state is kept in the
                // writer, so a cancelled call leaves it to be dropped in
                // bounded steps by the next one.
                let r = self.reencode(plain, limit, &mut budget).await;
                // The temporary value is dropped in bounded steps.
                while !self.post.drop_some() {
                    budget.charge().await;
                }
                let out = r?;
                self.poisoned = true;
                let r = write_charged(&mut self.writer, &out, &mut budget).await;
                self.buf = out;
                r?;
                self.poisoned = false;
                Ok(())
            }

            /// Decodes `plain` and re-encodes it with the writer's options
            /// (at most `limit` bytes), cooperatively.
            #[cfg(feature = "serde")]
            async fn reencode(
                &mut self,
                plain: Vec<u8>,
                limit: usize,
                budget: &mut Budget,
            ) -> Result<Vec<u8>, Error> {
                use crate::async_io::Post;
                let lossless = &crate::DecodeOptions::UNLIMITED;
                self.post = Post::Decode {
                    plain,
                    m: alloc::boxed::Box::new(crate::decode::Machine::new(lossless, 0)),
                };
                let (value, mut out) = loop {
                    let Post::Decode { plain, m } = &mut self.post else {
                        return Err(Error::without_offset(ErrorKind::UnexpectedEof));
                    };
                    let mut units = crate::async_io::FILL;
                    match m.step(plain, lossless, &mut units) {
                        Ok(crate::decode::Step::Pending) => budget.charge().await,
                        Ok(crate::decode::Step::Done(v, _)) => {
                            // The buffer is reused for the output.
                            let mut out = core::mem::take(plain);
                            out.clear();
                            break (v, out);
                        }
                        Err(e) => return Err(e),
                    }
                };
                self.post = Post::Encode(value);
                let Post::Encode(value) = &self.post else {
                    return Err(Error::without_offset(ErrorKind::UnexpectedEof));
                };
                let mut e = ValueEncoder::new(&self.opts, value);
                let r = loop {
                    let done = e.fill(&mut out, crate::async_io::FILL);
                    budget.charge().await;
                    if out.len() > limit {
                        break Err(Error::without_offset(ErrorKind::ItemTooLarge { limit }));
                    }
                    if done {
                        break Ok(());
                    }
                };
                while !e.release_some(crate::async_io::FILL) {
                    budget.charge().await;
                }
                drop(e);
                self.post.abandon();
                r.map(|()| out)
            }

            /// Flushes the writer. Cancel-safe.
            pub async fn flush(&mut self) -> Result<(), Error> {
                self.writer.flush().await?;
                Ok(())
            }

            /// The writer.
            pub fn get_ref(&self) -> &W {
                &self.writer
            }

            /// The writer.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.writer
            }

            /// The writer.
            pub fn into_inner(self) -> W {
                self.writer
            }
        }
    };
}
