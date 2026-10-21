//! Encoding text as encoded-words (RFC 2047 §2, §4, §5) with folding
//! (RFC 5322 §2.2.3, §3.2.2).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::sink::{FmtSink, Sink};
use crate::word::{is_language_tag, is_token_char};
use crate::{
    CharsetEncoder, CharsetError, EncodeMode, EncodeOptions, Encoding, Error, ErrorKind,
    MAX_LINE_LENGTH, Placement, codec,
};

/// Literal runs longer than this are encoded when not folding.
const MAX_LITERAL: usize = 997;

/// White space runs longer than this are encoded (all but one SPACE or TAB
/// next to literal text), so that every line stays within RFC 5322
/// §2.1.1's 998 characters: a fold goes before a run, and a run may hold
/// only one fold (RFC 5322 §3.2.2 `FWS`), so the line after a fold holds
/// the whole run.
const MAX_SPACE: usize = 8;

/// Encodes text as encoded-words in one charset.
///
/// ```
/// use utilify_rfc2047::{BasicCharset, EncodeMode, EncodeOptions, Encoder, Encoding};
///
/// let encoder = Encoder::new(BasicCharset::Utf8);
/// // Only what needs encoding is encoded (RFC 2047 §5).
/// assert_eq!(encoder.encode("Re: Grüße aus Köln")?,
///            "Re: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?= aus =?UTF-8?Q?K=C3=B6ln?=");
/// // A whole header field, folded for its name.
/// assert_eq!(encoder.encode_field("Subject", "Grüße")?,
///            "Subject: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?=");
///
/// let b = Encoder::new(BasicCharset::Iso8859_1).with_options(
///     EncodeOptions::new().with_encoding(Encoding::B).with_mode(EncodeMode::Always),
/// );
/// assert_eq!(b.encode("If you can read this yo")?,
///            "=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?=");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Encoder<C> {
    charset: C,
    options: EncodeOptions,
}

/// One piece of the text to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// SPACE / TAB, where a line may be folded.
    Space(usize, usize),
    /// Text written as it is.
    Literal(usize, usize),
    /// Text written as encoded-words.
    Encoded(usize, usize),
}

/// RFC 5322 §3.2.3 `atext`.
fn is_atext(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&c)
}

/// Whether a run (without white space) may stand unencoded.
fn literal_ok(run: &str, placement: Placement) -> bool {
    let b = run.as_bytes();
    let chars_ok = match placement {
        Placement::Text => b.iter().all(|c| matches!(c, 0x21..=0x7E)),
        Placement::Comment => b
            .iter()
            .all(|&c| matches!(c, 0x21..=0x7E) && !matches!(c, b'(' | b')' | b'\\')),
        Placement::Phrase => b.iter().all(|&c| is_atext(c)),
    };
    chars_ok && !b.windows(2).any(|w| w == b"=?")
}

/// Appends a piece, keeping encoded pieces maximal: encoded-words
/// separated only by white space lose that white space on display (§6.2),
/// so it is encoded with them.
fn push_piece(out: &mut Vec<Piece>, piece: Piece) {
    if let Piece::Space(start, end) = piece {
        if let Some(Piece::Space(_, e)) = out.last_mut() {
            if *e == start {
                *e = end;
                return;
            }
        }
    }
    if let Piece::Encoded(start, end) = piece {
        if let [.., Piece::Encoded(_, e), Piece::Space(..)] = out.as_slice() {
            debug_assert!(*e <= start);
            out.pop();
        }
        if let Some(Piece::Encoded(_, e)) = out.last_mut() {
            *e = end;
            return;
        }
    }
    out.push(piece);
}

