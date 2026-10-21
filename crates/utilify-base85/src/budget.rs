//! The cooperative budget shared by the `tokio` and `futures-io` adapters.

use core::task::{Context, Poll, ready};
use std::io;

/// Inner calls one public async `poll_*` call may make before it yields.
pub(crate) const POLL_BUDGET: usize = 16;

/// The budget of one public `poll_*` call, shared by every loop in it
/// (drain, then flush or shutdown; reads) and charged for every inner
/// call: successful short reads and writes, `Interrupted`, and the final
/// flush, shutdown or close. Spent, the call wakes its task and returns
/// `Pending`, keeping all state in the adapter.
#[derive(Debug)]
pub(crate) struct Budget {
    left: usize,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Budget { left: POLL_BUDGET }
    }

    /// Charges one inner call; `false` (nothing charged) once spent.
    pub(crate) fn take(&mut self) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        true
    }
}

/// Wakes the task and returns `Pending`: the budget is spent.
pub(crate) fn yield_now<T>(cx: &mut Context<'_>) -> Poll<T> {
    cx.waker().wake_by_ref();
    Poll::Pending
}

/// Output waiting to be written to an inner writer.
pub(crate) trait Pending {
    fn pending(&self) -> &[u8];
    fn consume(&mut self, n: usize);
}

impl Pending for crate::stream::EncodeBuffer {
    fn pending(&self) -> &[u8] {
        crate::stream::EncodeBuffer::pending(self)
    }
    fn consume(&mut self, n: usize) {
        crate::stream::EncodeBuffer::consume(self, n);
    }
}

/// Writes pending output with `write` until there is none (`Ok(true)`) or
/// the budget is spent (`Ok(false)`, without waking). `Interrupted` is
/// retried, each attempt charged.
pub(crate) fn drain_some<P: Pending>(
    out: &mut P,
    budget: &mut Budget,
    cx: &mut Context<'_>,
    mut write: impl FnMut(&mut Context<'_>, &[u8]) -> Poll<io::Result<usize>>,
) -> Poll<io::Result<bool>> {
    while !out.pending().is_empty() {
        if !budget.take() {
            return Poll::Ready(Ok(false));
        }
        match ready!(write(cx, out.pending())) {
            Ok(0) => {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write encoded output",
                )));
            }
            Ok(n) => out.consume(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Poll::Ready(Err(e)),
        }
    }
    Poll::Ready(Ok(true))
}

/// Writes all pending output, yielding once the budget is spent.
pub(crate) fn poll_drain<P: Pending>(
    out: &mut P,
    budget: &mut Budget,
    cx: &mut Context<'_>,
    write: impl FnMut(&mut Context<'_>, &[u8]) -> Poll<io::Result<usize>>,
) -> Poll<io::Result<()>> {
    if ready!(drain_some(out, budget, cx, write))? {
        Poll::Ready(Ok(()))
    } else {
        yield_now(cx)
    }
}

/// An inner flush, shutdown or close: retried after `Interrupted`, each
/// call charged; a spent budget yields before the call.
pub(crate) fn poll_inner(
    budget: &mut Budget,
    cx: &mut Context<'_>,
    mut call: impl FnMut(&mut Context<'_>) -> Poll<io::Result<()>>,
) -> Poll<io::Result<()>> {
    loop {
        if !budget.take() {
            return yield_now(cx);
        }
        match ready!(call(cx)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            r => return Poll::Ready(r),
        }
    }
}
