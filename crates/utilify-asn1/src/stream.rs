//! Streaming readers: the buffer management shared by the sync and async
//! drivers, and the `std::io` driver.

use alloc::vec::Vec;

use crate::core::{Core, Raw, Step};
use crate::error::{Error, ErrorKind, Result};
use crate::options::DecodeOptions;
use crate::reader::Event;

/// Read size when the decoder can take any amount.
const BLOCK: usize = 8 * 1024;

/// The decoder core plus its input buffer. Drivers call [`Buffered::poll`]
/// and, when asked, read into [`Buffered::spare`] and [`Buffered::commit`].
#[derive(Debug)]
pub(crate) struct Buffered {
    core: Core,
    buf: Vec<u8>,
    base: u64,
    eof: bool,
    failed: Option<Error>,
    /// Exact mode (whole-element reads): never read past what is needed,
    /// never discard, stop after one element.
    exact: bool,
    limit: usize,
    started: bool,
    /// Read target, kept apart from `buf` so that an interrupted or
    /// cancelled read commits nothing; initialised once and reused.
    scratch: Vec<u8>,
    /// Start of the element being captured by `read_element`.
    capture: Option<u64>,
}

pub(crate) enum ElementPoll {
    /// The element (or `None` at the end of the input).
    Done(Option<Vec<u8>>),
    /// An event was decoded; call again.
    Progress,
    /// A validation step was done; call again.
    Busy,
    /// Read, then call again.
    Read(usize),
}

pub(crate) enum Poll {
    /// Bounded work done without an event; call again (async: charge the
    /// budget).
    Busy,
    Event(Raw),
    Done,
    /// Read at least one byte, at most this many (exact mode) or any amount.
    Read(usize),
}

impl Buffered {
    pub(crate) fn new(opts: &DecodeOptions) -> Buffered {
        Buffered {
            core: Core::new(*opts, 0, true),
            buf: Vec::new(),
            base: 0,
            eof: false,
            failed: None,
            exact: false,
            limit: usize::MAX,
            started: false,
            scratch: Vec::new(),
            capture: None,
        }
    }

    /// For reading exactly one element of at most `max_element_len` bytes.
    pub(crate) fn exact(opts: &DecodeOptions) -> Buffered {
        Buffered {
            core: Core::new(*opts, 0, false),
            limit: opts.max_element_len,
            exact: true,
            ..Buffered::new(opts)
        }
    }

    pub(crate) fn position(&self) -> u64 {
        self.core.position()
    }

    pub(crate) fn depth(&self) -> usize {
        self.core.depth()
    }

    fn fail(&mut self, e: Error) -> Error {
        self.failed = Some(e.clone());
        e
    }

