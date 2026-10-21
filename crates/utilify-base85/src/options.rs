//! Codec options, presets and the slice / buffer entry points.

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};

use crate::display::Base85Display;
#[cfg(feature = "alloc")]
use crate::engine::StagedVec;
use crate::engine::{CountSink, DecState, EncState, SliceSink, is_ps_whitespace, wrapped_len};
use crate::{Alphabet, Error, ErrorKind, Result};

/// How the `<~` start delimiter and the `~>` end-of-data (EOD) marker are
/// handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Delimiters {
    /// No delimiters: `~` is an ordinary (invalid) byte.
    None,
    /// The `ASCII85Encode` / `ASCII85Decode` filter form (PLRM 3rd ed.
    /// §3.13.3, ISO 32000-1 §7.4.3): the encoder ends its output with the
    /// `~>` EOD marker; the decoder requires it. There is no start
    /// delimiter (`<~` belongs to the string syntax of §3.2.2, not to the
    /// filter), so a leading `<` is an ordinary symbol.
    End,
    /// The encoder writes none; the decoder accepts an optional leading `<~`
    /// and an optional `~>` end-of-data marker (PLRM 3rd ed. §3.13.3),
    /// which is required if `<~` was seen.
    #[default]
    Optional,
    /// The encoder wraps its output in `<~` … `~>` (PLRM 3rd ed. §3.2.2,
    /// "ASCII Base-85 Strings"); the decoder requires both.
    Required,
}

impl Delimiters {
    /// Whether the encoder writes `<~`.
    pub(crate) const fn writes_start(self) -> bool {
        matches!(self, Delimiters::Required)
    }

    /// Whether the encoder writes `~>`.
    pub(crate) const fn writes_end(self) -> bool {
        matches!(self, Delimiters::Required | Delimiters::End)
    }

    /// Whether the decoder recognises a leading `<~`.
    pub(crate) const fn reads_start(self) -> bool {
        matches!(self, Delimiters::Optional | Delimiters::Required)
    }

    /// Whether the decoder requires `~>`.
    pub(crate) const fn requires_end(self) -> bool {
        matches!(self, Delimiters::Required | Delimiters::End)
    }
}

/// Encoding and decoding options. Start from a preset and adjust with the
/// `const fn` builder methods.
///
/// ```
/// use utilify_base85::{Alphabet, Options};
/// const OPTS: Options = Options::ASCII85_BARE.zero_group(None).alphabet(Alphabet::Z85);
/// let mut buf = [0u8; 5];
/// OPTS.encode_to_slice(b"\0\0\0\0", &mut buf)?;
/// assert_eq!(&buf, b"00000");
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Options {
    pub(crate) alphabet: Alphabet,
    pub(crate) zero_group: Option<u8>,
    pub(crate) space_group: Option<u8>,
    pub(crate) partial: bool,
    pub(crate) delimiters: Delimiters,
    pub(crate) whitespace: bool,
    pub(crate) skip_invalid: bool,
    pub(crate) line_width: usize,
}

impl Default for Options {
    /// [`Options::ASCII85`], the PLRM filter form.
    fn default() -> Self {
        Options::ASCII85
    }
}

impl Options {
    /// The Ascii85 filter (PLRM 3rd ed. §3.13.3 `ASCII85Encode` /
    /// `ASCII85Decode`; ISO 32000-1 §7.4.3 `ASCII85Decode`): `!`-`u`, `z`
    /// for an all-zero group, partial final group, the `~>` EOD marker
    /// (written by the encoder, required by the decoder), and a newline at
    /// least every 80 characters ("inserts a newline in the encoded output
    /// at least once every 80 characters"). No `<~`: that belongs to the
    /// PostScript string syntax ([`Options::ADOBE`]); PDF streams do not
    /// use it. The decoder ignores white space.
    pub const ASCII85: Options = Options {
        alphabet: Alphabet::ASCII85,
        zero_group: Some(b'z'),
        space_group: None,
        partial: true,
        delimiters: Delimiters::End,
        whitespace: true,
        skip_invalid: false,
        line_width: 80,
    };

