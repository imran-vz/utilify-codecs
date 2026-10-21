//! Buffering cores shared by the sync and async stream adapters. They do no
//! I/O themselves; the adapters only move bytes in and out.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::engine::{DecState, EncState, Sink};
use crate::{Error, Options, Result};

/// Raw input bytes encoded per `absorb` call. With line breaking at width 1
/// every 4 bytes become at most 10 output bytes, so the output buffer
/// stays below `ENCODE_CHUNK * 3 + 8`.
const ENCODE_CHUNK: usize = 1024;

/// Encoded input bytes read from the inner reader at a time.
pub(crate) const DECODE_CHUNK: usize = 4096;

/// Encoder side: raw bytes in, encoded bytes waiting to be written out.
#[derive(Debug, Clone)]
pub(crate) struct EncodeBuffer {
    enc: EncState,
    out: Vec<u8>,
    pos: usize,
    /// The outcome of finalisation, once attempted; a failure is terminal.
    finished: Option<Result<()>>,
}

impl EncodeBuffer {
    pub(crate) fn new(opts: &Options) -> Result<EncodeBuffer> {
        Ok(EncodeBuffer {
            enc: EncState::new(opts)?,
            out: Vec::with_capacity(ENCODE_CHUNK * 3 + 8),
            pos: 0,
            finished: None,
        })
    }

    /// Encoded bytes not yet written to the inner writer.
    pub(crate) fn pending(&self) -> &[u8] {
        &self.out[self.pos..]
    }

    /// Marks `n` pending bytes as written.
    pub(crate) fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.out.len());
        if self.pos == self.out.len() {
            self.out.clear();
            self.pos = 0;
        }
    }

    /// Whether finalisation was attempted (successfully or not); no more
    /// data may be written.
    pub(crate) fn is_finished(&self) -> bool {
        self.finished.is_some()
    }

    /// Encodes up to `ENCODE_CHUNK` bytes of `data`; call only when nothing
    /// is pending. Returns how many bytes were taken.
    pub(crate) fn absorb(&mut self, data: &[u8]) -> Result<usize> {
        let n = data.len().min(ENCODE_CHUNK);
        self.enc.feed(&data[..n], &mut self.out)?;
        Ok(n)
    }

    /// Ends the encoding. Runs once; later calls return the same outcome,
    /// so a failed finalisation keeps failing with the same error.
    pub(crate) fn finish(&mut self) -> Result<()> {
        if let Some(res) = self.finished {
            return res;
        }
        let res = self.enc.finish(&mut self.out);
        self.finished = Some(res);
        res
    }
}

/// Up to 8 decoded bytes that did not fit the caller's buffer.
#[derive(Debug, Clone, Default)]
struct Spill {
    buf: [u8; 8],
    start: usize,
    end: usize,
}

/// Writes into the caller's buffer, spilling what does not fit.
struct ReadSink<'a> {
    out: &'a mut [u8],
    len: usize,
    spill: &'a mut Spill,
}

impl Sink for ReadSink<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        let room = self.out.len() - self.len;
        let k = room.min(bytes.len());
        self.out[self.len..self.len + k].copy_from_slice(&bytes[..k]);
        self.len += k;
        let rest = &bytes[k..];
        // At most 4 bytes per decoder step and the caller stops stepping
        // once the buffer is full, so the spill never overflows.
        let end = (self.spill.end + rest.len()).min(self.spill.buf.len());
        let take = end - self.spill.end;
        self.spill.buf[self.spill.end..end].copy_from_slice(&rest[..take]);
        self.spill.end = end;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecodeStatus {
    Running,
    /// The inner reader hit EOF and the decoder finished.
    Done,
    Failed(Error),
}

/// Decoder side: encoded bytes read from the inner reader, decoded bytes
/// handed out.
#[derive(Debug, Clone)]
pub(crate) struct DecodeBuffer {
    dec: DecState,
    input: Box<[u8]>,
    in_pos: usize,
    in_len: usize,
    spill: Spill,
    status: DecodeStatus,
}

impl DecodeBuffer {
    pub(crate) fn new(opts: &Options) -> Result<DecodeBuffer> {
        Ok(DecodeBuffer {
            dec: DecState::new(opts)?,
            input: alloc::vec![0u8; DECODE_CHUNK].into_boxed_slice(),
            in_pos: 0,
            in_len: 0,
            spill: Spill::default(),
            status: DecodeStatus::Running,
        })
    }

    /// Decodes buffered input into `out`. `Ok(0)` with a non-empty `out`
    /// means more input is needed (or the stream is done: see
    /// [`is_done`](Self::is_done)). An error after some bytes were produced
    /// is reported by the next call.
    pub(crate) fn decode(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut len = 0;
        if self.spill.start < self.spill.end {
            let k = (self.spill.end - self.spill.start).min(out.len());
            out[..k].copy_from_slice(&self.spill.buf[self.spill.start..self.spill.start + k]);
            self.spill.start += k;
            len = k;
            if self.spill.start == self.spill.end {
                self.spill = Spill::default();
            }
        }
        if let DecodeStatus::Failed(e) = self.status {
            return if len > 0 { Ok(len) } else { Err(e) };
        }
        let mut sink = ReadSink {
            out,
            len,
            spill: &mut self.spill,
        };
        while sink.len < sink.out.len() && self.in_pos < self.in_len {
            let b = self.input[self.in_pos];
            self.in_pos += 1;
            if let Err(e) = self.dec.step(b, &mut sink) {
                self.status = DecodeStatus::Failed(e);
                break;
            }
        }
        let len = sink.len;
        if len == 0 {
            if let DecodeStatus::Failed(e) = self.status {
                return Err(e);
            }
        }
        Ok(len)
    }

    /// Whether the decoder wants more input from the inner reader.
    pub(crate) fn needs_input(&self) -> bool {
        self.status == DecodeStatus::Running
            && self.in_pos == self.in_len
            && self.spill.start == self.spill.end
    }

    /// Whether everything has been decoded and handed out.
    pub(crate) fn is_done(&self) -> bool {
        self.status == DecodeStatus::Done && self.spill.start == self.spill.end
    }

    /// The buffer to read encoded input into; then call
    /// [`filled`](Self::filled).
    pub(crate) fn input_buf(&mut self) -> &mut [u8] {
        &mut self.input
    }

    /// Records that `n` bytes were read into [`input_buf`](Self::input_buf);
    /// `n == 0` is end of input.
    pub(crate) fn filled(&mut self, n: usize) {
        if n == 0 {
            let mut sink = ReadSink {
                out: &mut [],
                len: 0,
                spill: &mut self.spill,
            };
            self.status = match self.dec.finish(&mut sink) {
                Ok(()) => DecodeStatus::Done,
                Err(e) => DecodeStatus::Failed(e),
            };
        } else {
            self.in_pos = 0;
            self.in_len = n.min(self.input.len());
        }
    }
}
