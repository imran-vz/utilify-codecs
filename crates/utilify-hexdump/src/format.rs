//! Formatting: the line engine shared by [`Hexdump`], [`Dumper`] and the
//! writers.

#[cfg(feature = "std")]
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};
#[cfg(feature = "std")]
use core::ops::Range;

use crate::error::Error;
use crate::layout::{Layout, Squeeze};

/// The largest first reservation for a formatted dump; it grows from there
/// as lines are written (a squeezed dump can be far shorter than the input
/// suggests).
const FIRST_RESERVE: usize = 64 << 10;

/// The state of a dump being written line by line: which lines to write,
/// which to replace by `*` and which to skip, with one line of look-ahead
/// for [`Squeeze::XxdNul`] kept as offsets (its lines are all zeros).
#[derive(Clone, Debug, Default)]
pub(crate) struct Engine {
    /// Offset of the next byte, wrapping at `u64::MAX`.
    pos: u64,
    /// Whether any byte was dumped.
    any: bool,
    /// Whether any line was written (for line separators).
    written: bool,
    /// [`Squeeze::Repeated`]: the previous line was written as a line (not
    /// as `*` or skipped).
    prev_written: bool,
    /// [`Squeeze::XxdNul`]: full all-zero lines in the current run, the
    /// latest of which may turn out to be the last line.
    nul_run: u64,
    /// Offset of the second line of the run.
    nul_second: u64,
    /// Offset of the latest line of the run.
    nul_latest: u64,
    /// A line of zeros, for writing deferred lines of a run.
    zeros: Vec<u8>,
}

/// A line of the dump, as the [`Engine`] decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A data line at this offset; its bytes come with it.
    Data(u64),
    /// A `*` line.
    Star,
    /// The final length line: the end offset, in upper case or not.
    Final(u64, bool),
}

/// A line to write: what it is and whether a line terminator goes before
/// it (layouts without a trailing newline separate lines instead).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Job {
    kind: Kind,
    eol_before: bool,
}

/// Where the [`Engine`] puts its lines.
pub(crate) trait Lines {
    fn line(&mut self, l: &Layout, job: Job, bytes: &[u8]) -> fmt::Result;
}

/// Writes each line at once.
struct Now<'a, W: ?Sized>(&'a mut W);

impl<W: Write + ?Sized> Lines for Now<'_, W> {
    fn line(&mut self, l: &Layout, job: Job, bytes: &[u8]) -> fmt::Result {
        let mut unit = 0;
        while render_unit(l, job, bytes, unit, self.0)? {
            unit += 1;
        }
        Ok(())
    }
}

/// Writes unit `unit` of the line `job` (with `bytes`); returns whether
/// more units follow. A unit is at most one text of the layout and a few
/// characters, so a line can be written a bounded piece at a time.
///
/// The units of a data line: the terminator before it and the offset, one
/// per hex cell, the trailer with the start of the character column, one
/// per character, then the end of the column with the terminator after.
fn render_unit<W: Write + ?Sized>(
    l: &Layout,
    job: Job,
    bytes: &[u8],
    unit: usize,
    out: &mut W,
) -> Result<bool, fmt::Error> {
    let eol = l.line_ending.as_str();
    let before = |out: &mut W| -> fmt::Result {
        if job.eol_before {
            out.write_str(eol)?;
        }
        Ok(())
    };
    let after = |out: &mut W| -> fmt::Result {
        if l.trailing_newline {
            out.write_str(eol)?;
        }
        Ok(())
    };
    match job.kind {
        Kind::Star => {
            before(out)?;
            out.write_char('*')?;
            after(out)?;
            Ok(false)
        }
        Kind::Final(end, upper) => {
            before(out)?;
            l.render_offset_digits(out, end, upper)?;
            after(out)?;
            Ok(false)
        }
        Kind::Data(off) => {
            let cells = l.hex_cells(bytes);
            let chars = if l.chars.is_some() { bytes.len() } else { 0 };
            if unit == 0 {
                before(out)?;
                l.render_prefix(out, off)?;
            } else if unit <= cells {
                l.render_hex_cell(out, bytes, unit - 1, cells)?;
            } else if unit == cells + 1 {
                out.write_str(&l.hex_trailer)?;
                l.render_chars_open(out)?;
            } else if unit < cells + 2 + chars {
                l.render_char(out, unit - cells - 2, bytes[unit - cells - 2])?;
            } else {
                l.render_chars_close(out)?;
                after(out)?;
                return Ok(false);
            }
            Ok(true)
        }
    }
}