/// Splits `text` into the pieces to write. `fold_offset` is the
/// first-line offset when folding (`None`: no line limits).
fn pieces(
    text: &str,
    mode: EncodeMode,
    placement: Placement,
    fold_offset: Option<usize>,
) -> Vec<Piece> {
    let mut out = Vec::new();
    if text.is_empty() {
        return out;
    }
    if mode == EncodeMode::Always {
        // When folding, a leading SPACE / TAB stays literal so that a fold
        // can use it instead of adding a SPACE of its own.
        let lead = usize::from(
            fold_offset.is_some() && text.len() > 1 && matches!(text.as_bytes()[0], b' ' | b'\t'),
        );
        if lead == 1 {
            out.push(Piece::Space(0, 1));
        }
        out.push(Piece::Encoded(lead, text.len()));
        return out;
    }
    // Runs of white space and of other characters, alternating; `true`
    // for literal (non-space) runs.
    let b = text.as_bytes();
    let is_space = |c: u8| matches!(c, b' ' | b'\t');
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let space = is_space(b[i]);
        let mut j = i;
        while j < b.len() && is_space(b[j]) == space {
            j += 1;
        }
        spans.push((i, j));
        i = j;
    }
    let mut runs: Vec<(usize, usize, bool)> = Vec::with_capacity(spans.len());
    for (k, &(i, j)) in spans.iter().enumerate() {
        let literal = !is_space(b[i]) && {
            // White space ending the text stays on the run's line: all of
            // it when short, one character (the rest encoded) when long.
            let trailing = match spans.get(k + 1..) {
                Some(&[(s, e)]) if e - s <= MAX_SPACE => e - s,
                Some(&[_]) => 1,
                _ => 0,
            };
            let len = j - i + trailing;
            let fits = match fold_offset {
                // The first run, with nothing to fold before it, shares
                // the first line with the offset.
                Some(offset) if i == 0 => offset.saturating_add(len) <= MAX_LINE_LENGTH,
                // After a fold the line holds the white space before the
                // run (at most `MAX_SPACE`) and the run.
                Some(_) => len + MAX_SPACE <= MAX_LINE_LENGTH,
                None => len <= MAX_LITERAL,
            };
            fits && literal_ok(&text[i..j], placement)
        };
        runs.push((i, j, literal));
    }
    let literal_at = |k: Option<usize>| k.and_then(|k| runs.get(k)).is_some_and(|r| r.2);
    for (k, &(s, e, literal)) in runs.iter().enumerate() {
        let space = is_space(b[s]);
        if !space {
            push_piece(
                &mut out,
                if literal {
                    Piece::Literal(s, e)
                } else {
                    Piece::Encoded(s, e)
                },
            );
            continue;
        }
        let left = literal_at(k.checked_sub(1));
        let right = literal_at(Some(k + 1));
        let last = k + 1 == runs.len();
        // Leading white space shares the first line with the offset.
        let too_long = e - s > MAX_SPACE
            || (k == 0 && fold_offset.is_some_and(|o| o.saturating_add(e - s) > MAX_LINE_LENGTH));
        if !too_long && !(last && !left && k > 0) {
            push_piece(&mut out, Piece::Space(s, e));
            continue;
        }
        // A long run (or trailing white space after encoded-words): keep
        // one character next to literal text, encode the rest.
        let (mut a, mut z) = (s, e);
        // Leading white space keeps its first character to fold at (when
        // more follows it on that line), rather than add a space of its own.
        if left || (k == 0 && (!last || e - s >= 2)) {
            push_piece(&mut out, Piece::Space(a, a + 1));
            a += 1;
        }
        if right {
            z -= 1;
        }
        if a < z {
            push_piece(&mut out, Piece::Encoded(a, z));
        }
        if right {
            push_piece(&mut out, Piece::Space(z, e));
        }
    }
    out
}

/// Writes words and tracks the line length.
struct Writer<'s, S: Sink> {
    sink: &'s mut S,
    col: usize,
    /// Whether anything was written.
    started: bool,
}

impl<S: Sink> Writer<'_, S> {
    fn put(&mut self, s: &str) -> Result<(), Error> {
        self.started |= !s.is_empty();
        match s.rfind('\n') {
            Some(p) => self.col = s.len() - p - 1,
            None => self.col = self.col.saturating_add(s.len()),
        }
        self.sink.put(s)
    }
}

/// The fixed parts of the words.
struct Words<'c, C: ?Sized> {
    charset: &'c C,
    prefix: String,
    encoding: Encoding,
}

