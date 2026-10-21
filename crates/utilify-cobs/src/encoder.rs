//! Incremental (streaming) encoder.

use crate::slice::{MAX_CODE, MAX_RUN};
use crate::{Error, ErrorKind, Options, Variant};

/// Incremental COBS encoder for data that arrives in pieces, down to one
/// byte at a time. Works without `std` or `alloc`: it holds one code block
/// (255 bytes) and hands each finished block to a sink.
///
/// The sink is any `FnMut(&[u8]) -> Result<(), E>` where `E: From<Error>`
/// (so the encoder can report [`ErrorKind::FrameTooLong`]). It must be
/// *atomic*: a call that returns `Err` has accepted none of its bytes. A
/// UART driver that queues whole blocks, a copy into a fixed buffer or a
/// `Vec` all qualify; `std::io::Write::write_all` does **not** (it can write
/// a prefix and then fail), so for `std::io` and async writers use
/// [`FrameWriter`] instead, which tracks partial writes. Output is
/// byte-for-byte that of [`encode_to_slice`] with the same options,
/// including [`Options::delimiter`] (written by [`Encoder::finish`]).
///
/// ```
/// use utilify_cobs::{Encoder, Error, Options};
/// let mut out = Vec::new();
/// let mut sink = |block: &[u8]| -> Result<(), Error> {
///     out.extend_from_slice(block);
///     Ok(())
/// };
/// let mut enc = Encoder::new(Options::STANDARD.delimiter(true));
/// for &b in b"\x11\x22\x00\x33" {
///     enc.push(b, &mut sink).unwrap();
/// }
/// enc.finish(&mut sink).unwrap();
/// assert_eq!(out, b"\x03\x11\x22\x02\x33\x00");
/// ```
///
/// # Errors and retries
///
/// With an atomic sink the encoder keeps its state consistent, so every
/// operation can be retried after a sink error:
///
/// - [`push`](Self::push) that fails has not consumed the byte;
/// - [`encode`](Self::encode) returns how many bytes it consumed before the
///   failure;
/// - [`finish`](Self::finish) that fails resumes where it stopped when
///   called again (and [`encode`](Self::encode) after a failed `finish`
///   completes that frame first).
///
/// [`Options::max_frame_len`] is enforced: a frame never grows past what a
/// [`Decoder`](crate::Decoder) with the same options accepts, and the byte
/// that would exceed it is refused before anything is written. That error
/// is terminal for the frame: `push`, `encode` and `finish` keep returning
/// it until [`reset`](Self::reset), so a truncated frame is never finished.
///
/// [`encode_to_slice`]: crate::encode_to_slice
/// [`ErrorKind::FrameTooLong`]: crate::ErrorKind::FrameTooLong
#[cfg_attr(feature = "std", doc = "[`FrameWriter`]: crate::FrameWriter")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`FrameWriter`]: https://docs.rs/utilify-cobs/latest/utilify_cobs/struct.FrameWriter.html"
)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Encoder {
    opts: Options,
    /// `block[0]` is the code slot, `block[1..=len]` the pending data.
    block: [u8; MAX_RUN + 1],
    len: usize,
    /// Payload bytes consumed in the current frame.
    total: usize,
    /// Progress of `finish`: 0 not started, then the next step to emit.
    finishing: u8,
    /// The frame exceeded `max_frame_len`; terminal until reset.
    failed: Option<Error>,
}

impl Encoder {
    /// A new encoder at the start of a frame.
    #[must_use]
    pub const fn new(opts: Options) -> Self {
        Self {
            opts,
            block: [0; MAX_RUN + 1],
            len: 0,
            total: 0,
            finishing: 0,
            failed: None,
        }
    }

    /// The options in use.
    #[must_use]
    pub const fn options(&self) -> &Options {
        &self.opts
    }

    /// Discard the frame in progress (including an unfinished `finish`).
    pub fn reset(&mut self) {
        self.len = 0;
        self.total = 0;
        self.finishing = 0;
        self.failed = None;
    }

    /// Payload bytes consumed so far in the current frame.
    #[must_use]
    pub const fn frame_len(&self) -> usize {
        self.total
    }