/// Lines queued for writing a bounded piece at a time, with the bytes of
/// their data lines (a few lines at most: one input line queues at most
/// a deferred zero line and itself, the end at most three lines).
#[derive(Clone, Debug, Default)]
#[cfg(feature = "std")]
pub(crate) struct Queue {
    jobs: VecDeque<(Job, Range<usize>)>,
    bytes: Vec<u8>,
    /// The next unit of the first job.
    unit: usize,
}

#[cfg(feature = "std")]
impl Lines for Queue {
    fn line(&mut self, _: &Layout, job: Job, bytes: &[u8]) -> fmt::Result {
        let s = self.bytes.len();
        self.bytes.extend_from_slice(bytes);
        self.jobs.push_back((job, s..self.bytes.len()));
        Ok(())
    }
}

#[cfg(feature = "std")]
impl Queue {
    pub(crate) fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Writes queued lines to `out` until it has grown by `limit` bytes
    /// (by at most one unit more) or the queue is empty.
    pub(crate) fn render(&mut self, l: &Layout, out: &mut String, limit: usize) {
        let start = out.len();
        while let Some((job, r)) = self.jobs.front() {
            if out.len() - start >= limit {
                return;
            }
            // Writing to a `String` cannot fail.
            let more =
                render_unit(l, *job, &self.bytes[r.clone()], self.unit, out).unwrap_or(false);
            if more {
                self.unit += 1;
            } else {
                self.unit = 0;
                self.jobs.pop_front();
                if self.jobs.is_empty() {
                    self.bytes.clear();
                }
            }
        }
    }
}

impl Engine {
    pub(crate) fn new(start: u64) -> Self {
        Engine {
            pos: start,
            ..Engine::default()
        }
    }

    /// Offset of the next byte.
    pub(crate) fn pos(&self) -> u64 {
        self.pos
    }

    /// Hands a line to `out`, with the line terminator before it if the
    /// layout separates lines.
    fn emit<O: Lines + ?Sized>(
        &mut self,
        l: &Layout,
        out: &mut O,
        kind: Kind,
        bytes: &[u8],
    ) -> fmt::Result {
        let eol_before = self.written && !l.trailing_newline;
        self.written = true;
        out.line(l, Job { kind, eol_before }, bytes)
    }

    fn data_line<O: Lines + ?Sized>(
        &mut self,
        l: &Layout,
        out: &mut O,
        off: u64,
        line: &[u8],
    ) -> fmt::Result {
        self.emit(l, out, Kind::Data(off), line)
    }

    fn zero_line<O: Lines + ?Sized>(&mut self, l: &Layout, out: &mut O, off: u64) -> fmt::Result {
        let mut zeros = core::mem::take(&mut self.zeros);
        zeros.resize(l.bpl(), 0);
        let r = self.data_line(l, out, off, &zeros);
        self.zeros = zeros;
        r
    }

    fn star<O: Lines + ?Sized>(&mut self, l: &Layout, out: &mut O) -> fmt::Result {
        self.emit(l, out, Kind::Star, &[])
    }

