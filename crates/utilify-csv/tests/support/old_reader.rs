//! The reader this crate had before the streaming rewrite (a char-based
//! state machine over `&str` with look-ahead), kept as a test oracle: on
//! any input the new reader must give the same records, or the same error
//! kind at the same place.
#![allow(dead_code, clippy::all)]

/// The old error: a kind name and the position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: &'static str,
    pub found: Option<char>,
    pub offset: usize,
    pub line: usize,
    pub column: usize,
    pub record: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminator {
    CrLf,
    Any,
    Char(char),
}

#[derive(Debug, Clone)]
pub struct Opts {
    pub delimiters: Vec<char>,
    pub quote: Option<char>,
    pub terminator: Terminator,
    pub flexible: bool,
    pub lenient_quotes: bool,
    pub allow_control_chars: bool,
    pub strip_bom: bool,
    pub ascii_only: bool,
    pub skip_empty_lines: bool,
}

fn locate(
    text: &str,
    offset: usize,
    record: usize,
    kind: &'static str,
    found: Option<char>,
) -> Error {
    let mut line = 1;
    let mut column = 1;
    let mut prev_cr = false;
    for c in text[..offset].chars() {
        match c {
            '\n' if prev_cr => {}
            '\n' | '\r' => {
                line += 1;
                column = 1;
            }
            _ => column += 1,
        }
        prev_cr = c == '\r';
    }
    Error {
        kind,
        found,
        offset,
        line,
        column,
        record,
    }
}

/// Reads `text` (options assumed valid).
pub fn read(opts: &Opts, text: &str) -> Result<Vec<Vec<String>>, Error> {
    let mut records = Vec::new();
    Reader::new(opts, text, |r| {
        records.push(r);
        Ok(())
    })
    .run()?;
    Ok(records)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// At the start of a field.
    Start,
    /// Inside an unquoted field.
    Unquoted,
    /// Inside a quoted field opened at this byte offset.
    Quoted(usize),
    /// Just after the closing quote of a quoted field.
    AfterQuote,
}

struct Reader<'a, F> {
    opts: &'a Opts,
    text: &'a str,
    /// Records handed to `sink` so far.
    count: usize,
    sink: F,
    record: Vec<String>,
    field: String,
    field_quoted: bool,
    record_start: usize,
    expected: Option<usize>,
}

impl<'a, F: FnMut(Vec<String>) -> Result<(), Error>> Reader<'a, F> {
    fn new(opts: &'a Opts, text: &'a str, sink: F) -> Self {
        Reader {
            opts,
            text,
            count: 0,
            sink,
            record: Vec::new(),
            field: String::new(),
            field_quoted: false,
            record_start: 0,
            expected: None,
        }
    }

    fn at(&self, offset: usize, kind: &'static str, found: Option<char>) -> Error {
        locate(self.text, offset, self.count, kind, found)
    }

    fn end_field(&mut self) {
        self.record.push(std::mem::take(&mut self.field));
        self.field_quoted = false;
    }

    fn end_record(&mut self, next_start: usize) -> Result<(), Error> {
        let quoted = self.field_quoted;
        self.end_field();
        let record = std::mem::take(&mut self.record);
        let empty_line = record.len() == 1 && record[0].is_empty() && !quoted;
        if !(self.opts.skip_empty_lines && empty_line) {
            if !self.opts.flexible {
                match self.expected {
                    None => self.expected = Some(record.len()),
                    Some(expected) if expected != record.len() => {
                        return Err(self.at(self.record_start, "FieldCount", None));
                    }
                    Some(_) => {}
                }
            }
            (self.sink)(record)?;
            self.count += 1;
        }
        self.record_start = next_start;
        Ok(())
    }

    /// Adds `c`, found at byte `i`, to the field. Every character that
    /// enters a field goes through here: `ascii_only` applies to all of
    /// them, and the control-character rule to all but `structural` ones
    /// (the delimiter, quote or terminator, which a quoted field may hold).
    fn push_data(&mut self, c: char, i: usize, structural: bool) -> Result<(), Error> {
        let control = is_control(c) && !structural && !self.opts.allow_control_chars;
        if control || (self.opts.ascii_only && !c.is_ascii()) {
            return Err(self.at(i, "InvalidCharacter", Some(c)));
        }
        self.field.push(c);
        Ok(())
    }

