//! Decoding header text containing encoded-words (RFC 2047 §6).

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::sink::{FmtSink, Sink};
use crate::{
    CharsetDecoder, CharsetError, DecodeOptions, EncodedWord, Error, ErrorKind, Strictness,
    TokenKind, Tokens,
};

/// The largest up-front reservation for decoded output.
const RESERVE_CAP: usize = 16 * 1024;

/// Removes each CRLF followed by SPACE or TAB (RFC 5322 §2.2.3), and with
/// `bare_lf` each LF followed by one.
fn unfold_into(text: &str, bare_lf: bool, out: &mut impl Sink) -> Result<(), Error> {
    let b = text.as_bytes();
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        let skip = match (b[i], b.get(i + 1), b.get(i + 2)) {
            (b'\r', Some(b'\n'), Some(b' ' | b'\t')) => 2,
            (b'\n', Some(b' ' | b'\t'), _) if bare_lf => 1,
            _ => 0,
        };
        if skip > 0 {
            out.put(&text[last..i])?;
            i += skip;
            last = i;
        } else {
            i += 1;
        }
    }
    out.put(&text[last..])
}

fn needs_unfolding(text: &str, bare_lf: bool) -> bool {
    text.as_bytes().windows(2).enumerate().any(|(i, w)| {
        let next_wsp = |k: usize| matches!(text.as_bytes().get(k), Some(b' ' | b'\t'));
        (w == b"\r\n" && next_wsp(i + 2)) || (bare_lf && w[0] == b'\n' && next_wsp(i + 1))
    })
}

/// Unfolds a header field body (RFC 5322 §2.2.3): removes every CRLF that
/// is followed by SPACE or TAB. Borrows when there is nothing to remove.
///
/// ```
/// assert_eq!(utilify_rfc2047::unfold("a\r\n b\r\nc"), "a b\r\nc");
/// ```
#[must_use]
pub fn unfold(text: &str) -> Cow<'_, str> {
    if !needs_unfolding(text, false) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity((text.len()).min(16 * 1024));
    let _ = unfold_into(text, false, &mut out);
    Cow::Owned(out)
}

/// Decodes the encoded-words of header field bodies with a charset
/// backend.
///
/// The free functions [`decode`](crate::decode) and
/// [`decode_with`](crate::decode_with) use the default backend; a
/// `Decoder` takes any [`CharsetDecoder`].
///
/// ```
/// use utilify_rfc2047::{BasicCharsets, Context, DecodeOptions, Decoder};
///
/// let decoder = Decoder::new(
///     BasicCharsets,
///     DecodeOptions::STRICT.with_context(Context::AddressList),
/// );
/// assert_eq!(
///     decoder.decode("=?UTF-8?Q?J=C3=B6rg?= <j@example.org>")?,
///     "Jörg <j@example.org>"
/// );
///
/// // Into a buffer, or any fmt::Write.
/// let mut out = String::from("From: ");
/// decoder.decode_into("=?ISO-8859-1?Q?Andr=E9?= <a@b>", &mut out)?;
/// assert_eq!(out, "From: André <a@b>");
/// # Ok::<(), utilify_rfc2047::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Decoder<C> {
    charsets: C,
    options: DecodeOptions,
}

/// Consecutive decoded words waiting to be written (with
/// [`DecodeOptions::with_join_adjacent`] several, otherwise one).
struct Group<'a> {
    first: EncodedWord<'a>,
    /// The `Space` token before the group, if the group follows a word.
    space_before: Option<&'a str>,
    start: usize,
    end: usize,
    octets: Vec<u8>,
    /// Number of words joined.
    words: usize,
    /// Whether the octets do not decode strictly on their own (a character
    /// may be split across the next word).
    incomplete: bool,
}

/// At most this many adjacent words are joined to recover a split
/// character (a character has at most 4 octets).
const MAX_JOINED: usize = 4;

impl<C: CharsetDecoder> Decoder<C> {
    /// A decoder with these charsets and options.
    #[must_use]
    pub const fn new(charsets: C, options: DecodeOptions) -> Self {
        Self { charsets, options }
    }

    /// The options.
    #[must_use]
    pub const fn options(&self) -> &DecodeOptions {
        &self.options
    }

    /// The charset backend.
    #[must_use]
    pub const fn charsets(&self) -> &C {
        &self.charsets
    }