    /// Writes one line of the dump: a full line, or the short last one.
    /// `same` says whether it is a full line equal to the line before it.
    pub(crate) fn line<O: Lines + ?Sized>(
        &mut self,
        l: &Layout,
        out: &mut O,
        line: &[u8],
        same: bool,
    ) -> fmt::Result {
        let off = self.pos;
        self.pos = self.pos.wrapping_add(line.len() as u64);
        self.any |= !line.is_empty();
        match l.squeeze {
            Squeeze::Off => self.data_line(l, out, off, line),
            Squeeze::Repeated => {
                if !same {
                    self.prev_written = true;
                    self.data_line(l, out, off, line)
                } else if self.prev_written {
                    self.prev_written = false;
                    self.star(l, out)
                } else {
                    Ok(())
                }
            }
            Squeeze::XxdNul => {
                if line.len() == l.bpl() && line.iter().all(|&b| b == 0) {
                    self.nul_run += 1;
                    self.nul_latest = off;
                    match self.nul_run {
                        // The first line of a run is always written.
                        1 => self.data_line(l, out, off, line),
                        2 => {
                            self.nul_second = off;
                            Ok(())
                        }
                        // The third line is not the last: three lines before
                        // the last make a run that is squeezed.
                        4 => self.star(l, out),
                        _ => Ok(()),
                    }
                } else {
                    self.end_run(l, out, false)?;
                    self.data_line(l, out, off, line)
                }
            }
        }
    }

    /// Ends a run of zero lines: at a following line (`last` false, every
    /// line of the run is not the last line), or at the end of the dump
    /// (`last` true, the latest line of the run is the last line).
    fn end_run<O: Lines + ?Sized>(&mut self, l: &Layout, out: &mut O, last: bool) -> fmt::Result {
        let run = core::mem::take(&mut self.nul_run);
        match (run, last) {
            (0 | 1, _) => Ok(()),
            // Two lines: both written.
            (2, false) => self.zero_line(l, out, self.nul_second),
            // Three lines: first, `*`, third skipped.
            (3, false) => self.star(l, out),
            // Four or more: `*` already written.
            (_, false) => Ok(()),
            // One line before the last.
            (2, true) => self.zero_line(l, out, self.nul_second),
            // Two lines before the last: written in full.
            (3, true) => {
                self.zero_line(l, out, self.nul_second)?;
                self.zero_line(l, out, self.nul_latest)
            }
            // Three or more before the last: `*` written; the last is
            // always written.
            (_, true) => self.zero_line(l, out, self.nul_latest),
        }
    }

    /// Ends the dump: the deferred lines of a zero run and the final
    /// length line.
    pub(crate) fn finish<O: Lines + ?Sized>(&mut self, l: &Layout, out: &mut O) -> fmt::Result {
        if l.squeeze == Squeeze::XxdNul {
            self.end_run(l, out, true)?;
        }
        if let Some(upper) = l.final_offset {
            if self.any {
                self.emit(l, out, Kind::Final(self.pos, upper), &[])?;
            }
        }
        Ok(())
    }
}

/// Dumps a whole slice through an [`Engine`].
fn dump_slice<W: Write + ?Sized>(l: &Layout, data: &[u8], start: u64, out: &mut W) -> fmt::Result {
    let out = &mut Now(out);
    let mut e = Engine::new(start);
    let mut prev: &[u8] = &[];
    for line in data.chunks(l.bpl()) {
        let same = line.len() == l.bpl() && line == prev;
        e.line(l, out, line, same)?;
        prev = line;
    }
    e.finish(l, out)
}

impl Layout {
    /// Formats `data` as a dump whose first offset is 0.
    ///
    /// Fails only with [`ErrorKind::InvalidLayout`](crate::ErrorKind::InvalidLayout)
    /// (see [`validate`](Layout::validate)); the presets always succeed.
    pub fn format(&self, data: &[u8]) -> Result<String, Error> {
        self.format_at(data, 0)
    }

