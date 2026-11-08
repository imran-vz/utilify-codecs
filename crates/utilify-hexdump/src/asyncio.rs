//! Poll loops shared by the `tokio` and `futures-io` adapters, and a macro
//! defining the adapter types for each runtime.

use core::task::{Context, Poll, ready};
use std::io;

/// The cancellation and cooperation notes shared by the adapters' docs.
macro_rules! async_notes {
    () => {
        "\n\n**Cooperative:** each `poll_*` call does a bounded amount of \
         work (64 KiB rendered, parsed, copied or moved, every inner call \
         counting at least 256 bytes), then wakes the task and returns \
         `Pending`, so an always-ready inner stream cannot hold the \
         executor. Text is rendered and written a piece at a time; a \
         reader parses a completed line in the poll that completes it \
         (work in proportion to the layout's line length, not to the \
         input's: at most the layout's longest line plus two characters, \
         four bytes each, about 4 × the layout's `LayoutLimits::max_line_len`, \
         256 KiB by default, so a poll can \
         overshoot its budget by that one line's work). A `tokio` read \
         initialises at most 8 KiB of an uninitialised `ReadBuf`.\n\n\
         **Cancel safety:** all progress (pending output, decoder state) is \
         kept in the adapter, not in a future, so dropping a `write`, \
         `read`, `flush` or shutdown future loses or repeats nothing: bytes \
         a write accepted are written by the next write, flush or shutdown."
    };
}
pub(crate) use async_notes;

use crate::stream::{Decode, Encode, Next, ReadCore, WriteCore};

pub(crate) fn finished_error() -> io::Error {
    io::Error::other("write after shutdown")
}

/// Work one public `poll_*` call may do before it yields, in bytes moved,
/// rendered or examined.
pub(crate) const POLL_BUDGET: usize = 64 << 10;

/// The least an inner call is charged, so that an inner reader or writer
/// moving a byte at a time (or failing with `Interrupted`) is called at
/// most `POLL_BUDGET / CALL_COST` (256) times per poll.
const CALL_COST: usize = 256;

