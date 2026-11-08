//! The reader's state machine, shared by every reader.
//!
//! It is push-based: [`Core::feed`] takes any chunk of input and consumes it
//! up to the end of the next record. It never looks ahead (a CR, a quote
//! inside a quoted field and a partial UTF-8 sequence are states), so a
//! chunk boundary may fall anywhere, and every reader (slice, `io::Read`,
//! async, codec) gives the same records and errors. It decodes UTF-8
//! itself and tracks the byte offset, line and column of the next byte,
//! so errors are positioned without rescanning the input.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, ErrorKind, Limit, Position};
use crate::read::{ReadOptions, Terminator};
use crate::record::ByteRecord;

/// The record terminator as the state machine sees it: a [`Terminator`],
/// a string of two or more characters matched by [`Seps`], or a set
/// (`ReadOptions::terminators`): its characters in `Core::term_chars`, its
/// strings in [`Seps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Term {
    CrLf,
    Any,
    Char(char),
    Str,
    Set,
}

/// What a complete separator string is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SepKind {
    Delimiter,
    Terminator,
}

/// A node of a [`Matcher`]: the prefix of a separator string read so far.
#[derive(Debug, Clone)]
struct Node {
    /// Its edges when it has at most two (always so for one or two
    /// separator strings), so that the common case needs no indirection;
    /// all of them are in `Matcher::edges`, at `Matcher::spans`.
    inline: [(char, u32); 2],
    /// The number of edges, 3 standing for three or more.
    count: u8,
    /// The node of the longest proper suffix of this prefix that is a
    /// prefix of a separator string.
    fail: u32,
    /// The prefix's length in characters.
    depth: u32,
    /// The separator string this prefix completes.
    out: Option<SepKind>,
}

/// An Aho–Corasick automaton over characters for separator strings, none
/// containing another (`ReadOptions::validate`, with [`nested`]), so a
/// match is only ever complete at a node of its own and the earliest match
/// to end is also the leftmost. Built in O(m log m) for `m` characters of
/// separators; each input character costs amortised O(1) steps, each
/// O(1) for nodes of up to four edges and O(log k) for `k` edges.
#[derive(Debug, Clone)]
struct Matcher {
    nodes: Vec<Node>,
    edges: Vec<(char, u32)>,
    /// Per node, its edges in `edges`: (start, length).
    spans: Vec<(u32, u32)>,
    /// Some string contains another, or two are equal.
    nested: bool,
}

impl Matcher {
    fn new(patterns: &[(&str, SepKind)]) -> Matcher {
        let node = |depth| Node {
            inline: [('\0', 0); 2],
            count: 0,
            fail: 0,
            depth,
            out: None,
        };
        let mut nodes = alloc::vec![node(0)];
        let mut nested = false;
        // The trie's edges, keyed by (parent, character).
        let mut trie = BTreeMap::new();
        for &(p, kind) in patterns {
            let mut at = 0u32;
            for c in p.chars() {
                crate::stats::work(1);
                at = *trie.entry((at, c)).or_insert_with(|| {
                    let depth = nodes[at as usize].depth + 1;
                    nodes.push(node(depth));
                    (nodes.len() - 1) as u32
                });
            }
            let out = &mut nodes[at as usize].out;
            nested |= out.is_some();
            *out = Some(kind);
        }
        // Flatten the edges: the map is ordered by parent, then character.
        let mut edges = Vec::with_capacity(trie.len());
        let mut spans = alloc::vec![(0u32, 0u32); nodes.len()];
        for ((parent, c), child) in trie {
            let (start, len) = &mut spans[parent as usize];
            if *len == 0 {
                *start = edges.len() as u32;
            }
            let n = &mut nodes[parent as usize];
            if let Some(slot) = n.inline.get_mut(*len as usize) {
                *slot = (c, child);
            }
            *len += 1;
            n.count = (*len).min(3) as u8;
            edges.push((c, child));
        }
        // A string ending where another goes on is a prefix of it.
        nested |= nodes.iter().any(|n| n.out.is_some() && n.count > 0);
        let mut m = Matcher {
            nodes,
            edges,
            spans,
            nested,
        };
        // Failure links, breadth first (parents before children), and
        // whether a string ends on each node's failure chain (itself
        // included): a node whose failure chain holds one, other than the
        // end of its own string, is a prefix holding another string.
        let mut chain_out = alloc::vec![false; m.nodes.len()];
        let mut queue = VecDeque::new();
        queue.push_back(0u32);
        while let Some(u) = queue.pop_front() {
            let u = u as usize;
            let (start, len) = m.spans[u];
            for e in start as usize..(start + len) as usize {
                let (c, v) = m.edges[e];
                queue.push_back(v);
                let fail = if u == 0 {
                    0
                } else {
                    let mut f = m.nodes[u].fail;
                    loop {
                        if let Some(w) = m.child(f, c) {
                            break w;
                        }
                        if f == 0 {
                            break 0;
                        }
                        f = m.nodes[f as usize].fail;
                    }
                };
                m.nodes[v as usize].fail = fail;
                m.nested |= chain_out[fail as usize];
                chain_out[v as usize] =
                    m.nodes[v as usize].out.is_some() || chain_out[fail as usize];
            }
        }
        m.nodes.shrink_to_fit();
        // Only nodes of three or more edges read `edges` and `spans`.
        if m.nodes.iter().all(|n| n.count <= 2) {
            m.edges = Vec::new();
            m.spans = Vec::new();
        }
        m
    }

