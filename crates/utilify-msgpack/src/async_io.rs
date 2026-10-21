//! Runtime-agnostic async driver shared by the `tokio` and `futures-io`
//! modules.
//!
//! - **Budget:** every future charges one unit per inner I/O call (short
//!   reads and writes and `Interrupted` included) and per bounded piece of
//!   encoding or validation work, and yields (wake, `Pending`) every
//!   [`BUDGET`] units, so always-ready or one-byte-at-a-time I/O cannot
//!   keep one poll running.
//! - **Progress in the adapter:** [`ValueReader`]s keep the bytes of a
//!   message read so far; `ValueWriter`s keep how many bytes of the object
//!   being written the inner writer accepted (and a hash of them), so
//!   dropping a future never loses or duplicates data silently.
//!
//! [`ValueReader`]: crate::tokio::ValueReader

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use alloc::vec::Vec;

use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::error::{DecodeError, EncodeError, EncodeErrorKind};
use crate::frame::MessageBuf;
use crate::value::{Children, Value};

/// Units of work (inner calls, pieces of encoding) per poll.
pub(crate) const BUDGET: u32 = 64;

/// Size of the writers' staging buffer.
const WRITE_BUF: usize = 8 * 1024;

/// Work units per unit of budget in the writers' upfront validation: a
/// value or an unwound frame costs 1, and every 64 bytes of a string
/// another 1 (so a unit is at most about 64 KiB of UTF-8 checking).
const CHECK_STEP: usize = 1024;

/// Values and unwound frames the writers' encoder handles per piece (one
/// unit of budget).
const PRODUCE_WORK: usize = 1024;

/// Objects decoded per unit of budget by the async readers.
pub(crate) const DECODE_ITEMS: usize = 1024;

/// Bytes of a string, binary or extension handled per unit of budget (by
/// the readers' decoding and the writers' validation).
pub(crate) const DECODE_CHUNK: usize = 64 * 1024;

/// Values queued for dismantling: abandoned partial trees are taken apart
/// a bounded number of nodes per unit of budget instead of being dropped
/// in one go.
#[derive(Debug)]
pub(crate) enum Pending {
    Values(Vec<Value>),
    Pairs(Vec<(Value, Value)>),
    /// A whole abandoned decoder, moved here in O(1); its frames come out
    /// one per node of work.
    Stepper(crate::decode::Stepper),
}

/// Nodes dismantled per unit of budget.
const CLEANUP_STEP: usize = 1024;

/// A queue of partial trees to drop cooperatively.
#[derive(Debug, Default)]
pub(crate) struct Cleanup(Vec<Pending>);

impl Cleanup {
    /// Queues a decoder's partial tree.
    pub(crate) fn take_stepper(&mut self, st: crate::decode::Stepper) {
        self.0.push(Pending::Stepper(st));
    }

    /// Dismantles everything queued, [`CLEANUP_STEP`] nodes per unit of
    /// budget. Cancel-safe: what is left stays queued.
    pub(crate) async fn run(&mut self, budget: &mut Budget) {
        while !self.0.is_empty() {
            budget.spend().await;
            for _ in 0..CLEANUP_STEP {
                let Some(top) = self.0.last_mut() else { break };
                let node = match top {
                    Pending::Values(list) => list.pop(),
                    Pending::Pairs(pairs) => pairs.pop().map(|(k, v)| {
                        self.0.push(Pending::Values(alloc::vec![v]));
                        k
                    }),
                    Pending::Stepper(st) => match st.pop_part() {
                        Some(part) => {
                            self.0.push(part);
                            continue;
                        }
                        None => None,
                    },
                };
                match node {
                    None => {
                        self.0.pop();
                    }
                    // Containers give up their items (no recursion, no
                    // pass over them here); leaves are freed.
                    Some(Value::Array(a)) => self.0.push(Pending::Values(a.into_vec())),
                    Some(Value::Map(m)) => self.0.push(Pending::Pairs(m.into_vec())),
                    Some(leaf) => drop(leaf),
                }
            }
        }
    }
}

/// Decodes a complete message in bounded steps, the progress kept in
/// `state` (which the caller keeps across cancellation).
pub(crate) async fn decode_message(
    bytes: &[u8],
    state: &mut crate::decode::Stepper,
    opts: &DecodeOptions,
    budget: &mut Budget,
) -> Result<Value, DecodeError> {
    loop {
        budget.spend().await;
        if let Some(v) = state.step(bytes, opts, DECODE_ITEMS, DECODE_CHUNK)? {
            return Ok(v);
        }
    }
}

