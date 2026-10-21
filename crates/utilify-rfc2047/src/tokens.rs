//! Finding the encoded-words of a header field body (RFC 2047 §5, §6.1).

use alloc::vec::Vec;
use core::iter::FusedIterator;

use crate::{Context, DecodeOptions, EncodedWord, Error, ErrorKind, Placement};

// Counts the bytes examined, so that tests can check recognition stays
// linear without timing it.
#[cfg(test)]
std::thread_local! {
    pub(crate) static WORK: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[inline]
fn work(_n: usize) {
    #[cfg(test)]
    WORK.with(|w| w.set(w.get() + _n));
}

/// Characters an encoded-word cannot contain (§2: no white space; a line
/// break cannot be inside a word either).
fn is_wsp(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// RFC 5322 §3.2.3 specials.
fn is_special(c: u8) -> bool {
    b"()<>[]:;@\\,.\"".contains(&c)
}

/// Linear white space ends just before `i`: SPACE or TAB (the last
/// character of folding white space, CRLF WSP, is one of them).
fn lwsp_before(s: &[u8], i: usize) -> bool {
    i > 0 && matches!(s[i - 1], b' ' | b'\t')
}

/// Linear white space starts at `i`: SPACE, TAB, or CRLF followed by one of
/// them (RFC 5322 §3.2.2 folding).
fn lwsp_at(s: &[u8], i: usize) -> bool {
    match s.get(i) {
        Some(b' ' | b'\t') => true,
        Some(b'\r') => s.get(i + 1) == Some(&b'\n') && matches!(s.get(i + 2), Some(b' ' | b'\t')),
        _ => false,
    }
}

/// Whether the text between two encoded-words is only linear white space
/// (§6.2). Lenient: any SPACE, TAB, CR and LF.
pub(crate) fn is_lwsp(gap: &[u8], lenient: bool) -> bool {
    if lenient {
        return gap.iter().all(|&c| is_wsp(c));
    }
    let mut i = 0;
    while i < gap.len() {
        match gap[i] {
            b' ' | b'\t' => i += 1,
            b'\r' if lwsp_at(gap, i) => i += 3,
            _ => return false,
        }
    }
    true
}

/// A range of the input in which encoded-words may be recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
    placement: Placement,
}

/// Skips a quoted string or domain literal opening at `open`; returns the
/// position after its closing character (or the end of the input).
fn skip_quoted(s: &[u8], open: usize, close: u8) -> usize {
    let mut i = open + 1;
    while i < s.len() {
        work(1);
        match s[i] {
            b'\\' => i += 2,
            c if c == close => return i + 1,
            _ => i += 1,
        }
    }
    s.len()
}

/// Records the text of the comment opening at `open` (RFC 5322 §3.2.2:
/// nested comments, quoted-pairs; a quote is ordinary text there) as
/// comment spans, split at the parentheses of nested comments; returns the
/// position after the comment (or the end of the input). Iterative, so
/// deep nesting cannot exhaust the stack.
fn scan_comment(s: &[u8], open: usize, spans: &mut Vec<Span>) -> usize {
    let mut push = |start: usize, end: usize| {
        if start < end {
            spans.push(Span {
                start,
                end,
                placement: Placement::Comment,
            });
        }
    };
    let mut depth = 0usize;
    let mut seg = open;
    let mut i = open;
    while i < s.len() {
        work(1);
        match s[i] {
            b'\\' => i += 2,
            b'(' => {
                if depth > 0 {
                    push(seg, i);
                }
                depth += 1;
                i += 1;
                seg = i;
            }
            b')' => {
                push(seg, i);
                depth -= 1;
                i += 1;
                seg = i;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    push(seg.min(s.len()), s.len());
    s.len()
}

/// Where words may be recognised in a field body of a structured context
/// (not `Unstructured` or `Literal`).
fn spans(s: &[u8], context: Context) -> Vec<Span> {
    let mut spans = Vec::new();
    // Phrase text of the current address, not yet known to be a display
    // name or group name (AddressList), or of the phrase (Phrase).
    let mut pending: Vec<Span> = Vec::new();
    let mut piece: Option<usize> = None;
    let close = |piece: &mut Option<usize>, end: usize, pending: &mut Vec<Span>| {
        if let Some(start) = piece.take() {
            pending.push(Span {
                start,
                end,
                placement: Placement::Phrase,
            });
        }
    };
    let mut in_angle = false;
    let mut seen_angle = false;
    let mut in_group = false;
    let mut i = 0;
    while i < s.len() {
        work(1);
        let c = s[i];
        match c {
            b'(' => {
                close(&mut piece, i, &mut pending);
                i = scan_comment(s, i, &mut spans);
                continue;
            }
            b'"' | b'[' => {
                close(&mut piece, i, &mut pending);
                i = skip_quoted(s, i, if c == b'"' { b'"' } else { b']' });
                continue;
            }
            _ => {}
        }
        match context {
            Context::Phrase => {
                piece.get_or_insert(i);
            }
            Context::AddressList if in_angle => in_angle = c != b'>',
            Context::AddressList => match c {
                // RFC 5322 §3.4: display-name angle-addr.
                b'<' => {
                    close(&mut piece, i, &mut pending);
                    spans.append(&mut pending);
                    in_angle = true;
                    seen_angle = true;
                }
                // display-name ":" [group-list] ";"
                b':' if !in_group && !seen_angle => {
                    close(&mut piece, i, &mut pending);
                    spans.append(&mut pending);
                    in_group = true;
                }
                // The end of an address: without "<" it was an addr-spec,
                // which is never decoded.
                b',' | b';' => {
                    close(&mut piece, i, &mut pending);
                    pending.clear();
                    seen_angle = false;
                    if c == b';' {
                        in_group = false;
                    }
                }
                _ if !seen_angle => {
                    piece.get_or_insert(i);
                }
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
    close(&mut piece, s.len(), &mut pending);
    if context == Context::Phrase {
        spans.append(&mut pending);
    }
    spans.sort_unstable_by_key(|span| span.start);
    spans
}

/// The outcome of checking where a word-shaped candidate sits (strict).
enum Recognition {
    /// An encoded-word.
    Word,
    /// Ordinary text (§6.1).
    Text,
    /// A word of a phrase not separated from a special (§5 (3)).
    NotDelimited,
}

/// RFC 2047 §6.1: is the candidate `s[i..end]` an encoded-word here?
/// `special` is the position of the first RFC 5322 special at or after
/// `i` (or the end of the input).
fn recognise(s: &[u8], span: &Span, i: usize, end: usize, special: usize) -> Recognition {
    match span.placement {
        // (1) unstructured text, (3) comments: a whole run of printable
        // characters between linear white space (or the ends of the text;
        // in a comment, its parentheses).
        Placement::Text | Placement::Comment => {
            let before = i == span.start || lwsp_before(s, i);
            let after = end == span.end || lwsp_at(s, end);
            if before && after {
                Recognition::Word
            } else {
                Recognition::Text
            }
        }
        // (2) a word of a phrase: a whole atom, separated from adjacent
        // words and specials by linear white space.
        Placement::Phrase => {
            if special < end {
                return Recognition::Text;
            }
            let side = |ok: bool, neighbour: Option<u8>| {
                if ok {
                    Recognition::Word
                } else if neighbour.is_some_and(is_special) {
                    Recognition::NotDelimited
                } else {
                    // Part of a longer atom (or a bare line break).
                    Recognition::Text
                }
            };
            let before = side(i == 0 || lwsp_before(s, i), i.checked_sub(1).map(|k| s[k]));
            let after = side(end == s.len() || lwsp_at(s, end), s.get(end).copied());
            match (before, after) {
                (Recognition::Text, _) | (_, Recognition::Text) => Recognition::Text,
                (Recognition::NotDelimited, _) | (_, Recognition::NotDelimited) => {
                    Recognition::NotDelimited
                }
                _ => Recognition::Word,
            }
        }
    }
}

/// Finds the first match at or after a position; queries come in
/// non-decreasing order, so each byte is examined at most once overall.
#[derive(Debug, Clone)]
struct Finder {
    /// `(from, found)`: the first hit at or after `from` is at `found`
    /// (`found == len` for none).
    memo: Option<(usize, usize)>,
}

impl Finder {
    const fn new() -> Self {
        Self { memo: None }
    }

    fn find(&mut self, s: &[u8], from: usize, hit: impl Fn(&[u8], usize) -> bool) -> usize {
        if let Some((f, found)) = self.memo {
            if f <= from && from <= found {
                return found;
            }
        }
        let mut j = from.min(s.len());
        while j < s.len() && !hit(s, j) {
            j += 1;
        }
        work(j - from.min(j) + 1);
        self.memo = Some((from, j));
        j
    }
}

/// Searches for the shape `=?a?b?c?=` (no white space) at `i`, where `a` and
/// `b` contain no `?` and `c` ends at the first `?=`. All queries are made
/// with increasing positions, which keeps recognition linear.
#[derive(Debug, Clone)]
struct Candidates {
    ws: Finder,
    q1: Finder,
    q2: Finder,
    end: Finder,
}

impl Candidates {
    const fn new() -> Self {
        Self {
            ws: Finder::new(),
            q1: Finder::new(),
            q2: Finder::new(),
            end: Finder::new(),
        }
    }

    /// Returns the positions of the second and third `?` and the end.
    fn at(&mut self, s: &[u8], i: usize) -> Option<(usize, usize, usize)> {
        let ws = self.ws.find(s, i, |s, j| is_wsp(s[j]));
        let q1 = self.q1.find(s, i + 2, |s, j| s[j] == b'?');
        if q1 >= ws {
            return None;
        }
        let q2 = self.q2.find(s, q1 + 1, |s, j| s[j] == b'?');
        if q2 >= ws {
            return None;
        }
        let end = self.end.find(s, q2 + 1, |s, j| {
            s[j] == b'?' && s.get(j + 1) == Some(&b'=')
        });
        if end >= ws {
            return None;
        }
        Some((q1, q2, end + 2))
    }
}

/// What a [`Token`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TokenKind<'a> {
    /// Ordinary text, displayed as it is (after unfolding, RFC 5322
    /// §2.2.3). It includes word-shaped text that is not an encoded-word
    /// where it stands (§6.1) and, in lenient mode, malformed words.
    Text,
    /// Linear white space between two encoded-words, which is not
    /// displayed (RFC 2047 §6.2) when both words are decoded. A consumer
    /// that leaves one of them undecoded should keep it.
    Space,
    /// An encoded-word, syntactically valid (strict mode: RFC 2047 §2,
    /// RFC 2231 §5, and within the length limit). Its encoded-text and
    /// charset are not checked yet.
    Word {
        /// The word.
        word: EncodedWord<'a>,
        /// Where it stands, which selects the §5 "Q" restrictions.
        placement: Placement,
    },
}

/// A piece of a header field body: ordinary text, white space between
/// encoded-words, or an encoded-word. The tokens of a text, in order,
/// cover it exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token<'a> {
    kind: TokenKind<'a>,
    text: &'a str,
    offset: usize,
}

impl<'a> Token<'a> {
    /// What the token is.
    #[must_use]
    pub fn kind(&self) -> TokenKind<'a> {
        self.kind
    }

    /// The token's text as written (folded, as in the input).
    #[must_use]
    pub fn as_str(&self) -> &'a str {
        self.text
    }

    /// The byte offset of the token in the input.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// The byte offset just after the token.
    #[must_use]
    pub fn end(&self) -> usize {
        self.offset + self.text.len()
    }

    /// The encoded-word, for [`TokenKind::Word`].
    #[must_use]
    pub fn word(&self) -> Option<EncodedWord<'a>> {
        match self.kind {
            TokenKind::Word { word, .. } => Some(word),
            _ => None,
        }
    }
}

/// An iterator over the [`Token`]s of a header field body, from
/// [`tokens`](crate::tokens) or [`Decoder::tokens`](crate::Decoder::tokens).
///
/// It recognises encoded-words where the [`Context`] allows them (RFC 2047
/// §5, §6.1), checks their syntax and length in strict mode, and yields
/// maximal runs of ordinary text between them. In strict mode the first
/// invalid word ends the iteration with an `Err` (positions are byte
/// offsets into the input, with line and column). Linear in the input;
/// holds one list of the comment and phrase ranges of structured contexts.
///
/// ```
/// use utilify_rfc2047::{tokens, Context, DecodeOptions, TokenKind};
///
/// let opts = DecodeOptions::STRICT.with_context(Context::AddressList);
/// let kinds: Vec<_> = tokens("=?UTF-8?Q?J=C3=B6rg?= =?UTF-8?Q?_M?= <j@example.org>", &opts)
///     .map(|t| t.map(|t| (t.as_str(), matches!(t.kind(), TokenKind::Word { .. }))))
///     .collect::<Result<_, _>>()?;
/// assert_eq!(kinds, [
///     ("=?UTF-8?Q?J=C3=B6rg?=", true),
///     (" ", false), // TokenKind::Space
///     ("=?UTF-8?Q?_M?=", true),
///     (" <j@example.org>", false),
/// ]);
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Tokens<'a> {
    text: &'a str,
    strict: bool,
    max_word_length: Option<usize>,
    /// The ranges to search; `whole` stands for one span over the text
    /// (unstructured), so that it needs no allocation.
    spans: Vec<Span>,
    whole: bool,
    /// Index of the current span.
    k: usize,
    /// Scan position.
    i: usize,
    /// Start of the literal text not yet yielded.
    lit: usize,
    /// Whether the literal since `lit` follows an encoded-word.
    after_word: bool,
    candidates: Candidates,
    /// Queried with increasing positions, like `candidates`, so the check
    /// for specials inside phrase candidates stays linear overall.
    specials: Finder,
    queued: Option<Token<'a>>,
    error: Option<Error>,
    done: bool,
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a str, options: &DecodeOptions) -> Self {
        let s = text.as_bytes();
        let (spans, whole) = match options.context() {
            Context::Unstructured => (Vec::new(), true),
            Context::Literal => (Vec::new(), false),
            context if s.windows(2).any(|w| w == b"=?") => (spans(s, context), false),
            // Nothing word-shaped: no need to find comments and phrases.
            _ => (Vec::new(), false),
        };
        Self {
            text,
            strict: options.is_strict(),
            max_word_length: options.max_word_length(),
            spans,
            whole,
            k: 0,
            i: 0,
            lit: 0,
            after_word: false,
            candidates: Candidates::new(),
            specials: Finder::new(),
            queued: None,
            error: None,
            done: false,
        }
    }

    fn span(&self, k: usize) -> Option<Span> {
        if self.whole {
            (k == 0).then_some(Span {
                start: 0,
                end: self.text.len(),
                placement: Placement::Text,
            })
        } else {
            self.spans.get(k).copied()
        }
    }

    fn token(&self, kind: TokenKind<'a>, start: usize, end: usize) -> Token<'a> {
        Token {
            kind,
            text: &self.text[start..end],
            offset: start,
        }
    }

    fn fail(&mut self, e: Error) -> Option<Result<Token<'a>, Error>> {
        self.done = true;
        Some(Err(e.located(self.text.as_bytes())))
    }

    /// The next encoded-word at or after the scan position, as
    /// `(start, word token)`.
    /// Errors come with the start of the offending candidate.
    #[allow(clippy::type_complexity)]
    fn next_word(&mut self) -> Result<Option<(usize, Token<'a>)>, (usize, Error)> {
        let text = self.text;
        let s = text.as_bytes();
        while let Some(span) = self.span(self.k) {
            self.i = self.i.max(span.start);
            while self.i + 1 < span.end {
                work(1);
                let i = self.i;
                if s[i] != b'=' || s[i + 1] != b'?' {
                    self.i += 1;
                    continue;
                }
                let Some((q1, q2, end)) = self.candidates.at(s, i).filter(|c| c.2 <= span.end)
                else {
                    self.i += 2;
                    continue;
                };
                if self.strict {
                    let special = if span.placement == Placement::Phrase {
                        self.specials.find(s, i, |s, j| is_special(s[j]))
                    } else {
                        s.len()
                    };
                    match recognise(s, &span, i, end, special) {
                        Recognition::Word => {}
                        Recognition::Text => {
                            self.i += 2;
                            continue;
                        }
                        Recognition::NotDelimited => {
                            return Err((i, Error::new(ErrorKind::NotDelimited, i)));
                        }
                    }
                }
                work(end - i);
                let parsed = EncodedWord::from_parts(
                    &text[i..end],
                    &text[i + 2..q1],
                    &text[q1 + 1..q2],
                    &text[q2 + 1..end - 2],
                    q2 + 1 - i,
                    self.strict,
                )
                .map_err(|e| e.shifted(i))
                .and_then(|word| match self.max_word_length {
                    Some(max) if end - i > max => Err(Error::new(
                        ErrorKind::WordTooLong {
                            length: end - i,
                            max,
                        },
                        i,
                    )),
                    _ => Ok(word),
                });
                self.i = end;
                match parsed {
                    Ok(word) => {
                        let kind = TokenKind::Word {
                            word,
                            placement: span.placement,
                        };
                        return Ok(Some((i, self.token(kind, i, end))));
                    }
                    Err(e) if self.strict => return Err((i, e)),
                    // Left as is (RFC 2047 §6.3); it is ordinary text.
                    Err(_) => self.after_word = false,
                }
            }
            self.k += 1;
        }
        Ok(None)
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Result<Token<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(token) = self.queued.take() {
            return Some(Ok(token));
        }
        if self.done {
            return None;
        }
        if let Some(e) = self.error.take() {
            return self.fail(e);
        }
        match self.next_word() {
            Err((start, e)) => {
                // The text before the invalid word comes first.
                if start > self.lit {
                    let text = self.token(TokenKind::Text, self.lit, start);
                    self.lit = start;
                    self.error = Some(e);
                    return Some(Ok(text));
                }
                self.fail(e)
            }
            Ok(Some((start, word))) => {
                let gap = &self.text.as_bytes()[self.lit..start];
                let kind = if self.after_word && is_lwsp(gap, !self.strict) {
                    TokenKind::Space
                } else {
                    TokenKind::Text
                };
                let gap_token = self.token(kind, self.lit, start);
                self.lit = word.end();
                self.after_word = true;
                if gap_token.text.is_empty() {
                    Some(Ok(word))
                } else {
                    self.queued = Some(word);
                    Some(Ok(gap_token))
                }
            }
            Ok(None) => {
                self.done = true;
                let rest = self.token(TokenKind::Text, self.lit, self.text.len());
                self.lit = self.text.len();
                (!rest.text.is_empty()).then_some(Ok(rest))
            }
        }
    }
}

