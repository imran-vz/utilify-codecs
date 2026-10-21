//! `std::io` integration.

use alloc::vec::Vec;
use core::fmt;
use std::io;

/// Adapts a [`std::io::Write`] sink to [`core::fmt::Write`] without ever
/// losing or repeating output.
///
/// `fmt::Error` cannot say how much was written, so when a write fails
/// part-way the adapter keeps the bytes the inner writer has not accepted
/// (at most the text of that one call) and writes them first on the next
/// call, like `std::io::BufWriter` after an error. While bytes are kept, a
/// [`write_str`](fmt::Write::write_str) first writes them; if that fails it
/// returns `Err` without taking any of its own text, so kept output never
/// grows beyond one call's text. The failure itself is kept for
/// [`take_error`](IoWriter::take_error).
///
/// [`Emitter::from_io`](crate::Emitter::from_io) uses it and reports the
/// kept error as [`ErrorKind::Io`](crate::ErrorKind::Io); retrying with
/// [`Emitter::flush`](crate::Emitter::flush) or the next event writes the
/// rest.
#[derive(Debug)]
pub struct IoWriter<W> {
    inner: W,
    error: Option<io::Error>,
    /// Bytes given to the adapter but not yet accepted by `inner`.
    pending: Vec<u8>,
}

impl<W: io::Write> IoWriter<W> {
    /// Wraps `inner`.
    pub fn new(inner: W) -> IoWriter<W> {
        IoWriter {
            inner,
            error: None,
            pending: Vec::new(),
        }
    }

    /// Takes the error of the last failed write, if any.
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }

    /// Bytes kept after a failed write, not yet accepted by the inner
    /// writer.
    pub fn pending(&self) -> &[u8] {
        &self.pending
    }

    /// Writes the kept bytes, if any, then flushes the inner writer.
    /// Returns `Ok` only once every byte has been accepted.
    pub fn write_pending(&mut self) -> io::Result<()> {
        self.drain()?;
        self.inner.flush()
    }

    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The wrapped writer, mutably.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Unwraps the writer (dropping any kept bytes; see
    /// [`pending`](IoWriter::pending)).
    pub fn into_inner(self) -> W {
        self.inner
    }

    /// Writes `pending`, keeping what was not accepted.
    fn drain(&mut self) -> io::Result<()> {
        let mut done = 0;
        let r = loop {
            if done == self.pending.len() {
                break Ok(());
            }
            match self.inner.write(&self.pending[done..]) {
                Ok(0) => break Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        self.pending.drain(..done);
        if self.pending.capacity() > 64 * 1024 && self.pending.len() < 16 * 1024 {
            self.pending.shrink_to(16 * 1024);
        }
        r
    }

    /// Writes the kept bytes, if any, without flushing.
    pub(crate) fn drain_pending(&mut self) -> io::Result<()> {
        self.drain()
    }

    /// Writes `s` after any kept bytes. If the kept bytes cannot all be
    /// written, `s` is not taken; if `s` fails part-way, its rest is kept.
    fn write_bytes(&mut self, s: &[u8]) -> io::Result<()> {
        self.drain()?;
        let mut done = 0;
        while done < s.len() {
            match self.inner.write(&s[done..]) {
                Ok(0) => {
                    self.pending.extend_from_slice(&s[done..]);
                    return Err(io::ErrorKind::WriteZero.into());
                }
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.pending.extend_from_slice(&s[done..]);
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

impl<W: io::Write> fmt::Write for IoWriter<W> {
    /// Writes `s` (see the type documentation for what is kept on
    /// failure).
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_bytes(s.as_bytes()).map_err(|e| {
            self.error = Some(e);
            fmt::Error
        })
    }
}