    /// Formats `data` as a dump whose first byte is at offset `start` (like
    /// `hexdump -s` or `xxd -o`). Offsets wrap around at `u64::MAX`.
    pub fn format_at(&self, data: &[u8], start: u64) -> Result<String, Error> {
        self.validate()?;
        let lines = data.len().div_ceil(self.bpl());
        let hint = lines.saturating_mul(self.line_len_hint());
        let mut out = String::with_capacity(hint.min(FIRST_RESERVE));
        // Writing to a `String` cannot fail.
        let _ = dump_slice(self, data, start, &mut out);
        Ok(out)
    }

    /// Appends the dump of `data` from offset `start` to `out` (unchanged
    /// on error). `out` grows only as lines are written.
    pub fn format_into(&self, data: &[u8], start: u64, out: &mut String) -> Result<(), Error> {
        self.validate()?;
        // Writing to a `String` cannot fail.
        let _ = dump_slice(self, data, start, out);
        Ok(())
    }

    /// A lazy [`Display`](core::fmt::Display) of `data` in this layout,
    /// once the layout is [validated](Layout::validate).
    ///
    /// ```
    /// use utilify_hexdump::Layout;
    /// let l = Layout::xxd();
    /// assert_eq!(format!("{}", l.display(b"hi")?), l.format(b"hi")?);
    /// # Ok::<(), utilify_hexdump::Error>(())
    /// ```
    pub fn display<'a>(&'a self, data: &'a [u8]) -> Result<Hexdump<'a>, Error> {
        Hexdump::new(data).with_layout(self)
    }
}

static CANONICAL: Layout = Layout::hexdump_canonical();

/// A hex dump of a byte slice that formats itself lazily: line by line into
/// any [`fmt::Write`] (or [`io::Write`] with [`write_io`]), without
/// building the whole text.
///
#[cfg_attr(feature = "std", doc = "[`io::Write`]: std::io::Write")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`io::Write`]: https://doc.rust-lang.org/std/io/trait.Write.html"
)]
#[cfg_attr(feature = "std", doc = "[`write_io`]: Hexdump::write_io")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`write_io`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.Hexdump.html#method.write_io"
)]
///
/// ```
/// use utilify_hexdump::{Hexdump, Layout};
/// let bytes = b"FreeBSD: The power to serve\n";
/// assert_eq!(format!("{}", Hexdump::new(bytes)), "\
/// 00000000  46 72 65 65 42 53 44 3a  20 54 68 65 20 70 6f 77  |FreeBSD: The pow|
/// 00000010  65 72 20 74 6f 20 73 65  72 76 65 0a              |er to serve.|
/// 0000001c
/// ");
/// let xxd = Layout::xxd();
/// assert_eq!(
///     Hexdump::new(b"BSD").with_layout(&xxd)?.with_start(4).to_string(),
///     "00000004: 4253 44                                  BSD\n",
/// );
/// # Ok::<(), utilify_hexdump::Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Hexdump<'a> {
    data: &'a [u8],
    layout: &'a Layout,
    start: u64,
}

impl<'a> Hexdump<'a> {
    /// A dump of `data` in [`Layout::hexdump_canonical`] (`hexdump -C`)
    /// starting at offset 0.
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Hexdump {
            data,
            layout: &CANONICAL,
            start: 0,
        }
    }

    /// Uses `layout`, once it is [validated](Layout::validate) (so the
    /// dump always formats).
    pub fn with_layout(mut self, layout: &'a Layout) -> Result<Self, Error> {
        layout.validate()?;
        self.layout = layout;
        Ok(self)
    }

    /// Starts the offsets at `start` (like `hexdump -s` or `xxd -o`).
    #[must_use]
    pub fn with_start(mut self, start: u64) -> Self {
        self.start = start;
        self
    }

    /// The layout.
    #[must_use]
    pub fn layout(&self) -> &'a Layout {
        self.layout
    }

    /// Writes the dump to `out`.
    pub fn write_to<W: Write + ?Sized>(&self, out: &mut W) -> fmt::Result {
        dump_slice(self.layout, self.data, self.start, out)
    }

    /// Writes the dump to `out` through a small buffer (a few lines at a
    /// time).
    #[cfg(feature = "std")]
    pub fn write_io<W: std::io::Write>(&self, out: W) -> std::io::Result<()> {
        let mut w = crate::DumpWriter::new(out, self.layout.clone())?.with_start(self.start);
        std::io::Write::write_all(&mut w, self.data)?;
        w.finish().map(|_| ())
    }
}

