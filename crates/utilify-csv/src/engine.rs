//! The reader's state machine, shared by every reader.
//!
//! It is push-based: [`Core::feed`] takes any chunk of input and consumes it
//! up to the end of the next record. It never looks ahead (a CR, a quote
//! inside a quoted field and a partial UTF-8 sequence are states), so a
//! chunk boundary may fall anywhere, and every reader (slice, `io::Read`,
//! async, codec) gives the same records and errors. It decodes UTF-8
//! itself and tracks the byte offset, line and column of the next byte,
//! so errors are positioned without rescanning the input.

use alloc::vec::Vec;

use crate::error::{Error, ErrorKind, Limit, Position};
use crate::read::{ReadOptions, Terminator};
use crate::record::ByteRecord;

/// A set of characters prepared for per-character tests: a bitmap for
/// ASCII and a sorted, deduplicated list for the rest.
#[derive(Debug, Clone)]
pub(crate) struct CharSet {
    ascii: u128,
    other: Vec<char>,
}

impl CharSet {
    /// O(d log d).
    pub(crate) fn new(chars: &[char]) -> CharSet {
        let mut ascii = 0u128;
        let mut other = Vec::new();
        for &c in chars {
            if c.is_ascii() {
                ascii |= 1 << (c as u32);
            } else {
                other.push(c);
            }
        }
        other.sort_unstable();
        other.dedup();
        other.shrink_to_fit();
        crate::stats::work(chars.len());
        CharSet { ascii, other }
    }

    /// Whether the ASCII byte `b` is in the set (no work counted: the fast
    /// path's run is counted as a whole).
    pub(crate) fn has_ascii(&self, b: u8) -> bool {
        b < 0x80 && self.ascii & (1 << u32::from(b)) != 0
    }

    /// O(1) for ASCII, O(log d) otherwise.
    pub(crate) fn contains(&self, c: char) -> bool {
        if c.is_ascii() {
            crate::stats::work(1);
            return self.ascii & (1 << (c as u32)) != 0;
        }
        if self.other.is_empty() {
            crate::stats::work(1);
            return false;
        }
        crate::stats::work(1 + self.other.len().ilog2() as usize);
        self.other.binary_search(&c).is_ok()
    }
}

/// A control character that RFC 4180's ABNF excludes from field data: C0
/// controls other than CR and LF (which the terminator rules govern), and
/// DEL.
pub(crate) fn is_control(c: char) -> bool {
    (c < '\x20' && c != '\r' && c != '\n') || c == '\x7f'
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// At the start of a field.
    Start,
    /// Inside an unquoted field.
    Unquoted,
    /// Inside a quoted field.
    Quoted,
    /// After a quote inside a quoted field: a second quote is data, anything
    /// else closes the field.
    QuoteInQuoted,
    /// Just after the closing quote of a quoted field.
    AfterQuote,
    /// After a CR outside quotes with CRLF terminators (an LF must follow).
    Cr { after_quote: bool },
    /// After a CR outside quotes with [`Terminator::Any`]: the record ends
    /// here, with the LF that follows if there is one (it is waited for,
    /// so a record's frame and length include its whole terminator).
    CrAny,
    /// After a CR ending a comment line with [`Terminator::Any`]: an LF
    /// here belongs to it.
    SkipLf,
    /// In a comment line.
    Comment,
    /// In a comment line, after a CR, with CRLF terminators.
    CommentCr,
}

/// One unit of input: a character, or (in a byte read) a byte that is not
/// part of valid UTF-8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Char(char),
    Raw(u8),
}

impl Tok {
    fn char(self) -> Option<char> {
        match self {
            Tok::Char(c) => Some(c),
            Tok::Raw(_) => None,
        }
    }

    fn is(self, c: char) -> bool {
        self == Tok::Char(c)
    }

    fn is_opt(self, c: Option<char>) -> bool {
        c.is_some_and(|c| self.is(c))
    }
}

/// The position of the next byte.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor {
    byte: u64,
    line: u64,
    column: u64,
    prev_cr: bool,
}