/// An async byte source: one inner read per call.
pub(crate) trait Source {
    fn read_some<'a>(&'a mut self, buf: &'a mut [u8]) -> impl Future<Output = io::Result<usize>>;
}

/// An async byte sink: one inner write (or flush) per call.
pub(crate) trait Sink {
    fn write_some<'a>(&'a mut self, buf: &'a [u8]) -> impl Future<Output = io::Result<usize>>;
    fn flush_inner(&mut self) -> impl Future<Output = io::Result<()>>;
}

/// The work budget of one future: yields every [`BUDGET`] units.
#[derive(Default)]
pub(crate) struct Budget(u32);

impl Budget {
    pub(crate) async fn spend(&mut self) {
        self.0 += 1;
        if self.0 >= BUDGET {
            self.0 = 0;
            YieldNow(false).await;
        }
    }
}

/// Pending once (after waking the task), then ready.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

// ---------------------------------------------------------------- reading

/// Reads the bytes of exactly one object into `state` (kept by the caller
/// across cancellation), returning them once complete, or `None` at a
/// clean end of input. Offsets in errors are relative to the object.
pub(crate) async fn read_message<S: Source>(
    src: &mut S,
    state: &mut Option<MessageBuf>,
    opts: &DecodeOptions,
    budget: &mut Budget,
) -> Result<Option<Vec<u8>>, DecodeError> {
    loop {
        // Charged before the read, so no yield separates a completed read
        // from recording it in `state`.
        budget.spend().await;
        let msg = state.get_or_insert_with(|| MessageBuf::new(opts));
        let at = msg.len();
        let buf = match msg.want() {
            Ok(Some(buf)) => buf,
            Ok(None) => return Ok(state.take().map(MessageBuf::into_bytes)),
            Err(e) => {
                *state = None;
                return Err(e);
            }
        };
        // A read future dropped while pending consumed nothing; a ready one
        // is recorded before any other await.
        let r = src.read_some(buf).await;
        let msg = state.as_mut().expect("message state");
        match r {
            Ok(0) => {
                let e = msg.eof();
                *state = None;
                return match e {
                    None => Ok(None),
                    Some(e) => Err(e),
                };
            }
            Ok(n) => msg.got(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                *state = None;
                return Err(DecodeError::io(e, at));
            }
        }
    }
}

// ---------------------------------------------------------------- writing

/// Progress of an object whose writing was interrupted: bytes the inner
/// writer accepted, their FNV-1a hash (a diagnostic for streamed values),
/// and, for objects that were encoded in memory first (serde), the whole
/// encoding, so a retry can be checked byte for byte and finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Partial {
    pub(crate) accepted: u64,
    hash: u64,
    retained: Option<Vec<u8>>,
}

use crate::encode::{FNV_OFFSET, fnv1a as fnv};

/// Produces an encoding piece by piece (each piece bounded work).
pub(crate) trait Produce {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, EncodeError>;
}

/// Encodes a checked `Value` lazily: headers and small items gather in an
/// 8 KiB buffer; large payloads are passed through from the value.
pub(crate) struct ValueProducer<'v> {
    opts: EncodeOptions,
    stack: Vec<Children<'v>>,
    next: Option<&'v Value>,
    buf: Vec<u8>,
    payload: &'v [u8],
}

impl<'v> ValueProducer<'v> {
    pub(crate) fn new(value: &'v Value, opts: EncodeOptions) -> Self {
        ValueProducer {
            opts,
            stack: Vec::new(),
            next: Some(value),
            buf: Vec::new(),
            payload: &[],
        }
    }

    /// The next value in wire order, `Err(())` after `work` frame pops
    /// (more remain), or `Ok(None)` at the end.
    fn advance(&mut self, work: &mut usize) -> Result<Option<&'v Value>, ()> {
        loop {
            if let Some(v) = self.next.take() {
                return Ok(Some(v));
            }
            let Some(top) = self.stack.last_mut() else {
                return Ok(None);
            };
            match top.next() {
                Some(child) => self.next = Some(child),
                None => {
                    self.stack.pop();
                    // Unwinding deep nesting is work too.
                    if *work == 0 {
                        return Err(());
                    }
                    *work -= 1;
                }
            }
        }
    }
}