/// The cooperative budget of one public `poll_*` call, shared by every
/// loop in it (render, drain, flush, shutdown; fill, decode and copy out)
/// and charged for every inner call and for the work between them. Spent,
/// the call wakes its task and returns `Pending`, keeping all state in the
/// adapter.
#[derive(Debug)]
pub(crate) struct Budget {
    left: usize,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Budget { left: POLL_BUDGET }
    }

    fn spent(&self) -> bool {
        self.left == 0
    }

    /// Charges an inner call that moved `n` bytes.
    fn charge_call(&mut self, n: usize) {
        self.charge(n.max(CALL_COST));
    }

    /// Charges work done in the adapter (rendering, parsing, copying,
    /// initialising a caller's buffer).
    pub(crate) fn charge(&mut self, work: usize) {
        self.left = self.left.saturating_sub(work);
    }

    fn yield_now<T>(cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

/// An inner async writer, seen through the runtime's trait.
pub(crate) trait Sink {
    fn write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>>;
    fn flush(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>;
    fn close(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>;
}

/// An inner async buffered reader, seen through the runtime's trait.
pub(crate) trait Source {
    fn fill(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>>;
    fn consume(&mut self, n: usize);
}

/// Renders and writes output until there is none (`Ok(true)`) or the
/// budget is spent (`Ok(false)`). Text is rendered no more than the budget
/// has left (and a unit of a line) ahead of the writes, and no write is
/// offered more than the budget has left.
fn drain_some<E: Encode, S: Sink>(
    core: &mut WriteCore<E>,
    budget: &mut Budget,
    cx: &mut Context<'_>,
    inner: &mut S,
) -> Poll<io::Result<bool>> {
    while core.has_output() {
        if budget.spent() {
            return Poll::Ready(Ok(false));
        }
        if core.pending().is_empty() {
            let work = core.refill(budget.left);
            budget.charge(work);
            continue;
        }
        let pending = core.pending();
        let offer = &pending[..pending.len().min(budget.left)];
        match ready!(inner.write(cx, offer)) {
            Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
            Ok(n) => {
                budget.charge_call(n);
                core.advance(n.min(offer.len()));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => budget.charge_call(0),
            Err(e) => return Poll::Ready(Err(e)),
        }
    }
    Poll::Ready(Ok(true))
}

/// Writes all pending output, yielding when the budget is spent.
fn poll_drain<E: Encode, S: Sink>(
    core: &mut WriteCore<E>,
    budget: &mut Budget,
    cx: &mut Context<'_>,
    inner: &mut S,
) -> Poll<io::Result<()>> {
    if ready!(drain_some(core, budget, cx, inner))? {
        Poll::Ready(Ok(()))
    } else {
        Budget::yield_now(cx)
    }
}

/// An inner flush or shutdown, retried after `Interrupted`; each call is
/// charged, and a spent budget yields before the call.
fn poll_inner(
    budget: &mut Budget,
    cx: &mut Context<'_>,
    mut call: impl FnMut(&mut Context<'_>) -> Poll<io::Result<()>>,
) -> Poll<io::Result<()>> {
    loop {
        if budget.spent() {
            return Budget::yield_now(cx);
        }
        let r = ready!(call(cx));
        budget.charge_call(0);
        match r {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            r => return Poll::Ready(r),
        }
    }
}

/// `poll_write`: pending output first (so `Pending` or an error consumes no
/// input), then a prefix of `buf` no longer than the rest of the budget
/// can render, whose output is written eagerly within the budget. Once the
/// prefix is accepted its length is returned: output the inner writer did
/// not take (not ready, an error, the budget spent) stays pending for the
/// next call.
pub(crate) fn poll_write<E: Encode, S: Sink>(
    core: &mut WriteCore<E>,
    cx: &mut Context<'_>,
    inner: &mut S,
    buf: &[u8],
) -> Poll<io::Result<usize>> {
    if core.is_finished() {
        return Poll::Ready(Err(finished_error()));
    }
    let mut budget = Budget::new();
    ready!(poll_drain(core, &mut budget, cx, inner))?;
    if buf.is_empty() {
        return Poll::Ready(Ok(0));
    }
    if budget.spent() {
        return Budget::yield_now(cx);
    }
    // No output is left and the budget is not spent: this takes a byte
    // at least. Half the budget is left for writing what it renders.
    let (n, work) = core.accept(buf, budget.left.div_ceil(2));
    budget.charge(work);
    let _ = drain_some(core, &mut budget, cx, inner);
    Poll::Ready(Ok(n))
}

/// `poll_flush`: pending output, then the inner flush.
pub(crate) fn poll_flush<E: Encode, S: Sink>(
    core: &mut WriteCore<E>,
    cx: &mut Context<'_>,
    inner: &mut S,
) -> Poll<io::Result<()>> {
    let mut budget = Budget::new();
    ready!(poll_drain(core, &mut budget, cx, inner))?;
    poll_inner(&mut budget, cx, |cx| inner.flush(cx))
}

/// `poll_shutdown` / `poll_close`: pending output, the end of the dump,
/// then the inner shutdown. A retry after an error or `Pending` redoes
/// whatever is outstanding (the end is encoded once).
pub(crate) fn poll_close<E: Encode, S: Sink>(
    core: &mut WriteCore<E>,
    cx: &mut Context<'_>,
    inner: &mut S,
) -> Poll<io::Result<()>> {
    let mut budget = Budget::new();
    ready!(poll_drain(core, &mut budget, cx, inner))?;
    core.finish();
    ready!(poll_drain(core, &mut budget, cx, inner))?;
    poll_inner(&mut budget, cx, |cx| inner.close(cx))
}

/// `poll_read`: fills the inner buffer and feeds the core no more of it
/// than the budget has left, until output is staged, then copies out no
/// more than the budget has left; yields when the budget is spent, keeping
/// the state.
#[cfg(feature = "futures-io")]
pub(crate) fn poll_read<D: Decode, S: Source>(
    core: &mut ReadCore<D>,
    cx: &mut Context<'_>,
    inner: &mut S,
    buf: &mut [u8],
) -> Poll<io::Result<usize>> {
    poll_read_with(Budget::new(), core, cx, inner, buf)
}

/// [`poll_read`] with the budget of the call, which may already be
/// charged (for initialising the caller's buffer).
pub(crate) fn poll_read_with<D: Decode, S: Source>(
    mut budget: Budget,
    core: &mut ReadCore<D>,
    cx: &mut Context<'_>,
    inner: &mut S,
    buf: &mut [u8],
) -> Poll<io::Result<usize>> {
    loop {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if budget.spent() && core.has_output() {
            return Budget::yield_now(cx);
        }
        let room = buf.len().min(budget.left.max(1));
        match core.next(&mut buf[..room]) {
            Next::Read(n) => return Poll::Ready(Ok(n)),
            Next::Eof => return Poll::Ready(Ok(0)),
            Next::Fail(e) => return Poll::Ready(Err(e.into())),
            Next::Fill if budget.spent() => return Budget::yield_now(cx),
            Next::Fill => {
                let avail = ready!(inner.fill(cx))?;
                // Not empty unless `avail` is (the end): the budget is not spent.
                let avail = &avail[..avail.len().min(budget.left)];
                let (n, work) = core.feed(avail);
                inner.consume(n);
                budget.charge_call(work);
            }
        }
    }
}

/// Defines `DumpWriter`, `DumpReader`, `hex::EncoderWriter` and
/// `hex::DecoderReader` with their inherent methods in the calling module;
/// the module implements the runtime's traits.
macro_rules! async_types {
    ($rt:literal, $write:literal, $bufread:literal, $shutdown:literal) => {
        use crate::format::Dumper;
        use crate::layout::Layout;
        use crate::parse::ParseOptions;
        use crate::stream::{LineDecoder, ReadCore, WriteCore};

        #[doc = concat!("The async version of [`crate::DumpWriter`] over `", $write, "`: the bytes written")]
        /// are formatted as a hex dump, lines are written as they complete and
        /// offsets continue across writes. Memory is bounded by a few lines.
        ///
        #[doc = concat!("`", $shutdown, "` writes the short last line and the final length")]
        /// line, then shuts the inner writer down; without it the dump is
        /// incomplete (async writers cannot finish on drop). The inner writer
        /// must be `Unpin` (wrap others in `Box::pin`).
        #[doc = crate::asyncio::async_notes!()]
        #[derive(Debug)]
        pub struct DumpWriter<W> {
            pub(crate) inner: W,
            pub(crate) core: WriteCore<Dumper>,
        }

        impl<W> DumpWriter<W> {
            /// A writer dumping into `inner` in `layout`, starting at offset
            /// 0; fails, before anything is written, if the layout does not
            /// [validate](Layout::validate).
            pub fn new(inner: W, layout: Layout) -> Result<Self, crate::Error> {
                Ok(DumpWriter {
                    inner,
                    core: WriteCore::new(Dumper::new(layout)?),
                })
            }

            /// Starts the offsets at `start`; only before anything is written.
            #[must_use]
            pub fn with_start(mut self, start: u64) -> Self {
                self.core.enc.set_start(start);
                self
            }

            /// The offset of the next byte.
            pub fn offset(&self) -> u64 {
                self.core.enc.offset()
            }

            /// The inner writer.
            pub fn get_ref(&self) -> &W {
                &self.inner
            }

            /// The inner writer. Writing to it directly interleaves with the dump.
            pub fn get_mut(&mut self) -> &mut W {
                &mut self.inner
            }

            /// The inner writer; output not yet written to it is lost.
            pub fn into_inner(self) -> W {
                self.inner
            }
        }

        #[doc = concat!("The async version of [`crate::DumpReader`] over `", $bufread, "`: the bytes a")]
        /// hex dump describes, parsed line by line with `*` repeats expanded
        /// lazily. Memory is bounded by the layout's line length (a line is
        /// scanned as it arrives, keeping its first bytes);
        /// [`ParseOptions::max_line_len`] limits a line's length and
        /// [`ParseOptions::max_len`] caps the output. Errors come in input
        /// order as an `io::Error` wrapping the crate's [`Error`](crate::Error).
        /// The inner reader must be `Unpin` (wrap others in `Box::pin`).
        #[doc = crate::asyncio::async_notes!()]
        #[derive(Debug)]
        pub struct DumpReader<R> {
            pub(crate) inner: R,
            pub(crate) core: ReadCore<LineDecoder>,
        }

        impl<R> DumpReader<R> {
            /// A reader of the dump in `layout` read from `inner`. Fails
            /// ([`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout))
            /// if the layout is over the size limits (see
            /// [`DumpParser::new`](crate::DumpParser::new)).
            pub fn new(inner: R, layout: Layout, opts: ParseOptions) -> Result<Self, crate::Error> {
                Ok(DumpReader {
                    inner,
                    core: ReadCore::new(LineDecoder::new(layout, opts)?),
                })
            }

            /// The offset of the first byte, once the first line is read.
            pub fn start(&self) -> Option<u64> {
                self.core.dec.parser.start()
            }

            /// The inner reader.
            pub fn get_ref(&self) -> &R {
                &self.inner
            }

            /// The inner reader.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner
            }

            /// The inner reader.
            pub fn into_inner(self) -> R {
                self.inner
            }
        }

        #[doc = concat!("Plain hex strings over ", $rt, ": the async versions of")]
        /// [`crate::hex::EncoderWriter`] and [`crate::hex::DecoderReader`].
        pub mod hex {
            use crate::hex::{Delimiter, EncodeOptions, Encoder};
            use crate::stream::{HexDecoder, ReadCore, WriteCore};

            #[doc = concat!("The async version of [`crate::hex::EncoderWriter`] over `", $write, "`.")]
            #[doc = concat!("`", $shutdown, "` flushes and shuts the inner writer down.")]
            #[doc = crate::asyncio::async_notes!()]
            #[derive(Debug)]
            pub struct EncoderWriter<W> {
                pub(crate) inner: W,
                pub(crate) core: WriteCore<Encoder>,
            }

            impl<W> EncoderWriter<W> {
                /// A writer encoding into `inner` with `opts`.
                pub fn new(inner: W, opts: EncodeOptions) -> Self {
                    EncoderWriter {
                        inner,
                        core: WriteCore::new(Encoder::new(opts)),
                    }
                }

                /// The inner writer.
                pub fn get_ref(&self) -> &W {
                    &self.inner
                }

                /// The inner writer.
                pub fn get_mut(&mut self) -> &mut W {
                    &mut self.inner
                }

                /// The inner writer; output not yet written to it is lost.
                pub fn into_inner(self) -> W {
                    self.inner
                }
            }

            #[doc = concat!("The async version of [`crate::hex::DecoderReader`] over `", $bufread, "`.")]
            #[doc = crate::asyncio::async_notes!()]
            #[derive(Debug)]
            pub struct DecoderReader<R> {
                pub(crate) inner: R,
                pub(crate) core: ReadCore<HexDecoder>,
            }

            impl<R> DecoderReader<R> {
                /// A reader decoding `inner`; `delimiter` `None` detects it.
                pub fn new(inner: R, delimiter: Option<Delimiter>) -> Self {
                    DecoderReader {
                        inner,
                        core: ReadCore::new(HexDecoder::new(delimiter)),
                    }
                }

                /// The inner reader.
                pub fn get_ref(&self) -> &R {
                    &self.inner
                }

                /// The inner reader.
                pub fn get_mut(&mut self) -> &mut R {
                    &mut self.inner
                }

                /// The inner reader.
                pub fn into_inner(self) -> R {
                    self.inner
                }
            }
        }
    };
}

pub(crate) use async_types;