impl Cursor {
    const START: Cursor = Cursor {
        byte: 0,
        line: 1,
        column: 1,
        prev_cr: false,
    };
}

#[derive(Debug, Clone)]
pub(crate) struct Core {
    delimiters: CharSet,
    quote: Option<char>,
    terminator: Terminator,
    comment: Option<char>,
    flexible: bool,
    lenient_quotes: bool,
    allow_control_chars: bool,
    strip_bom: bool,
    ascii_only: bool,
    skip_empty_lines: bool,
    max_record_len: u64,
    max_fields: usize,
    max_skip_len: u64,
    /// Input skipped since the last record.
    skipped: u64,
    /// Invalid UTF-8 is an error (text reads) rather than data.
    pub(crate) strict_utf8: bool,
    /// Record, per field, where its text starts in the input if it is one
    /// contiguous run of it ([`spans`](Self::spans)).
    track_spans: bool,

    state: State,
    cur: Cursor,
    quote_open: Cursor,
    pending_quote: Cursor,
    cr_at: Cursor,
    utf8: [u8; 4],
    utf8_len: u8,
    utf8_need: u8,
    utf8_at: Cursor,
    started: bool,
    /// Index of the record being read (records delivered so far).
    record: u64,
    expected: Option<u64>,
    in_record: bool,
    record_start: Cursor,
    record_len: u64,
    /// Fields completed in the current record.
    fields: usize,
    field_quoted: bool,
    field_has_data: bool,
    field_start: u64,
    field_end: u64,
    contiguous: bool,
    /// Per field of the current record: the input offset of its text, if
    /// contiguous.
    pub(crate) spans: Vec<Option<u64>>,
}

/// What feeding a chunk did.
pub(crate) struct Fed {
    /// Bytes consumed.
    pub(crate) used: usize,
    /// `Ok(true)` when a record is complete (and `used` stops right after
    /// it), `Ok(false)` when the chunk was consumed without completing one.
    pub(crate) result: Result<bool, Error>,
}

impl Core {
    /// A reader for `opts`, which the caller has validated. O(d log d).
    pub(crate) fn new(opts: &ReadOptions) -> Core {
        Core {
            delimiters: CharSet::new(&opts.delimiters),
            quote: opts.quote,
            terminator: opts.terminator,
            comment: opts.comment,
            flexible: opts.flexible,
            lenient_quotes: opts.lenient_quotes,
            allow_control_chars: opts.allow_control_chars,
            strip_bom: opts.strip_bom,
            ascii_only: opts.ascii_only,
            skip_empty_lines: opts.skip_empty_lines,
            max_record_len: u64::try_from(opts.max_record_len).unwrap_or(u64::MAX),
            max_fields: opts.max_fields,
            max_skip_len: u64::try_from(opts.max_skip_len).unwrap_or(u64::MAX),
            skipped: 0,
            strict_utf8: true,
            track_spans: false,
            state: State::Start,
            cur: Cursor::START,
            quote_open: Cursor::START,
            pending_quote: Cursor::START,
            cr_at: Cursor::START,
            utf8: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
            utf8_at: Cursor::START,
            started: false,
            record: 0,
            expected: None,
            in_record: false,
            record_start: Cursor::START,
            record_len: 0,
            fields: 0,
            field_quoted: false,
            field_has_data: false,
            field_start: 0,
            field_end: 0,
            contiguous: true,
            spans: Vec::new(),
        }
    }

    pub(crate) fn track_spans(&mut self) {
        self.track_spans = true;
    }

    /// The position of the next byte.
    pub(crate) fn position(&self) -> Position {
        let field = if self.in_record { self.fields } else { 0 };
        self.at(self.cur, field)
    }

    fn at(&self, c: Cursor, field: usize) -> Position {
        Position::new(c.byte, c.line, c.column, self.record, field as u64)
    }

    fn err(&self, kind: ErrorKind, c: Cursor, rec: &ByteRecord) -> Error {
        Error::at(kind, self.at(c, rec.ends.len()))
    }

