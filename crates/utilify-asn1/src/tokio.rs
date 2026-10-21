//! Async streaming over `::tokio::io::AsyncRead` (feature `tokio`).
//!
//! Mirrors the `std::io` [`StreamReader`](crate::StreamReader) name for
//! name, with the same options, limits and events. Nothing is spawned; the
//! futures are driven by the caller's runtime, and every method is
//! cancel-safe (progress lives in the reader). There is no async version of
//! the free function [`crate::read_element`]: it never reads past the
//! element, which needs its progress in a future's local state, so it could
//! not be cancel-safe; use [`StreamReader::read_element`].

use alloc::vec::Vec;
use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll as TaskPoll};

use ::tokio::io::AsyncRead;

use crate::error::Result;
use crate::options::DecodeOptions;
use crate::reader::Event;
use crate::stream::{Buffered, ElementPoll, Poll};

/// The async counterpart of [`crate::StreamReader`].
#[derive(Debug)]
pub struct StreamReader<R> {
    inner: R,
    state: Buffered,
}

impl<R: AsyncRead + Unpin> StreamReader<R> {
    /// A reader decoding `inner` under `options`.
    pub fn new(inner: R, options: &DecodeOptions) -> StreamReader<R> {
        StreamReader {
            inner,
            state: Buffered::new(options),
        }
    }

    /// The next event, or `None` at the end of the input.
    ///
    /// Cancel-safe: input read before the future is dropped stays in the
    /// reader, and a later call continues from it. After a cancelled
    /// [`read_element`](StreamReader::read_element), `next` fails with
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) until
    /// `read_element` is called again and completes.
    pub async fn next(&mut self) -> Result<Option<Event<'_>>> {
        let mut budget = Budget::new();
        let raw = loop {
            match self.state.poll_event()? {
                Poll::Event(raw) => break raw,
                Poll::Done => return Ok(None),
                Poll::Read(n) => {
                    read_into(&mut self.inner, &mut self.state, n, &mut budget).await?;
                }
                Poll::Busy => budget.spend_n(Budget::VALIDATE_COST).await,
            }
        };
        Ok(Some(self.state.event(raw)))
    }

    /// The async counterpart of [`crate::StreamReader::read_element`]: the
    /// next complete top-level element, or `None` at the end of the input.
    ///
    /// Cancel-safe: the partly read element is kept in the reader, so a
    /// later call resumes it; nothing is lost or read twice. Until it
    /// completes, [`next`](StreamReader::next) is refused.
    pub async fn read_element(&mut self) -> Result<Option<Vec<u8>>> {
        let mut budget = Budget::new();
        loop {
            match self.state.poll_element()? {
                ElementPoll::Done(e) => return Ok(e),
                ElementPoll::Progress => budget.spend().await,
                ElementPoll::Busy => budget.spend_n(Budget::VALIDATE_COST).await,
                ElementPoll::Read(n) => {
                    read_into(&mut self.inner, &mut self.state, n, &mut budget).await?;
                }
            }
        }
    }

    /// Offset of the next byte to be decoded.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.state.position()
    }

    /// Number of constructed elements currently open.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.state.depth()
    }

    /// The underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The underlying reader (reading from it directly loses data the
    /// decoder has buffered).
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The underlying reader.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

/// Read once into the decoder's scratch buffer. Cancellation-safe: the
/// bytes are committed only after the read completes.
async fn read_into<R: AsyncRead + Unpin + ?Sized>(
    r: &mut R,
    state: &mut Buffered,
    n: usize,
    budget: &mut Budget,
) -> Result<()> {
    loop {
        // Every inner read is charged, `Interrupted` included.
        budget.spend().await;
        let res = {
            let spare = state.spare(n);
            poll_fn(|cx: &mut Context<'_>| -> TaskPoll<std::io::Result<usize>> {
                poll_read_tokio(&mut *r, cx, spare)
            })
            .await
        };
        match res {
            Ok(got) => {
                state.commit(got);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(state.io_error(e)),
        }
    }
}

/// Work allowed per call before yielding to the executor (cooperative
/// scheduling): one budget per public call, charged for every inner read
/// and decode step; when spent, the reader returns `Pending` once and wakes
/// itself.
struct Budget(u32);

impl Budget {
    const STEPS: u32 = 256;
    /// About 512 KiB of contents validation per poll.
    const VALIDATE_COST: u32 = 32;

    fn new() -> Budget {
        Budget(Budget::STEPS)
    }

    async fn spend(&mut self) {
        self.spend_n(1).await;
    }

    /// Charge `n` units (a validation step of up to 64 KiB costs
    /// [`Budget::VALIDATE_COST`]).
    async fn spend_n(&mut self, n: u32) {
        self.0 = self.0.saturating_sub(n);
        if self.0 > 0 {
            return;
        }
        self.0 = Budget::STEPS;
        let mut yielded = false;
        poll_fn(|cx: &mut Context<'_>| {
            if yielded {
                TaskPoll::Ready(())
            } else {
                yielded = true;
                cx.waker().wake_by_ref();
                TaskPoll::Pending
            }
        })
        .await;
    }
}

fn poll_read_tokio<R: AsyncRead + Unpin + ?Sized>(
    r: &mut R,
    cx: &mut Context<'_>,
    spare: &mut [u8],
) -> TaskPoll<std::io::Result<usize>> {
    let mut rb = ::tokio::io::ReadBuf::new(spare);
    match Pin::new(r).poll_read(cx, &mut rb) {
        TaskPoll::Ready(Ok(())) => TaskPoll::Ready(Ok(rb.filled().len())),
        TaskPoll::Ready(Err(e)) => TaskPoll::Ready(Err(e)),
        TaskPoll::Pending => TaskPoll::Pending,
    }
}