    /// Adds `c` (neither a delimiter nor a terminator) to an unquoted field.
    fn unquoted_data(&mut self, c: char, i: usize) -> Result<(), Error> {
        let opts = self.opts;
        let structural = opts.quote == Some(c);
        if structural {
            if !opts.lenient_quotes {
                return Err(self.at(i, "QuoteInUnquotedField", None));
            }
        } else if (c == '\r' || c == '\n') && opts.terminator == Terminator::CrLf {
            return Err(self.at(i, "InvalidLineBreak", None));
        }
        self.push_data(c, i, structural)
    }

    fn run(mut self) -> Result<(), Error> {
        let opts = self.opts;
        let text = self.text;
        let start = if opts.strip_bom && text.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        self.record_start = start;
        let bytes = text.as_bytes();
        let mut chars = text[start..].char_indices().peekable();
        let mut state = State::Start;
        let mut in_record = false;
        while let Some((rel, c)) = chars.next() {
            let i = rel + start;
            in_record = true;
            match state {
                State::Start | State::Unquoted => {
                    if state == State::Start && opts.quote == Some(c) {
                        state = State::Quoted(i);
                        self.field_quoted = true;
                    } else if self.opts.delimiters.contains(&c) {
                        self.end_field();
                        state = State::Start;
                    } else if let Some((len, pair)) = terminator_len(opts.terminator, c, bytes, i) {
                        if pair {
                            chars.next();
                        }
                        self.end_record(i + len)?;
                        state = State::Start;
                        in_record = false;
                    } else {
                        self.unquoted_data(c, i)?;
                        state = State::Unquoted;
                    }
                }
                State::Quoted(_) => {
                    if opts.quote == Some(c) {
                        if chars.peek().map(|&(_, n)| n) == Some(c) {
                            chars.next();
                            self.push_data(c, i, true)?;
                        } else {
                            state = State::AfterQuote;
                        }
                    } else {
                        let structural = self.opts.delimiters.contains(&c)
                            || matches!(opts.terminator, Terminator::Char(t) if t == c);
                        self.push_data(c, i, structural)?;
                    }
                }
                State::AfterQuote => {
                    if self.opts.delimiters.contains(&c) {
                        self.end_field();
                        state = State::Start;
                    } else if let Some((len, pair)) = terminator_len(opts.terminator, c, bytes, i) {
                        if pair {
                            chars.next();
                        }
                        self.end_record(i + len)?;
                        state = State::Start;
                        in_record = false;
                    } else if opts.lenient_quotes {
                        // Text after the closing quote is read as an
                        // unquoted field continues, with the same checks.
                        self.unquoted_data(c, i)?;
                        state = State::Unquoted;
                    } else {
                        return Err(self.at(i, "UnexpectedAfterQuote", Some(c)));
                    }
                }
            }
        }
        if let State::Quoted(open) = state {
            if !opts.lenient_quotes {
                return Err(self.at(open, "UnterminatedQuote", None));
            }
        }
        if in_record {
            self.end_record(text.len())?;
        }
        Ok(())
    }
}

/// The length in bytes of the record terminator starting at `i` (where the
/// character `c` is), if one starts there, and whether it is the two
/// characters CR LF.
fn terminator_len(
    terminator: Terminator,
    c: char,
    bytes: &[u8],
    i: usize,
) -> Option<(usize, bool)> {
    match terminator {
        Terminator::CrLf => (c == '\r' && bytes.get(i + 1) == Some(&b'\n')).then_some((2, true)),
        Terminator::Any => match c {
            '\r' if bytes.get(i + 1) == Some(&b'\n') => Some((2, true)),
            '\r' | '\n' => Some((1, false)),
            _ => None,
        },
        Terminator::Char(t) => (c == t).then(|| (t.len_utf8(), false)),
    }
}

/// A control character that RFC 4180's ABNF excludes from field data: C0
/// controls other than CR and LF (which the terminator rules govern), and
/// DEL.
fn is_control(c: char) -> bool {
    (c < '\x20' && c != '\r' && c != '\n') || c == '\x7f'
}