impl fmt::Display for Hexdump<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_to(f)
    }
}

/// A streaming formatter without I/O: bytes go in through
/// [`write`](Dumper::write), dump lines come out into any [`fmt::Write`]
/// as soon as they are complete, and offsets continue across calls. The
/// result is the same as [`Layout::format_at`] on all the bytes at once.
///
/// It holds at most two lines of bytes (the incomplete line and, for
/// [`Squeeze::Repeated`], the previous line). For `std::io`, see
/// [`DumpWriter`].
///
#[cfg_attr(feature = "std", doc = "[`DumpWriter`]: crate::DumpWriter")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`DumpWriter`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.DumpWriter.html"
)]
///
/// ```
/// use utilify_hexdump::{Dumper, Layout};
/// let mut d = Dumper::new(Layout::xxd())?;
/// let mut out = String::new();
/// d.write(b"Hello, ", &mut out).unwrap();
/// assert_eq!(out, ""); // no complete line yet
/// d.write(b"world! Hello again.", &mut out).unwrap();
/// d.finish(&mut out).unwrap();
/// assert_eq!(out, Layout::xxd().format(b"Hello, world! Hello again.")?);
/// # Ok::<(), utilify_hexdump::Error>(())
/// ```
///
/// After an error from the output the dump is incomplete (part of a line
/// may have been written), so the error is sticky: every later
/// [`write`](Dumper::write) and [`finish`](Dumper::finish) returns an
/// error too, and never reports a dump with lost lines as complete.
#[derive(Clone, Debug)]
pub struct Dumper {
    layout: Layout,
    engine: Engine,
    /// The incomplete line.
    partial: Vec<u8>,
    /// The previous full line ([`Squeeze::Repeated`] only).
    prev: Vec<u8>,
    has_prev: bool,
    finished: bool,
    /// The output failed: the dump is incomplete.
    failed: bool,
    /// Lines not yet written (the streaming adapters' path only).
    #[cfg(feature = "std")]
    queue: Queue,
}

impl Dumper {
    /// A formatter for `layout` starting at offset 0; fails if the layout
    /// does not [validate](Layout::validate).
    pub fn new(layout: Layout) -> Result<Self, Error> {
        layout.validate()?;
        Ok(Dumper {
            layout,
            engine: Engine::new(0),
            partial: Vec::new(),
            prev: Vec::new(),
            has_prev: false,
            finished: false,
            failed: false,
            #[cfg(feature = "std")]
            queue: Queue::default(),
        })
    }

    /// Starts the offsets at `start` (before anything is written).
    #[must_use]
    pub fn with_start(mut self, start: u64) -> Self {
        self.set_start(start);
        self
    }

    /// The layout.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The offset of the next byte to be written.
    #[must_use]
    pub fn offset(&self) -> u64 {
        self.engine.pos().wrapping_add(self.partial.len() as u64)
    }

    /// Starts the offsets at `start` if nothing was written yet.
    pub(crate) fn set_start(&mut self, start: u64) {
        if !self.engine.any && self.partial.is_empty() {
            self.engine = Engine::new(start);
        }
    }