impl Produce for ValueProducer<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, EncodeError> {
        if !self.payload.is_empty() {
            let n = self.payload.len().min(WRITE_BUF);
            let (piece, rest) = self.payload.split_at(n);
            self.payload = rest;
            return Ok(Some(piece));
        }
        self.buf.clear();
        // At most PRODUCE_WORK values and frame pops per piece (a piece may
        // come out empty when only frames were unwound).
        let mut work = PRODUCE_WORK;
        while self.buf.len() < WRITE_BUF && work > 0 {
            work -= 1;
            let v = match self.advance(&mut work) {
                Ok(Some(v)) => v,
                Ok(None) => break,
                Err(()) => return Ok(Some(&self.buf[..])),
            };
            let payload = self.opts.write_head(&mut self.buf, v)?;
            if let Some(c) = Children::of(v) {
                self.stack.push(c);
            }
            if self.buf.len() + payload.len() <= WRITE_BUF {
                self.buf.extend_from_slice(payload);
            } else {
                self.payload = payload;
                break;
            }
        }
        if self.buf.is_empty() && self.next.is_none() && self.stack.is_empty() {
            return Ok(None);
        }
        Ok(Some(&self.buf[..]))
    }
}

/// Checks `value` as the encoder would, [`CHECK_STEP`] values per unit of
/// budget, before anything is written.
pub(crate) async fn check_value(
    value: &Value,
    opts: &EncodeOptions,
    budget: &mut Budget,
) -> Result<(), EncodeError> {
    let mut stack: Vec<Children<'_>> = Vec::new();
    let mut next = Some(value);
    let mut steps = 0;
    loop {
        let v = match next.take() {
            Some(v) => v,
            None => match stack.last_mut() {
                None => return Ok(()),
                Some(top) => match top.next() {
                    Some(c) => c,
                    None => {
                        stack.pop();
                        // Unwinding is charged like a value.
                        steps += 1;
                        if steps >= CHECK_STEP {
                            steps = 0;
                            budget.spend().await;
                        }
                        continue;
                    }
                },
            },
        };
        match v {
            // Long strings: UTF-8 checked in pieces, each charged.
            Value::String(st) if st.len() > DECODE_CHUNK && !opts.allow_invalid_utf8 => {
                crate::encode::len32("string", st.len())?;
                let b = st.as_bytes();
                let mut valid = 0;
                while valid < b.len() {
                    budget.spend().await;
                    let end = b.len().min(valid + DECODE_CHUNK);
                    match core::str::from_utf8(&b[valid..end]) {
                        Ok(_) => valid = end,
                        Err(e) if e.error_len().is_none() && end < b.len() => {
                            valid += e.valid_up_to()
                        }
                        Err(_) => return Err(EncodeError::new(EncodeErrorKind::InvalidUtf8)),
                    }
                }
            }
            _ => opts.check_node(v)?,
        }
        if let Some(c) = Children::of(v) {
            stack.push(c);
        }
        steps += 1 + match v {
            Value::String(st) => st.len() / 64,
            _ => 0,
        };
        if steps >= CHECK_STEP {
            steps = 0;
            budget.spend().await;
        }
    }
}