    /// The tokens of `text` under these options (see [`Tokens`]).
    #[must_use]
    pub fn tokens<'a>(&self, text: &'a str) -> Tokens<'a> {
        Tokens::new(text, &self.options)
    }

    /// Decodes the encoded-words of a header field body (with or without
    /// folding).
    ///
    /// Words are recognised only where the [`Context`](crate::Context) of
    /// the options allows (RFC 2047 §5, §6.1). Text outside encoded-words
    /// is kept (unfolded unless disabled); linear white space between two
    /// adjacent encoded-words is dropped (§6.2). Returns
    /// [`Cow::Borrowed`] without allocating when the input is valid UTF-8,
    /// contains no `=?` and has nothing to unfold.
    ///
    /// # Errors
    ///
    /// In strict mode, an [`Error`] for the first invalid encoded-word (or
    /// [`ErrorKind::InvalidUtf8`]). Lenient decoding never fails.
    pub fn decode<'a, I: AsRef<[u8]> + ?Sized>(&self, input: &'a I) -> Result<Cow<'a, str>, Error> {
        let text = self.text(input.as_ref())?;
        if let Cow::Borrowed(s) = text {
            if self.is_verbatim(s) {
                return Ok(Cow::Borrowed(s));
            }
        }
        // Reserve from the input only up to a cap; the output grows as it is
        // decoded.
        let mut out = String::with_capacity(text.len().min(RESERVE_CAP));
        self.run(&text, &mut out)?;
        Ok(Cow::Owned(out))
    }

    /// Decodes like [`Decoder::decode`] and appends the text to `out`.
    ///
    /// # Errors
    ///
    /// As [`Decoder::decode`]; `out` is unchanged on error.
    pub fn decode_into<I: AsRef<[u8]> + ?Sized>(
        &self,
        input: &I,
        out: &mut String,
    ) -> Result<(), Error> {
        // Decoded into a local buffer: `out` (contents and capacity) is
        // touched only once the whole input has decoded.
        let decoded = self.decode(input)?;
        out.push_str(&decoded);
        Ok(())
    }

    /// Decodes like [`Decoder::decode`] and writes the text to `out`.
    ///
    /// # Errors
    ///
    /// As [`Decoder::decode`], and [`ErrorKind::Write`] when `out` fails.
    /// Decoding errors are found before anything is written; a failing
    /// `out` may have accepted part of the text.
    pub fn decode_to_fmt<I: AsRef<[u8]> + ?Sized, W: fmt::Write + ?Sized>(
        &self,
        input: &I,
        out: &mut W,
    ) -> Result<(), Error> {
        let decoded = self.decode(input)?;
        FmtSink(out).put(&decoded)
    }

    /// The input as text: UTF-8 (RFC 6532), or lossily converted in
    /// lenient mode.
    fn text<'a>(&self, input: &'a [u8]) -> Result<Cow<'a, str>, Error> {
        match core::str::from_utf8(input) {
            Ok(s) => Ok(Cow::Borrowed(s)),
            Err(e) if self.options.is_strict() => {
                Err(Error::new(ErrorKind::InvalidUtf8, e.valid_up_to()).located(input))
            }
            Err(_) => Ok(String::from_utf8_lossy(input)),
        }
    }

    /// Whether decoding `text` gives `text` back without looking further.
    fn is_verbatim(&self, text: &str) -> bool {
        let words = !matches!(self.options.context(), crate::Context::Literal)
            && text.as_bytes().windows(2).any(|w| w == b"=?");
        !words && !(self.options.unfold() && needs_unfolding(text, !self.options.is_strict()))
    }

    fn literal(&self, text: &str, out: &mut impl Sink) -> Result<(), Error> {
        if self.options.unfold() {
            unfold_into(text, !self.options.is_strict(), out)
        } else {
            out.put(text)
        }
    }

    fn run(&self, text: &str, out: &mut impl Sink) -> Result<(), Error> {
        let strict = self.options.is_strict();
        let strictness = self.options.strictness();
        let located = |e: Error| e.located(text.as_bytes());
        let mut group: Option<Group<'_>> = None;
        // Whether the last thing written is a decoded word.
        let mut after_word = false;
        let mut space: Option<&str> = None;
        let mut scratch = String::new();
        for token in Tokens::new(text, &self.options) {
            let token = token?;
            let (word, placement) = match token.kind() {
                TokenKind::Space => {
                    space = Some(token.as_str());
                    continue;
                }
                TokenKind::Word { word, placement } => (word, placement),
                _ => {
                    self.flush(&mut group, &mut after_word, &mut scratch, text, out)?;
                    self.literal(token.as_str(), out)?;
                    after_word = false;
                    continue;
                }
            };
            let start = token.offset();
            let mut octets = Vec::new();
            if let Err(e) = word.decode_octets_into(strictness, placement, &mut octets) {
                if strict {
                    let e = word
                        .unknown_charset(&self.charsets, strictness)
                        .unwrap_or(e);
                    return Err(located(e.shifted(start)));
                }
                // Left as is, with the white space before it.
                self.flush(&mut group, &mut after_word, &mut scratch, text, out)?;
                if let Some(sp) = space.take() {
                    self.literal(sp, out)?;
                }
                out.put(word.as_str())?;
                after_word = false;
                continue;
            }
            if let Some(g) = group.as_mut() {
                if self.joins(g, &word, start, space, &octets, &mut scratch) {
                    g.octets.extend_from_slice(&octets);
                    g.end = token.end();
                    g.words += 1;
                    g.incomplete =
                        !self.strictly_valid(g.first.charset_name(), &g.octets, &mut scratch);
                    space = None;
                    continue;
                }
            }
            self.flush(&mut group, &mut after_word, &mut scratch, text, out)?;
            let incomplete = self.options.join_adjacent()
                && self.charsets.can_join(word.charset_name())
                && !self.strictly_valid(word.charset_name(), &octets, &mut scratch);
            group = Some(Group {
                first: word,
                space_before: space.take(),
                start,
                end: token.end(),
                octets,
                words: 1,
                incomplete,
            });
        }
        self.flush(&mut group, &mut after_word, &mut scratch, text, out)
    }

    /// Whether the octets decode strictly in the charset (an unknown
    /// charset counts as valid: there is nothing to recover).
    fn strictly_valid(&self, name: &str, octets: &[u8], scratch: &mut String) -> bool {
        scratch.clear();
        !matches!(
            self.charsets
                .decode(name, octets, Strictness::Strict, scratch),
            Err(CharsetError::Undecodable { .. } | CharsetError::NotEndingInAscii { .. })
        )
    }

    /// [`DecodeOptions::with_join_adjacent`]: whether `word` (at `start`,
    /// after the white space `space`) continues the group, recovering a
    /// character split across words. Only a group that does not decode
    /// on its own is extended, only in a charset the backend allows
    /// ([`CharsetDecoder::can_join`]: no byte order marks or shift
    /// states), only with an adjacent word in the same charset and
    /// language, and only if that word does not decode on its own either
    /// or the joined octets do.
    fn joins(
        &self,
        g: &Group<'_>,
        word: &EncodedWord<'_>,
        start: usize,
        space: Option<&str>,
        octets: &[u8],
        scratch: &mut String,
    ) -> bool {
        if !(g.incomplete
            && g.words < MAX_JOINED
            && g.end == start - space.map_or(0, str::len)
            && g.first
                .charset_name()
                .eq_ignore_ascii_case(word.charset_name())
            && g.first.language() == word.language())
        {
            return false;
        }
        if !self.strictly_valid(word.charset_name(), octets, scratch) {
            return true;
        }
        let mut joined = g.octets.clone();
        joined.extend_from_slice(octets);
        self.strictly_valid(word.charset_name(), &joined, scratch)
    }

    /// Decodes and writes the pending group of words.
    fn flush(
        &self,
        group: &mut Option<Group<'_>>,
        after_word: &mut bool,
        scratch: &mut String,
        text: &str,
        out: &mut impl Sink,
    ) -> Result<(), Error> {
        let Some(g) = group.take() else {
            return Ok(());
        };
        scratch.clear();
        let strictness = self.options.strictness();
        match g
            .first
            .decode_octets_with(&self.charsets, &g.octets, strictness, scratch)
        {
            Ok(()) => {
                // RFC 2047 §6.2: white space between two decoded words is
                // not displayed.
                if let Some(sp) = g.space_before {
                    if !*after_word {
                        self.literal(sp, out)?;
                    }
                }
                out.put(scratch)?;
                *after_word = true;
            }
            Err(e) if strictness == Strictness::Strict => {
                return Err(e.shifted(g.start).located(text.as_bytes()));
            }
            Err(_) => {
                // Left as is (RFC 2047 §6.3).
                if let Some(sp) = g.space_before {
                    self.literal(sp, out)?;
                }
                self.literal(&text[g.start..g.end], out)?;
                *after_word = false;
            }
        }
        Ok(())
    }
}