    pub(crate) fn poll(&mut self) -> Result<Poll> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.exact && self.started && self.core.at_top() {
            return Ok(Poll::Done);
        }
        if !self.exact {
            // Drop bytes no longer needed once they are half the buffer.
            let keep = self
                .capture
                .map_or(self.core.retain_from(), |c| c.min(self.core.retain_from()));
            let dead = (keep - self.base) as usize;
            if dead > 0 && dead >= self.buf.len() / 2 {
                self.buf.drain(..dead);
                self.base = keep;
            }
        }
        // An active capture holds everything from its start: bounded by
        // max_element_len on every path.
        if let Some(c) = self.capture {
            // The element's own bytes so far (read-ahead is not charged).
            let held = self.core.position() - c;
            if held > self.core.options().max_element_len as u64 {
                let e = Error::at(
                    ErrorKind::LengthLimit,
                    c,
                    "element longer than max_element_len",
                );
                return Err(self.fail(e));
            }
        }
        let step = self.core.step(&self.buf, self.base, self.eof);
        match step {
            Ok(Step::Event(raw)) => {
                self.started = true;
                if self.exact && self.core.position() > self.limit as u64 {
                    let e = Error::at(
                        ErrorKind::LengthLimit,
                        self.core.position(),
                        "element longer than max_element_len",
                    );
                    return Err(self.fail(e));
                }
                Ok(Poll::Event(raw))
            }
            Ok(Step::Done) => Ok(Poll::Done),
            Ok(Step::Busy) => Ok(Poll::Busy),
            Ok(Step::Need(upto)) => {
                let avail_end = self.base + self.buf.len() as u64;
                let want = (upto - avail_end) as usize;
                if self.exact {
                    if upto > self.limit as u64 {
                        let e = Error::at(
                            ErrorKind::LengthLimit,
                            self.core.position(),
                            "element longer than max_element_len",
                        );
                        return Err(self.fail(e));
                    }
                    Ok(Poll::Read(want.clamp(1, BLOCK)))
                } else {
                    Ok(Poll::Read(BLOCK))
                }
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// The next event for `next()`: refused while a `read_element` call is
    /// unfinished (its partly read element would otherwise be split).
    pub(crate) fn poll_event(&mut self) -> Result<Poll> {
        if self.capture.is_some() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                Some(self.core.position()),
                "an unfinished read_element must be called again before next()",
            ));
        }
        self.poll()
    }

    /// One step of reading a whole element: kept in `self`, so it resumes
    /// where it stopped after a cancelled or failed call.
    pub(crate) fn poll_element(&mut self) -> Result<ElementPoll> {
        if self.capture.is_none() {
            if !self.core.at_top() {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    Some(self.core.position()),
                    "read_element called inside an element (after next() started one)",
                ));
            }
            // Start the buffer at the element, so that it can be handed
            // over without copying when it is complete.
            let pos = self.core.position();
            let dead = (pos - self.base) as usize;
            if dead > 0 {
                self.buf.drain(..dead);
                self.base = pos;
            }
            self.capture = Some(pos);
        }
        let start = self.capture.unwrap_or(0);
        match self.poll()? {
            Poll::Event(_) => {
                let pos = self.core.position();
                if pos - start > self.core.options().max_element_len as u64 {
                    let e = Error::at(
                        ErrorKind::LengthLimit,
                        start,
                        "element longer than max_element_len",
                    );
                    return Err(self.fail(e));
                }
                if self.core.at_top() {
                    self.capture = None;
                    let s = (start - self.base) as usize;
                    let e = (pos - self.base) as usize;
                    // Hand the buffer over; only the read-ahead after the
                    // element (at most one read) is copied.
                    let rest = self.buf.split_off(e);
                    let mut element = core::mem::replace(&mut self.buf, rest);
                    self.base = pos;
                    if s > 0 {
                        element.drain(..s);
                    }
                    return Ok(ElementPoll::Done(Some(element)));
                }
                Ok(ElementPoll::Progress)
            }
            Poll::Done => {
                self.capture = None;
                Ok(ElementPoll::Done(None))
            }
            Poll::Read(n) => Ok(ElementPoll::Read(n)),
            Poll::Busy => Ok(ElementPoll::Busy),
        }
    }

    /// Room for up to `n` (at most [`BLOCK`]) bytes to read into. Nothing
    /// is committed until [`Buffered::commit`].
    pub(crate) fn spare(&mut self, n: usize) -> &mut [u8] {
        let n = n.clamp(1, BLOCK);
        if self.scratch.len() < n {
            self.scratch.resize(n, 0);
        }
        &mut self.scratch[..n]
    }

    /// `n` bytes of the spare room were filled (`0`: end of input).
    pub(crate) fn commit(&mut self, n: usize) {
        let n = n.min(self.scratch.len());
        if n == 0 {
            self.eof = true;
        } else {
            self.buf.extend_from_slice(&self.scratch[..n]);
        }
    }

    /// An I/O error of the inner reader. Not sticky: the decoder state
    /// (and a partly read element) is kept, and a later call reads again.
    pub(crate) fn io_error(&mut self, e: std::io::Error) -> Error {
        let pos = self.base + self.buf.len() as u64;
        Error::io(e, Some(pos))
    }

    pub(crate) fn event(&self, raw: Raw) -> Event<'_> {
        Event::from_raw(raw, &self.buf, self.base)
    }

    /// After an exact read: the element's bytes, or `None` if the input
    /// was empty.
    pub(crate) fn into_element(self) -> Option<Vec<u8>> {
        if self.started { Some(self.buf) } else { None }
    }
}

