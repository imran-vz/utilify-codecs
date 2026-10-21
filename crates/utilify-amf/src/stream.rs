//! Drivers that run the resumable decoders and encoders over readers and
//! writers.
//!
//! A decoder reports how many more bytes its current field needs; the
//! drivers read exactly that many (never past the end of the value) and
//! grow their buffer as bytes arrive, never from a declared length.

use alloc::vec::Vec;

use crate::read::{Cursor, Short, Step};
use crate::{Error, ErrorKind, Result};

/// Externalizable decisions, one list per object in the order they start.
#[cfg(feature = "serde")]
pub(crate) type Decisions = Vec<Vec<crate::PartKind>>;

/// A resumable decoder of one value at a time.
pub(crate) trait Resumable {
    type Output;

    /// Reads tokens from `cur` until the value is complete or the input
    /// runs out.
    fn run(&mut self, cur: &mut Cursor<'_>) -> Step<Self::Output>;

    /// Forgets the tables and any partial value.
    fn reset(&mut self);

    /// A decoder with these options.
    #[cfg(feature = "tokio-util")]
    fn fresh(options: &crate::DecodeOptions) -> Self;

    /// Whether a value is partly read.
    #[cfg(feature = "tokio-util")]
    fn in_value(&self) -> bool;

    /// Records externalizable decisions from now on.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    fn record_decisions(&mut self, on: bool);

    /// The externalizable decisions recorded since the last call.
    #[cfg_attr(not(any(feature = "tokio", feature = "futures-io")), allow(dead_code))]
    fn take_decisions(&mut self) -> Vec<Vec<crate::PartKind>>;

    /// Like [`reset`](Self::reset), moving the tables and any partial
    /// value to `trash` instead of dropping them.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn discard(&mut self, trash: &mut crate::trash::Trash);

    /// Moves a finished value to `trash`.
    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn shed(value: Self::Output, trash: &mut crate::trash::Trash);
}

impl Resumable for crate::amf0::Machine {
    type Output = crate::amf0::Value;

    fn run(&mut self, cur: &mut Cursor<'_>) -> Step<Self::Output> {
        crate::amf0::Machine::run_some(self, cur)
    }

    fn reset(&mut self) {
        crate::amf0::Machine::reset(self);
    }

    #[cfg(feature = "tokio-util")]
    fn fresh(options: &crate::DecodeOptions) -> Self {
        crate::amf0::Machine::new(options.clone())
    }

    #[cfg(feature = "tokio-util")]
    fn in_value(&self) -> bool {
        crate::amf0::Machine::in_value(self)
    }

    fn record_decisions(&mut self, on: bool) {
        crate::amf0::Machine::record_decisions(self, on);
    }

    fn take_decisions(&mut self) -> Vec<Vec<crate::PartKind>> {
        crate::amf0::Machine::take_decisions(self)
    }

    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn discard(&mut self, trash: &mut crate::trash::Trash) {
        crate::amf0::Machine::discard(self, trash);
    }

    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn shed(value: Self::Output, trash: &mut crate::trash::Trash) {
        trash.value0(value);
    }
}

impl Resumable for crate::amf3::Machine {
    type Output = crate::amf3::Value;

    fn run(&mut self, cur: &mut Cursor<'_>) -> Step<Self::Output> {
        crate::amf3::Machine::run_some(self, cur)
    }

    fn reset(&mut self) {
        crate::amf3::Machine::reset(self);
    }

    #[cfg(feature = "tokio-util")]
    fn fresh(options: &crate::DecodeOptions) -> Self {
        crate::amf3::Machine::new(options.clone())
    }

    #[cfg(feature = "tokio-util")]
    fn in_value(&self) -> bool {
        crate::amf3::Machine::in_value(self)
    }

    fn record_decisions(&mut self, on: bool) {
        crate::amf3::Machine::record_decisions(self, on);
    }

    fn take_decisions(&mut self) -> Vec<Vec<crate::PartKind>> {
        crate::amf3::Machine::take_decisions(self)
    }

    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn discard(&mut self, trash: &mut crate::trash::Trash) {
        crate::amf3::Machine::discard(self, trash);
    }

