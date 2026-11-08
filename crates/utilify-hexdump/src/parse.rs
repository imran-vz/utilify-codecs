//! Parsing dumps back to bytes: the line parser shared by the batch and
//! streaming APIs, and the batch reading used by detection.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::error::{Error, ErrorKind, Position};
use crate::layout::{Layout, LineEnding, Radix};

/// Options for parsing: [`Layout::parse_with`], [`DumpParser`], the readers
/// and detection.
///
/// The default is strict about the shape of every line: each must be
/// exactly what the layout would print for the bytes it holds, including
/// the character column and the offsets. The leniencies on by default are
/// ones the tools' own output varies in, or that copying a dump commonly
/// introduces: letter case of hex digits, trailing spaces, `\r\n` line ends,
/// a missing final newline, and a missing final length line.
///
/// ```
/// use utilify_hexdump::ParseOptions;
/// const OPTS: ParseOptions = ParseOptions::new().verify_chars(false).max_len(1 << 20);
/// assert!(!OPTS.verify_chars);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ParseOptions {
    /// Check that the character column matches the bytes (default `true`).
    /// When off, everything after the hex area is ignored, as `xxd -r` does.
    pub verify_chars: bool,
    /// Accept hex digits (and hex offsets) in either case (default `true`).
    pub ignore_case: bool,
    /// Ignore spaces and tabs at the end of lines and accept `\r\n` line
    /// ends on an LF layout, or `\n` alone on a CRLF layout (default
    /// `true`).
    pub ignore_trailing_whitespace: bool,
    /// Require the final length line when the layout has one (default
    /// `false`).
    pub require_final_offset: bool,
    /// Take the first line's offset as the start offset (dumps made with
    /// `hexdump -s`, `xxd -s`/`-o`) instead of requiring 0 (default `false`).
    pub any_start_offset: bool,
    /// Largest decoded length, in bytes, including what `*` lines expand to
    /// (default [`ParseOptions::DEFAULT_MAX_LEN`], 16 MiB). A few characters
    /// (`*` and a large offset) can otherwise ask for exabytes. In-memory
    /// parsing validates the whole text before any repeat is expanded and
    /// reports allocation failure as [`ErrorKind::TooLarge`] instead of
    /// aborting; streaming parsing reports `TooLarge` at the line that
    /// crosses the limit.
    pub max_len: usize,
    /// Longest line, in bytes without its terminator (`\n` or `\r\n`),
    /// that [`DumpParser`] and the streaming readers accept (default
    /// [`ParseOptions::DEFAULT_MAX_LINE_LEN`], 64 KiB); a longer line is
    /// [`ErrorKind::LineTooLong`], reported before any of it is buffered
    /// or parsed. In-memory parsing ([`Layout::parse_with`], detection) is
    /// bounded by the text itself and ignores this.
    pub max_line_len: usize,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl ParseOptions {
    /// The default [`max_len`](Self::max_len): 16 MiB.
    pub const DEFAULT_MAX_LEN: usize = 16 << 20;
    /// The default [`max_line_len`](Self::max_line_len): 64 KiB.
    pub const DEFAULT_MAX_LINE_LEN: usize = 64 << 10;

    /// The default options.
    #[must_use]
    pub const fn new() -> Self {
        ParseOptions {
            verify_chars: true,
            ignore_case: true,
            ignore_trailing_whitespace: true,
            require_final_offset: false,
            any_start_offset: false,
            max_len: Self::DEFAULT_MAX_LEN,
            max_line_len: Self::DEFAULT_MAX_LINE_LEN,
        }
    }

    /// Exactly what the layout prints: letter case, whitespace and line
    /// ends must match, and the final length line is required where the
    /// layout has one.
    #[must_use]
    pub const fn strict() -> Self {
        Self::new()
            .ignore_case(false)
            .ignore_trailing_whitespace(false)
            .require_final_offset(true)
    }

    /// The bytes and offsets only, like `xxd -r`: the character column is
    /// not checked and the dump may start at any offset.
    #[must_use]
    pub const fn lenient() -> Self {
        Self::new().verify_chars(false).any_start_offset(true)
    }

    /// Sets [`verify_chars`](Self::verify_chars).
    #[must_use]
    pub const fn verify_chars(mut self, on: bool) -> Self {
        self.verify_chars = on;
        self
    }
    /// Sets [`ignore_case`](Self::ignore_case).
    #[must_use]
    pub const fn ignore_case(mut self, on: bool) -> Self {
        self.ignore_case = on;
        self
    }
    /// Sets [`ignore_trailing_whitespace`](Self::ignore_trailing_whitespace).
    #[must_use]
    pub const fn ignore_trailing_whitespace(mut self, on: bool) -> Self {
        self.ignore_trailing_whitespace = on;
        self
    }
    /// Sets [`require_final_offset`](Self::require_final_offset).
    #[must_use]
    pub const fn require_final_offset(mut self, on: bool) -> Self {
        self.require_final_offset = on;
        self
    }
    /// Sets [`max_len`](Self::max_len).
    #[must_use]
    pub const fn max_len(mut self, n: usize) -> Self {
        self.max_len = n;
        self
    }
    /// Sets [`max_line_len`](Self::max_line_len).
    #[must_use]
    pub const fn max_line_len(mut self, n: usize) -> Self {
        self.max_line_len = n;
        self
    }
    /// Sets [`any_start_offset`](Self::any_start_offset).
    #[must_use]
    pub const fn any_start_offset(mut self, on: bool) -> Self {
        self.any_start_offset = on;
        self
    }
}