    /// An Ascii85 string in PostScript program text (PLRM 3rd ed. §3.2.2,
    /// "ASCII Base-85 Strings"): the filter encoding of
    /// [`Options::ASCII85`] enclosed in `<~` … `~>`, lines of at most 80
    /// characters. The decoder requires both delimiters.
    pub const ADOBE: Options = Options::ASCII85.delimiters(Delimiters::Required);

    /// The bare Ascii85 body: the groups of PLRM 3rd ed. §3.13.3 with no
    /// delimiters and no line breaks, as used inside other formats. The
    /// decoder ignores white space and accepts an optional leading `<~`
    /// and an optional `~>` (required after `<~`).
    pub const ASCII85_BARE: Options = Options::ASCII85
        .delimiters(Delimiters::Optional)
        .line_width(0);

    /// [`Options::ASCII85_BARE`] plus the btoa 4.2 `y` shorthand for a group
    /// of four spaces (0x20202020). The btoa file framing (`xbtoa Begin` /
    /// `xbtoa End` lines) is out of scope.
    pub const BTOA: Options = Options::ASCII85_BARE.space_group(Some(b'y'));

    /// Strict ZeroMQ Z85 (ZMQ RFC 32/Z85): data must be a multiple of 4
    /// bytes, text a multiple of 5 symbols; no shorthand, no white space, no
    /// delimiters.
    pub const Z85: Options = Options {
        alphabet: Alphabet::Z85,
        zero_group: None,
        space_group: None,
        partial: false,
        delimiters: Delimiters::None,
        whitespace: false,
        skip_invalid: false,
        line_width: 0,
    };

    /// Z85 with Ascii85-style partial final groups (n bytes → n + 1
    /// symbols), so any length can be encoded. Not part of RFC 32.
    pub const Z85_PADDED: Options = Options::Z85.partial(true);

    /// Arbitrary data in the RFC 1924 alphabet, grouped like Ascii85 (with
    /// partial final groups). RFC 1924 itself only defines 128-bit
    /// addresses; see [`rfc1924`](crate::rfc1924) for that.
    pub const RFC1924: Options = Options::Z85_PADDED.alphabet(Alphabet::RFC1924);

    /// Use a different alphabet.
    #[must_use]
    pub const fn alphabet(mut self, alphabet: Alphabet) -> Self {
        self.alphabet = alphabet;
        self
    }

    /// The single character standing for an all-zero group (`z` in
    /// Ascii85), or `None`.
    #[must_use]
    pub const fn zero_group(mut self, byte: Option<u8>) -> Self {
        self.zero_group = byte;
        self
    }

    /// The single character standing for a group of four spaces (`y` in
    /// btoa 4.2), or `None`.
    #[must_use]
    pub const fn space_group(mut self, byte: Option<u8>) -> Self {
        self.space_group = byte;
        self
    }

    /// Allow a partial final group (n bytes ↔ n + 1 symbols, n = 1..=3).
    #[must_use]
    pub const fn partial(mut self, allow: bool) -> Self {
        self.partial = allow;
        self
    }

    /// Delimiter handling.
    #[must_use]
    pub const fn delimiters(mut self, delimiters: Delimiters) -> Self {
        self.delimiters = delimiters;
        self
    }

    /// Whether the decoder ignores PostScript white space (PLRM 3rd ed.
    /// Table 3.1: NUL, TAB, LF, FF, CR, SP).
    #[must_use]
    pub const fn ignore_whitespace(mut self, ignore: bool) -> Self {
        self.whitespace = ignore;
        self
    }

    /// Whether the decoder silently drops bytes that are not symbols,
    /// shorthands or delimiters. A lenient extension; off in every preset.
    #[must_use]
    pub const fn skip_invalid(mut self, skip: bool) -> Self {
        self.skip_invalid = skip;
        self
    }