    /// Feeds `input`, appending to `rec` (which holds the record read so
    /// far: the caller clears it before each record). Stops right after a
    /// complete record.
    pub(crate) fn feed(&mut self, input: &[u8], rec: &mut ByteRecord) -> Fed {
        let mut i = 0;
        while i < input.len() {
            // A CR ended the record (`Terminator::Any`) and this byte is not
            // its LF: the record is complete, and the byte is the next
            // record's (left unconsumed if this one is delivered).
            if self.state == State::CrAny && input[i] != b'\n' {
                self.state = State::Start;
                match self.end_record(rec) {
                    Ok(false) => continue,
                    r => return Fed { used: i, result: r },
                }
            }
            // Inside a field, a run of plain ASCII bytes (printable, and
            // neither the quote, a delimiter nor the terminator) is data
            // whatever the options: it is taken in one step, with the same
            // effect as byte by byte.
            if self.utf8_need == 0
                && self.in_record
                && matches!(self.state, State::Unquoted | State::Quoted)
            {
                let n = self.plain_run(&input[i..]);
                if n > 0 {
                    self.take_run(&input[i..i + n], rec);
                    i += n;
                    continue;
                }
            }
            // In a comment line, ASCII bytes other than CR, LF and the
            // terminator are skipped in one step (counted against
            // `max_skip_len`, one column each).
            if self.utf8_need == 0 && self.state == State::Comment {
                let n = self.comment_run(&input[i..]);
                if n > 0 {
                    // Bytes that fit the limit, then (if any) the first one
                    // past it, reported where it is, as byte by byte.
                    let left = self.max_skip_len.saturating_sub(self.skipped);
                    let fit = usize::try_from(left).unwrap_or(usize::MAX).min(n);
                    self.skipped += fit as u64;
                    self.cur.byte += fit as u64;
                    self.cur.column += fit as u64;
                    self.cur.prev_cr = false;
                    i += fit;
                    if fit < n {
                        let at = self.cur;
                        let e = self.skip(1, at, rec);
                        return Fed {
                            used: i + 1,
                            result: e.map(|()| false),
                        };
                    }
                    continue;
                }
            }
            let b = input[i];
            i += 1;
            match self.byte(b, rec) {
                Ok(false) => {}
                Ok(true) => {
                    return Fed {
                        used: i,
                        result: Ok(true),
                    };
                }
                Err(e) => {
                    return Fed {
                        used: i,
                        result: Err(e),
                    };
                }
            }
        }
        Fed {
            used: i,
            result: Ok(false),
        }
    }

    /// The length of the leading run of plain bytes, up to the room left in
    /// the record (the byte that would exceed it takes the slow path, for
    /// the exact error).
    fn plain_run(&self, input: &[u8]) -> usize {
        let room = self.max_record_len.saturating_sub(self.record_len);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        let quote = match self.quote {
            Some(q) if q.is_ascii() => q as u8,
            _ => 0,
        };
        let term = match self.terminator {
            Terminator::Char(t) if t.is_ascii() => t as u8,
            _ => 0,
        };
        let mut n = 0;
        for &b in input.iter().take(room) {
            if !(0x20..0x7F).contains(&b) || b == quote || b == term || self.delimiters.has_ascii(b)
            {
                break;
            }
            n += 1;
        }
        n
    }

    /// The length of the leading run of comment bytes that cannot end the
    /// comment: ASCII, neither CR, LF nor the terminator, up to the room
    /// left in the skip limit plus one (the byte past it errs).
    fn comment_run(&self, input: &[u8]) -> usize {
        let term = match self.terminator {
            Terminator::Char(t) if t.is_ascii() => t as u8,
            Terminator::Char(_) => return 0,
            _ => b'\n',
        };
        let room = self
            .max_skip_len
            .saturating_sub(self.skipped)
            .saturating_add(1);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        input
            .iter()
            .take(room)
            .take_while(|&&b| b < 0x80 && b != b'\r' && b != b'\n' && b != term)
            .count()
    }