/// Result of a successful parse.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Parsed {
    /// The bytes.
    pub data: Vec<u8>,
    /// Offset of the first byte (0 unless
    /// [`ParseOptions::any_start_offset`] is on).
    pub start: u64,
}

/// What one line of a dump decodes to: the repeats a `*` line before it
/// stands for (now that this line's offset says how many), then the bytes
/// written on it. See [`DumpParser::parse_line`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedLine<'a> {
    repeat: Option<(&'a [u8], u64)>,
    data: &'a [u8],
}

impl<'a> ParsedLine<'a> {
    /// `Some((line, count))`: `count` copies of `line` come before
    /// [`data`](Self::data).
    #[must_use]
    pub fn repeat(&self) -> Option<(&'a [u8], u64)> {
        self.repeat
    }
    /// The bytes written on the line (empty for a `*` line or the final
    /// length line).
    #[must_use]
    pub fn data(&self) -> &'a [u8] {
        self.data
    }
    /// The number of bytes the line decodes to, repeats included.
    #[must_use]
    pub fn len(&self) -> u128 {
        let rep = self
            .repeat
            .map_or(0, |(l, n)| l.len() as u128 * u128::from(n));
        rep + self.data.len() as u128
    }
    /// Whether the line decodes to no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What the parser needs to know about a whole line besides its first
/// characters, gathered in one pass over its bytes: by
/// [`DumpParser::parse_line`], or a chunk at a time as the streaming
/// readers buffer the line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LineScan {
    /// Characters in the line without its `\n`.
    pub(crate) chars: usize,
    /// The run of spaces and tabs ending the bytes scanned, and the run
    /// ending before the last byte (before a `\r`).
    ws: usize,
    ws_prev: usize,
    /// The run of offset digits at the start, and their value (`None` once
    /// it overflows).
    digits: usize,
    value: Option<u64>,
    digits_done: bool,
}

impl LineScan {
    pub(crate) fn new() -> Self {
        LineScan {
            chars: 0,
            ws: 0,
            ws_prev: 0,
            digits: 0,
            value: Some(0),
            digits_done: false,
        }
    }

    /// Scans the next bytes of the line (not its `\n`); the characters are
    /// counted by the caller.
    pub(crate) fn bytes(&mut self, radix: Option<Radix>, bytes: &[u8]) {
        for &b in bytes {
            self.ws_prev = self.ws;
            self.ws = if b == b' ' || b == b'\t' {
                self.ws + 1
            } else {
                0
            };
            if !self.digits_done {
                // Offset digits are ASCII: a byte of a longer character
                // is never one.
                match radix.and_then(|r| r.digit(char::from(b))) {
                    Some(d) => {
                        self.digits += 1;
                        let base = radix.map_or(16, Radix::base);
                        self.value = self
                            .value
                            .and_then(|v| v.checked_mul(base))
                            .and_then(|v| v.checked_add(d));
                    }
                    None => self.digits_done = true,
                }
            }
        }
    }
}

/// The body of a line (terminator and, when ignored, trailing whitespace
/// removed) as characters: its first characters decoded, as many as a line
/// of the layout can have, and its length.
struct Body<'a> {
    head: &'a [char],
    len: usize,
    /// The line, for characters past `head` (which checking a line never
    /// needs, so a streamed line's first bytes are enough).
    raw: &'a [u8],
}

/// A line without its `\n`: its bytes (or, streamed, only its first
/// bytes, enough for the characters a line of the layout can have), its
/// length and its last byte.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Raw<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) len: usize,
    pub(crate) last: Option<u8>,
}

impl<'a> Raw<'a> {
    fn whole(bytes: &'a [u8]) -> Self {
        Raw {
            bytes,
            len: bytes.len(),
            last: bytes.last().copied(),
        }
    }

    /// The length without the terminator (`\n` or `\r\n`, if
    /// `terminated`): what [`ParseOptions::max_line_len`] limits.
    pub(crate) fn body_len(&self, terminated: bool) -> usize {
        if terminated && self.last == Some(b'\r') {
            self.len - 1
        } else {
            self.len
        }
    }
}

impl Body<'_> {
    fn len(&self) -> usize {
        self.len
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn get(&self, k: usize) -> Option<char> {
        if k >= self.len {
            return None;
        }
        match self.head.get(k) {
            Some(&c) => Some(c),
            None => core::str::from_utf8(self.raw).ok()?.chars().nth(k),
        }
    }
}

/// Counters and flags of a [`DumpParser`].
#[derive(Clone, Copy, Debug, Default)]
struct State {
    /// Lines seen.
    line_no: usize,
    /// Byte offset of the current line in the input.
    line_start: u64,
    /// Byte offset of the next line in the input.
    in_offset: u64,
    start: Option<u64>,
    /// Decoded length so far; kept past 2^64 (offsets wrap at `u64::MAX`).
    total: u128,
    /// Where `total` first exceeded the limit.
    over: Option<Position>,
    /// A full line was seen; it is in `prev`.
    has_prev: bool,
    /// The current line (in `cur`) is full and becomes `prev` next time.
    cur_full: bool,
    /// A `*` line is waiting for the offset after it: its line and byte
    /// offset.
    squeeze: Option<(usize, u64)>,
    short_seen: bool,
    final_seen: bool,
    finished: bool,
}

impl State {
    /// The offset reached: start plus length, wrapping at `u64::MAX` like
    /// the formatter's offsets.
    fn offset(&self, base: u64) -> u64 {
        // Truncation is the reduction modulo 2^64.
        base.wrapping_add(self.total as u64)
    }