    /// Encode one byte of the current frame; see [`encode`](Self::encode).
    /// On error the byte has not been consumed.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::FrameTooLong`](crate::ErrorKind::FrameTooLong), or
    /// whatever `sink` returns.
    pub fn push<E: From<Error>>(
        &mut self,
        byte: u8,
        sink: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        self.encode(&[byte], sink).1
    }

    /// Encode more bytes of the current frame, passing every completed code
    /// block to `sink`. Returns the number of bytes of `data` consumed (all
    /// of them unless there is an error) and the result.
    ///
    /// A full 254-byte block is held back until the next byte arrives,
    /// because if the frame ends there it may be written differently
    /// (§III.B optimization, COBS/R).
    pub fn encode<E: From<Error>>(
        &mut self,
        data: &[u8],
        mut sink: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> (usize, Result<(), E>) {
        if let Some(e) = &self.failed {
            return (0, Err(E::from(e.clone())));
        }
        if self.finishing != 0 {
            if let Err(e) = self.finish(&mut sink) {
                return (0, Err(e));
            }
        }
        let max = self.opts.max_frame_len;
        let mut rest = data;
        while let Some(&first) = rest.first() {
            let consumed = data.len() - rest.len();
            if self.total >= max {
                let e = Error::at(ErrorKind::FrameTooLong { limit: max }, self.total);
                self.failed = Some(e.clone());
                return (consumed, Err(E::from(e)));
            }
            if self.len == MAX_RUN {
                // More data follows a full block: it is a plain 0xFF block.
                self.block[0] = MAX_CODE;
                if let Err(e) = sink(&self.block) {
                    return (consumed, Err(e));
                }
                self.len = 0;
            }
            if first == 0 {
                self.block[0] = (self.len + 1) as u8;
                if let Err(e) = sink(&self.block[..=self.len]) {
                    return (consumed, Err(e));
                }
                self.len = 0;
                self.total += 1;
                rest = &rest[1..];
                continue;
            }
            // Copy the run of non-zero bytes that fits in this block (and
            // under the frame limit).
            let room = (MAX_RUN - self.len).min(max - self.total);
            let take = rest
                .iter()
                .take(room)
                .position(|&b| b == 0)
                .unwrap_or(room.min(rest.len()));
            self.block[1 + self.len..1 + self.len + take].copy_from_slice(&rest[..take]);
            self.len += take;
            self.total += take;
            rest = &rest[take..];
        }
        (data.len(), Ok(()))
    }

    /// End the current frame: write the final block (and the delimiter, if
    /// [`Options::delimiter`] is on) to `sink`. The encoder is then ready
    /// for the next frame. If the sink fails, calling `finish` again resumes
    /// with the part that was not accepted.
    ///
    /// # Errors
    ///
    /// The frame's [`ErrorKind::FrameTooLong`] error, if `encode` reported
    /// one, or whatever `sink` returns.
    pub fn finish<E: From<Error>>(
        &mut self,
        mut sink: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        if let Some(e) = &self.failed {
            return Err(E::from(e.clone()));
        }
        let len = self.len;
        let listing = len == MAX_RUN && self.opts.always_append_phantom;
        if self.finishing == 0 {
            self.finishing = 1;
        }
        if self.finishing == 1 {
            if listing {
                // Listing 1: the full block, then the phantom zero as 0x01.
                self.block[0] = MAX_CODE;
                sink(&self.block)?;
            } else {
                let code = if len == MAX_RUN {
                    MAX_CODE
                } else {
                    (len + 1) as u8
                };
                let last = self.block[len];
                if self.opts.variant == Variant::CobsR && len > 0 && last >= code {
                    // COBS/R: the last data byte takes the code byte's place.
                    // `block[len]` keeps that byte, so a retry is identical.
                    self.block[0] = last;
                    sink(&self.block[..len])?;
                } else {
                    self.block[0] = code;
                    sink(&self.block[..=len])?;
                }
            }
            self.finishing = 2;
        }
        if self.finishing == 2 {
            if listing {
                sink(&[1])?;
            }
            self.finishing = 3;
        }
        if self.opts.delimiter {
            sink(&[0])?;
        }
        self.reset();
        Ok(())
    }
}