    /// Takes a run of plain bytes as data (see [`plain_run`](Self::plain_run)):
    /// as `push_data` would, byte by byte.
    fn take_run(&mut self, run: &[u8], rec: &mut ByteRecord) {
        let n = run.len() as u64;
        crate::stats::work(run.len());
        rec.data.extend_from_slice(run);
        if self.track_spans {
            let start = self.cur.byte;
            if !self.field_has_data {
                self.field_has_data = true;
                self.field_start = start;
            } else if start != self.field_end {
                self.contiguous = false;
            }
            self.field_end = start + n;
        }
        self.record_len += n;
        self.cur.byte += n;
        self.cur.column += n;
        self.cur.prev_cr = false;
    }

    /// Ends the input: completes the last record, if any. `Ok(true)` when
    /// it gives a record. Calling it again gives `Ok(false)`.
    pub(crate) fn finish(&mut self, rec: &mut ByteRecord) -> Result<bool, Error> {
        if self.utf8_need > 0 {
            if self.strict_utf8 {
                self.utf8_need = 0;
                return Err(self.err(ErrorKind::InvalidUtf8, self.utf8_at, rec));
            }
            self.flush_raw(rec)?;
        }
        match self.state {
            State::QuoteInQuoted => self.state = State::AfterQuote,
            State::Quoted if !self.lenient_quotes => {
                return Err(self.err(ErrorKind::UnterminatedQuote, self.quote_open, rec));
            }
            State::Cr { after_quote } => return Err(self.cr_error(after_quote, rec)),
            _ => {}
        }
        if self.in_record {
            let r = self.end_record(rec);
            self.state = State::Start;
            return r;
        }
        Ok(false)
    }

    fn cr_error(&self, after_quote: bool, rec: &ByteRecord) -> Error {
        let kind = if after_quote && !self.lenient_quotes {
            ErrorKind::UnexpectedAfterQuote { found: '\r' }
        } else {
            ErrorKind::InvalidLineBreak
        };
        self.err(kind, self.cr_at, rec)
    }

    /// The pending bytes of an invalid UTF-8 sequence, as raw data.
    fn flush_raw(&mut self, rec: &mut ByteRecord) -> Result<(), Error> {
        let n = usize::from(self.utf8_len);
        self.utf8_need = 0;
        self.utf8_len = 0;
        let pending = self.utf8;
        for &b in &pending[..n] {
            // A raw byte is never structural, so it never ends a record.
            self.token(Tok::Raw(b), 1, rec)?;
        }
        Ok(())
    }

    /// One byte of input; `Ok(true)` when it completes a record.
    fn byte(&mut self, b: u8, rec: &mut ByteRecord) -> Result<bool, Error> {
        if self.utf8_need > 0 {
            let lead = self.utf8[0];
            let (lo, hi) = if self.utf8_len == 1 {
                match lead {
                    0xE0 => (0xA0, 0xBF),
                    0xED => (0x80, 0x9F),
                    0xF0 => (0x90, 0xBF),
                    0xF4 => (0x80, 0x8F),
                    _ => (0x80, 0xBF),
                }
            } else {
                (0x80, 0xBF)
            };
            if (lo..=hi).contains(&b) {
                self.utf8[usize::from(self.utf8_len)] = b;
                self.utf8_len += 1;
                self.utf8_need -= 1;
                if self.utf8_need > 0 {
                    return Ok(false);
                }
                let n = usize::from(self.utf8_len);
                self.utf8_len = 0;
                let c = decode(&self.utf8[..n]);
                return self.token(Tok::Char(c), n, rec);
            }
            if self.strict_utf8 {
                self.utf8_need = 0;
                return Err(self.err(ErrorKind::InvalidUtf8, self.utf8_at, rec));
            }
            self.flush_raw(rec)?;
            // `b` starts afresh.
        }
        if b < 0x80 {
            return self.token(Tok::Char(char::from(b)), 1, rec);
        }
        let need = match b {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => 0,
        };
        if need == 0 {
            if self.strict_utf8 {
                return Err(self.err(ErrorKind::InvalidUtf8, self.cur, rec));
            }
            return self.token(Tok::Raw(b), 1, rec);
        }
        self.utf8[0] = b;
        self.utf8_len = 1;
        self.utf8_need = need;
        self.utf8_at = self.cur;
        Ok(false)
    }