    #[cfg(any(feature = "tokio", feature = "futures-io"))]
    fn shed(value: Self::Output, trash: &mut crate::trash::Trash) {
        trash.value3(value);
    }
}

/// Size of the chunks read from a reader (and of the buffer async writers
/// fill before writing).
pub(crate) const CHUNK: usize = 8 * 1024;

/// The bytes of the value being read, and the decoder's progress in them.
pub(crate) struct Pending {
    pub(crate) buf: Vec<u8>,
    /// Start of the unconsumed bytes in `buf`.
    start: usize,
    /// Absolute offset of `buf[start]`.
    base: u64,
    /// Keep every byte of the value (for serde `from_reader`).
    record: bool,
    /// Most bytes kept when recording.
    limit: usize,
}

/// What a driver must do next.
pub(crate) enum Want<T> {
    Done(T),
    /// The decoder paused after its share of work: charge and go on.
    Pause,
    /// Read up to `need` more bytes; `at` is the offset for an EOF error.
    Read {
        need: usize,
        at: u64,
    },
}

impl Pending {
    pub(crate) fn new(record: bool) -> Self {
        Pending {
            buf: Vec::new(),
            start: 0,
            base: 0,
            record,
            limit: usize::MAX,
        }
    }

    /// Records the value's bytes, at most `limit` of them.
    #[cfg_attr(
        not(any(
            all(feature = "serde", feature = "std"),
            feature = "tokio",
            feature = "futures-io"
        )),
        allow(dead_code)
    )]
    pub(crate) fn recording(limit: usize) -> Self {
        Pending {
            limit,
            ..Pending::new(true)
        }
    }

    /// Appends bytes read, within the recording limit.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<()> {
        if self.record && bytes.len() > self.limit - self.buf.len().min(self.limit) {
            return Err(Error::new(ErrorKind::MessageTooLong { limit: self.limit }));
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// Runs the decoder over the buffered bytes. When the value ends (or
    /// fails) the decoder is reset if `reset`; otherwise the caller must
    /// reset or discard it.
    pub(crate) fn step<M: Resumable>(&mut self, m: &mut M, reset: bool) -> Result<Want<M::Output>> {
        let mut cur = Cursor::new(&self.buf[self.start..], self.base);
        match m.run(&mut cur) {
            Ok(v) => {
                if reset {
                    m.reset();
                }
                Ok(Want::Done(v))
            }
            Err(Short::Fail(e)) => {
                if reset {
                    m.reset();
                }
                Err(e)
            }
            Err(Short::Pause) => {
                let consumed = cur.pos();
                self.base += consumed as u64;
                if self.record {
                    self.start += consumed;
                } else {
                    self.buf.drain(..self.start + consumed);
                    self.start = 0;
                }
                Ok(Want::Pause)
            }
            Err(Short::More { at, need }) => {
                let consumed = cur.pos();
                self.base += consumed as u64;
                if self.record {
                    self.start += consumed;
                } else {
                    self.buf.drain(..self.start + consumed);
                    self.start = 0;
                }
                Ok(Want::Read { need, at })
            }
        }
    }

    /// Whether no byte of a value has arrived.
    fn untouched(&self) -> bool {
        self.base == 0 && self.buf.len() == self.start
    }

    /// The error (or clean end) after the reader ended before `need`
    /// bytes arrived (the caller resets the decoder).
    pub(crate) fn eof<T>(&self, at: u64) -> Result<Option<T>> {
        if self.untouched() {
            Ok(None)
        } else {
            Err(Error::at(ErrorKind::UnexpectedEof, at))
        }
    }
}

