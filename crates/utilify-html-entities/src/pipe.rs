//! The part of every I/O adapter that is not I/O: a byte transform and the
//! output it has produced but not yet handed on.

use alloc::{boxed::Box, string::String};

use crate::error::Result;
use crate::stream::{StreamDecoder, StreamEncoder};

/// Input is fed to the transform at most this many bytes at a time, which
/// bounds the output buffer (decoding: about 1.2x; encoding: at most 12x for
/// ASCII input).
pub(crate) const CHUNK: usize = 4096;

/// A sans-I/O byte transform.
pub(crate) trait Transform: Clone {
    fn push(&mut self, input: &[u8], out: &mut String) -> Result<()>;
    fn finish(&mut self, out: &mut String) -> Result<()>;
}

impl Transform for StreamDecoder {
    fn push(&mut self, input: &[u8], out: &mut String) -> Result<()> {
        self.push_bytes(input, out)
    }
    fn finish(&mut self, out: &mut String) -> Result<()> {
        StreamDecoder::finish(self, out)
    }
}

impl Transform for StreamEncoder {
    fn push(&mut self, input: &[u8], out: &mut String) -> Result<()> {
        self.push_bytes(input, out)
    }
    fn finish(&mut self, out: &mut String) -> Result<()> {
        StreamEncoder::finish(self, out)
    }
}

#[derive(Debug)]
pub(crate) struct Pipe<T> {
    transform: T,
    out: String,
    pos: usize,
    finished: bool,
    /// The result of finishing, repeated to later callers.
    finish_result: Result<()>,
    error: Option<crate::Error>,
    /// Reader adapters read their input into this.
    pub(crate) input: Box<[u8]>,
}

impl<T: Transform> Pipe<T> {
    pub(crate) fn reader(transform: T) -> Self {
        Self {
            transform,
            out: String::new(),
            pos: 0,
            finished: false,
            finish_result: Ok(()),
            error: None,
            input: alloc::vec![0; CHUNK].into_boxed_slice(),
        }
    }

    pub(crate) fn writer(transform: T) -> Self {
        Self {
            transform,
            out: String::new(),
            pos: 0,
            finished: false,
            finish_result: Ok(()),
            error: None,
            input: Box::new([]),
        }
    }

    /// Output not handed on yet.
    pub(crate) fn pending(&self) -> &[u8] {
        &self.out.as_bytes()[self.pos..]
    }

    /// Marks `n` bytes of [`pending`](Pipe::pending) as handed on.
    pub(crate) fn consume(&mut self, n: usize) {
        self.pos += n;
        if self.pos >= self.out.len() {
            self.out.clear();
            self.pos = 0;
        }
    }

    /// Copies pending output into `dst`.
    pub(crate) fn take(&mut self, dst: &mut [u8]) -> usize {
        let p = self.pending();
        let n = p.len().min(dst.len());
        dst[..n].copy_from_slice(&p[..n]);
        self.consume(n);
        n
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// Feeds `self.input[..n]` (reader side), or ends the input if `n == 0`.
    ///
    /// An error is held back while there is output from before it to hand
    /// on, then returned by every later call (see [`error`](Pipe::error)).
    pub(crate) fn feed_input(&mut self, n: usize) -> Result<()> {
        let r = if n == 0 {
            self.finish()
        } else {
            let n = n.min(self.input.len());
            self.transform.push(&self.input[..n], &mut self.out)
        };
        if let Err(e) = r {
            self.error = Some(e);
            if self.pending().is_empty() {
                return Err(e);
            }
        }
        Ok(())
    }

    /// The reader side's error, once the output before it has been read.
    pub(crate) fn error(&self) -> Result<()> {
        match self.error {
            Some(e) if self.pending().is_empty() => Err(e),
            _ => Ok(()),
        }
    }

    /// Feeds up to [`CHUNK`] bytes of `data` (writer side); returns how many.
    ///
    /// Transactional: on error the transform state and the output are put
    /// back as they were, so none of `data` has been accepted (the
    /// `Write::write` contract).
    pub(crate) fn feed(&mut self, data: &[u8]) -> Result<usize> {
        let n = data.len().min(CHUNK);
        let saved = self.transform.clone();
        let len = self.out.len();
        if let Err(e) = self.transform.push(&data[..n], &mut self.out) {
            self.transform = saved;
            self.out.truncate(len);
            return Err(e);
        }
        Ok(n)
    }

    /// Ends the input (once).
    pub(crate) fn finish(&mut self) -> Result<()> {
        if !self.finished {
            self.finished = true;
            self.finish_result = self.transform.finish(&mut self.out);
        }
        self.finish_result
    }
}