/// A validating pull reader over any [`std::io::Read`], in bounded memory.
///
/// Events are the same as [`Reader`](crate::Reader)'s and pass the same
/// checks. Contents of up to [`DecodeOptions::max_buffered_len`] bytes
/// arrive whole in [`Event::Primitive`]; longer OCTET STRING, BIT STRING
/// and non-universal contents arrive as [`Event::PrimitiveStart`],
/// [`Event::Chunk`]s and [`Event::PrimitiveEnd`]. Memory stays within about
/// twice `max_buffered_len` plus the frame stack (bounded by
/// [`DecodeOptions::max_depth`]). Reads are buffered internally, so a
/// `BufReader` is not needed.
///
/// ```
/// use utilify_asn1::{DecodeOptions, Event, StreamReader};
/// // BER, indefinite length: SEQUENCE { INTEGER 5 }
/// let input: &[u8] = &[0x30, 0x80, 0x02, 0x01, 0x05, 0x00, 0x00];
/// let mut r = StreamReader::new(input, &DecodeOptions::ber());
/// let mut n = 0;
/// while let Some(event) = r.next()? {
///     if let Event::Primitive(_, contents) = event {
///         assert_eq!(contents, [5]);
///     }
///     n += 1;
/// }
/// assert_eq!(n, 3);
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Debug)]
pub struct StreamReader<R> {
    inner: R,
    state: Buffered,
}

impl<R: std::io::Read> StreamReader<R> {
    /// A reader decoding `inner` under `options`.
    pub fn new(inner: R, options: &DecodeOptions) -> StreamReader<R> {
        StreamReader {
            inner,
            state: Buffered::new(options),
        }
    }

    /// The next event, or `None` at the end of the input (between
    /// top-level elements).
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Event<'_>>> {
        let raw = loop {
            match self.state.poll_event()? {
                Poll::Event(raw) => break raw,
                Poll::Done => return Ok(None),
                Poll::Read(n) => read_into(&mut self.inner, &mut self.state, n)?,
                Poll::Busy => {}
            }
        };
        Ok(Some(self.state.event(raw)))
    }

    /// Read the next complete top-level element (validating it) and return
    /// its encoding, or `None` at the end of the input. Must be called
    /// between elements (not after [`next`](StreamReader::next) has started
    /// one). The element may be at most
    /// [`DecodeOptions::max_element_len`] bytes. Unlike the free function
    /// [`read_element`], it reads ahead into the reader's buffer; mix it
    /// freely with `next`.
    pub fn read_element(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            match self.state.poll_element()? {
                ElementPoll::Done(e) => return Ok(e),
                ElementPoll::Progress | ElementPoll::Busy => {}
                ElementPoll::Read(n) => read_into(&mut self.inner, &mut self.state, n)?,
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

pub(crate) fn read_into<R: std::io::Read + ?Sized>(
    r: &mut R,
    state: &mut Buffered,
    n: usize,
) -> Result<()> {
    loop {
        let spare = state.spare(n);
        match r.read(spare) {
            Ok(got) => {
                state.commit(got);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(state.io_error(e)),
        }
    }
}

/// Read exactly one complete element from `reader` (validating it under
/// `options`) and return its encoding, or `None` if the reader is at its
/// end. Never reads past the element, so further elements can follow. The
/// element may be at most [`DecodeOptions::max_element_len`] bytes.
///
/// ```
/// use utilify_asn1::{read_element, DecodeOptions};
/// let mut input: &[u8] = &[0x05, 0x00, 0x01, 0x01, 0xff];
/// assert_eq!(read_element(&mut input, &DecodeOptions::der())?, Some(vec![0x05, 0x00]));
/// assert_eq!(read_element(&mut input, &DecodeOptions::der())?, Some(vec![0x01, 0x01, 0xff]));
/// assert_eq!(read_element(&mut input, &DecodeOptions::der())?, None);
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
pub fn read_element<R: std::io::Read + ?Sized>(
    reader: &mut R,
    options: &DecodeOptions,
) -> Result<Option<Vec<u8>>> {
    let mut state = Buffered::exact(options);
    loop {
        match state.poll()? {
            Poll::Event(_) => {}
            Poll::Done => return Ok(state.into_element()),
            Poll::Read(n) => read_into(reader, &mut state, n)?,
            Poll::Busy => {}
        }
    }
}