impl<C: CharsetEncoder + ?Sized> Words<'_, C> {
    /// The octets of `text[from..]`'s longest prefix (at least one
    /// character) whose word is at most `max` characters long: `(end,
    /// octets)`, or `None` when not even one character fits.
    fn next(
        &self,
        text: &str,
        from: usize,
        max: usize,
        base: usize,
    ) -> Result<Option<(usize, Vec<u8>)>, Error> {
        let budget = match max.checked_sub(self.prefix.len() + 2) {
            Some(b) => b,
            None => return Ok(None),
        };
        let stateless = self.charset.is_stateless();
        let mut octets = Vec::new();
        let mut piece = Vec::new();
        let mut q_len = 0;
        let mut end = from;
        for (pos, ch) in text[from..].char_indices() {
            let pos = from + pos;
            let next = pos + ch.len_utf8();
            piece.clear();
            let len = if stateless {
                self.encode(&text[pos..next], base + pos, &mut piece)?;
                match self.encoding {
                    Encoding::B => codec::b_len(octets.len() + piece.len()),
                    Encoding::Q => q_len + piece.iter().map(|&b| codec::q_len(b)).sum::<usize>(),
                }
            } else {
                self.encode(&text[from..next], base + from, &mut piece)?;
                match self.encoding {
                    Encoding::B => codec::b_len(piece.len()),
                    Encoding::Q => piece.iter().map(|&b| codec::q_len(b)).sum::<usize>(),
                }
            };
            if len > budget {
                break;
            }
            if stateless {
                octets.extend_from_slice(&piece);
            } else {
                core::mem::swap(&mut octets, &mut piece);
            }
            q_len = len;
            end = next;
        }
        Ok((end > from).then_some((end, octets)))
    }

    fn encode(&self, text: &str, base: usize, out: &mut Vec<u8>) -> Result<(), Error> {
        self.charset.encode(text, out).map_err(|e| {
            let name = self.charset.name();
            match e {
                CharsetError::Unencodable {
                    position,
                    character,
                } => Error::new(ErrorKind::Unencodable { character }, base + position)
                    .with_charset(name)
                    .with_source(e),
                CharsetError::UnknownCharset => {
                    Error::new(ErrorKind::UnknownCharset, base).with_charset(name)
                }
                _ => Error::new(
                    ErrorKind::Unencodable {
                        character: '\u{FFFD}',
                    },
                    base,
                )
                .with_charset(name)
                .with_source(e),
            }
        })
    }

    fn write<S: Sink>(&self, octets: &[u8], w: &mut Writer<'_, S>) -> Result<(), Error> {
        let mut word = String::with_capacity(self.prefix.len() + 2 + octets.len() * 3);
        word.push_str(&self.prefix);
        match self.encoding {
            Encoding::B => codec::encode_b(octets, &mut word),
            Encoding::Q => codec::encode_q(octets, &mut word),
        }
        word.push_str("?=");
        w.put(&word)
    }
}

impl<C> Encoder<C> {
    /// An encoder for `charset` with the default [`EncodeOptions`].
    #[must_use]
    pub fn new(charset: C) -> Self {
        Self {
            charset,
            options: EncodeOptions::new(),
        }
    }

    /// Replaces the options.
    #[must_use]
    pub fn with_options(mut self, options: EncodeOptions) -> Self {
        self.options = options;
        self
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &EncodeOptions {
        &self.options
    }

    /// The charset.
    #[must_use]
    pub fn charset(&self) -> &C {
        &self.charset
    }
}

impl<C: CharsetEncoder> Encoder<C> {
    /// Encodes `text` (see [`EncodeOptions`] and [`EncodeMode`]).
    ///
    /// Each word holds whole characters (RFC 2047 §5) and is
    /// self-contained (stateful charsets such as ISO-2022-JP return to
    /// ASCII in each word, §3). Empty text gives an empty string.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unencodable`] for a character the charset lacks,
    /// [`ErrorKind::InvalidLanguage`] for a malformed language tag,
    /// [`ErrorKind::InvalidCharsetName`] when the charset's name is not a
    /// token, [`ErrorKind::NoRoom`] when a character does not fit in a word
    /// of the maximum length.
    pub fn encode(&self, text: &str) -> Result<String, Error> {
        let mut out = String::new();
        self.encode_into(text, &mut out)?;
        Ok(out)
    }

