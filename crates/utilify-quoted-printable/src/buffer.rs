//! Buffering shared by the sync and async I/O adapters.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::decode::{Decoder, Sink};
use crate::encode::Encoder;
use crate::error::Error;
use crate::options::{DecodeOptions, EncodeOptions};

/// Input octets taken per step.
pub(crate) const CHUNK: usize = 8 * 1024;

/// Decoded octets handed out per read or poll, whatever the size of the
/// caller's buffer: expanding a long white-space run is work too, so it is
/// done in pieces of at most this size (the rest of the run stays a count).
pub(crate) const OUTPUT_PER_READ: usize = 64 * 1024;

/// Async adapters: inner `poll_read` / `poll_write` / `poll_flush` /
/// `poll_shutdown` calls one public poll may make before it wakes itself
/// and returns `Pending`. Shared by every loop in that poll.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) const POLL_BUDGET: usize = 32;

/// The work allowance of one public async poll.
#[cfg(any(feature = "tokio", feature = "futures-io"))]
pub(crate) struct Budget(usize);

#[cfg(any(feature = "tokio", feature = "futures-io"))]
impl Budget {
    pub(crate) const fn new() -> Self {
        Self(POLL_BUDGET)
    }

    /// Charges one inner call; when the budget is spent, wakes the task and
    /// returns `Pending`.
    pub(crate) fn charge(&mut self, cx: &mut core::task::Context<'_>) -> core::task::Poll<()> {
        if self.0 == 0 {
            cx.waker().wake_by_ref();
            return core::task::Poll::Pending;
        }
        self.0 -= 1;
        core::task::Poll::Ready(())
    }
}

/// Encoded output waiting to be written, and the encoder producing it.
#[derive(Debug)]
pub(crate) struct EncodeBuffer {
    encoder: Encoder,
    out: String,
    written: usize,
    finished: bool,
}

impl EncodeBuffer {
    pub(crate) const fn new(options: EncodeOptions) -> Self {
        Self {
            encoder: Encoder::new(options),
            out: String::new(),
            written: 0,
            finished: false,
        }
    }

    pub(crate) const fn options(&self) -> &EncodeOptions {
        self.encoder.options()
    }

    pub(crate) const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Output not yet written.
    pub(crate) fn pending(&self) -> &[u8] {
        self.out.as_bytes().get(self.written..).unwrap_or_default()
    }

    /// Marks `n` pending octets as written.
    pub(crate) fn advance(&mut self, n: usize) {
        self.written += n;
        if self.written >= self.out.len() {
            self.out.clear();
            self.written = 0;
        }
    }

    /// Encodes up to [`CHUNK`] octets of `input` (only call with nothing
    /// pending); returns how many were taken.
    pub(crate) fn accept(&mut self, input: &[u8]) -> usize {
        let n = input.len().min(CHUNK);
        self.encoder.encode_chunk(&input[..n], &mut self.out);
        n
    }

    /// Ends the input (once); its tail becomes pending. Encoding has no
    /// data errors, so finishing can only fail in the wrapped writer, and a
    /// retry simply continues draining what is pending.
    pub(crate) fn finish(&mut self) {
        if !self.finished {
            self.encoder.finish(&mut self.out);
            self.finished = true;
        }
    }
}

/// What a reader should do next.
pub(crate) enum Step {
    /// Decoded octets are available.
    Output,
    /// Decoding failed.
    Failed(Error),
    /// The stream is decoded completely.
    Done,
    /// Read more input into [`DecodeBuffer::input`], then call
    /// [`DecodeBuffer::consume`].
    NeedInput,
}

#[derive(Debug)]
enum Segment {
    Bytes {
        data: Vec<u8>,
        read: usize,
    },
    Run {
        byte: u8,
        count: usize,
    },
    /// Held white space taken over from the decoder as it is: runs before
    /// `next` are read; every count is at least 1.
    Runs {
        runs: Vec<(u8, usize)>,
        next: usize,
    },
}

/// Held white space with up to this many runs is queued run by run; a
/// longer list is queued as it is, without traversing it.
const RUNS_INLINE: usize = 8;

/// Decoded output as a queue of literal blocks and octet runs. Runs (held
/// white space that turned out to be data) are kept as counts and expanded
/// only into the reader's destination, so a long run never needs a buffer
/// of its size.
#[derive(Debug, Default)]
struct Output {
    segments: VecDeque<Segment>,
}

impl Output {
    fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    fn clear(&mut self) {
        self.segments.clear();
    }

    /// Appends literal octets to the last block (or a new one).
    fn append(&mut self, bytes: impl IntoIterator<Item = u8>) {
        if let Some(Segment::Bytes { data, .. }) = self.segments.back_mut() {
            data.extend(bytes);
            return;
        }
        self.segments.push_back(Segment::Bytes {
            data: bytes.into_iter().collect(),
            read: 0,
        });
    }

