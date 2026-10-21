//! Framed `std::io` reader and writer.

use std::io::{self, Read, Write};

use alloc::vec::Vec;

use crate::stream::{Outgoing, ReadCore, Step, WriteCore};
use crate::{Error, Options, Result};

/// Reads `0x00`-delimited COBS frames from a [`std::io::Read`].
///
/// Buffers input internally (8 KiB), so the source need not be buffered.
/// Uses [`Options::lenient`], [`Options::skip_empty_frames`] and
/// [`Options::max_frame_len`] (default 1 MiB), which bounds memory. After a
/// decoding error the reader resynchronises at the next delimiter and can
/// keep going; `Interrupted` reads are retried, other I/O errors (including
/// `WouldBlock`) are returned without losing state.
///
/// ```
/// use utilify_cobs::{FrameReader, Options};
/// let wire: &[u8] = b"\x02\x11\x01\x00\x04abc\x00";
/// let mut reader = FrameReader::new(wire, Options::STANDARD);
/// assert_eq!(reader.read_frame().unwrap(), Some(&b"\x11\x00"[..]));
/// assert_eq!(reader.read_frame().unwrap(), Some(&b"abc"[..]));
/// assert_eq!(reader.read_frame().unwrap(), None);
/// ```
///
/// It is also an [`Iterator`] over owned frames.
#[derive(Debug)]
pub struct FrameReader<R> {
    inner: R,
    core: ReadCore,
}

impl<R> FrameReader<R> {
    /// Wrap `inner`.
    pub fn new(inner: R, opts: Options) -> Self {
        Self {
            inner,
            core: ReadCore::new(opts),
        }
    }

    /// The options in use.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The wrapped reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// The wrapped reader, mutably. Reading from it directly skips data.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Bytes read from the source but not yet decoded.
    pub fn buffer(&self) -> &[u8] {
        self.core.buffered()
    }