    /// Whether [`finish`](Dumper::finish) was called.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    fn full_line<O: Lines + ?Sized>(&mut self, line: &[u8], out: &mut O) -> fmt::Result {
        let repeated = self.layout.squeeze == Squeeze::Repeated;
        let same = repeated && self.has_prev && self.prev == line;
        self.engine.line(&self.layout, out, line, same)?;
        if repeated && !same {
            self.prev.clear();
            self.prev.extend_from_slice(line);
            self.has_prev = true;
        }
        Ok(())
    }

    /// Dumps `data`, writing every line it completes to `out`. Bytes of an
    /// incomplete line are kept for the next call or [`finish`](Self::finish).
    /// Returns an error (and writes nothing) after `finish` or after an
    /// earlier error.
    pub fn write<W: Write + ?Sized>(&mut self, data: &[u8], out: &mut W) -> fmt::Result {
        self.write_to(data, &mut Now(out))
    }

    fn write_to<O: Lines + ?Sized>(&mut self, data: &[u8], out: &mut O) -> fmt::Result {
        if self.finished || self.failed {
            return Err(fmt::Error);
        }
        let r = self.write_lines(data, out);
        self.failed = r.is_err();
        r
    }

    fn write_lines<O: Lines + ?Sized>(&mut self, data: &[u8], out: &mut O) -> fmt::Result {
        let bpl = self.layout.bpl();
        let mut data = data;
        if !self.partial.is_empty() {
            let k = (bpl - self.partial.len()).min(data.len());
            self.partial.extend_from_slice(&data[..k]);
            data = &data[k..];
            if self.partial.len() < bpl {
                return Ok(());
            }
            let line = core::mem::take(&mut self.partial);
            let r = self.full_line(&line, out);
            self.partial = line;
            self.partial.clear();
            r?;
        }
        let mut chunks = data.chunks_exact(bpl);
        for line in &mut chunks {
            self.full_line(line, out)?;
        }
        self.partial.extend_from_slice(chunks.remainder());
        Ok(())
    }

    /// Writes the incomplete last line, the deferred lines of an `xxd -a`
    /// zero run and the final length line. Later calls do nothing, or
    /// return the error again if this one (or an earlier `write`) failed.
    pub fn finish<W: Write + ?Sized>(&mut self, out: &mut W) -> fmt::Result {
        self.finish_to(&mut Now(out))
    }

    fn finish_to<O: Lines + ?Sized>(&mut self, out: &mut O) -> fmt::Result {
        if self.failed {
            return Err(fmt::Error);
        }
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        let mut r = Ok(());
        if !self.partial.is_empty() {
            let line = core::mem::take(&mut self.partial);
            r = self.engine.line(&self.layout, out, &line, false);
        }
        let r = r.and_then(|()| self.engine.finish(&self.layout, out));
        self.failed = r.is_err();
        r
    }
}

/// The streaming adapters' path: input is taken a line at a time and its
/// lines are queued, then written a bounded piece at a time, so the work of
/// one call is bounded whatever the layout's line length.
#[cfg(feature = "std")]
impl Dumper {
    /// Takes the bytes of `data` up to the end of the next line and queues
    /// the lines they complete; returns how many bytes it took.
    pub(crate) fn feed_line(&mut self, data: &[u8]) -> usize {
        let k = (self.layout.bpl() - self.partial.len()).min(data.len());
        let mut q = core::mem::take(&mut self.queue);
        // Queueing cannot fail; after `finish` nothing is taken.
        let r = self.write_to(&data[..k], &mut q);
        self.queue = q;
        if r.is_ok() { k } else { 0 }
    }

    /// Queues the end of the dump, as [`finish`](Self::finish) writes it.
    pub(crate) fn finish_queued(&mut self) {
        let mut q = core::mem::take(&mut self.queue);
        let _ = self.finish_to(&mut q);
        self.queue = q;
    }

    /// Whether queued lines are left.
    pub(crate) fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Writes queued lines to `out` until it has grown by `limit` bytes (or
    /// by one unit of a line more) or none is left.
    pub(crate) fn render_queued(&mut self, out: &mut String, limit: usize) {
        self.queue.render(&self.layout, out, limit);
    }
}