    /// Encodes `text` and appends it to `out`.
    ///
    /// # Errors
    ///
    /// As [`Encoder::encode`]; `out` is unchanged on error.
    pub fn encode_into(&self, text: &str, out: &mut String) -> Result<(), Error> {
        // Built in a local buffer: `out` is touched only once the whole
        // text has been encoded.
        out.push_str(&self.encode_local(text, self.options.first_line_offset())?);
        Ok(())
    }

    /// The encoded text, or the error located in `text`.
    fn encode_local(&self, text: &str, offset: usize) -> Result<String, Error> {
        Ok(self.encode_body(text, offset, false)?.0)
    }

    /// The encoded text and whether it starts with a fold the caller's
    /// separator may stand for (`lead_fold`, see [`Encoder::run`]).
    fn encode_body(
        &self,
        text: &str,
        offset: usize,
        lead_fold: bool,
    ) -> Result<(String, bool), Error> {
        let mut local = String::new();
        let folded = self
            .run(text, offset, lead_fold, &mut local)
            .map_err(|e| e.located(text.as_bytes()))?;
        Ok((local, folded))
    }

    /// Encodes `text` and writes it to `out`.
    ///
    /// # Errors
    ///
    /// As [`Encoder::encode`], and [`ErrorKind::Write`] when `out` fails.
    /// Encoding errors are found before anything is written; a failing
    /// `out` may have accepted part of the output.
    pub fn encode_to_fmt<W: fmt::Write + ?Sized>(
        &self,
        text: &str,
        out: &mut W,
    ) -> Result<(), Error> {
        let encoded = self.encode_local(text, self.options.first_line_offset())?;
        FmtSink(out).put(&encoded)
    }

    /// Writes a whole header field, `name: body`, with the body encoded
    /// and folded so that the first line, which holds the name, stays
    /// within the line length too. No CRLF is written at the end.
    ///
    /// ```
    /// use utilify_rfc2047::{BasicCharset, Encoder};
    ///
    /// let field = Encoder::new(BasicCharset::Utf8)
    ///     .encode_field("Subject", "Ünïcödé text that is long enough to need folding: €€€€€€€€")?;
    /// assert_eq!(field, "Subject: =?UTF-8?Q?=C3=9Cn=C3=AFc=C3=B6d=C3=A9?= text that is long enough to\r\n need folding: =?UTF-8?Q?=E2=82=AC=E2=82=AC=E2=82=AC=E2=82=AC=E2=82=AC?=\r\n =?UTF-8?Q?=E2=82=AC=E2=82=AC=E2=82=AC?=");
    /// assert!(field.split("\r\n").all(|line| line.len() <= 76));
    /// # Ok::<(), utilify_rfc2047::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidFieldName`] unless `name` is 1 to 997 RFC 5322
    /// §3.6.8 `ftext` characters; otherwise as [`Encoder::encode`].
    pub fn encode_field(&self, name: &str, text: &str) -> Result<String, Error> {
        let mut out = String::new();
        self.encode_field_into(name, text, &mut out)?;
        Ok(out)
    }

    /// Like [`Encoder::encode_field`], appending to `out`.
    ///
    /// # Errors
    ///
    /// As [`Encoder::encode_field`]; `out` is unchanged on error.
    pub fn encode_field_into(&self, name: &str, text: &str, out: &mut String) -> Result<(), Error> {
        let valid = (1..=MAX_LITERAL).contains(&name.len())
            && name.bytes().all(|c| matches!(c, 0x21..=0x7E) && c != b':');
        if !valid {
            return Err(Error::new(ErrorKind::InvalidFieldName, 0));
        }
        let (body, folded) = self.encode_body(text, name.len() + 2, true)?;
        out.push_str(name);
        out.push(':');
        // The fold that starts a body with no room on the first line takes
        // the place of the space after the colon: "Name:" CRLF SPACE body
        // unfolds to "Name: body".
        if !body.is_empty() && !folded {
            out.push(' ');
        }
        out.push_str(&body);
        Ok(())
    }