    /// One token at the cursor, which then moves past it.
    fn token(&mut self, t: Tok, len: usize, rec: &mut ByteRecord) -> Result<bool, Error> {
        let at = self.cur;
        let r = self.step(t, len, at, rec);
        let cur = &mut self.cur;
        cur.byte += len as u64;
        match t {
            Tok::Char('\n') if cur.prev_cr => {}
            Tok::Char('\n' | '\r') => {
                cur.line += 1;
                cur.column = 1;
            }
            _ => cur.column += 1,
        }
        cur.prev_cr = t == Tok::Char('\r');
        r
    }

    fn step(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        rec: &mut ByteRecord,
    ) -> Result<bool, Error> {
        if !self.started {
            self.started = true;
            if self.strip_bom && t.is('\u{feff}') {
                return Ok(false);
            }
        }
        match self.state {
            State::SkipLf => {
                self.state = State::Start;
                if t.is('\n') {
                    self.skip(len, at, rec)?;
                    return Ok(false);
                }
            }
            State::Comment => {
                self.skip(len, at, rec)?;
                match (self.terminator, t) {
                    (Terminator::CrLf, Tok::Char('\r')) => self.state = State::CommentCr,
                    (Terminator::Any, Tok::Char('\r')) => self.state = State::SkipLf,
                    (Terminator::Any, Tok::Char('\n')) => self.state = State::Start,
                    (Terminator::Char(c), _) if t.is(c) => self.state = State::Start,
                    _ => {}
                }
                return Ok(false);
            }
            State::CommentCr => {
                self.skip(len, at, rec)?;
                self.state = match t {
                    Tok::Char('\n') => State::Start,
                    Tok::Char('\r') => State::CommentCr,
                    _ => State::Comment,
                };
                return Ok(false);
            }
            _ => {}
        }
        if !self.in_record {
            // The first token of a record.
            if t.is_opt(self.comment) {
                self.skip(len, at, rec)?;
                self.state = State::Comment;
                return Ok(false);
            }
            self.in_record = true;
            self.record_start = at;
            self.record_len = 0;
        }
        self.record_len += len as u64;
        if self.record_len > self.max_record_len {
            let max = usize::try_from(self.max_record_len).unwrap_or(usize::MAX);
            return Err(self.err(
                ErrorKind::LimitExceeded {
                    limit: Limit::RecordLen,
                    max,
                },
                at,
                rec,
            ));
        }
        let c = t.char();
        match self.state {
            State::Start | State::Unquoted => {
                if self.state == State::Start && t.is_opt(self.quote) {
                    self.state = State::Quoted;
                    self.quote_open = at;
                    self.field_quoted = true;
                    return Ok(false);
                }
                if let Some(c) = c {
                    if self.delimiters.contains(c) {
                        self.delimiter(at, rec)?;
                        return Ok(false);
                    }
                    if let Some(r) = self.terminator(c, at, false, rec) {
                        return r;
                    }
                }
                self.unquoted_data(t, len, at, rec)?;
                self.state = State::Unquoted;
                Ok(false)
            }
            State::Quoted => {
                if t.is_opt(self.quote) {
                    self.state = State::QuoteInQuoted;
                    self.pending_quote = at;
                    return Ok(false);
                }
                let structural = c.is_some_and(|c| {
                    self.delimiters.contains(c) || self.terminator == Terminator::Char(c)
                });
                self.push_data(t, len, at, structural, rec)?;
                Ok(false)
            }
            State::QuoteInQuoted => {
                if t.is_opt(self.quote) {
                    let q = self.pending_quote;
                    self.push_data(t, len, q, true, rec)?;
                    self.state = State::Quoted;
                    return Ok(false);
                }
                self.state = State::AfterQuote;
                self.after_quote(t, len, at, rec)
            }
            State::AfterQuote => self.after_quote(t, len, at, rec),
            State::Cr { after_quote } => {
                if t.is('\n') {
                    self.state = State::Start;
                    return self.end_record(rec);
                }
                Err(self.cr_error(after_quote, rec))
            }
            // Only an LF reaches here (`feed` ends the record before any
            // other byte).
            State::CrAny => {
                self.state = State::Start;
                self.end_record(rec)
            }
            // Handled above.
            State::SkipLf | State::Comment | State::CommentCr => Ok(false),
        }
    }