/// Reads one value from `r`; `None` when the reader is at its end before
/// the first byte.
#[cfg(feature = "std")]
pub(crate) fn read_sync<R: std::io::Read + ?Sized, M: Resumable>(
    r: &mut R,
    m: &mut M,
    pending: &mut Pending,
) -> Result<Option<M::Output>> {
    let mut chunk = [0u8; CHUNK];
    // The reader ended after delivering some bytes: decode once more so the
    // error names the exact field.
    let mut ended = false;
    loop {
        match pending.step(m, true)? {
            Want::Done(v) => return Ok(Some(v)),
            Want::Pause => {}
            Want::Read { at, .. } if ended => {
                m.reset();
                return pending.eof(at);
            }
            Want::Read { mut need, at } => {
                let mut got = false;
                while need > 0 {
                    let n = need.min(CHUNK);
                    match r.read(&mut chunk[..n]) {
                        Ok(0) if got => {
                            ended = true;
                            break;
                        }
                        Ok(0) => {
                            m.reset();
                            return pending.eof(at);
                        }
                        Ok(k) => {
                            got = true;
                            if let Err(e) = pending.push(&chunk[..k]) {
                                m.reset();
                                return Err(e);
                            }
                            need -= k;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => {
                            m.reset();
                            return Err(Error::io(e));
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Async.

#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) use async_io::*;

#[cfg(any(feature = "tokio", feature = "futures-io"))]
mod async_io {
    use core::future::poll_fn;
    use core::pin::Pin;
    use core::task::{Context, Poll};

    use alloc::vec::Vec;

    use super::{CHUNK, Pending, Resumable, Want};
    use crate::trash::Trash;
    use crate::{Error, ErrorKind, Result};

    /// Inner calls (reads, writes, flushes — successful, short or
    /// `Interrupted`) one async call makes before it yields: it wakes its
    /// task and returns `Pending` once, so that always-ready I/O cannot
    /// keep one poll running for a whole value.
    pub(crate) const POLL_BUDGET: usize = 64;

    /// One budget per public async call, charged for every inner call and
    /// shared by all its loops.
    pub(crate) struct Budget(usize);

    impl Budget {
        pub(crate) fn new() -> Self {
            Budget(0)
        }

        pub(crate) async fn charge(&mut self) {
            self.0 += 1;
            if self.0 >= POLL_BUDGET {
                self.0 = 0;
                let mut yielded = false;
                poll_fn(|cx| {
                    if yielded {
                        return Poll::Ready(());
                    }
                    yielded = true;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                })
                .await;
            }
        }
    }

    /// An async byte source.
    pub(crate) trait AsyncIn {
        fn poll_read_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<std::io::Result<usize>>;
    }

    /// An async byte sink.
    pub(crate) trait AsyncOut {
        fn poll_write_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>>;
        fn poll_flush_all(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>>;
    }

    /// A `tokio::io` reader or writer.
    #[cfg(feature = "tokio")]
    #[derive(Debug)]
    pub(crate) struct TokioIo<T>(pub(crate) T);

    #[cfg(feature = "tokio")]
    impl<T: ::tokio::io::AsyncRead + Unpin> AsyncIn for TokioIo<T> {
        fn poll_read_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            let mut rb = ::tokio::io::ReadBuf::new(buf);
            match Pin::new(&mut self.0).poll_read(cx, &mut rb) {
                Poll::Ready(Ok(())) => Poll::Ready(Ok(rb.filled().len())),
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                Poll::Pending => Poll::Pending,
            }
        }
    }

    #[cfg(feature = "tokio")]
    impl<T: ::tokio::io::AsyncWrite + Unpin> AsyncOut for TokioIo<T> {
        fn poll_write_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Pin::new(&mut self.0).poll_write(cx, buf)
        }

        fn poll_flush_all(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }
    }

    /// A `futures_io` reader or writer.
    #[cfg(feature = "futures-io")]
    #[derive(Debug)]
    pub(crate) struct FuturesIo<T>(pub(crate) T);

    #[cfg(feature = "futures-io")]
    impl<T: ::futures_io::AsyncRead + Unpin> AsyncIn for FuturesIo<T> {
        fn poll_read_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }

    #[cfg(feature = "futures-io")]
    impl<T: ::futures_io::AsyncWrite + Unpin> AsyncOut for FuturesIo<T> {
        fn poll_write_some(
            &mut self,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Pin::new(&mut self.0).poll_write(cx, buf)
        }

        fn poll_flush_all(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }
    }

    /// Nodes of finished values and tables freed per budget charge.
    pub(crate) const TRASH_PER_CHARGE: usize = 256;

    /// The progress of reading one value, kept by a reader adapter so that
    /// a dropped future loses nothing: every byte read is stored before
    /// the next await.
    pub(crate) struct ReadState<M: Resumable> {
        machine: M,
        /// The value being read, if one has started.
        pending: Option<Pending>,
        chunk: Vec<u8>,
        /// Most bytes of a recorded message.
        limit: usize,
        /// Values and tables finished with, freed in budgeted pieces.
        pub(crate) trash: Trash,
        /// The method reading the current value (or whose result is
        /// waiting in `outcome`).
        mode: Option<ReadMode>,
        /// The result of the last value, kept while its garbage is freed,
        /// so a call dropped meanwhile loses nothing.
        outcome: Option<Outcome<M::Output>>,
    }

    /// Which reader method a value is read for.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ReadMode {
        /// `read_value`: the value is returned; bytes are not kept.
        Value,
        /// `read_message`: only the bytes are returned.
        Message,
        /// `deserialize`: the bytes and the externalizable decisions.
        #[cfg_attr(not(feature = "serde"), allow(dead_code))]
        Framed,
    }

    /// What one read call returns.
    type Outcome<T> = Result<Option<Message<T>>>;

    /// One value read: the value (unless recorded) and, when recorded, its
    /// bytes and the externalizable decisions made while reading it.
    pub(crate) struct Message<T> {
        pub(crate) value: Option<T>,
        pub(crate) bytes: Vec<u8>,
        #[cfg_attr(not(feature = "serde"), allow(dead_code))]
        pub(crate) decisions: Vec<Vec<crate::PartKind>>,
    }

    impl<M: Resumable> ReadState<M> {
        pub(crate) fn new(machine: M, limit: usize) -> Self {
            ReadState {
                machine,
                pending: None,
                chunk: Vec::new(),
                limit,
                trash: Trash::default(),
                mode: None,
                outcome: None,
            }
        }

        /// Ends the current value: its tables, any partial value and (when
        /// recorded) the finished one go to the trash, and `result` is kept
        /// until the trash is empty.
        fn finish(&mut self, result: Outcome<M::Output>) {
            self.machine.discard(&mut self.trash);
            self.pending = None;
            self.outcome = Some(result);
        }

        /// Frees the trash in budgeted pieces.
        async fn empty_trash(&mut self, budget: &mut Budget) {
            while !self.trash.work(TRASH_PER_CHARGE) {
                budget.charge().await;
            }
        }

        /// Reads one value for `mode`; `None` at a clean end of input. For
        /// `Message` and `Framed` its bytes are kept (within the limit) and
        /// the value itself is not returned. A value is read for one
        /// method: a call for another while one is partly read, or while
        /// its result waits for cleanup, fails.
        ///
        /// Freeing what the value leaves behind (its reference tables and,
        /// when recorded, the value) is budgeted like reading it.
        pub(crate) async fn read<I: AsyncIn>(
            &mut self,
            io: &mut I,
            mode: ReadMode,
        ) -> Outcome<M::Output> {
            if self.mode.is_some_and(|m| m != mode) {
                return Err(Error::message(
                    "a value is partly read (or its result is being collected) by another \
                     method; call that method again to finish it",
                ));
            }
            let record = mode != ReadMode::Value;
            let mut budget = Budget::new();
            if self.outcome.is_some() {
                self.empty_trash(&mut budget).await;
                self.mode = None;
                if let Some(r) = self.outcome.take() {
                    return r;
                }
            }
            if self.pending.is_none() {
                self.mode = Some(mode);
                self.machine.record_decisions(record);
                self.pending = Some(if record {
                    Pending::recording(self.limit)
                } else {
                    Pending::new(false)
                });
            }
            loop {
                let Some(pending) = self.pending.as_mut() else {
                    self.mode = None;
                    return Ok(None);
                };
                let want = match pending.step(&mut self.machine, false) {
                    Ok(w) => w,
                    Err(e) => {
                        self.finish(Err(e));
                        break;
                    }
                };
                match want {
                    Want::Done(value) => {
                        let done = self.pending.take().map(|p| p.buf).unwrap_or_default();
                        let decisions = self.machine.take_decisions();
                        let message = if record {
                            M::shed(value, &mut self.trash);
                            let decisions = if mode == ReadMode::Framed {
                                decisions
                            } else {
                                self.trash.pile(decisions);
                                Vec::new()
                            };
                            Message {
                                value: None,
                                bytes: done,
                                decisions,
                            }
                        } else {
                            self.trash.pile(decisions);
                            Message {
                                value: Some(value),
                                bytes: Vec::new(),
                                decisions: Vec::new(),
                            }
                        };
                        self.finish(Ok(Some(message)));
                        break;
                    }
                    Want::Pause => budget.charge().await,
                    Want::Read { need, at } => {
                        let n = need.min(CHUNK);
                        if self.chunk.len() < n {
                            self.chunk.resize(n, 0);
                        }
                        let chunk = &mut self.chunk[..n];
                        let r = poll_fn(|cx| io.poll_read_some(cx, chunk)).await;
                        match r {
                            Ok(0) => {
                                let r = pending.eof::<Message<M::Output>>(at);
                                self.finish(r);
                                break;
                            }
                            Ok(k) => {
                                if let Err(e) = pending.push(&self.chunk[..k]) {
                                    self.finish(Err(e));
                                    break;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            // The reader's error: the progress is kept, so
                            // reading again continues.
                            Err(e) => return Err(Error::io(e)),
                        }
                        budget.charge().await;
                    }
                }
            }
            self.empty_trash(&mut budget).await;
            self.mode = None;
            self.outcome.take().unwrap_or(Ok(None))
        }
    }

    /// FNV-1a over `bytes`, continuing from `h`.
    fn checksum(mut h: u64, bytes: &[u8]) -> u64 {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    const CHECKSUM_SEED: u64 = 0xcbf2_9ce4_8422_2325;

    /// Bytes of validation work between budget charges.
    pub(crate) const CHECK_PIECE: usize = 1024;

    /// A value the inner writer accepted part of before the call that was
    /// writing it ended (an I/O error, or a dropped future).
    #[derive(Clone, Copy)]
    struct Partial {
        delivered: u64,
        checksum: u64,
    }

    /// The progress of writing, kept by a writer adapter.
    pub(crate) struct WriteState {
        buf: Vec<u8>,
        partial: Option<Partial>,
    }

    impl WriteState {
        pub(crate) fn new() -> Self {
            WriteState {
                buf: Vec::new(),
                partial: None,
            }
        }

        /// Runs a validation pass in pieces, charging the budget for each.
        pub(crate) async fn check(
            &mut self,
            budget: &mut Budget,
            mut step: impl FnMut() -> Result<bool>,
        ) -> Result<()> {
            while !step()? {
                budget.charge().await;
            }
            Ok(())
        }

        /// Writes an encoding produced piece by piece by `fill`, which
        /// appends up to about [`CHUNK`] bytes and says whether it is done.
        /// The value must have been validated.
        ///
        /// If an earlier call delivered part of a value and then ended, this
        /// call must be for the same value: its first bytes are produced
        /// again, checked against what was delivered, and skipped.
        pub(crate) async fn write_encoding<O: AsyncOut>(
            &mut self,
            io: &mut O,
            budget: &mut Budget,
            mut fill: impl FnMut(&mut Vec<u8>) -> Result<bool>,
        ) -> Result<()> {
            let resume = self.partial.unwrap_or(Partial {
                delivered: 0,
                checksum: CHECKSUM_SEED,
            });
            self.partial = Some(resume);
            let mut produced = 0u64;
            let mut produced_sum = CHECKSUM_SEED;
            self.buf.clear();
            loop {
                let done = fill(&mut self.buf)?;
                if !done && self.buf.len() < CHUNK {
                    // The encoder paused after its share of work: charge
                    // it, and keep filling the same buffer.
                    budget.charge().await;
                    continue;
                }
                let mut sent = 0usize;
                if produced < resume.delivered {
                    let n = (resume.delivered - produced).min(self.buf.len() as u64) as usize;
                    produced_sum = checksum(produced_sum, &self.buf[..n]);
                    produced += n as u64;
                    sent = n;
                    let mismatch = (produced == resume.delivered
                        && produced_sum != resume.checksum)
                        || (done && produced < resume.delivered);
                    if mismatch {
                        return Err(Error::new(ErrorKind::PartialWrite));
                    }
                }
                while sent < self.buf.len() {
                    let rest = &self.buf[sent..];
                    let r = poll_fn(|cx| io.poll_write_some(cx, rest)).await;
                    match r {
                        Ok(0) => return Err(Error::io(std::io::ErrorKind::WriteZero.into())),
                        Ok(n) => {
                            // Recorded before the next await, so a dropped
                            // future never forgets accepted bytes.
                            if let Some(p) = &mut self.partial {
                                p.checksum = checksum(p.checksum, &self.buf[sent..sent + n]);
                                p.delivered += n as u64;
                            }
                            sent += n;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(Error::io(e)),
                    }
                    budget.charge().await;
                }
                self.buf.clear();
                if done {
                    break;
                }
                budget.charge().await;
            }
            self.partial = None;
            Ok(())
        }

        /// Flushes the inner writer; fails while a value is partly written
        /// (the stream is incomplete until it is written again).
        pub(crate) async fn flush<O: AsyncOut>(&mut self, io: &mut O) -> Result<()> {
            if self.partial.is_some() {
                return Err(Error::new(ErrorKind::PartialWrite));
            }
            let mut budget = Budget::new();
            loop {
                match poll_fn(|cx| io.poll_flush_all(cx)).await {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(Error::io(e)),
                }
                budget.charge().await;
            }
        }
    }
}

/// The body of an async module: `Reader` and `Writer` adapters for one
/// AMF version and one runtime.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
macro_rules! async_module {
    (
        version: $v:ident,
        name: $name:literal,
        io: $io:ident,
        read: $read:path,
        write: $write:path $(,)?
    ) => {
        use crate::stream::{$io, CHUNK, ReadState, WriteState};
        use crate::{DecodeOptions, EncodeOptions, Result};
        use super::{Machine, Value};

        #[doc = concat!("Reads ", $name, " values one after another from an async reader.")]
        ///
        /// **Cancel-safe:** all progress (bytes already consumed, the
        /// partly decoded value, and a finished result whose cleanup is
        /// pending) is kept in the reader, so a dropped `read_value` /
        /// `read_message` / `deserialize` future loses nothing; calling the
        /// same method again continues the same value. Each value has its own reference
        /// tables. Reads take exactly the bytes of a value, so the inner
        /// reader is left just after it.
        pub struct Reader<R> {
            io: $io<R>,
            #[cfg_attr(not(feature = "serde"), allow(dead_code))]
            options: DecodeOptions,
            state: ReadState<Machine>,
        }

        impl<R> core::fmt::Debug for Reader<R> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct("Reader").finish_non_exhaustive()
            }
        }

        impl<R: $read + Unpin> Reader<R> {
            /// A reader over `inner`.
            pub fn new(inner: R, options: &DecodeOptions) -> Self {
                Reader {
                    io: $io(inner),
                    options: options.clone(),
                    state: ReadState::new(Machine::new(options.clone()), options.max_message_len),
                }
            }

            /// The next value, or `None` if the input ends before its first
            /// byte. Cooperative and cancel-safe; the value is built as its
            /// bytes arrive (the bytes are not kept).
            ///
            /// **One method per value:** a value is read, and what it leaves
            /// behind is freed, for the method that started it. While a value
            /// is partly read, or its result waits for that cleanup (a future
            /// dropped meanwhile), the other read methods fail; call the same
            /// method again to finish and collect the result.
            pub async fn read_value(&mut self) -> Result<Option<Value>> {
                Ok(self.state.read(&mut self.io, crate::stream::ReadMode::Value).await?.and_then(|m| m.value))
            }

            /// The bytes of the next value (checked as a whole value), or
            /// `None` at a clean end of input. Cooperative and cancel-safe,
            /// within [`DecodeOptions::max_message_len`]: use it to
            /// deserialise elsewhere (for example in `spawn_blocking`) with
            #[doc = concat!("`", stringify!($v), "::from_slice_with` (feature `serde`). The value is")]
            /// decoded to check it, then freed with its reference tables in
            /// budgeted pieces, so a large message never holds one poll.
            ///
            /// **One method per value:** a value is read, and what it leaves
            /// behind is freed, for the method that started it. While a value
            /// is partly read, or its result waits for that cleanup (a future
            /// dropped meanwhile), the other read methods fail; call the same
            /// method again to finish and collect the result.
            pub async fn read_message(&mut self) -> Result<Option<alloc::vec::Vec<u8>>> {
                Ok(self.state.read(&mut self.io, crate::stream::ReadMode::Message).await?.map(|m| m.bytes))
            }

            /// The next value as a `T` (see
            #[doc = concat!("[`", stringify!($v), "::from_slice`](crate::", stringify!($v), "::from_slice)).")]
            ///
            /// The value's bytes are read cooperatively and cancel-safely,
            /// within [`DecodeOptions::max_message_len`]; then `T` is
            /// deserialised from them **in one step**, since serde cannot
            /// pause between visitor calls. The work of that step is bounded
            /// by the message length; for large messages, use
            /// [`read_message`](Self::read_message) and deserialise
            /// elsewhere. Externalizable handlers are asked once per part
            /// (the decisions made while reading are reused).
            ///
            /// **One method per value:** a value is read, and what it leaves
            /// behind is freed, for the method that started it. While a value
            /// is partly read, or its result waits for that cleanup (a future
            /// dropped meanwhile), the other read methods fail; call the same
            /// method again to finish and collect the result.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub async fn deserialize<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
                match self.state.read(&mut self.io, crate::stream::ReadMode::Framed).await? {
                    Some(m) => super::de::from_framed(&m.bytes, &self.options, m.decisions),
                    None => Err(crate::Error::at(crate::ErrorKind::UnexpectedEof, 0)),
                }
            }

            /// The inner reader.
            pub fn get_ref(&self) -> &R {
                &self.io.0
            }

            /// The inner reader (reading from it directly while a value is
            /// partly read corrupts the stream).
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.io.0
            }

            /// The inner reader; a partly read value is dropped.
            pub fn into_inner(self) -> R {
                self.io.0
            }
        }

        #[doc = concat!("Writes ", $name, " values to an async writer, streaming each through a buffer")]
        /// of about 8 KiB (long payloads go out in pieces).
        ///
        /// **Cancellation and errors:** a value is validated before its
        /// first byte is written, and the writer remembers how much of it
        /// the inner writer accepted. If a write fails with an I/O error or
        /// its future is dropped, call it again with the same value to
        /// finish it (like `std::io::BufWriter`, the retry completes all
        /// outstanding work); writing a different value instead fails with
        /// [`ErrorKind::PartialWrite`](crate::ErrorKind::PartialWrite), as
        /// does [`flush`](Self::flush) while a value is incomplete. Nothing
        /// is flushed unless `flush` is called.
        pub struct Writer<W> {
            io: $io<W>,
            options: EncodeOptions,
            state: WriteState,
        }

        impl<W> core::fmt::Debug for Writer<W> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct("Writer").field("options", &self.options).finish_non_exhaustive()
            }
        }

        impl<W: $write + Unpin> Writer<W> {
            /// A writer over `inner`.
            pub fn new(inner: W, options: &EncodeOptions) -> Self {
                Writer {
                    io: $io(inner),
                    options: *options,
                    state: WriteState::new(),
                }
            }

            /// Writes one value (its own reference tables). The value is
            /// checked first (in budgeted pieces), so one that cannot be
            /// encoded writes nothing.
            ///
            /// **Resumable:** if this fails with an I/O error or its future
            /// is dropped after part of the value was written, call it again
            /// **with the same value**: its encoding is produced again, the
            /// part already delivered is checked and skipped, and the rest
            /// is written, so nothing is duplicated or lost. A value whose
            /// encoding does not start with the delivered bytes fails with
            /// [`ErrorKind::PartialWrite`](crate::ErrorKind::PartialWrite)
            /// (and the partial value stays pending).
            pub async fn write_value(&mut self, value: &Value) -> Result<()> {
                let mut budget = crate::stream::Budget::new();
                let mut checking = super::encode::Encoding::new(value, &self.options);
                let mut size = crate::write::Count(0);
                self.state
                    .check(&mut budget, || {
                        size.0 = 0;
                        checking.run(&mut size, |c| c.0 >= crate::stream::CHECK_PIECE)
                    })
                    .await?;
                let mut encoding = super::encode::Encoding::new(value, &self.options);
                self.state
                    .write_encoding(&mut self.io, &mut budget, |buf| encoding.run(buf, |b| b.len() >= CHUNK))
                    .await
            }

            /// Serialises one value with serde. serde cannot pause for the
            /// writer, so the value is serialised into memory first, within
            /// [`EncodeOptions::max_buffered_bytes`]. Resumable like
            /// [`write_value`](Self::write_value): after an I/O error or a
            /// dropped future, call it again with the same value.
            #[cfg(feature = "serde")]
            #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
            pub async fn serialize<T: serde::Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                let mut budget = crate::stream::Budget::new();
                let bytes: alloc::vec::Vec<u8> = super::ser::to_vec_limited(value, &self.options)?;
                let mut at = 0;
                self.state
                    .write_encoding(&mut self.io, &mut budget, |buf| {
                        let end = (at + CHUNK).min(bytes.len());
                        buf.extend_from_slice(&bytes[at..end]);
                        at = end;
                        Ok(at == bytes.len())
                    })
                    .await
            }

            /// Flushes the inner writer. Fails with
            /// [`ErrorKind::PartialWrite`](crate::ErrorKind::PartialWrite)
            /// while a value is partly written, so it never reports success
            /// with output outstanding. Cancel-safe.
            pub async fn flush(&mut self) -> Result<()> {
                self.state.flush(&mut self.io).await
            }

            /// The inner writer.
            pub fn get_ref(&self) -> &W {
                &self.io.0
            }

            /// The inner writer.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.io.0
            }

            /// The inner writer.
            pub fn into_inner(self) -> W {
                self.io.0
            }
        }
    };
}

#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) use async_module;

#[cfg(all(test, feature = "tokio", feature = "serde"))]
mod tests {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::*;
    use crate::DecodeOptions;

    fn block_on<T>(f: impl Future<Output = T>) -> T {
        let mut f = pin!(f);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return v;
            }
        }
    }

    fn u29(n: u32, b: &mut Vec<u8>) {
        let mut buf = [0u8; 4];
        let k = crate::write::u29_bytes(n, &mut buf);
        b.extend_from_slice(&buf[..k]);
    }

    /// An AVM+ value: an AMF 3 array of `n` distinct inline strings.
    fn avm_strings(n: u32) -> Vec<u8> {
        let mut b = vec![0x11, 0x09];
        u29((n << 1) | 1, &mut b);
        b.push(0x01);
        for i in 0..n {
            let s = std::format!("{i:07}");
            b.push(0x06);
            u29(((s.len() as u32) << 1) | 1, &mut b);
            b.extend_from_slice(s.as_bytes());
        }
        b
    }

    /// Units the reader's cleanup did while reading one value with `mode`.
    fn freed<M: Resumable>(machine: M, bytes: &[u8], mode: ReadMode) -> usize {
        let mut state = ReadState::new(machine, usize::MAX);
        let mut io = TokioIo(bytes);
        assert!(matches!(block_on(state.read(&mut io, mode)), Ok(Some(_))));
        assert!(state.trash.is_empty());
        state.trash.freed
    }

    #[test]
    fn amf0_root_leaves_its_amf3_tables_to_the_budgeted_cleanup() {
        let n = 20_000;
        let bytes = avm_strings(n);
        let opts = DecodeOptions::STRICT;
        for mode in [ReadMode::Value, ReadMode::Message, ReadMode::Framed] {
            let units = freed(crate::amf0::Machine::new(opts.clone()), &bytes, mode);
            // The `n` string-table entries at least (and, unless the value
            // is returned, its `n` elements).
            let want = if mode == ReadMode::Value { n } else { 2 * n } as usize;
            assert!(units >= want, "{units} units for {want} nodes");
        }
    }

    #[test]
    fn read_message_frees_unused_decisions_in_the_budgeted_cleanup() {
        // `n` Flex externalizable objects (one traits entry, then traits
        // references), each with one decision list.
        let n = 20_000u32;
        let class = b"flex.messaging.io.ArrayCollection";
        let mut b = vec![0x09];
        u29((n << 1) | 1, &mut b);
        b.push(0x01);
        for i in 0..n {
            if i == 0 {
                b.extend_from_slice(&[0x0A, 0x07]);
                u29(((class.len() as u32) << 1) | 1, &mut b);
                b.extend_from_slice(class);
            } else {
                b.extend_from_slice(&[0x0A, 0x01]);
            }
            b.push(0x01);
        }
        let opts = DecodeOptions::FLEX;
        let message = freed(
            crate::amf3::Machine::new(opts.clone()),
            &b,
            ReadMode::Message,
        );
        let framed = freed(
            crate::amf3::Machine::new(opts.clone()),
            &b,
            ReadMode::Framed,
        );
        // `deserialize` keeps the decisions; `read_message` frees them
        // through the queue, one unit each.
        assert!(
            message >= framed + n as usize,
            "read_message {message} units, deserialize {framed}"
        );
    }

    #[test]
    fn cleanup_work_per_call_is_bounded() {
        let mut trash = crate::trash::Trash::default();
        let names: Vec<alloc::sync::Arc<str>> = (0..100_000)
            .map(|i| alloc::sync::Arc::from(std::format!("{i}").as_str()))
            .collect();
        trash.pile(names);
        let mut calls = 0;
        while !trash.work(TRASH_PER_CHARGE) {
            calls += 1;
        }
        assert!(calls >= 100_000 / TRASH_PER_CHARGE - 1, "{calls}");
        assert!(trash.freed <= (calls + 1) * TRASH_PER_CHARGE);
    }
}