    /// The child of node `s` by `c`.
    fn child(&self, s: u32, c: char) -> Option<u32> {
        self.edge(s, &self.nodes[s as usize], c)
    }

    /// The child of node `n` by `c`.
    #[inline(always)]
    fn edge(&self, s: u32, n: &Node, c: char) -> Option<u32> {
        if n.count > 2 {
            return self.spilled_edge(s, c);
        }
        crate::stats::work(1);
        n.inline[..usize::from(n.count)]
            .iter()
            .find(|e| e.0 == c)
            .map(|e| e.1)
    }

    /// [`edge`](Self::edge) for a node of three or more edges.
    #[inline(never)]
    fn spilled_edge(&self, s: u32, c: char) -> Option<u32> {
        let (start, len) = self.spans[s as usize];
        let edges = &self.edges[start as usize..(start + len) as usize];
        if edges.len() <= 4 {
            crate::stats::work(1);
            edges.iter().find(|e| e.0 == c).map(|e| e.1)
        } else {
            crate::stats::work(1 + edges.len().ilog2() as usize);
            edges
                .binary_search_by_key(&c, |e| e.0)
                .ok()
                .map(|i| edges[i].1)
        }
    }

    /// The node after `c` from node `s`.
    fn next(&self, mut s: u32, c: char) -> u32 {
        loop {
            let node = &self.nodes[s as usize];
            if let Some(n) = self.edge(s, node, c) {
                return n;
            }
            if s == 0 {
                return 0;
            }
            s = node.fail;
        }
    }

    fn depth(&self, s: u32) -> usize {
        self.nodes[s as usize].depth as usize
    }

    fn out(&self, s: u32) -> Option<SepKind> {
        self.nodes[s as usize].out
    }
}

/// Whether one of `patterns` (none empty) contains another, or two are
/// equal. O(m log m) for `m` characters.
pub(crate) fn nested(patterns: &[&str]) -> bool {
    let patterns: Vec<_> = patterns.iter().map(|&p| (p, SepKind::Terminator)).collect();
    Matcher::new(&patterns).nested
}