    fn line_pos(&self) -> Position {
        Position::new(self.line_no, 1, self.line_start)
    }

    fn add(&mut self, n: u64, max_len: usize) {
        // At most one `u64` per line: no overflow before 2^64 lines.
        self.total = self.total.saturating_add(u128::from(n));
        if self.over.is_none() && self.total > max_len as u128 {
            self.over = Some(self.line_pos());
        }
    }
}

/// A streaming parser without I/O: feed it a dump one line at a time with
/// [`parse_line`](DumpParser::parse_line), then call
/// [`finish`](DumpParser::finish). It accepts exactly what
/// [`Layout::parse_with`] accepts, and holds two lines whatever the dump
/// describes: `*` repeats are returned as a line and a count, not
/// expanded.
///
/// Errors are reported in input order, so bytes of earlier lines have been
/// returned when a later line fails; [`ParseOptions::max_len`] is checked
/// at every line ([`ErrorKind::TooLarge`] at the line that crosses it).
/// For `std::io`, see [`DumpReader`].
///
#[cfg_attr(feature = "std", doc = "[`DumpReader`]: crate::DumpReader")]
#[cfg_attr(
    not(feature = "std"),
    doc = "[`DumpReader`]: https://docs.rs/utilify-hexdump/latest/utilify_hexdump/struct.DumpReader.html"
)]
///
/// ```
/// use utilify_hexdump::{DumpParser, Layout, ParseOptions};
/// let dump = "\
/// 00000000  61 61 61 61 61 61 61 61  61 61 61 61 61 61 61 61  |aaaaaaaaaaaaaaaa|
/// *
/// 00000030  62                                                |b|
/// 00000031
/// ";
/// let mut p = DumpParser::new(Layout::hexdump_canonical(), ParseOptions::new())?;
/// let mut out = Vec::new();
/// for line in dump.split_inclusive('\n') {
///     let l = p.parse_line(line).unwrap();
///     if let Some((bytes, count)) = l.repeat() {
///         for _ in 0..count {
///             out.extend_from_slice(bytes);
///         }
///     }
///     out.extend_from_slice(l.data());
/// }
/// p.finish().unwrap();
/// assert_eq!(out.len(), 0x31);
/// # Ok::<(), utilify_hexdump::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct DumpParser {
    layout: Layout,
    opts: ParseOptions,
    /// In-memory parsing, which validates the whole text first: record the
    /// output limit instead of failing, and ignore the line limit.
    in_memory: bool,
    st: State,
    prev: Vec<u8>,
    cur: Vec<u8>,
    expect: String,
    /// The first characters of the line being parsed.
    chars: Vec<char>,
    /// How many: what a line of the layout can have, and two more.
    head_cap: usize,
    failed: Option<Error>,
}

impl DumpParser {
    /// A parser for dumps in `layout`. Fails
    /// ([`ErrorKind::InvalidLayout`]) if the layout is over the size limits
    /// ([`Layout::MAX_OFFSET_WIDTH`] and the layout's
    /// [`LayoutLimits`](crate::LayoutLimits)), so that parsing a line is a bounded unit of work; the other rules of
    /// [`Layout::validate`] are not needed for parsing.
    pub fn new(layout: Layout, opts: ParseOptions) -> Result<Self, Error> {
        layout.check_limits()?;
        Ok(DumpParser {
            head_cap: layout.max_line_len().saturating_add(2),
            layout,
            opts,
            in_memory: false,
            st: State {
                // Without `any_start_offset` the dump must start at 0.
                start: if opts.any_start_offset { None } else { Some(0) },
                ..State::default()
            },
            prev: Vec::new(),
            cur: Vec::new(),
            expect: String::new(),
            chars: Vec::new(),
            failed: None,
        })
    }