    /// Copies into `dst`. Every segment (and every run of a
    /// [`Segment::Runs`]) holds at least one octet, so the segments and runs
    /// visited are bounded by `dst.len()` too.
    fn copy_to(&mut self, dst: &mut [u8]) -> usize {
        let mut n = 0;
        while n < dst.len() {
            let Some(front) = self.segments.front_mut() else {
                break;
            };
            let exhausted = match front {
                Segment::Bytes { data, read } => {
                    let available = data.get(*read..).unwrap_or_default();
                    let k = available.len().min(dst.len() - n);
                    dst[n..n + k].copy_from_slice(&available[..k]);
                    *read += k;
                    n += k;
                    *read >= data.len()
                }
                Segment::Run { byte, count } => {
                    let k = (*count).min(dst.len() - n);
                    dst[n..n + k].fill(*byte);
                    *count -= k;
                    n += k;
                    *count == 0
                }
                Segment::Runs { runs, next } => {
                    while n < dst.len() {
                        let Some((byte, count)) = runs.get_mut(*next) else {
                            break;
                        };
                        let k = (*count).min(dst.len() - n);
                        dst[n..n + k].fill(*byte);
                        *count -= k;
                        n += k;
                        if *count == 0 {
                            *next += 1;
                        }
                    }
                    *next >= runs.len()
                }
            };
            if exhausted {
                self.segments.pop_front();
            }
        }
        n
    }
}

impl Sink for Output {
    fn push(&mut self, byte: u8) {
        self.append([byte]);
    }

    fn extend_from_slice(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.append(bytes.iter().copied());
        }
    }

    fn push_run(&mut self, byte: u8, count: usize) {
        if count == 0 {
            return;
        }
        if let Some(Segment::Run {
            byte: last,
            count: n,
        }) = self.segments.back_mut()
        {
            if *last == byte {
                *n += count;
                return;
            }
        }
        if count <= 16 {
            // Short runs are cheaper as bytes.
            self.append(core::iter::repeat_n(byte, count));
        } else {
            self.segments.push_back(Segment::Run { byte, count });
        }
    }

    fn push_runs(&mut self, runs: &mut Vec<(u8, usize)>) {
        if runs.len() <= RUNS_INLINE {
            for &(byte, count) in runs.iter() {
                self.push_run(byte, count);
            }
            runs.clear();
        } else {
            self.segments.push_back(Segment::Runs {
                runs: core::mem::take(runs),
                next: 0,
            });
        }
    }
}

/// Input and decoded output buffers, and the decoder between them.
#[derive(Debug)]
pub(crate) struct DecodeBuffer {
    decoder: Decoder,
    input: Box<[u8]>,
    out: Output,
    error: Option<Error>,
    done: bool,
}

impl DecodeBuffer {
    pub(crate) fn new(options: DecodeOptions) -> Self {
        Self {
            decoder: Decoder::new(options),
            input: vec![0; CHUNK].into_boxed_slice(),
            out: Output::default(),
            error: None,
            done: false,
        }
    }

    pub(crate) const fn options(&self) -> &DecodeOptions {
        self.decoder.options()
    }

    pub(crate) fn step(&self) -> Step {
        if !self.out.is_empty() {
            Step::Output
        } else if let Some(error) = self.error {
            Step::Failed(error)
        } else if self.done {
            Step::Done
        } else {
            Step::NeedInput
        }
    }

    /// How many octets the next [`copy_to`](Self::copy_to) may write into
    /// a buffer of `room` octets: at most [`OUTPUT_PER_READ`].
    pub(crate) fn output_limit(room: usize) -> usize {
        room.min(OUTPUT_PER_READ)
    }

    /// Copies available output into `dst` (at most [`OUTPUT_PER_READ`]
    /// octets, at least one when there is output and room); returns the
    /// count.
    pub(crate) fn copy_to(&mut self, dst: &mut [u8]) -> usize {
        let room = Self::output_limit(dst.len());
        self.out.copy_to(&mut dst[..room])
    }

    /// The buffer to read input into.
    pub(crate) fn input(&mut self) -> &mut [u8] {
        &mut self.input
    }

    /// Decodes the first `n` octets of [`input`](Self::input); `n == 0`
    /// means end of input. Only call when [`step`](Self::step) says
    /// [`Step::NeedInput`].
    pub(crate) fn consume(&mut self, n: usize) {
        self.out.clear();
        let result = if n == 0 {
            self.done = true;
            self.decoder.finish_partial(&mut self.out)
        } else {
            let n = n.min(self.input.len());
            self.decoder
                .decode_chunk_partial(&self.input[..n], &mut self.out)
        };
        if let Err(error) = result {
            self.error = Some(error);
        }
    }
}