/// The separator strings of a reader (`ReadOptions::delimiter_str`,
/// `ReadOptions::terminator_str`).
#[derive(Debug, Clone)]
struct Seps {
    /// Matches them outside quotes.
    matcher: Matcher,
    /// Matches the terminator string in comment lines.
    comment: Option<Matcher>,
    /// Their characters, and those of a terminator set: structural (not
    /// control-character data) inside a quoted field.
    chars: CharSet,
}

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

    /// The ASCII members as a bitmap.
    fn ascii_bits(&self) -> u128 {
        self.ascii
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
    /// After a CR outside quotes with [`Terminator::Any`] (or a set holding
    /// CR and LF): the record ends
    /// here, with the LF that follows if there is one (it is waited for,
    /// so a record's frame and length include its whole terminator).
    CrAny,
    /// After a CR ending a comment line with [`Terminator::Any`] (or a set
    /// holding CR and LF): an LF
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
    terminator: Term,
    /// The characters of a terminator set (empty otherwise).
    term_chars: CharSet,
    /// The terminator set holds CR and LF: CR LF is one line break.
    term_crlf: bool,
    /// ASCII bytes that end a run of plain data (see `plain_run`).
    stop: u128,
    /// With a terminator set: ASCII bytes that end a run of comment bytes
    /// (see `comment_run`), or `None` when every comment character must be
    /// matched against the set's strings.
    comment_stop: Option<u128>,
    /// The separator strings, if any.
    seps: Option<Box<Seps>>,
    /// The characters of the separator-string prefix matched so far
    /// (`sep_state`), not yet known to be data, with their positions.
    held: VecDeque<(char, Cursor)>,
    sep_state: u32,
    /// The terminator string's matcher state in a comment line.
    comment_state: u32,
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
        let delimiters = CharSet::new(&opts.delimiters);
        let term_str = opts.terminator_string();
        let set = opts.terminator_set_parts();
        let terminator = match (set, term_str, opts.terminator) {
            (Some(_), _, _) => Term::Set,
            (None, Some(_), _) => Term::Str,
            (None, None, Terminator::CrLf) => Term::CrLf,
            (None, None, Terminator::Any) => Term::Any,
            (None, None, Terminator::Char(c)) => Term::Char(c),
        };
        let (set_chars, set_strs): (&[char], &[String]) = set.unwrap_or((&[], &[]));
        let term_chars = CharSet::new(set_chars);
        let term_crlf = term_chars.contains('\r') && term_chars.contains('\n');
        let ascii_bit = |c: char| if c.is_ascii() { 1u128 << (c as u32) } else { 0 };
        // Control characters, DEL, the quote, a character terminator and
        // the delimiters end a run of plain bytes; so does the first
        // character of a separator string.
        let mut stop = ((1u128 << 0x20) - 1) | (1 << 0x7F) | delimiters.ascii_bits();
        stop |= opts.quote.map_or(0, ascii_bit);
        if let Term::Char(t) = terminator {
            stop |= ascii_bit(t);
        }
        stop |= term_chars.ascii_bits();
        let comment_stop = (terminator == Term::Set && set_strs.is_empty())
            .then(|| (1u128 << b'\r') | (1 << b'\n') | term_chars.ascii_bits());
        let mut patterns = Vec::new();
        if let Some(d) = opts.delimiter_string() {
            patterns.push((d, SepKind::Delimiter));
        }
        let mut term_strs: Vec<&str> = set_strs.iter().map(String::as_str).collect();
        term_strs.extend(term_str);
        for &t in &term_strs {
            patterns.push((t, SepKind::Terminator));
        }
        // A terminator set goes through `sep_token` (with or without
        // strings), which handles its characters, so that the
        // single-terminator paths are left as they were.
        let seps = (!patterns.is_empty() || terminator == Term::Set).then(|| {
            // Structural inside quotes (see `dispatch`).
            let mut chars = set_chars.to_vec();
            for &(p, _) in &patterns {
                stop |= p.chars().next().map_or(0, ascii_bit);
                chars.extend(p.chars());
            }
            Box::new(Seps {
                matcher: Matcher::new(&patterns),
                comment: (!term_strs.is_empty()).then(|| {
                    let p: Vec<_> = term_strs
                        .iter()
                        .map(|&t| (t, SepKind::Terminator))
                        .collect();
                    Matcher::new(&p)
                }),
                chars: CharSet::new(&chars),
            })
        });
        Core {
            delimiters,
            quote: opts.quote,
            terminator,
            term_chars,
            term_crlf,
            stop,
            comment_stop,
            seps,
            held: VecDeque::new(),
            sep_state: 0,
            comment_state: 0,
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
                && self.held.is_empty()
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
        let stop = self.stop;
        input
            .iter()
            .take(room)
            .take_while(|&&b| b < 0x80 && stop & (1 << b) == 0)
            .count()
    }

    /// The length of the leading run of comment bytes that cannot end the
    /// comment: ASCII, neither CR, LF nor the terminator, up to the room
    /// left in the skip limit plus one (the byte past it errs).
    fn comment_run(&self, input: &[u8]) -> usize {
        let term = match self.terminator {
            Term::Char(t) if t.is_ascii() => t as u8,
            Term::Char(_) | Term::Str => return 0,
            Term::Set => return self.comment_set_run(input),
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

    /// [`comment_run`](Self::comment_run) with a terminator set.
    fn comment_set_run(&self, input: &[u8]) -> usize {
        let Some(stop) = self.comment_stop else {
            return 0;
        };
        let room = self
            .max_skip_len
            .saturating_sub(self.skipped)
            .saturating_add(1);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        input
            .iter()
            .take(room)
            .take_while(|&&b| b < 0x80 && stop & (1 << b) == 0)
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
        self.flush_held(rec)?;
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
                    (Term::CrLf, Tok::Char('\r')) => self.state = State::CommentCr,
                    (Term::Any, Tok::Char('\r')) => self.state = State::SkipLf,
                    (Term::Any, Tok::Char('\n')) => self.state = State::Start,
                    (Term::Char(c), _) if t.is(c) => self.state = State::Start,
                    (Term::Str, _) => self.comment_sep(t),
                    (Term::Set, _) => self.comment_set(t),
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
                self.comment_state = 0;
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
        if self.seps.is_some() {
            match self.state {
                State::Start | State::Unquoted | State::AfterQuote => {
                    return self.sep_token(t, len, at, rec);
                }
                State::QuoteInQuoted if !t.is_opt(self.quote) => {
                    self.state = State::AfterQuote;
                    return self.sep_token(t, len, at, rec);
                }
                _ => {}
            }
        }
        self.dispatch(t, len, at, rec)
    }

    /// Feeds a token to the separator-string matcher (outside quotes).
    /// The tokens that can no longer be part of a separator go on as data
    /// (or as the quote, a delimiter or a line break) in order; a complete
    /// separator ends the field or the record at its first character, and
    /// so does a character of a terminator set.
    fn sep_token(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        rec: &mut ByteRecord,
    ) -> Result<bool, Error> {
        let (next, keep, out) = match (self.seps.as_deref(), t) {
            (Some(seps), Tok::Char(c)) => {
                let next = seps.matcher.next(self.sep_state, c);
                (next, seps.matcher.depth(next), seps.matcher.out(next))
            }
            _ => (0, 0, None),
        };
        // `held` holds the matcher's prefix (as many characters as its
        // depth); with this token, all but the last `keep` are data.
        let flush = self.held.len() + 1 - keep;
        for _ in 0..flush.min(self.held.len()) {
            if let Some((c, at)) = self.held.pop_front() {
                // Separator characters are never the quote nor a single-
                // character delimiter or terminator, so never end a record.
                self.dispatch(Tok::Char(c), c.len_utf8(), at, rec)?;
            }
        }
        self.sep_state = next;
        if keep == 0 {
            if let Tok::Char(c) = t {
                if self.terminator == Term::Set && self.term_chars.contains(c) {
                    return self.set_terminator(c, rec);
                }
            }
            return self.dispatch(t, len, at, rec);
        }
        if let Tok::Char(c) = t {
            self.held.push_back((c, at));
        }
        let Some(kind) = out else {
            return Ok(false);
        };
        let start = self.held.front().map_or(at, |h| h.1);
        self.held.clear();
        self.sep_state = 0;
        match kind {
            SepKind::Delimiter => {
                self.delimiter(start, rec)?;
                Ok(false)
            }
            SepKind::Terminator => {
                self.state = State::Start;
                self.end_record(rec)
            }
        }
    }

    /// At the end of the input, the held characters are data.
    fn flush_held(&mut self, rec: &mut ByteRecord) -> Result<(), Error> {
        self.sep_state = 0;
        while let Some((c, at)) = self.held.pop_front() {
            self.dispatch(Tok::Char(c), c.len_utf8(), at, rec)?;
        }
        Ok(())
    }

    /// A token of a comment line, with a terminator set.
    #[inline(never)]
    fn comment_set(&mut self, t: Tok) {
        match t {
            Tok::Char(c) if self.term_chars.contains(c) => {
                self.comment_state = 0;
                self.state = if c == '\r' && self.term_crlf {
                    State::SkipLf
                } else {
                    State::Start
                };
            }
            _ => self.comment_sep(t),
        }
    }

    /// A token of a comment line, with a terminator string.
    fn comment_sep(&mut self, t: Tok) {
        let Some(m) = self.seps.as_deref().and_then(|s| s.comment.as_ref()) else {
            return;
        };
        self.comment_state = match t {
            Tok::Char(c) => m.next(self.comment_state, c),
            Tok::Raw(_) => 0,
        };
        if m.out(self.comment_state).is_some() {
            self.comment_state = 0;
            self.state = State::Start;
        }
    }

    /// One token in the current state, past the separator strings.
    fn dispatch(
        &mut self,
        t: Tok,
        len: usize,
        at: Cursor,
        rec: &mut ByteRecord,
    ) -> Result<bool, Error> {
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
                    self.delimiters.contains(c)
                        || self.terminator == Term::Char(c)
                        || self.seps.as_deref().is_some_and(|s| s.chars.contains(c))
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
            // Matched in `sep_token`.
            Term::Str | Term::Set => None,
            Term::CrLf => (c == '\r').then(|| {
                self.state = State::Cr { after_quote };
                self.cr_at = at;
                Ok(false)
            }),
            Term::Any => match c {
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
            Term::Char(t) => (c == t).then(|| {
                self.state = State::Start;
                self.end_record(rec)
            }),
        }
    }

    /// A character of the terminator set, outside quotes (after the
    /// characters held by the matcher).
    fn set_terminator(&mut self, c: char, rec: &mut ByteRecord) -> Result<bool, Error> {
        if c == '\r' && self.term_crlf {
            // As with `Terminator::Any`: an LF next is part of it.
            self.state = State::CrAny;
            return Ok(false);
        }
        self.state = State::Start;
        self.end_record(rec)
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
        } else if (t.is('\r') || t.is('\n')) && self.terminator == Term::CrLf {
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