    fn after_quote(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        rec: &mut ByteRecord,
    ) -> Result<bool, Error> {
        if let Some(c) = t.char() {
            if self.delimiters.contains(c) {
                self.delimiter(at, rec)?;
                return Ok(false);
            }
            if let Some(r) = self.terminator(c, at, true, rec) {
                return r;
            }
        }
        if self.lenient_quotes {
            // Text after the closing quote is read as an unquoted field
            // continues, with the same checks.
            self.unquoted_data(t, len, at, rec)?;
            self.state = State::Unquoted;
            return Ok(false);
        }
        let found = t.char().unwrap_or(char::REPLACEMENT_CHARACTER);
        Err(self.err(ErrorKind::UnexpectedAfterQuote { found }, at, rec))
    }

    /// Handles `c` if it starts a record terminator (outside quotes).
    fn terminator(
        &mut self,
        c: char,
        at: Cursor,
        after_quote: bool,
        rec: &mut ByteRecord,
    ) -> Option<Result<bool, Error>> {
        match self.terminator {
            Terminator::CrLf => (c == '\r').then(|| {
                self.state = State::Cr { after_quote };
                self.cr_at = at;
                Ok(false)
            }),
            Terminator::Any => match c {
                '\r' => {
                    // The record ends with the next byte, unless it is an LF.
                    self.state = State::CrAny;
                    Some(Ok(false))
                }
                '\n' => {
                    self.state = State::Start;
                    Some(self.end_record(rec))
                }
                _ => None,
            },
            Terminator::Char(t) => (c == t).then(|| {
                self.state = State::Start;
                self.end_record(rec)
            }),
        }
    }

    /// Adds `t` (neither a delimiter nor a terminator) to an unquoted field.
    fn unquoted_data(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        rec: &mut ByteRecord,
    ) -> Result<(), Error> {
        let structural = t.is_opt(self.quote);
        if structural {
            if !self.lenient_quotes {
                return Err(self.err(ErrorKind::QuoteInUnquotedField, at, rec));
            }
        } else if (t.is('\r') || t.is('\n')) && self.terminator == Terminator::CrLf {
            return Err(self.err(ErrorKind::InvalidLineBreak, at, rec));
        }
        self.push_data(t, len, at, structural, rec)
    }