    /// Break encoded lines with `\n` so that no line is longer than `width`
    /// characters (0: no breaks). The PostScript `ASCII85Encode` filter
    /// breaks lines "at least once every 80 characters" (PLRM 3rd ed.
    /// §3.13.3), so [`Options::ASCII85`] and [`Options::ADOBE`] use 80; every
    /// other preset uses 0. `<~` and `~>` are never split, so with `width < 4` a delimiter
    /// may stand alone on a longer line. Requires `ignore_whitespace(true)`.
    #[must_use]
    pub const fn line_width(mut self, width: usize) -> Self {
        self.line_width = width;
        self
    }

    /// The configured alphabet.
    #[must_use]
    pub const fn get_alphabet(&self) -> &Alphabet {
        &self.alphabet
    }

    /// The all-zero group shorthand.
    #[must_use]
    pub const fn get_zero_group(&self) -> Option<u8> {
        self.zero_group
    }

    /// The four-spaces group shorthand.
    #[must_use]
    pub const fn get_space_group(&self) -> Option<u8> {
        self.space_group
    }

    /// Whether partial final groups are allowed.
    #[must_use]
    pub const fn get_partial(&self) -> bool {
        self.partial
    }

    /// The delimiter handling.
    #[must_use]
    pub const fn get_delimiters(&self) -> Delimiters {
        self.delimiters
    }

    /// Whether the decoder ignores white space.
    #[must_use]
    pub const fn get_ignore_whitespace(&self) -> bool {
        self.whitespace
    }

    /// Whether the decoder skips invalid bytes.
    #[must_use]
    pub const fn get_skip_invalid(&self) -> bool {
        self.skip_invalid
    }

    /// The line width (0: no line breaks).
    #[must_use]
    pub const fn get_line_width(&self) -> usize {
        self.line_width
    }

    /// Checks that the shorthands, delimiters and line breaking are usable
    /// with the alphabet. Every encoder and decoder calls it.
    pub fn validate(&self) -> Result<()> {
        let delims = self.delimiters != Delimiters::None;
        if delims && self.alphabet.contains(b'~') {
            return Err(Error::bare(ErrorKind::DelimiterInAlphabet));
        }
        if self.whitespace {
            if let Some(&byte) = self
                .alphabet
                .symbols()
                .iter()
                .find(|&&b| is_ps_whitespace(b))
            {
                return Err(Error::bare(ErrorKind::WhitespaceInAlphabet { byte }));
            }
        } else if self.line_width != 0 {
            return Err(Error::bare(ErrorKind::LineWidthWithoutWhitespace));
        }
        for byte in [self.zero_group, self.space_group].into_iter().flatten() {
            if !byte.is_ascii() {
                return Err(Error::bare(ErrorKind::NonAscii { byte }));
            }
            if self.alphabet.contains(byte) {
                return Err(Error::bare(ErrorKind::ShorthandInAlphabet { byte }));
            }
            // `<` would make a leading `<~` ambiguous; `~` is the end marker.
            if (self.whitespace && is_ps_whitespace(byte))
                || (delims && byte == b'~')
                || (self.delimiters.reads_start() && byte == b'<')
            {
                return Err(Error::bare(ErrorKind::InvalidShorthand { byte }));
            }
        }
        if let (Some(z), Some(y)) = (self.zero_group, self.space_group) {
            if z == y {
                return Err(Error::bare(ErrorKind::InvalidShorthand { byte: z }));
            }
        }
        Ok(())
    }

    fn check_encode(&self, data: &[u8]) -> Result<()> {
        self.validate()?;
        if !self.partial && data.len() % 4 != 0 {
            return Err(Error::bare(ErrorKind::InvalidInputLength {
                len: data.len() as u64,
            }));
        }
        Ok(())
    }

    /// Encodes `data`.
    ///
    /// Fails only on invalid options or, when partial groups are disabled
    /// (strict Z85), on a length that is not a multiple of 4.
    ///
    /// ```
    /// use utilify_base85::Options;
    /// let frame = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];
    /// assert_eq!(Options::Z85.encode(&frame)?, "HelloWorld"); // RFC 32 test case
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn encode(&self, data: impl AsRef<[u8]>) -> Result<String> {
        let mut s = String::new();
        self.encode_into(data, &mut s)?;
        Ok(s)
    }