    /// The layout.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &ParseOptions {
        &self.opts
    }

    /// The offset of the first byte: 0 unless
    /// [`ParseOptions::any_start_offset`] is on, in which case it is known
    /// once the first line is parsed.
    #[must_use]
    pub fn start(&self) -> Option<u64> {
        self.st.start
    }

    /// The number of bytes decoded so far, repeats included.
    #[must_use]
    pub fn decoded_len(&self) -> u128 {
        self.st.total
    }

    /// The number of lines parsed.
    #[must_use]
    pub fn lines(&self) -> usize {
        self.st.line_no
    }

    /// Parses the next line. `line` is one line of the dump with its
    /// terminating `\n`, if it has one (as [`str::split_inclusive`] or
    /// `BufRead::read_line` give it): only the last line of the input may
    /// lack it, and an empty `line` is ignored. A line longer than
    /// [`ParseOptions::max_line_len`] (terminator excluded) is
    /// [`ErrorKind::LineTooLong`] before any of it is copied.
    ///
    /// After an error, every later call returns the same error.
    pub fn parse_line(&mut self, line: &str) -> Result<ParsedLine<'_>, Error> {
        let (raw, terminated) = match line.strip_suffix('\n') {
            Some(r) => (r, true),
            None => (line, false),
        };
        let radix = self.radix();
        self.parse_text(Raw::whole(raw.as_bytes()), terminated, raw, || {
            let mut scan = LineScan::new();
            scan.chars = raw.chars().count();
            scan.bytes(radix, raw.as_bytes());
            let nl = raw.find('\n').map(|k| raw[..k].chars().count() + 1);
            (scan, nl)
        })
    }

    /// The radix of the offsets, if any.
    pub(crate) fn radix(&self) -> Option<Radix> {
        self.layout.offset.as_ref().map(|o| o.radix)
    }

    /// The most bytes of a line the parser looks at: the characters a line
    /// of the layout can have (and two more), four bytes each. The
    /// streaming readers keep no more of a line than this.
    #[cfg(feature = "std")]
    pub(crate) fn head_bytes(&self) -> usize {
        self.head_cap.saturating_mul(4)
    }

    /// Parses a line the streaming readers scanned as it arrived: `raw`
    /// holds at least its first [`head_bytes`](Self::head_bytes) bytes,
    /// the line (without its `\n`; `terminated` says whether it had one) is
    /// UTF-8 without a `\n`, and `scan` covers it. Only the characters a
    /// line of the layout can have are decoded.
    #[cfg(feature = "std")]
    pub(crate) fn parse_scanned(
        &mut self,
        raw: Raw<'_>,
        terminated: bool,
        scan: &LineScan,
    ) -> Result<ParsedLine<'_>, Error> {
        let window = &raw.bytes[..raw.bytes.len().min(self.head_bytes())];
        // The window may end inside a character.
        let head = match core::str::from_utf8(window) {
            Ok(h) => h,
            Err(e) => core::str::from_utf8(&window[..e.valid_up_to()]).unwrap_or(""),
        };
        self.parse_text(raw, terminated, head, || (*scan, None))
    }

    /// [`parse_line`](Self::parse_line) on the line `raw` (without its
    /// `\n`, if `terminated`), which begins with `head` (at least the
    /// characters a line of the layout can have); `scan` gives the
    /// [`LineScan`] of `raw` and the column of a `\n` in it, after the
    /// checks that need neither.
    fn parse_text(
        &mut self,
        raw: Raw<'_>,
        terminated: bool,
        head: &str,
        scan: impl FnOnce() -> (LineScan, Option<usize>),
    ) -> Result<ParsedLine<'_>, Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.st.cur_full {
            core::mem::swap(&mut self.prev, &mut self.cur);
            self.st.has_prev = true;
            self.st.cur_full = false;
        }
        self.cur.clear();
        if raw.len == 0 && !terminated {
            return Ok(ParsedLine {
                repeat: None,
                data: &[],
            });
        }
        self.st.line_no += 1;
        self.st.line_start = self.st.in_offset;
        self.st.in_offset += (raw.len + usize::from(terminated)) as u64;
        let mut chars = None;
        let r = if !self.in_memory && raw.body_len(terminated) > self.opts.max_line_len {
            Err(Error::at(ErrorKind::LineTooLong, self.st.line_no, 1, 0))
        } else if self.st.finished {
            Err(Error::at(ErrorKind::TrailingData, self.st.line_no, 1, 0))
        } else {
            let (sc, nl) = scan();
            chars = Some(sc.chars);
            match nl {
                Some(column) => Err(Error::at(
                    ErrorKind::UnexpectedChar {
                        expected: None,
                        found: Some('\n'),
                    },
                    self.st.line_no,
                    column,
                    0,
                )),
                None => self.parse_body(raw, head, &sc, terminated),
            }
        };
        // The errors above carry the line and column; add the byte offset.
        let r = r.map_err(|mut e| {
            if let Some(p) = e.position() {
                let k = byte_index(raw, head, chars, p.column - 1);
                e.set_position(Position::new(
                    p.line,
                    p.column,
                    self.st.line_start + k as u64,
                ));
            }
            e
        });
        let r = r.and_then(|rep| match self.st.over {
            Some(p) if !self.in_memory => Err(Error::new(ErrorKind::TooLarge, Some(p))),
            _ => Ok(rep),
        });
        match r {
            Ok(rep) => Ok(ParsedLine {
                repeat: rep.map(|n| (&self.prev[..], n)),
                data: &self.cur,
            }),
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    /// Ends the dump: checks that no `*` line is left without the offset
    /// after it, and that the final length line is there if
    /// [`ParseOptions::require_final_offset`] wants it.
    pub fn finish(&mut self) -> Result<(), Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let r = if let Some((line, offset)) = self.st.squeeze {
            Err(Error::at(ErrorKind::UnterminatedSqueeze, line, 1, offset))
        } else if !self.st.final_seen
            && self.opts.require_final_offset
            && self.layout.final_offset.is_some()
            && self.st.total > 0
        {
            Err(Error::at(
                ErrorKind::MissingFinalOffset,
                self.st.line_no + 1,
                1,
                self.st.in_offset,
            ))
        } else {
            Ok(())
        };
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        self.st.finished = true;
        r
    }

    /// Parses one line (terminator removed). Returns the repeat count of a
    /// `*` line resolved by this line; the bytes written on it are in
    /// `cur`. Errors carry the line and column; the caller adds the byte
    /// offset.
    fn parse_body(
        &mut self,
        raw: Raw<'_>,
        head: &str,
        scan: &LineScan,
        terminated: bool,
    ) -> Result<Option<u64>, Error> {
        let DumpParser {
            layout,
            opts,
            st,
            cur,
            expect,
            chars,
            head_cap,
            ..
        } = self;
        // Text after the bytes is ignored like an unverified character
        // column.
        let lax_text;
        let opts: &ParseOptions = if layout.trailing_text {
            lax_text = opts.verify_chars(false);
            &lax_text
        } else {
            opts
        };
        let line_no = st.line_no;
        let at = |kind, column| Error::at(kind, line_no, column, 0);
        let bpl = layout.bpl();
        // The line terminator: `\r\n` is consumed for a CRLF layout (and
        // required unless trailing whitespace is ignored), and accepted for
        // an LF layout when trailing whitespace is ignored.
        let cr = raw.last == Some(b'\r');
        let strip_cr = match layout.line_ending {
            LineEnding::CrLf if cr => true,
            LineEnding::CrLf if terminated && !opts.ignore_trailing_whitespace => {
                return Err(at(
                    ErrorKind::UnexpectedChar {
                        expected: Some('\r'),
                        found: None,
                    },
                    scan.chars + 1,
                ));
            }
            LineEnding::CrLf => false,
            LineEnding::Lf => opts.ignore_trailing_whitespace && cr,
        };
        let mut len = scan.chars - usize::from(strip_cr);
        if opts.ignore_trailing_whitespace {
            len -= if strip_cr { scan.ws_prev } else { scan.ws };
        }
        chars.clear();
        chars.extend(head.chars().take(len.min(*head_cap)));
        let body = Body {
            head: chars,
            len,
            raw: raw.bytes,
        };
        let body = &body;

        if st.final_seen {
            return Err(at(ErrorKind::TrailingData, 1));
        }

        // `*`: repeat of the previous line.
        if body.len() == 1 && body.get(0) == Some('*') {
            if layout.offset.is_none() || !st.has_prev || st.squeeze.is_some() || st.short_seen {
                return Err(at(ErrorKind::MisplacedSqueeze, 1));
            }
            st.squeeze = Some((line_no, st.line_start));
            return Ok(None);
        }

        // The offset.
        let mut pos = 0usize;
        let mut found_offset: Option<u64> = None;
        if layout.offset.is_some() {
            // The digits cannot run into the whitespace removed.
            pos = scan.digits.min(body.len());
            let v = scan.value.ok_or(at(ErrorKind::InvalidOffset, 1))?;
            if pos == 0 {
                return Err(at(ErrorKind::InvalidOffset, 1));
            }
            found_offset = Some(v);
        }

        let base = *st.start.get_or_insert(found_offset.unwrap_or(0));
        let current = st.offset(base);

        // Final length line: just the offset (and nothing else).
        let is_final = match &layout.offset {
            Some(_) => pos == body.len(),
            None => body.is_empty(),
        };
        if is_final {
            if layout.final_offset.is_none() {
                return Err(if layout.offset.is_some() {
                    at(
                        ErrorKind::UnexpectedChar {
                            expected: first_after_digits(layout),
                            found: None,
                        },
                        pos + 1,
                    )
                } else {
                    at(ErrorKind::EmptyLine, 1)
                });
            }
            let value = found_offset.unwrap_or(current);
            let mut rep = None;
            if st.squeeze.take().is_some() {
                rep = Some(record_squeeze(layout, st, base, value, opts.max_len)?);
            }
            let current = st.offset(base);
            if value != current {
                return Err(at(
                    ErrorKind::FinalOffsetMismatch {
                        expected: current,
                        found: value,
                    },
                    1,
                ));
            }
            if found_offset.is_some() {
                expect.clear();
                let _ = layout.render_offset_digits(
                    expect,
                    value,
                    layout.final_offset.unwrap_or(false),
                );
                compare(expect, body, line_no, expect.chars().count(), opts)?;
            }
            st.final_seen = true;
            return Ok(rep);
        }

        if st.short_seen {
            return Err(at(ErrorKind::DataAfterShortLine, 1));
        }

        let mut rep = None;
        if let Some(found) = found_offset {
            if st.squeeze.take().is_some() {
                rep = Some(record_squeeze(layout, st, base, found, opts.max_len)?);
            } else if found != current {
                return Err(at(
                    ErrorKind::OffsetMismatch {
                        expected: current,
                        found,
                    },
                    1,
                ));
            }
        }
        let line_offset = st.offset(base);

        // Locate the bytes: the layout fixes the column of every byte.
        expect.clear();
        let _ = layout.render_prefix(expect, line_offset);
        let prefix_len = expect.chars().count();
        let byte_prefix = layout.byte_prefix.chars().count();
        let mut col = prefix_len + byte_prefix;
        cur.clear();
        for i in 0..bpl {
            if i > 0 {
                col += layout.separator_width(i - 1) + byte_prefix;
            }
            let (Some(a), Some(b)) = (body.get(col), body.get(col + 1)) else {
                break;
            };
            let (Some(hi), Some(lo)) = (a.to_digit(16), b.to_digit(16)) else {
                break;
            };
            if !a.is_ascii() || !b.is_ascii() {
                break;
            }
            cur.push((hi * 16 + lo) as u8);
            col += 2;
        }
        let n = cur.len();
        if n > 0 && n < bpl && layout.pad {
            // Not padding where the next byte would be: a bad digit.
            let (a, b) = (body.get(col), body.get(col + 1));
            if a.is_some_and(|c| c != ' ') || b.is_some_and(|c| c != ' ') {
                let bad = if a.is_some_and(|c| c.is_ascii_hexdigit()) {
                    col + 1
                } else {
                    col
                };
                let found = body.get(bad);
                if found != Some(' ') || bad == col {
                    return Err(at(ErrorKind::InvalidHexDigit { found }, bad + 1));
                }
            }
        }
        if n == 0 {
            // Report the first character that differs from a line holding
            // one byte.
            let _ = layout.render_hex(expect, &[0]);
            let hex_end = expect.chars().count();
            let lax = opts.verify_chars(false);
            compare(expect, body, line_no, hex_end, &lax)?;
            return Err(at(ErrorKind::EmptyLine, 1));
        }

        // Re-render and compare.
        let _ = layout.render_hex(expect, cur);
        let hex_end = expect.chars().count();
        if opts.verify_chars {
            let _ = layout.render_chars(expect, cur);
        }
        compare(expect, body, line_no, hex_end, opts)?;
        if layout.trailing_text {
            // Ignored text starts with a space or tab.
            let found = body.get(hex_end);
            if found.is_some_and(|c| c != ' ' && c != '\t') {
                return Err(at(
                    ErrorKind::UnexpectedChar {
                        expected: Some(' '),
                        found,
                    },
                    hex_end + 1,
                ));
            }
        }

        st.add(n as u64, opts.max_len);
        if n < bpl {
            st.short_seen = true;
        } else {
            st.cur_full = true;
        }
        Ok(rep)
    }
}