    /// Encodes `text`, `offset` characters into the first line. With
    /// `lead_fold`, when not even one character of a first encoded-word
    /// fits after the offset and the text has no white space of its own to
    /// fold at, the output starts with CRLF SPACE (the caller's separator,
    /// as in `encode_field`) and `true` is returned; without it that is
    /// [`ErrorKind::NoRoom`], since the added SPACE would change the text.
    fn run<S: Sink>(
        &self,
        text: &str,
        offset: usize,
        lead_fold: bool,
        sink: &mut S,
    ) -> Result<bool, Error> {
        let mut lead_folded = false;
        let opts = &self.options;
        let name = self.charset.name();
        if name.is_empty() || !name.bytes().all(is_token_char) {
            return Err(Error::new(ErrorKind::InvalidCharsetName, 0).with_charset(name));
        }
        let mut prefix = String::from("=?");
        prefix.push_str(name);
        if let Some(lang) = opts.language() {
            if !is_language_tag(lang) {
                return Err(Error::new(ErrorKind::InvalidLanguage, 0));
            }
            prefix.push('*');
            prefix.push_str(lang);
        }
        prefix.push('?');
        prefix.push_str(opts.encoding().as_str());
        prefix.push('?');
        let words = Words {
            charset: &self.charset,
            prefix,
            encoding: opts.encoding(),
        };
        let fold = opts.folding();
        let line = opts.line_length();
        let max_word = opts.max_word_length();
        let mut w = Writer {
            sink,
            col: if fold { offset } else { 0 },
            started: false,
        };
        let mut space: Option<&str> = None;
        let pieces = pieces(text, opts.mode(), opts.placement(), fold.then_some(offset));
        for (k, &piece) in pieces.iter().enumerate() {
            match piece {
                Piece::Space(s, e) => space = Some(&text[s..e]),
                Piece::Literal(s, e) => {
                    let sp = space.take().unwrap_or("");
                    // White space at the end stays on this line.
                    let trailing = match pieces.get(k + 1..) {
                        Some([Piece::Space(s, e)]) => e - s,
                        _ => 0,
                    };
                    let len = e - s + trailing;
                    if fold
                        && !sp.is_empty()
                        && w.col > 0
                        && w.col.saturating_add(sp.len() + len) > line
                    {
                        w.put("\r\n")?;
                    }
                    w.put(sp)?;
                    w.put(&text[s..e])?;
                }
                Piece::Encoded(s, e) => {
                    let sp = space.take().unwrap_or("");
                    let region = &text[..e];
                    // The first word goes on the current line if one
                    // character fits there.
                    let room = |col: usize| {
                        if fold {
                            max_word.min(line.saturating_sub(col))
                        } else {
                            max_word
                        }
                    };
                    let mut first =
                        words.next(region, s, room(w.col.saturating_add(sp.len())), 0)?;
                    if first.is_none() && fold {
                        if !sp.is_empty() && w.col > 0 {
                            w.put("\r\n")?;
                            first = words.next(region, s, room(sp.len()), 0)?;
                        } else if sp.is_empty() && !w.started && lead_fold {
                            // Nothing fits after the field name: start on
                            // a new line.
                            w.put("\r\n ")?;
                            lead_folded = true;
                            first = words.next(region, s, room(1), 0)?;
                        }
                    }
                    let Some((mut at, octets)) = first else {
                        return Err(Error::new(ErrorKind::NoRoom, s));
                    };
                    w.put(sp)?;
                    words.write(&octets, &mut w)?;
                    while at < e {
                        let separator = if fold { "\r\n " } else { " " };
                        let col = if fold { 1 } else { w.col + 1 };
                        let Some((next, octets)) = words.next(region, at, room(col), 0)? else {
                            return Err(Error::new(ErrorKind::NoRoom, at));
                        };
                        w.put(separator)?;
                        words.write(&octets, &mut w)?;
                        at = next;
                    }
                }
            }
        }
        if let Some(sp) = space {
            w.put(sp)?;
        }
        Ok(lead_folded)
    }
}