impl FusedIterator for Tokens<'_> {}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::WORK;
    use crate::{Context, DecodeOptions, Decoder};

    /// Decodes `input` and returns the number of bytes examined.
    fn cost(input: &[u8], opts: &DecodeOptions) -> usize {
        WORK.with(|w| w.set(0));
        let _ = Decoder::new(crate::BasicCharsets, *opts).decode(input);
        WORK.with(core::cell::Cell::get)
    }

    /// Pathological inputs (overlapping candidates, unterminated words,
    /// specials, comments, quotes) cost a bounded number of steps per byte
    /// in every context and mode.
    #[test]
    fn linear_on_pathological_input() {
        let units: [&[u8]; 14] = [
            b"=?a?b?x",
            b".=?a?b?x",
            b"=?a?b?x.",
            b" =?a?b?x",
            b"=?",
            b"=?a?",
            b"=?a?b?",
            b"=?a?Q?a?=x",
            b"?=?=",
            b"(=?a?b?x",
            b"\"=?a?b?x",
            b"<=?a?b?x",
            b",=?a?b?x@",
            b"=?UTF-8?Q?a?= ",
        ];
        for unit in units {
            for context in [
                Context::Unstructured,
                Context::Structured,
                Context::AddressList,
                Context::Phrase,
            ] {
                for base in [DecodeOptions::STRICT, DecodeOptions::LENIENT] {
                    let opts = base.with_context(context);
                    for n in [4_000, 16_000] {
                        let mut input = b"x".to_vec();
                        for _ in 0..n {
                            input.extend_from_slice(unit);
                        }
                        input.extend_from_slice(b"?=");
                        let c = cost(&input, &opts);
                        assert!(
                            c <= 16 * input.len(),
                            "{:?} {context:?}: {c} steps for {} bytes",
                            alloc::string::String::from_utf8_lossy(unit),
                            input.len()
                        );
                    }
                }
            }
        }
    }

    /// The reviewer's case: strict phrase decoding of overlapping
    /// candidates.
    #[test]
    fn phrase_overlapping_candidates() {
        let opts = DecodeOptions::STRICT.with_context(Context::Phrase);
        for n in [16_000, 64_000] {
            let input = "=?a?b?x".repeat(n);
            let input = alloc::format!("x{input}?=");
            let c = cost(input.as_bytes(), &opts);
            assert!(c <= 16 * input.len(), "{c} steps for {} bytes", input.len());
            let decoder = Decoder::new(crate::BasicCharsets, opts);
            assert_eq!(decoder.decode(input.as_bytes()).unwrap(), input);
        }
    }
}