/// The byte index of character `k` of `raw` (its length at or past the
/// end), whose first characters are `head` and which has `chars`
/// characters, if known.
fn byte_index(raw: Raw<'_>, head: &str, chars: Option<usize>, k: usize) -> usize {
    if let Some((b, _)) = head.char_indices().nth(k) {
        return b;
    }
    if head.len() == raw.len || chars.is_some_and(|c| k >= c) {
        return raw.len;
    }
    core::str::from_utf8(raw.bytes)
        .ok()
        .and_then(|s| s.char_indices().nth(k))
        .map_or(raw.len, |(b, _)| b)
}

fn trim_end_ws(s: &[char]) -> &[char] {
    let mut n = s.len();
    while n > 0 && (s[n - 1] == ' ' || s[n - 1] == '\t') {
        n -= 1;
    }
    &s[..n]
}

fn first_after_digits(l: &Layout) -> Option<char> {
    let of = l.offset.as_ref()?;
    of.suffix
        .chars()
        .next()
        .or_else(|| l.offset_separator.chars().next())
        .or_else(|| l.byte_prefix.chars().next())
}

/// Records a `*` repeat of the previous full line up to offset `to` and
/// returns the repeat count. Offsets wrap at `u64::MAX` like the
/// formatter's, so the distance is taken modulo 2^64; it must be a positive
/// whole number of lines. A smaller offset than the current one could only
/// be reached by wrapping around; that reading is taken only when the
/// repeat fits in `max_len`, otherwise the offset is going backwards.
fn record_squeeze(
    l: &Layout,
    st: &mut State,
    base: u64,
    to: u64,
    max_len: usize,
) -> Result<u64, Error> {
    let bpl = l.bpl() as u64;
    let from = st.offset(base);
    if !st.has_prev {
        return Err(Error::at(ErrorKind::MisplacedSqueeze, st.line_no, 1, 0));
    }
    let misaligned = Error::at(
        ErrorKind::SqueezeMisaligned { from, found: to },
        st.line_no,
        1,
        0,
    );
    let dist = to.wrapping_sub(from);
    if dist == 0 || dist % bpl != 0 {
        return Err(misaligned);
    }
    let budget = (max_len as u128).saturating_sub(st.total);
    if to < from && u128::from(dist) > budget {
        return Err(misaligned);
    }
    st.add(dist, max_len);
    Ok(dist / bpl)
}