/// Writes what `produce` yields, resuming an interrupted object.
///
/// If `state` records a partial object, its first `accepted` bytes are
/// produced again but not written. The caller promises the value encodes
/// byte for byte as the interrupted one; where the interrupted object's
/// bytes were retained they are compared exactly, otherwise the skipped
/// prefix is compared with the recorded hash (which catches most mistakes
/// but proves nothing). A difference found is
/// [`EncodeErrorKind::ResumeMismatch`]. Progress is recorded in `state`
/// right after every inner write, with no await in between.
pub(crate) async fn write_object<S: Sink, P: Produce>(
    sink: &mut S,
    state: &mut Option<Partial>,
    mut produce: P,
    budget: &mut Budget,
) -> Result<(), EncodeError> {
    let skip = state.as_ref().map_or(0, |p| p.accepted);
    let mut produced: u64 = 0;
    let mut prefix = FNV_OFFSET;
    while let Some(piece) = produce.next_piece()? {
        budget.spend().await;
        let mut piece = piece;
        if let Some(retained) = state.as_ref().and_then(|p| p.retained.as_deref()) {
            // Exact: the whole encoding must equal the retained bytes.
            let at = usize::try_from(produced).unwrap_or(usize::MAX);
            if retained.get(at..at.saturating_add(piece.len())) != Some(piece) {
                return Err(mismatch(skip));
            }
        }
        if produced < skip {
            let k = usize::try_from(skip - produced).map_or(piece.len(), |s| s.min(piece.len()));
            prefix = fnv(prefix, &piece[..k]);
            produced += k as u64;
            piece = &piece[k..];
            if produced == skip && state.as_ref().map(|p| p.hash) != Some(prefix) {
                return Err(mismatch(skip));
            }
        }
        while !piece.is_empty() {
            budget.spend().await;
            let r = sink.write_some(piece).await;
            match r {
                Ok(0) => return Err(EncodeError::from(io::Error::from(io::ErrorKind::WriteZero))),
                Ok(n) => {
                    let p = state.get_or_insert(Partial {
                        accepted: 0,
                        hash: FNV_OFFSET,
                        retained: None,
                    });
                    p.accepted += n as u64;
                    p.hash = fnv(p.hash, &piece[..n]);
                    produced += n as u64;
                    piece = &piece[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(EncodeError::from(e)),
            }
        }
    }
    let retained_len = state
        .as_ref()
        .and_then(|p| p.retained.as_ref())
        .map(|r| r.len() as u64);
    if produced < skip || retained_len.is_some_and(|n| n != produced) {
        return Err(mismatch(skip));
    }
    *state = None;
    Ok(())
}

/// Writes an encoding built in memory (serde), keeping it in `state`
/// until it is completely written: after an interruption, a retry must
/// produce the same bytes exactly (else
/// [`EncodeErrorKind::ResumeMismatch`]), and only the rest is written.
#[cfg(feature = "serde")]
pub(crate) async fn write_retained<S: Sink>(
    sink: &mut S,
    state: &mut Option<Partial>,
    bytes: Vec<u8>,
    budget: &mut Budget,
) -> Result<(), EncodeError> {
    match state {
        Some(p) => {
            // Compared in pieces of WRITE_BUF, each charged; nothing changes
            // until the comparison is complete.
            let mut at = 0;
            match &p.retained {
                Some(r) => {
                    if r.len() != bytes.len() {
                        return Err(mismatch(p.accepted));
                    }
                    while at < bytes.len() {
                        budget.spend().await;
                        let end = bytes.len().min(at + WRITE_BUF);
                        if r[at..end] != bytes[at..end] {
                            return Err(mismatch(p.accepted));
                        }
                        at = end;
                    }
                }
                // Interrupted while streamed: compare what can be compared.
                None => {
                    let skip = usize::try_from(p.accepted).unwrap_or(usize::MAX);
                    if bytes.len() < skip {
                        return Err(mismatch(p.accepted));
                    }
                    let mut h = FNV_OFFSET;
                    while at < skip {
                        budget.spend().await;
                        let end = skip.min(at + WRITE_BUF);
                        h = fnv(h, &bytes[at..end]);
                        at = end;
                    }
                    if h != p.hash {
                        return Err(mismatch(p.accepted));
                    }
                }
            }
            p.retained = Some(bytes);
        }
        None => {
            *state = Some(Partial {
                accepted: 0,
                hash: FNV_OFFSET,
                retained: Some(bytes),
            });
        }
    }
    loop {
        let p = state.as_mut().expect("partial");
        let retained = p.retained.as_deref().unwrap_or_default();
        let at = usize::try_from(p.accepted).unwrap_or(usize::MAX);
        if at >= retained.len() {
            *state = None;
            return Ok(());
        }
        let end = retained.len().min(at + WRITE_BUF);
        budget.spend().await;
        let p = state.as_mut().expect("partial");
        let retained = p.retained.as_deref().unwrap_or_default();
        match sink.write_some(&retained[at..end]).await {
            Ok(0) => return Err(EncodeError::from(io::Error::from(io::ErrorKind::WriteZero))),
            Ok(n) => {
                p.hash = fnv(p.hash, &retained[at..at + n]);
                p.accepted += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(EncodeError::from(e)),
        }
    }
}

fn mismatch(written: u64) -> EncodeError {
    EncodeError::new(EncodeErrorKind::ResumeMismatch { written })
}

/// Flushes the inner writer, retrying `Interrupted` within the budget.
pub(crate) async fn flush<S: Sink>(sink: &mut S, budget: &mut Budget) -> Result<(), EncodeError> {
    loop {
        budget.spend().await;
        let r = sink.flush_inner().await;
        match r {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(EncodeError::from(e)),
        }
    }
}

/// Generates the public async API over one runtime's traits.
macro_rules! async_api {
    ($rt:literal, $module:literal, $read:path, $write:path, $wrap:ident) => {
        use alloc::vec::Vec;

        use crate::async_io::{
            Budget, Partial, ValueProducer, check_value, read_message, write_object,
        };
        use crate::decode::DecodeOptions;
        use crate::encode::EncodeOptions;
        use crate::error::{DecodeError, DecodeErrorKind, EncodeError};
        use crate::frame::MessageBuf;
        use crate::value::Value;

        #[doc = concat!("Reads and decodes one object from an ", $rt, " reader with the strict")]
        /// [`DecodeOptions`], consuming exactly its bytes (the async
        /// [`decode_from_reader`](crate::decode_from_reader)).
        ///
        /// **Not cancel-safe:** bytes read before the future is dropped are
        /// lost. Use [`ValueReader::read_value`] to keep them.
        pub async fn decode_from_reader<R: $read + Unpin + ?Sized>(
            reader: &mut R,
        ) -> Result<Value, DecodeError> {
            decode_from_reader_with(reader, &DecodeOptions::STRICT).await
        }

        /// [`decode_from_reader`] with `opts` (limits included). **Not
        /// cancel-safe** (see [`decode_from_reader`]).
        pub async fn decode_from_reader_with<R: $read + Unpin + ?Sized>(
            reader: &mut R,
            opts: &DecodeOptions,
        ) -> Result<Value, DecodeError> {
            let mut state = None;
            let mut budget = Budget::default();
            match read_message(&mut $wrap(reader), &mut state, opts, &mut budget).await? {
                Some(bytes) => {
                    let mut stepper = crate::decode::Stepper::default();
                    let r =
                        crate::async_io::decode_message(&bytes, &mut stepper, opts, &mut budget)
                            .await;
                    if r.is_err() {
                        // Dismantle the partial tree in bounded steps
                        // before returning the error.
                        let mut cleanup = crate::async_io::Cleanup::default();
                        cleanup.take_stepper(stepper);
                        cleanup.run(&mut budget).await;
                    }
                    r
                }
                None => Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
            }
        }

        /// Encodes `value` (smallest form, iteratively) while writing it
        /// through an 8 KiB buffer (large strings and binaries go straight
        /// from the value); checked before the first write; does not flush.
        ///
        /// **Not cancel-safe:** if the future is dropped after writing
        /// began, part of the object is on the stream and the progress is
        /// lost. Use [`ValueWriter::write_value`] to resume instead.
        pub async fn encode_to_writer<W: $write + Unpin + ?Sized>(
            writer: &mut W,
            value: &Value,
        ) -> Result<(), EncodeError> {
            encode_to_writer_with(writer, value, &EncodeOptions::SMALLEST).await
        }

        /// [`encode_to_writer`] with `opts`. **Not cancel-safe** (see
        /// [`encode_to_writer`]).
        pub async fn encode_to_writer_with<W: $write + Unpin + ?Sized>(
            writer: &mut W,
            value: &Value,
            opts: &EncodeOptions,
        ) -> Result<(), EncodeError> {
            let mut budget = Budget::default();
            check_value(value, opts, &mut budget).await?;
            let mut state = None;
            let producer = ValueProducer::new(value, *opts);
            write_object(&mut $wrap(writer), &mut state, producer, &mut budget).await
        }

        /// Reads one object (at most
        /// [`DecodeOptions::max_message_len`] bytes) and deserializes a `T`
        /// from it (the async [`from_reader`](crate::from_reader)).
        ///
        /// Framing is cooperative, but serde deserializes synchronously:
        /// the final poll runs `T`'s deserialization of the whole object in
        /// one step, bounded by [`DecodeOptions::max_message_len`] (16 MiB
        /// by default). For short polls use [`ValueReader::read_message`]
        /// (frame only) or [`ValueReader::read_value`].
        ///
        /// **Not cancel-safe:** bytes read before the future is dropped are
        /// lost. Use [`ValueReader::read`] to keep them.
        #[cfg(feature = "serde")]
        pub async fn from_reader<R: $read + Unpin + ?Sized, T: serde::de::DeserializeOwned>(
            reader: &mut R,
        ) -> Result<T, DecodeError> {
            from_reader_with(reader, &DecodeOptions::STRICT).await
        }

        /// [`from_reader`] with `opts`. **Not cancel-safe** (see
        /// [`from_reader`]).
        #[cfg(feature = "serde")]
        pub async fn from_reader_with<R: $read + Unpin + ?Sized, T: serde::de::DeserializeOwned>(
            reader: &mut R,
            opts: &DecodeOptions,
        ) -> Result<T, DecodeError> {
            let mut state = None;
            let mut budget = Budget::default();
            match read_message(&mut $wrap(reader), &mut state, opts, &mut budget).await? {
                Some(bytes) => crate::from_slice_with(&bytes, opts),
                None => Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
            }
        }

        /// Serializes `value` and writes it; does not flush (the async
        /// [`to_writer`](crate::to_writer)). Serde serializes synchronously,
        /// so the encoding is built in memory first, up to
        /// [`EncodeOptions::max_message_len`] (16 MiB by default; larger
        /// values are [`EncodeErrorKind::MessageTooLong`](crate::EncodeErrorKind::MessageTooLong)).
        /// The caller's `Serialize` runs in one poll and its work is not
        /// bounded by the writer's budget (only the writing is); for
        /// [`Value`] use [`encode_to_writer`], which is budgeted throughout.
        ///
        /// **Not cancel-safe** (see [`encode_to_writer`]); use
        /// [`ValueWriter::write`] to resume instead.
        #[cfg(feature = "serde")]
        pub async fn to_writer<W: $write + Unpin + ?Sized, T: serde::Serialize + ?Sized>(
            writer: &mut W,
            value: &T,
        ) -> Result<(), EncodeError> {
            to_writer_with(writer, value, &EncodeOptions::SMALLEST).await
        }

        /// [`to_writer`] with `opts`. **Not cancel-safe.**
        #[cfg(feature = "serde")]
        pub async fn to_writer_with<W: $write + Unpin + ?Sized, T: serde::Serialize + ?Sized>(
            writer: &mut W,
            value: &T,
            opts: &EncodeOptions,
        ) -> Result<(), EncodeError> {
            let bytes = crate::serde_impl::ser::serialize_limited(value, opts)?;
            let mut state = None;
            let mut budget = Budget::default();
            crate::async_io::write_retained(&mut $wrap(writer), &mut state, bytes, &mut budget)
                .await
        }

        #[doc = concat!("A MessagePack stream read one object at a time from an ", $rt, " reader")]
        /// (the async [`ValueReader`](crate::ValueReader)). Errors carry
        /// stream offsets.
        ///
        /// The bytes of an object read so far live here, not in the
        /// future: its reading methods are **cancel-safe** (drop a
        /// `read_value` future and call it again to continue the same
        /// object).
        #[derive(Debug)]
        pub struct ValueReader<R> {
            reader: R,
            opts: DecodeOptions,
            position: usize,
            pending: Option<MessageBuf>,
            /// A complete message being decoded, and the decoder's state.
            decoding: Option<(Vec<u8>, crate::decode::Stepper)>,
            /// Partial trees of abandoned decodes, dismantled in bounded
            /// steps at the start of the next call.
            cleanup: crate::async_io::Cleanup,
        }

        impl<R: $read + Unpin> ValueReader<R> {
            /// A reader with the strict [`DecodeOptions`].
            pub fn new(reader: R) -> Self {
                Self::with_options(reader, DecodeOptions::STRICT)
            }

            /// A reader with `opts`.
            pub fn with_options(reader: R, opts: DecodeOptions) -> Self {
                ValueReader {
                    reader,
                    opts,
                    position: 0,
                    pending: None,
                    decoding: None,
                    cleanup: crate::async_io::Cleanup::default(),
                }
            }

            /// The bytes of the next object, once all have arrived.
            async fn next_message(
                &mut self,
                budget: &mut Budget,
            ) -> Result<Option<Vec<u8>>, DecodeError> {
                let base = self.position;
                read_message(
                    &mut $wrap(&mut self.reader),
                    &mut self.pending,
                    &self.opts,
                    budget,
                )
                .await
                .map_err(|e| e.shifted(base))
            }

            /// The raw bytes of the next object (framed, not decoded), or
            /// `None` at a clean end of input: the frame-only method, for
            /// deserializing elsewhere (e.g. on a blocking thread).
            ///
            /// **Cancel-safe:** bytes read before the future is dropped are
            /// kept, and the next call continues the same object. If a
            /// `read_value` was interrupted while decoding, its bytes are
            /// returned here and the values it had built are dismantled in
            /// bounded steps at the start of the next call.
            pub async fn read_message(&mut self) -> Result<Option<Vec<u8>>, DecodeError> {
                let mut budget = Budget::default();
                self.cleanup.run(&mut budget).await;
                let bytes = match self.decoding.take() {
                    // A `read_value` was interrupted while decoding: its
                    // partial tree is dismantled in steps, later.
                    Some((bytes, stepper)) => {
                        self.cleanup.take_stepper(stepper);
                        bytes
                    }
                    None => match self.next_message(&mut budget).await? {
                        Some(bytes) => bytes,
                        None => return Ok(None),
                    },
                };
                self.position += bytes.len();
                Ok(Some(bytes))
            }

            /// The next object, or `None` at a clean end of input. The
            /// object is decoded in bounded steps across polls.
            ///
            /// **Cancel-safe:** bytes read and decoding done before the
            /// future is dropped are kept, and the next call continues the
            /// same object. An object that is framed but does not decode
            /// (invalid UTF-8, say) is consumed, as by the sync reader; the
            /// error is returned at once, and the values decoded before it
            /// are dismantled in bounded steps at the start of the next call
            /// on this reader.
            pub async fn read_value(&mut self) -> Result<Option<Value>, DecodeError> {
                let base = self.position;
                let mut budget = Budget::default();
                self.cleanup.run(&mut budget).await;
                if self.decoding.is_none() {
                    match self.next_message(&mut budget).await? {
                        Some(bytes) => {
                            self.decoding = Some((bytes, crate::decode::Stepper::default()))
                        }
                        None => return Ok(None),
                    }
                }
                let (bytes, stepper) = self.decoding.as_mut().expect("message");
                let r =
                    crate::async_io::decode_message(bytes, stepper, &self.opts, &mut budget).await;
                let (bytes, stepper) = self.decoding.take().expect("message");
                self.position += bytes.len();
                if r.is_err() {
                    // The partial tree is dismantled in bounded steps at
                    // the start of the next call; the error is returned now.
                    self.cleanup.take_stepper(stepper);
                }
                r.map(Some).map_err(|e| e.shifted(base))
            }

            /// The next object deserialized as a `T`, or `None` at a clean
            /// end of input. **Cancel-safe** while reading (as
            /// [`read_value`](Self::read_value)).
            ///
            /// Framing is cooperative, but serde deserializes synchronously:
            /// the final poll runs `T`'s deserialization of the whole
            /// object in one step, bounded by
            /// [`DecodeOptions::max_message_len`] (16 MiB by default). To
            /// keep polls short, use [`read_message`](Self::read_message)
            /// and deserialize the bytes elsewhere, or
            /// [`read_value`](Self::read_value).
            #[cfg(feature = "serde")]
            pub async fn read<T: serde::de::DeserializeOwned>(
                &mut self,
            ) -> Result<Option<T>, DecodeError> {
                let base = self.position;
                let mut budget = Budget::default();
                self.cleanup.run(&mut budget).await;
                let bytes = match self.decoding.take() {
                    // A `read_value` was interrupted while decoding: finish
                    // that object as a `T` instead.
                    Some((bytes, stepper)) => {
                        self.cleanup.take_stepper(stepper);
                        bytes
                    }
                    None => match self.next_message(&mut budget).await? {
                        Some(bytes) => bytes,
                        None => return Ok(None),
                    },
                };
                self.position += bytes.len();
                crate::from_slice_with(&bytes, &self.opts)
                    .map(Some)
                    .map_err(|e| e.shifted(base))
            }

            /// Bytes of complete objects consumed from the stream so far
            /// (bytes of an object still being read are not counted).
            pub fn position(&self) -> usize {
                self.position
            }

            /// The underlying reader.
            pub fn get_ref(&self) -> &R {
                &self.reader
            }

            /// The underlying reader, mutably (reading from it between
            /// objects only).
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.reader
            }

            /// The underlying reader; the bytes of an incomplete object are
            /// dropped.
            pub fn into_inner(self) -> R {
                self.reader
            }
        }

        #[doc = concat!("Writes MessagePack objects to an ", $rt, " writer, streaming each")]
        /// through an 8 KiB buffer, with the progress of an interrupted
        /// object kept here.
        ///
        /// Its writing methods are **cancel-safe**: progress is recorded
        /// here after every inner write. If a future is dropped (or an I/O
        /// error occurs) after the inner writer accepted part of an object,
        /// [`partial`](Self::partial) reports how much, and calling a
        /// writing method again **with a value that encodes to the same
        /// bytes** writes only the rest:
        ///
        /// - [`write`](Self::write) (serde) keeps the interrupted object's
        ///   whole encoding (it is built in memory anyway) and compares the
        ///   retry's encoding with it byte for byte: any difference is
        ///   [`EncodeErrorKind::ResumeMismatch`](crate::EncodeErrorKind::ResumeMismatch).
        /// - [`write_value`](Self::write_value) streams, so it keeps only the
        ///   count and a 64-bit hash of the written prefix. The retry's
        ///   prefix is checked against the hash, which catches most
        ///   mistakes but does not prove the values equal: passing the same
        ///   value is the caller's responsibility (a different value with
        ///   the same prefix, say `"xyz"` after `"abc"` was cut after its
        ///   header, is written on). The hash is a diagnostic.
        ///
        /// [`discard_partial`](Self::discard_partial) gives up on an
        /// unfinished object instead.
        ///
        /// ```
        /// # tokio_test::block_on(async {
        #[doc = concat!("use utilify_msgpack::", $module, "::ValueWriter;")]
        /// let mut w = ValueWriter::new(Vec::new());
        /// w.write_value(&"abc".into()).await.unwrap();
        /// assert_eq!(w.into_inner(), [0xa3, b'a', b'b', b'c']);
        /// # });
        /// ```
        #[derive(Debug)]
        pub struct ValueWriter<W> {
            writer: W,
            opts: EncodeOptions,
            partial: Option<Partial>,
        }

        impl<W: $write + Unpin> ValueWriter<W> {
            /// A writer with [`EncodeOptions::SMALLEST`].
            pub fn new(writer: W) -> Self {
                Self::with_options(writer, EncodeOptions::SMALLEST)
            }

            /// A writer with `opts`.
            pub fn with_options(writer: W, opts: EncodeOptions) -> Self {
                ValueWriter {
                    writer,
                    opts,
                    partial: None,
                }
            }

            /// Writes `value` (checked first, in bounded steps); does not
            /// flush. **Cancel-safe** (see the type docs): a retry after an
            /// interruption must pass a value with a byte-identical
            /// encoding.
            pub async fn write_value(&mut self, value: &Value) -> Result<(), EncodeError> {
                let mut budget = Budget::default();
                check_value(value, &self.opts, &mut budget).await?;
                let producer = ValueProducer::new(value, self.opts);
                write_object(
                    &mut $wrap(&mut self.writer),
                    &mut self.partial,
                    producer,
                    &mut budget,
                )
                .await
            }

            /// Serializes `value` (in memory, up to
            /// [`EncodeOptions::max_message_len`]) and writes it; does not
            /// flush. **Cancel-safe** (see the type docs): after an
            /// interruption the encoding is kept here, and a retry must
            /// encode to exactly the same bytes. The caller's `Serialize`
            /// runs in one poll and its work is not bounded by the writer's
            /// budget; for [`Value`] use [`write_value`](Self::write_value),
            /// which is budgeted throughout.
            #[cfg(feature = "serde")]
            pub async fn write<T: serde::Serialize + ?Sized>(
                &mut self,
                value: &T,
            ) -> Result<(), EncodeError> {
                let bytes = crate::serde_impl::ser::serialize_limited(value, &self.opts)?;
                let mut budget = Budget::default();
                crate::async_io::write_retained(
                    &mut $wrap(&mut self.writer),
                    &mut self.partial,
                    bytes,
                    &mut budget,
                )
                .await
            }

            /// Flushes the inner writer. **Cancel-safe.**
            pub async fn flush(&mut self) -> Result<(), EncodeError> {
                let mut budget = Budget::default();
                crate::async_io::flush(&mut $wrap(&mut self.writer), &mut budget).await
            }

            /// Bytes of an unfinished object already accepted by the inner
            /// writer (after a dropped future or an I/O error), if any.
            pub fn partial(&self) -> Option<u64> {
                self.partial.as_ref().map(|p| p.accepted)
            }

            /// Forgets an unfinished object: the stream keeps its partial
            /// bytes, and the next write starts a new object.
            pub fn discard_partial(&mut self) {
                self.partial = None;
            }

            /// The underlying writer.
            pub fn get_ref(&self) -> &W {
                &self.writer
            }

            /// The underlying writer, mutably.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.writer
            }

            /// The underlying writer.
            pub fn into_inner(self) -> W {
                self.writer
            }
        }
    };
}

pub(crate) use async_api;