    /// Encodes `data`, appending to `out`. Returns the number of bytes
    /// appended; on error `out` is unchanged.
    ///
    /// ```
    /// let mut s = String::from("key=");
    /// utilify_base85::Options::Z85.encode_into([0u8; 4], &mut s)?;
    /// assert_eq!(s, "key=00000");
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn encode_into(&self, data: impl AsRef<[u8]>, out: &mut String) -> Result<usize> {
        let data = data.as_ref();
        self.check_encode(data)?;
        // Reserve the exact output (every byte string is valid input).
        out.reserve(self.encoded_len(data)?);
        let start = out.len();
        let mut enc = EncState::new(self)?;
        let res = enc.feed(data, out).and_then(|()| enc.finish(out));
        match res {
            Ok(()) => Ok(out.len() - start),
            Err(e) => {
                out.truncate(start);
                Err(e)
            }
        }
    }

    /// Encodes `data` into `out`, returning the number of bytes written.
    /// Fails with [`ErrorKind::OutputTooSmall`] if `out` is shorter than
    /// [`encoded_len`](Self::encoded_len).
    ///
    /// On any error the contents of `out` are unspecified (it may have been
    /// partly written); use [`encode_into`](Self::encode_into) to keep the
    /// destination unchanged on error.
    ///
    /// ```
    /// let mut buf = [0u8; 16];
    /// let n = utilify_base85::Options::ASCII85_BARE.encode_to_slice(b"Hello", &mut buf)?;
    /// assert_eq!(&buf[..n], b"87cURDZ");
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    pub fn encode_to_slice(&self, data: impl AsRef<[u8]>, out: &mut [u8]) -> Result<usize> {
        let data = data.as_ref();
        self.check_encode(data)?;
        let mut sink = SliceSink { buf: out, len: 0 };
        let mut enc = EncState::new(self)?;
        enc.feed(data, &mut sink)?;
        enc.finish(&mut sink)?;
        Ok(sink.len)
    }