/// Compares an expected rendering with the actual line. Characters before
/// `hex_end` (offset and hex area) are compared ignoring ASCII case when
/// allowed. When the character column is not verified, the line may
/// continue after `hex_end` with anything.
fn compare(
    expect: &str,
    body: &Body<'_>,
    line_no: usize,
    hex_end: usize,
    opts: &ParseOptions,
) -> Result<(), Error> {
    let all: Vec<char> = expect.chars().collect();
    let end = if opts.verify_chars {
        all.len()
    } else {
        hex_end.min(all.len())
    };
    let exp = if opts.ignore_trailing_whitespace {
        trim_end_ws(&all[..end])
    } else {
        &all[..end]
    };
    let mismatch = |k: usize| {
        let e = all.get(k).copied().filter(|_| k < end);
        let f = body.get(k);
        let kind = if k < hex_end
            && e.is_some_and(|c| c.is_ascii_hexdigit())
            && !f.is_some_and(|c| c.is_ascii_hexdigit())
        {
            ErrorKind::InvalidHexDigit { found: f }
        } else {
            ErrorKind::UnexpectedChar {
                expected: e,
                found: f,
            }
        };
        Error::at(kind, line_no, k + 1, 0)
    };
    for (k, &e) in exp.iter().enumerate() {
        match body.get(k) {
            Some(f) if f == e => {}
            Some(f) if opts.ignore_case && k < hex_end && f.eq_ignore_ascii_case(&e) => {}
            _ => return Err(mismatch(k)),
        }
    }
    if opts.verify_chars {
        if body.len() > exp.len() {
            return Err(mismatch(exp.len()));
        }
    } else {
        // The (trimmed) padding of the hex area, where present, must be the
        // padding; anything may follow it.
        let start = exp.len();
        for (k, &e) in all.iter().enumerate().take(end.min(body.len())).skip(start) {
            if body.get(k) != Some(e) {
                return Err(mismatch(k));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------ batch reading

/// A `*` line: `count` copies of `out[src]`, inserted before `out[at]`.
#[derive(Debug)]
struct Repeat {
    at: usize,
    src: Range<usize>,
    count: u64,
    pos: Position,
}

/// A validated dump before its repeats are expanded: the bytes written on
/// data lines, the `*` repeats, the decoded length and the start offset.
/// Holding this costs memory linear in the input whatever the decoded
/// length, so readings over the output limit can still be compared. The
/// length is kept in a `u128`, so a dump describing 2^64 bytes or more (its
/// offsets wrapping at `u64::MAX`) is still a reading, just too large.
#[derive(Debug)]
pub(crate) struct Reading {
    out: Vec<u8>,
    repeats: Vec<Repeat>,
    total: u128,
    start: u64,
    /// Where `total` first exceeded [`ParseOptions::max_len`].
    over: Option<Position>,
}

/// A run of the decoded bytes: `count` copies of `out[src]`.
#[derive(Clone, Debug)]
struct Seg {
    src: Range<usize>,
    count: u64,
}

impl Seg {
    fn len(&self) -> u128 {
        self.src.len() as u128 * self.count as u128
    }
}

impl Reading {
    /// The decoded bytes as runs, without expanding anything.
    fn segs(&self) -> Vec<Seg> {
        let mut v = Vec::with_capacity(2 * self.repeats.len() + 1);
        let mut p = 0;
        for r in &self.repeats {
            if p < r.at {
                v.push(Seg {
                    src: p..r.at,
                    count: 1,
                });
            }
            v.push(Seg {
                src: r.src.clone(),
                count: r.count,
            });
            p = r.at;
        }
        if p < self.out.len() {
            v.push(Seg {
                src: p..self.out.len(),
                count: 1,
            });
        }
        v
    }

    /// The decoded length.
    pub(crate) fn len(&self) -> u128 {
        self.total
    }

    /// The start offset.
    pub(crate) fn start(&self) -> u64 {
        self.start
    }

    /// Whether this reading decodes to the same bytes as `other` (start
    /// offsets are not compared), without expanding repeats. `None` when
    /// the comparison would take more than linear work (see
    /// [`same_runs`]).
    pub(crate) fn same_bytes(&self, other: &Reading) -> Option<bool> {
        if self.total != other.total {
            return Some(false);
        }
        same_runs(&self.out, &self.segs(), &other.out, &other.segs())
    }

    /// Whether this reading decodes to `bytes`.
    pub(crate) fn is(&self, bytes: &[u8]) -> Option<bool> {
        if self.total != bytes.len() as u128 {
            return Some(false);
        }
        let whole = [Seg {
            src: 0..bytes.len(),
            count: 1,
        }];
        same_runs(&self.out, &self.segs(), bytes, &whole)
    }

    /// Appends the output to `data`, refusing it when longer than the
    /// `max_len` the reading was validated with. Allocation failures are
    /// reported, not aborted on. Returns the start offset.
    pub(crate) fn expand_into(self, data: &mut Vec<u8>) -> Result<u64, Error> {
        if let Some(p) = self.over {
            return Err(Error::new(ErrorKind::TooLarge, Some(p)));
        }
        let Some(last) = self.repeats.last() else {
            if data.is_empty() {
                *data = self.out;
            } else {
                data.extend_from_slice(&self.out);
            }
            return Ok(self.start);
        };
        // `total <= max_len <= usize::MAX` (no `over`).
        data.try_reserve_exact(self.total as usize)
            .map_err(|_| Error::new(ErrorKind::TooLarge, Some(last.pos)))?;
        let mut p = 0;
        for r in &self.repeats {
            data.extend_from_slice(&self.out[p..r.at]);
            for _ in 0..r.count {
                data.extend_from_slice(&self.out[r.src.clone()]);
            }
            p = r.at;
        }
        data.extend_from_slice(&self.out[p..]);
        Ok(self.start)
    }

    /// Builds the output (see [`expand_into`](Self::expand_into)).
    pub(crate) fn expand(self) -> Result<Parsed, Error> {
        let mut data = Vec::new();
        let start = self.expand_into(&mut data)?;
        Ok(Parsed { data, start })
    }
}

/// Compares two byte strings given as runs (`count` copies of a slice of
/// `ao` or `bo`) of equal total length, without expanding them.
///
/// Where a run of `a` with period `p` overlaps a run of `b` with period
/// `q`, comparing the first `p + q` bytes of the overlap is enough: by the
/// Fine–Wilf theorem a common prefix that long has period `gcd(p, q)`, so
/// both runs have that period over the whole overlap. Each overlap costs at
/// most `min(len, p + q)` steps. Every run of either side is preceded in
/// its dump by a written line at least as long as its period, so for the
/// layouts [`detect`](crate::detect) tries this is linear in the written
/// bytes; the work is capped at a multiple of that anyway, and `None` is
/// returned past the cap.
fn same_runs(ao: &[u8], a: &[Seg], bo: &[u8], b: &[Seg]) -> Option<bool> {
    let cap = 16 * (ao.len() + bo.len()) + 4096;
    let mut work = 0usize;
    let (mut i, mut j) = (0, 0);
    let (mut oa, mut ob) = (0u128, 0u128);
    loop {
        while i < a.len() && oa == a[i].len() {
            i += 1;
            oa = 0;
        }
        while j < b.len() && ob == b[j].len() {
            j += 1;
            ob = 0;
        }
        let (Some(sa), Some(sb)) = (a.get(i), b.get(j)) else {
            return Some(i == a.len() && j == b.len());
        };
        let m = (sa.len() - oa).min(sb.len() - ob);
        let (p, q) = (sa.src.len() as u128, sb.src.len() as u128);
        let k = m.min(p + q);
        // `k <= p + q`, two slice lengths.
        work = work.saturating_add(k as usize);
        if work > cap {
            return None;
        }
        for t in 0..k {
            let x = ao[sa.src.start + ((oa + t) % p) as usize];
            let y = bo[sb.src.start + ((ob + t) % q) as usize];
            if x != y {
                return Some(false);
            }
        }
        oa += m;
        ob += m;
    }
}

impl Layout {
    /// Parses a dump in this layout with the default [`ParseOptions`].
    ///
    /// ```
    /// use utilify_hexdump::Layout;
    /// let text = "00000000: 4865 6c6c 6f0a                           Hello.\n";
    /// assert_eq!(Layout::xxd().parse(text).unwrap(), b"Hello\n");
    /// ```
    pub fn parse(&self, text: &str) -> Result<Vec<u8>, Error> {
        self.parse_with(text, &ParseOptions::default())
            .map(|p| p.data)
    }

    /// Parses a dump in this layout.
    ///
    /// A `*` line (when the layout has offsets) stands for repeats of the
    /// line before it up to the next line's offset; the final length line
    /// is optional unless required by the options. The whole text is
    /// validated before anything is expanded, and work is linear in the
    /// size of the input plus the output. A layout over the size limits
    /// ([`Layout::MAX_OFFSET_WIDTH`] and the layout's
    /// [`LayoutLimits`](crate::LayoutLimits)) is
    /// [`ErrorKind::InvalidLayout`].
    pub fn parse_with(&self, text: &str, opts: &ParseOptions) -> Result<Parsed, Error> {
        self.read(text, opts)?.expand()
    }

    /// [`parse_with`](Self::parse_with), appending the bytes to `out`
    /// (unchanged on error). Returns the start offset.
    pub fn parse_into(
        &self,
        text: &str,
        opts: &ParseOptions,
        out: &mut Vec<u8>,
    ) -> Result<u64, Error> {
        self.read(text, opts)?.expand_into(out)
    }

    /// Validates the whole text without expanding `*` lines. The output
    /// limit is only recorded (in [`Reading::over`]), except that an offset
    /// after `*` that is smaller than the one before is a wrap-around past
    /// `u64::MAX` only when the repeat fits in the limit.
    pub(crate) fn read(&self, text: &str, opts: &ParseOptions) -> Result<Reading, Error> {
        let mut p = DumpParser::new(self.clone(), *opts)?;
        p.in_memory = true;
        let mut sink = Reading {
            // Grows with the validated lines, not the text's length.
            out: Vec::new(),
            repeats: Vec::new(),
            total: 0,
            start: 0,
            over: None,
        };
        // The bytes of the last data line, which a `*` repeats.
        let mut last = 0..0;
        for line in text.split_inclusive('\n') {
            // Where this line starts (`split_inclusive` yields no empty line).
            let pos = Position::new(p.st.line_no + 1, 1, p.st.in_offset);
            let l = p.parse_line(line)?;
            if let Some((_, count)) = l.repeat {
                sink.repeats.push(Repeat {
                    at: sink.out.len(),
                    src: last.clone(),
                    count,
                    pos,
                });
            }
            if !l.data.is_empty() {
                let s = sink.out.len();
                sink.out.extend_from_slice(l.data);
                last = s..sink.out.len();
            }
        }
        p.finish()?;
        sink.total = p.st.total;
        sink.start = p.st.start.unwrap_or(0);
        sink.over = p.st.over;
        Ok(sink)
    }
}

#[cfg(test)]
mod tests {
    use super::{Seg, same_runs};
    use alloc::vec::Vec;

    fn expand(out: &[u8], segs: &[Seg]) -> Vec<u8> {
        let mut v = Vec::new();
        for s in segs {
            for _ in 0..s.count {
                v.extend_from_slice(&out[s.src.clone()]);
            }
        }
        v
    }

    /// Random runs over a two-letter alphabet (so equal strings are
    /// common), compared with and without expansion.
    #[test]
    fn same_runs_matches_expansion() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let gen_side = |next: &mut dyn FnMut(u64) -> u64| {
            let mut out = Vec::new();
            let mut segs = Vec::new();
            for _ in 0..1 + next(4) {
                let len = 1 + next(6) as usize;
                let start = out.len();
                for _ in 0..len {
                    out.push(next(2) as u8);
                }
                segs.push(Seg {
                    src: start..start + len,
                    count: 1 + next(5),
                });
            }
            (out, segs)
        };
        let mut equal = 0;
        for _ in 0..200_000 {
            let (ao, a) = gen_side(&mut next);
            let (bo, b) = gen_side(&mut next);
            let (x, y) = (expand(&ao, &a), expand(&bo, &b));
            if x.len() != y.len() {
                continue;
            }
            equal += usize::from(x == y);
            assert_eq!(same_runs(&ao, &a, &bo, &b), Some(x == y), "{a:?} {b:?}");
        }
        assert!(equal > 100, "{equal}");
    }

    /// Long periodic runs with different periods compare in a few steps
    /// (48 TiB each here).
    #[test]
    fn same_runs_skips_long_periodic_overlaps() {
        let ao = [0u8, 1, 0, 1];
        let a = [Seg {
            src: 0..4,
            count: 3 << 42,
        }];
        let b = [Seg {
            src: 0..6,
            count: 2 << 42,
        }];
        assert_eq!(same_runs(&ao, &a, &[0, 1, 0, 1, 0, 1], &b), Some(true));
        assert_eq!(same_runs(&ao, &a, &[0, 1, 0, 1, 1, 0], &b), Some(false));
    }
}