    /// Adds `t`, found at `at`, to the field. Every token that enters a
    /// field goes through here: `ascii_only` applies to all of them, and
    /// the control-character rule to all but `structural` ones (the
    /// delimiter, quote or terminator, which a quoted field may hold).
    fn push_data(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        structural: bool,
        rec: &mut ByteRecord,
    ) -> Result<(), Error> {
        match t {
            Tok::Char(c) => {
                let control = is_control(c) && !structural && !self.allow_control_chars;
                if control || (self.ascii_only && !c.is_ascii()) {
                    return Err(self.err(ErrorKind::InvalidCharacter { found: c }, at, rec));
                }
                let mut buf = [0u8; 4];
                rec.data
                    .extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            Tok::Raw(b) => {
                if self.ascii_only {
                    return Err(self.err(ErrorKind::InvalidByte { found: b }, at, rec));
                }
                if rec.invalid_at.is_none() {
                    rec.invalid_at = Some(self.at(at, rec.ends.len()));
                }
                rec.data.push(b);
            }
        }
        if self.track_spans {
            let start = at.byte;
            if !self.field_has_data {
                self.field_has_data = true;
                self.field_start = start;
            } else if start != self.field_end {
                self.contiguous = false;
            }
            self.field_end = start + len as u64;
        }
        Ok(())
    }

    /// Counts `len` bytes of skipped input against `max_skip_len`.
    fn skip(&mut self, len: usize, at: Cursor, rec: &ByteRecord) -> Result<(), Error> {
        self.skipped = self.skipped.saturating_add(len as u64);
        if self.skipped > self.max_skip_len {
            let max = usize::try_from(self.max_skip_len).unwrap_or(usize::MAX);
            return Err(self.err(
                ErrorKind::LimitExceeded {
                    limit: Limit::SkipLen,
                    max,
                },
                at,
                rec,
            ));
        }
        Ok(())
    }

    /// A delimiter: ends the field, unless the next one would be one too
    /// many.
    fn delimiter(&mut self, at: Cursor, rec: &mut ByteRecord) -> Result<(), Error> {
        // The field being ended plus the one the delimiter starts.
        if rec.ends.len() + 2 > self.max_fields {
            let max = self.max_fields;
            return Err(self.err(
                ErrorKind::LimitExceeded {
                    limit: Limit::Fields,
                    max,
                },
                at,
                rec,
            ));
        }
        self.end_field(rec);
        self.state = State::Start;
        Ok(())
    }

    fn end_field(&mut self, rec: &mut ByteRecord) {
        rec.ends.push(rec.data.len());
        self.fields += 1;
        if self.track_spans {
            self.spans.push(if !self.contiguous {
                None
            } else if self.field_has_data {
                Some(self.field_start)
            } else {
                Some(0)
            });
            self.field_has_data = false;
            self.contiguous = true;
        }
        self.field_quoted = false;
    }

    /// Ends the record. `Ok(false)` if it is an empty line being skipped.
    fn end_record(&mut self, rec: &mut ByteRecord) -> Result<bool, Error> {
        let quoted = self.field_quoted;
        self.end_field(rec);
        self.in_record = false;
        self.fields = 0;
        let n = rec.ends.len();
        if self.skip_empty_lines && n == 1 && rec.data.is_empty() && !quoted {
            rec.clear();
            self.spans.clear();
            self.skipped = self.skipped.saturating_add(self.record_len);
            if self.skipped > self.max_skip_len {
                let max = usize::try_from(self.max_skip_len).unwrap_or(usize::MAX);
                let at = self.record_start;
                return Err(self.err(
                    ErrorKind::LimitExceeded {
                        limit: Limit::SkipLen,
                        max,
                    },
                    at,
                    rec,
                ));
            }
            return Ok(false);
        }
        self.skipped = 0;
        let start = self.at(self.record_start, 0);
        rec.position = Some(start);
        let index = self.record;
        self.record += 1;
        if !self.flexible {
            let n = n as u64;
            match self.expected {
                None => self.expected = Some(n),
                Some(expected) if expected != n => {
                    let mut at = start;
                    at.record = index;
                    at.field = expected.min(n);
                    return Err(Error::at(ErrorKind::FieldCount { expected, found: n }, at));
                }
                Some(_) => {}
            }
        }
        Ok(true)
    }
}

/// Decodes one complete, valid UTF-8 sequence (checked byte by byte as it
/// arrived).
fn decode(b: &[u8]) -> char {
    let cp = match *b {
        [a, b2] => (u32::from(a & 0x1F) << 6) | u32::from(b2 & 0x3F),
        [a, b2, c] => {
            (u32::from(a & 0x0F) << 12) | (u32::from(b2 & 0x3F) << 6) | u32::from(c & 0x3F)
        }
        [a, b2, c, d] => {
            (u32::from(a & 0x07) << 18)
                | (u32::from(b2 & 0x3F) << 12)
                | (u32::from(c & 0x3F) << 6)
                | u32::from(d & 0x3F)
        }
        _ => 0xFFFD,
    };
    char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER)
}