    /// A [`Display`](core::fmt::Display) wrapper that encodes `data` while
    /// formatting, without allocating. Fails on the same errors as
    /// [`encode`](Self::encode).
    ///
    /// ```
    /// use utilify_base85::Options;
    /// let key = [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B];
    /// assert_eq!(format!("key: {}", Options::Z85.display(&key)?), "key: HelloWorld");
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    pub fn display<'a>(&self, data: &'a [u8]) -> Result<Base85Display<'a>> {
        self.check_encode(data)?;
        Ok(Base85Display::new(*self, data))
    }

    /// The exact length of the encoding of `data` (scans `data` for
    /// shorthand groups). Saturates at `usize::MAX`.
    ///
    /// ```
    /// use utilify_base85::Options;
    /// assert_eq!(Options::ASCII85_BARE.encoded_len([0u8; 8])?, 2); // "zz"
    /// assert_eq!(Options::ASCII85.encoded_len([0u8; 8])?, 4); // "zz~>"
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    pub fn encoded_len(&self, data: impl AsRef<[u8]>) -> Result<usize> {
        let data = data.as_ref();
        self.check_encode(data)?;
        let mut chunks = data.chunks_exact(4);
        let mut tokens = 0usize;
        for c in &mut chunks {
            let v = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
            let short = (v == 0 && self.zero_group.is_some())
                || (v == 0x2020_2020 && self.space_group.is_some());
            tokens = tokens.saturating_add(if short { 1 } else { 5 });
        }
        let rem = chunks.remainder().len();
        if rem > 0 {
            tokens = tokens.saturating_add(rem + 1);
        }
        let d = self.delimiters;
        Ok(
            wrapped_len(d.writes_start(), tokens, d.writes_end(), self.line_width)
                .unwrap_or(usize::MAX),
        )
    }

    /// An upper bound on the encoded length of `len` bytes, exact when no
    /// group shorthand is enabled; `None` if it overflows `usize`. Does not
    /// check the options or the strict Z85 length rule.
    #[must_use]
    pub const fn max_encoded_len(&self, len: usize) -> Option<usize> {
        let groups = match (len / 4).checked_mul(5) {
            Some(g) => g,
            None => return None,
        };
        let rem = len % 4;
        let tokens = match groups.checked_add(if rem > 0 { rem + 1 } else { 0 }) {
            Some(t) => t,
            None => return None,
        };
        let d = self.delimiters;
        wrapped_len(d.writes_start(), tokens, d.writes_end(), self.line_width)
    }

    /// Decodes `input`.
    ///
    /// ```
    /// use utilify_base85::{ErrorKind, Options};
    /// assert_eq!(Options::ASCII85.decode("87cURD]i,\"Ebo80~>")?, b"Hello World!");
    /// let err = Options::ASCII85_BARE.decode("87czU").unwrap_err();
    /// assert_eq!(err.kind(), ErrorKind::MisplacedShorthand { byte: b'z' });
    /// assert_eq!(err.position(), Some(3));
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn decode(&self, input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decode_into(input, &mut out)?;
        Ok(out)
    }

    /// Decodes `input`, appending to `out`. Returns the number of bytes
    /// appended; on error `out` is restored to its original length.
    #[cfg(feature = "alloc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "alloc")))]
    pub fn decode_into(&self, input: impl AsRef<[u8]>, out: &mut Vec<u8>) -> Result<usize> {
        let input = input.as_ref();
        let start = out.len();
        let mut dec = DecState::new(self)?;
        // Nothing is reserved up front: output is staged locally and appended
        // in 4 KiB chunks of validated bytes, so `out` grows only with
        // validated output.
        let mut sink = StagedVec::new(out);
        let res = dec
            .feed(input, &mut sink)
            .and_then(|()| dec.finish(&mut sink));
        match res {
            Ok(()) => {
                sink.flush();
                Ok(out.len() - start)
            }
            Err(e) => {
                out.truncate(start);
                Err(e)
            }
        }
    }

    /// Decodes `input` into `out`, returning the number of bytes written.
    /// Fails with [`ErrorKind::OutputTooSmall`] when `out` is too short
    /// ([`max_decoded_len`](Self::max_decoded_len) is always enough).
    ///
    /// On any error (invalid input or a short buffer) the contents of `out`
    /// are unspecified (it may have been partly written); use
    /// [`decode_into`](Self::decode_into) to keep the destination unchanged
    /// on error.
    ///
    /// ```
    /// let mut buf = [0u8; 8];
    /// let n = utilify_base85::Options::Z85.decode_to_slice("HelloWorld", &mut buf)?;
    /// assert_eq!(&buf[..n], [0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B]);
    /// # Ok::<(), utilify_base85::Error>(())
    /// ```
    pub fn decode_to_slice(&self, input: impl AsRef<[u8]>, out: &mut [u8]) -> Result<usize> {
        let mut sink = SliceSink { buf: out, len: 0 };
        let mut dec = DecState::new(self)?;
        dec.feed(input.as_ref(), &mut sink)?;
        dec.finish(&mut sink)?;
        Ok(sink.len)
    }

    /// The exact decoded length of `input`, validating it fully (the same
    /// errors as [`decode`](Self::decode)) without writing output.
    pub fn decoded_len(&self, input: impl AsRef<[u8]>) -> Result<usize> {
        let mut sink = CountSink(0);
        let mut dec = DecState::new(self)?;
        dec.feed(input.as_ref(), &mut sink)?;
        dec.finish(&mut sink)?;
        Ok(sink.0)
    }

    /// An upper bound on the decoded length of `len` bytes of input
    /// (4 × `len` when a shorthand is enabled). Saturates at `usize::MAX`.
    #[must_use]
    pub const fn max_decoded_len(&self, len: usize) -> usize {
        if self.zero_group.is_some() || self.space_group.is_some() {
            len.saturating_mul(4)
        } else {
            len / 5 * 4 + (len % 5).saturating_sub(1)
        }
    }
}