    /// Give back the wrapped reader. Bytes already buffered (see
    /// [`FrameReader::buffer`]) are lost.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> FrameReader<R> {
    /// Read the next frame. Returns `Ok(None)` at a clean end of input
    /// (between frames).
    ///
    /// # Errors
    ///
    /// Decoding errors of [`Decoder`](crate::Decoder) (the reader stays
    /// usable), [`ErrorKind::MissingDelimiter`](crate::ErrorKind::MissingDelimiter)
    /// when the input ends inside a frame (unless lenient), and I/O errors.
    pub fn read_frame(&mut self) -> Result<Option<&[u8]>> {
        loop {
            match self.core.step() {
                Step::Frame => return Ok(Some(self.core.frame())),
                Step::Error(e) => return Err(e),
                Step::NeedInput => {}
            }
            let n = loop {
                match self.inner.read(self.core.spare()) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(Error::from(e)),
                }
            };
            if n == 0 {
                return if self.core.eof()? {
                    Ok(Some(self.core.frame()))
                } else {
                    Ok(None)
                };
            }
            self.core.filled(n);
        }
    }

    /// Read the next frame into an owned `Vec`.
    ///
    /// # Errors
    ///
    /// As [`FrameReader::read_frame`].
    pub fn read_frame_vec(&mut self) -> Result<Option<Vec<u8>>> {
        match self.read_frame() {
            Ok(Some(_)) => Ok(Some(self.core.take_frame())),
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl<R: Read> Iterator for FrameReader<R> {
    type Item = Result<Vec<u8>>;

    /// The next frame as a `Vec`, `None` at a clean end of input.
    fn next(&mut self) -> Option<Self::Item> {
        self.read_frame_vec().transpose()
    }
}

/// Writes `0x00`-delimited COBS frames to a [`std::io::Write`].
///
/// Each frame is encoded with the writer's options (variant, phantom
/// handling) and always ends with `0x00`. Payloads longer than
/// [`Options::max_frame_len`] are refused. Frames are encoded as they are
/// written, through an internal buffer of about 8 KiB, never whole into
/// memory. If a write fails part-way, the frame is still accepted whole:
/// the rest of its payload not yet encoded is copied into the writer (at
/// most [`Options::max_frame_len`] bytes) and sent first by the next
/// [`write_frame`](Self::write_frame) or [`flush`](Self::flush), so the
/// stream never carries a torn frame.
///
/// ```
/// use utilify_cobs::{FrameWriter, Options};
/// let mut writer = FrameWriter::new(Vec::new(), Options::STANDARD);
/// writer.write_frame(b"\x11\x00").unwrap();
/// writer.write_frame(b"abc").unwrap();
/// assert_eq!(writer.into_inner(), b"\x02\x11\x01\x00\x04abc\x00");
/// ```
#[derive(Debug)]
pub struct FrameWriter<W> {
    inner: W,
    core: WriteCore,
}

impl<W> FrameWriter<W> {
    /// Wrap `inner`.
    pub fn new(inner: W, opts: Options) -> Self {
        Self {
            inner,
            core: WriteCore::new(opts),
        }
    }

    /// The options in use.
    pub fn options(&self) -> &Options {
        self.core.options()
    }

    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// The wrapped writer, mutably. Writing to it directly can corrupt a
    /// frame that is still pending.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Encoded bytes of the current frame not yet accepted by the writer.
    /// The rest of a frame is encoded only as these are accepted, so this
    /// can be empty while a frame is unfinished; see
    /// [`has_pending`](Self::has_pending).
    pub fn pending(&self) -> &[u8] {
        self.core.pending()
    }

    /// Whether part of a frame (encoded or not) is still to be written.
    pub fn has_pending(&self) -> bool {
        self.core.has_pending()
    }

    /// Give back the wrapped writer. Pending bytes and the unwritten rest
    /// of a frame (see [`FrameWriter::has_pending`]) are lost; call
    /// [`flush`](Self::flush) first.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> FrameWriter<W> {
    /// Encode `payload` and write it as one frame. Does not flush.
    ///
    /// Follows the `Write` contract: `Err` means `payload` was not accepted
    /// (nothing of it was written). If the writer fails after part of the
    /// frame went out, the frame is accepted, `Ok` is returned, the unsent
    /// rest stays in the writer (see [`has_pending`](Self::has_pending)),
    /// and the error is returned
    /// by the next `write_frame` or [`flush`](Self::flush), which then
    /// resend the rest. Bytes still pending from an earlier call are sent
    /// before `payload` is taken.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::FrameTooLong`](crate::ErrorKind::FrameTooLong) (checked
    /// before anything is written) and I/O errors.
    pub fn write_frame(&mut self, payload: &[u8]) -> Result<()> {
        self.core.take_deferred()?;
        write_pending(&mut self.inner, &mut self.core, &[])?;
        self.core.begin(payload)?;
        // Dropping `out` keeps the rest of a frame that failed part-way.
        let out = Outgoing {
            core: &mut self.core,
            payload,
        };
        match write_pending(&mut self.inner, out.core, payload) {
            Ok(()) => Ok(()),
            Err(e) => out.core.frame_failed(e),
        }
    }

    /// Write any pending bytes and flush the wrapped writer.
    ///
    /// # Errors
    ///
    /// I/O errors.
    pub fn flush(&mut self) -> Result<()> {
        self.core.take_deferred()?;
        write_pending(&mut self.inner, &mut self.core, &[])?;
        self.inner.flush().map_err(Error::from)
    }
}

/// Write everything pending, encoding the rest of an open frame piece by
/// piece (`payload` as for [`WriteCore::refill`]).
fn write_pending<W: Write>(inner: &mut W, core: &mut WriteCore, payload: &[u8]) -> Result<()> {
    loop {
        if core.needs_refill() {
            core.refill(payload, usize::MAX)?;
            continue;
        }
        if core.pending().is_empty() {
            return Ok(());
        }
        match inner.write(core.pending()) {
            Ok(0) => return Err(Error::from(io::Error::from(io::ErrorKind::WriteZero))),
            Ok(n) => core.advance(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::from(e)),
        }
    }
}
