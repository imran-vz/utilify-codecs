//! I/O-independent buffering shared by the sync and async adapters.

use crate::engine::{self, DecodeState, SliceOutput};
use crate::error::Error;
use crate::options::Options;

/// Encoded output buffered by the encoders, in bytes.
const ENCODE_BUF: usize = 1024;
/// Input read per step by the decoders, in bytes.
const DECODE_IN: usize = 768;
/// Decoded output of one step: at most 768 new symbols, one symbol
/// completed from a UTF-8 sequence split across reads and two carried
/// symbols give 257 groups (514 bytes); one more byte at the end.
pub(crate) const DECODE_OUT: usize = 516;

/// The state of an encoder: a pending odd byte and buffered output.
#[derive(Debug, Clone)]
pub(crate) struct EncodeCore {
    options: Options,
    pending: Option<u8>,
    buf: [u8; ENCODE_BUF],
    pos: usize,
    len: usize,
    finished: bool,
}

impl EncodeCore {
    pub(crate) fn new(options: Options) -> EncodeCore {
        EncodeCore {
            options,
            pending: None,
            buf: [0; ENCODE_BUF],
            pos: 0,
            len: 0,
            finished: false,
        }
    }

    pub(crate) fn options(&self) -> &Options {
        &self.options
    }

    /// Encoded bytes not yet written to the inner writer.
    pub(crate) fn output(&self) -> &[u8] {
        &self.buf[self.pos..self.len]
    }

    /// Marks `n` bytes of [`output`](Self::output) as written.
    pub(crate) fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.len);
        if self.pos == self.len {
            self.pos = 0;
            self.len = 0;
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// Encodes a prefix of `input` (at least one byte if `input` is not
    /// empty) into the buffer, which must be empty, and returns its length.
    pub(crate) fn encode(&mut self, input: &[u8]) -> usize {
        if input.is_empty() || self.len != 0 {
            return 0;
        }
        let alphabet = *self.options.alphabet();
        let mut consumed = 0;
        let mut written = 0;
        if let Some(a) = self.pending {
            let (c, w) = engine::encode_some(&alphabet, &[a, input[0]], &mut self.buf, false);
            if c == 0 {
                return 0;
            }
            self.pending = None;
            written = w;
            consumed = 1;
        }
        let rest = &input[consumed..];
        let (c, w) = engine::encode_some(&alphabet, rest, &mut self.buf[written..], false);
        written += w;
        consumed += c;
        if let [b] = &rest[c..] {
            self.pending = Some(*b);
            consumed += 1;
        }
        self.len = written;
        self.pos = 0;
        consumed
    }

    /// Encodes the pending odd byte, if any; the buffer must be empty.
    /// Later calls do nothing.
    pub(crate) fn finish(&mut self) {
        if self.finished || self.len != 0 {
            return;
        }
        self.finished = true;
        if let Some(a) = self.pending.take() {
            let alphabet = *self.options.alphabet();
            let (_, w) = engine::encode_some(&alphabet, &[a], &mut self.buf, true);
            self.len = w;
            self.pos = 0;
        }
    }
}

/// The state of a decoder: the engine, an input buffer and decoded output.
#[derive(Debug, Clone)]
pub(crate) struct DecodeCore {
    options: Options,
    state: DecodeState,
    input: [u8; DECODE_IN],
    out: [u8; DECODE_OUT],
    pos: usize,
    len: usize,
    error: Option<Error>,
    eof: bool,
}

/// What a decoder should do next.
pub(crate) enum Next {
    /// Return the error.
    Error(Error),
    /// End of stream.
    Eof,
    /// Read more input into [`DecodeCore::input_buf`].
    Read,
}

impl DecodeCore {
    pub(crate) fn new(options: Options) -> DecodeCore {
        DecodeCore {
            options,
            state: DecodeState::new(),
            input: [0; DECODE_IN],
            out: [0; DECODE_OUT],
            pos: 0,
            len: 0,
            error: None,
            eof: false,
        }
    }

    pub(crate) fn options(&self) -> &Options {
        &self.options
    }

    /// Copies decoded bytes to `dst`, returning how many.
    pub(crate) fn take_output(&mut self, dst: &mut [u8]) -> usize {
        let src = &self.out[self.pos..self.len];
        let n = src.len().min(dst.len());
        dst[..n].copy_from_slice(&src[..n]);
        self.pos += n;
        n
    }

    pub(crate) fn has_output(&self) -> bool {
        self.pos < self.len
    }

    /// What to do once the output is drained.
    pub(crate) fn next(&self) -> Next {
        match self.error {
            Some(e) => Next::Error(e),
            None if self.eof => Next::Eof,
            None => Next::Read,
        }
    }

    pub(crate) fn input_buf(&mut self) -> &mut [u8] {
        &mut self.input
    }

    /// Decodes the `n` bytes read into [`input_buf`](Self::input_buf);
    /// `n == 0` is the end of the input.
    pub(crate) fn decode_read(&mut self, n: usize) {
        if self.error.is_some() || self.eof {
            return;
        }
        let mut sink = SliceOutput {
            buf: &mut self.out,
            len: 0,
        };
        let result = if n == 0 {
            self.eof = true;
            self.state.finish(&self.options, &mut sink)
        } else {
            let n = n.min(DECODE_IN);
            self.state.feed(&self.options, &self.input[..n], &mut sink)
        };
        self.pos = 0;
        self.len = sink.len;
        if let Err(e) = result {
            self.error = Some(e);
        }
    }
}
