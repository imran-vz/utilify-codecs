//! The async emitter, generated for each async I/O trait (`tokio`,
//! `futures-io`).

use alloc::vec::Vec;
use core::fmt;

/// Output is written to the async sink in pieces of at most this size, and
/// is written as soon as this much is buffered.
pub(crate) const CHUNK: usize = 8 * 1024;

/// Calls into the sink (writes and flushes) allowed before the emitter
/// yields to the executor (wakes itself and returns `Pending` once), so a
/// sink that is always ready, even one accepting a byte at a time, cannot
/// keep one poll running.
pub(crate) const CALLS_PER_POLL: usize = 32;

/// A future that wakes its task and returns `Pending` once.
pub(crate) struct YieldNow(pub(crate) bool);

impl core::future::Future for YieldNow {
    type Output = ();
    fn poll(
        mut self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<()> {
        if self.0 {
            core::task::Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            core::task::Poll::Pending
        }
    }
}

/// Characters of a string scalar read, profiled or written per work step.
pub(crate) const WORK_STEP: usize = 16 * 1024;

/// Tracking entries freed per work step.
pub(crate) const FREE_STEP: usize = 256;

/// What one work step costs, in sink calls (so that a poll does at most a
/// few steps besides its writes).
pub(crate) const WORK_COST: usize = 8;

/// Buffer capacity kept after a large event has been written.
pub(crate) const KEEP_CAPACITY: usize = 4 * CHUNK;

/// The byte buffer the inner sync emitter writes to.
#[derive(Debug, Default)]
pub(crate) struct Bytes(pub(crate) Vec<u8>);

impl fmt::Write for Bytes {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

macro_rules! async_api {
    ($write:path, $ext:path, $name:literal) => {
        use $ext as _;

        use crate::async_impl::{
            Bytes, CALLS_PER_POLL, CHUNK, FREE_STEP, KEEP_CAPACITY, WORK_COST, WORK_STEP, YieldNow,
        };
        use crate::error::{Error, Result};
        use crate::event::Event;
        use crate::options::Options;

        #[doc = concat!("An event emitter writing to a `", $name, "` sink.")]
        ///
        /// It mirrors [`crate::Emitter`] event for event, with identical
        /// output. A string scalar is read, profiled (for its style) and
        /// written in steps of 16 Ki characters; other events are small
        /// and handled in one step. Output is written to the sink in pieces
        /// of at most 8 KiB whenever 8 KiB or more is waiting, so at most
        /// 8 KiB plus one step's output is buffered. Memory is that buffer,
        /// the current string's code points (4 bytes per character, one
        /// exact reservation, at most [`Options::max_event_len`] of text),
        /// and the tracked keys and anchors (at most
        /// [`Options::max_tracked`]). Tracking sets released when a mapping
        /// or document ends are freed a few hundred entries per step. No
        /// task is spawned.
        ///
        /// # Fairness
        ///
        /// One budget per poll: each call into the sink (write or flush,
        /// successful or not) costs 1 and each work step (16 Ki characters
        /// read, profiled or written, or 256 tracking entries freed) costs
        /// 8; after 32 the emitter wakes its task and returns `Pending`
        /// once. So a poll does at most about 64 Ki characters of work or
        /// 32 sink calls (under a millisecond in release builds), whatever
        /// the sink or the event size. Names (anchors, tags) are at most
        /// [`Options::max_name_len`], 64 KiB, and handled in one step.
        ///
        /// # Cancellation
        ///
        /// Every method is cancel-safe: the number of bytes the sink has
        /// accepted, and a string scalar being written, are kept in the
        /// emitter, not in the future, so dropping a future never repeats
        /// or loses output. [`emit`](Emitter::emit) takes the event once
        /// earlier output is down to less than 8 KiB and (for a string)
        /// once its text has been read; if its future is dropped before
        /// that, the event was not taken (and the partial reading is
        /// discarded); if dropped after, the event has been emitted and the
        /// next call finishes writing it (do not emit it again).
        /// [`events`](Emitter::events) tells which happened.
        ///
        /// # Errors
        ///
        /// Event errors stop the emitter, as in [`crate::Emitter`]. I/O
        /// errors do not: the unwritten output stays buffered, and the next
        /// [`emit`](Emitter::emit), [`flush`](Emitter::flush) or
        /// [`finish`](Emitter::finish) retries it.
        #[derive(Debug)]
        pub struct Emitter<W> {
            inner: crate::Emitter<Bytes>,
            writer: W,
            /// Bytes of the buffer the sink has already accepted.
            written: usize,
            /// Sink calls made since the emitter last yielded.
            calls: usize,
        }

        impl<W: $write + Unpin> Emitter<W> {
            /// An emitter with the default options.
            pub fn new(writer: W) -> Emitter<W> {
                Emitter::with_options(writer, Options::YAML_1_2)
            }

            /// An emitter with the given options.
            pub fn with_options(writer: W, options: Options) -> Emitter<W> {
                let mut inner = crate::Emitter::with_options(Bytes::default(), options);
                inner.set_deferred();
                Emitter {
                    inner,
                    writer,
                    written: 0,
                    calls: 0,
                }
            }

            /// The options in use.
            pub fn options(&self) -> &Options {
                self.inner.options()
            }

            /// The sink.
            pub fn get_ref(&self) -> &W {
                &self.writer
            }

            /// The sink, mutably. Output not yet written (see
            /// [`buffered`](Emitter::buffered)) is still in the emitter.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.writer
            }

            /// The number of events taken so far (see
            /// [`crate::Emitter::events`]); after a cancelled or failed
            /// [`emit`](Emitter::emit), it says whether the event was taken.
            pub fn events(&self) -> u64 {
                self.inner.events()
            }

            /// The number of output bytes waiting to be written.
            pub fn buffered(&self) -> usize {
                self.inner.get_ref().0.len() - self.written
            }

            /// The sink, dropping any output not yet written; call
            /// [`finish`](Emitter::finish) first.
            pub fn into_inner(self) -> W {
                self.writer
            }

            /// Processes one event (see [`crate::Emitter::emit`]).
            ///
            /// Earlier output is written first, until less than 8 KiB of it
            /// waits; only then is the event taken and rendered, and
            /// output is written again while 8 KiB or more waits. So at
            /// most 8 KiB plus one event's output is ever buffered. If the
            /// sink fails before the event is taken, the error is
            /// `ErrorKind::OutputPending` and the event was not taken (emit
            /// it again); an `ErrorKind::Io` error means it was.
            /// Cancel-safe (see the type documentation): a future dropped
            /// before the event is taken has not taken it.
            ///
            /// A string scalar is read, profiled and written in steps of
            /// 16 Ki characters, a few per poll; the event is taken once it
            /// has been read (if the future is dropped before, it was not).
            /// Its output is identical to the sync emitter's.
            pub async fn emit<'e>(&mut self, event: impl Into<Event<'e>>) -> Result<()> {
                let event = event.into();
                self.settle(CHUNK, Error::pending).await?;
                if let Event::Scalar(s) = event {
                    if matches!(
                        s.value,
                        crate::ScalarValue::Str(_) | crate::ScalarValue::Utf16(_)
                    ) {
                        let mut prep = self
                            .inner
                            .prepare_string(&s)
                            .map_err(|e| self.inner.poison(e))?;
                        loop {
                            let done = prep
                                .step(s.value, self.inner.options(), WORK_STEP)
                                .map_err(|e| self.inner.poison(e))?;
                            if done {
                                break;
                            }
                            self.work().await;
                        }
                        self.inner.commit_prepared(&s, prep)?;
                        self.finish_job(Error::io).await?;
                        return self.drain(CHUNK, Error::io).await;
                    }
                }
                self.inner.emit(event)?;
                self.drain(CHUNK, Error::io).await
            }

            /// Completes a string scalar left unfinished by a dropped
            /// future, frees released tracking sets, and writes earlier
            /// output while at least `min` bytes of it wait, all within the
            /// poll budget.
            async fn settle(
                &mut self,
                min: usize,
                fail: fn(std::io::Error) -> Error,
            ) -> Result<()> {
                self.finish_job(fail).await?;
                while !self.inner.collect_garbage(FREE_STEP) {
                    self.work().await;
                }
                self.drain(min, fail).await
            }

            /// Writes the pending string scalar, a step at a time.
            async fn finish_job(&mut self, fail: fn(std::io::Error) -> Error) -> Result<()> {
                // Earlier output first, so that at most one step's output
                // waits for the sink.
                while self.inner.has_job() {
                    self.drain(CHUNK, fail).await?;
                    self.inner.step_job(WORK_STEP)?;
                    if self.inner.has_job() {
                        self.work().await;
                    }
                }
                Ok(())
            }

            /// Writes all buffered output and flushes the sink. Cancel-safe
            /// and retryable: it returns `Ok` only once every byte has been
            /// accepted.
            pub async fn flush(&mut self) -> Result<()> {
                // An earlier event error stops the emitter for good.
                self.inner.flush()?;
                self.settle(1, Error::io).await?;
                self.charge().await;
                self.writer.flush().await.map_err(Error::io)
            }

            /// Ends the open document (see [`crate::Emitter::end_stream`]),
            /// writes all buffered output and flushes the sink. Cancel-safe
            /// and retryable after an I/O error; the emitter then accepts a
            /// new document. Use [`into_inner`](Emitter::into_inner) to get
            /// the sink back.
            pub async fn finish(&mut self) -> Result<()> {
                self.settle(CHUNK, Error::io).await?;
                self.inner.end_stream()?;
                self.flush().await
            }

            /// Counts one work step (reading, writing or freeing a bounded
            /// number of elements) against the poll budget.
            async fn work(&mut self) {
                for _ in 0..WORK_COST {
                    self.charge().await;
                }
            }

            /// Counts one sink call; after `CALLS_PER_POLL` of them, yields
            /// once (wake and `Pending`) so the executor can run other
            /// tasks. The count lives in the emitter, so it is shared by
            /// every loop of a call.
            async fn charge(&mut self) {
                self.calls += 1;
                if self.calls > CALLS_PER_POLL {
                    self.calls = 1;
                    YieldNow(false).await;
                }
            }

            /// Writes buffered output while at least `min` bytes wait, in
            /// pieces of at most `CHUNK`. Progress is recorded after every
            /// accepted write.
            async fn drain(&mut self, min: usize, fail: fn(std::io::Error) -> Error) -> Result<()> {
                loop {
                    let buf = &self.inner.get_ref().0;
                    let rest = &buf[self.written..];
                    if rest.is_empty() || rest.len() < min {
                        break;
                    }
                    let end = rest.len().min(CHUNK);
                    self.charge().await;
                    let piece = &self.inner.get_ref().0[self.written..self.written + end];
                    let n = self.writer.write(piece).await.map_err(fail)?;
                    if n == 0 {
                        return Err(fail(std::io::ErrorKind::WriteZero.into()));
                    }
                    self.written += n;
                }
                let buf = &mut self.inner.get_mut().0;
                buf.drain(..self.written);
                self.written = 0;
                if buf.capacity() > KEEP_CAPACITY && buf.len() < CHUNK {
                    buf.shrink_to(CHUNK);
                }
                Ok(())
            }
        }
    };
}

pub(crate) use async_api;
