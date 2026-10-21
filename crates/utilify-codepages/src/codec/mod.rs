//! The converters: error sinks, the streaming `Decoder` / `Encoder` (the
//! single implementation of every conversion) and the one-shot functions.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::page::{Kind, PageDef};
use crate::table::{Code, encoder, spec_table};
use crate::{Bom, BomHandling, CodePage, Error, OnError, Options};

#[cfg(feature = "cjk")]
mod gb18030;
#[cfg(feature = "iscii")]
mod iscii;
#[cfg(feature = "cjk")]
mod iso2022;
mod single;
mod utf;

/// Unconsumed bytes a decoder may leave between calls: no decision needs
/// more than 4 bytes from the start of a sequence, so at most 3 are left,
/// or 4 while a BOM is being recognised.
const PENDING: usize = 8;
/// The pending bytes joined with the start of the next chunk.
const WINDOW: usize = 16;
/// The most output capacity reserved ahead from an input's length; beyond
/// it the buffer grows with the output actually produced.
const RESERVE: usize = 16 * 1024;

// ------------------------------------------------------------------ sinks

/// Output of a decoder plus its error policy. `base` is the stream offset
/// of the first byte of the slice being decoded.
pub(crate) struct DecodeSink<'a> {
    pub(crate) out: &'a mut String,
    code_page: u16,
    on_error: OnError,
    base: usize,
}

impl DecodeSink<'_> {
    pub(crate) fn push(&mut self, c: char) {
        self.out.push(c);
    }

    /// Pushes a BMP code unit (never a surrogate in the tables).
    pub(crate) fn push_unit(&mut self, u: u16) {
        self.out
            .push(char::from_u32(u32::from(u)).unwrap_or(char::REPLACEMENT_CHARACTER));
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        self.out.push_str(s);
    }

    /// Stream offset of the byte at `rel` in the current slice.
    pub(crate) fn abs(&self, rel: usize) -> usize {
        self.base.saturating_add(rel)
    }

    /// Whether rejected input is an error (rather than replaced).
    #[cfg_attr(not(feature = "cjk"), allow(dead_code))]
    pub(crate) fn fails(&self) -> bool {
        self.on_error == OnError::Fail
    }

    /// Reports `length` rejected bytes at `rel` in the current slice.
    pub(crate) fn error(&mut self, rel: usize, length: usize) -> Result<(), Error> {
        self.error_at(self.abs(rel), length)
    }

    /// Reports `length` rejected bytes at stream offset `position`.
    pub(crate) fn error_at(&mut self, position: usize, length: usize) -> Result<(), Error> {
        match self.on_error {
            OnError::Fail => Err(Error::Undecodable {
                code_page: self.code_page,
                position,
                length,
            }),
            OnError::ReplaceWith(c) => {
                self.out.push(c);
                Ok(())
            }
            _ => {
                self.out.push(char::REPLACEMENT_CHARACTER);
                Ok(())
            }
        }
    }
}

/// Output of an encoder plus its error policy. `base` is the stream offset
/// of the first byte of the text being encoded.
pub(crate) struct EncodeSink<'a> {
    pub(crate) out: &'a mut Vec<u8>,
    code_page: u16,
    on_error: OnError,
    base: usize,
}

impl EncodeSink<'_> {
    /// Handles the unencodable character `c` at `rel` in the current text:
    /// the error, or the replacement written through `enc` (which encodes
    /// one character with the encoder's state machine, returning `false` if
    /// it cannot).
    pub(crate) fn replace(
        &mut self,
        c: char,
        rel: usize,
        enc: impl FnMut(&mut Vec<u8>, char) -> bool,
    ) -> Result<(), Error> {
        self.replace_at(c, self.base.saturating_add(rel), enc)
    }

    /// As [`EncodeSink::replace`], for a character at stream offset
    /// `position`.
    pub(crate) fn replace_at(
        &mut self,
        c: char,
        position: usize,
        mut enc: impl FnMut(&mut Vec<u8>, char) -> bool,
    ) -> Result<(), Error> {
        let bad = |character| Error::UnencodableReplacement {
            code_page: self.code_page,
            character,
        };
        let r = match self.on_error {
            OnError::Fail => {
                return Err(Error::Unencodable {
                    code_page: self.code_page,
                    character: c,
                    position,
                });
            }
            OnError::CharRef => {
                let mut buf = [0u8; 12];
                for ch in char_ref(c, &mut buf).chars() {
                    if !enc(self.out, ch) {
                        return Err(bad(ch));
                    }
                }
                return Ok(());
            }
            OnError::ReplaceWith(r) => r,
            _ => '?',
        };
        if enc(self.out, r) {
            Ok(())
        } else {
            Err(bad(r))
        }
    }
}

/// `&#N;` for `c`.
fn char_ref(c: char, buf: &mut [u8; 12]) -> &str {
    let mut digits = [0u8; 7];
    let mut n = u32::from(c);
    let mut k = digits.len();
    loop {
        k -= 1;
        digits[k] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let d = &digits[k..];
    buf[0] = b'&';
    buf[1] = b'#';
    buf[2..2 + d.len()].copy_from_slice(d);
    buf[2 + d.len()] = b';';
    core::str::from_utf8(&buf[..3 + d.len()]).unwrap_or("?")
}

// ---------------------------------------------------------- decoder state

#[derive(Clone, Debug)]
enum DecState {
    Table,
    Utf8,
    Utf7(utf::Utf7Dec),
    Utf16 {
        big_endian: bool,
    },
    Utf32 {
        big_endian: bool,
    },
    Ascii,
    #[cfg(feature = "cjk")]
    Gb18030,
    #[cfg(feature = "cjk")]
    Jp(iso2022::JpDec),
    #[cfg(feature = "cjk")]
    Kr(iso2022::KrDec),
    #[cfg(feature = "cjk")]
    Cn(iso2022::CnDec),
    #[cfg(feature = "cjk")]
    Hz(iso2022::HzDec),
    #[cfg(feature = "iscii")]
    Iscii(iscii::IsciiDec),
    /// A kind whose feature is disabled (never in the registry).
    #[allow(dead_code)]
    Unsupported,
}

impl DecState {
    #[cfg_attr(not(feature = "cjk"), allow(unused_variables))]
    fn new(page: &'static PageDef, options: Options) -> Self {
        match page.kind {
            Kind::Table => DecState::Table,
            Kind::Utf8 => DecState::Utf8,
            Kind::Utf7 => DecState::Utf7(utf::Utf7Dec::default()),
            Kind::Utf16 { big_endian } => DecState::Utf16 { big_endian },
            Kind::Utf32 { big_endian } => DecState::Utf32 { big_endian },
            Kind::Ascii => DecState::Ascii,
            #[cfg(feature = "cjk")]
            Kind::Gb18030 => DecState::Gb18030,
            #[cfg(feature = "cjk")]
            Kind::Iso2022Jp(v) => DecState::Jp(iso2022::JpDec::new(v, options.accept_unterminated)),
            #[cfg(feature = "cjk")]
            Kind::Iso2022Kr => DecState::Kr(iso2022::KrDec::default()),
            #[cfg(feature = "cjk")]
            Kind::Iso2022Cn => DecState::Cn(iso2022::CnDec::default()),
            #[cfg(feature = "cjk")]
            Kind::Hz => DecState::Hz(iso2022::HzDec::default()),
            #[cfg(feature = "iscii")]
            Kind::Iscii(script) => DecState::Iscii(iscii::IsciiDec::new(script)),
            #[allow(unreachable_patterns)]
            _ => DecState::Unsupported,
        }
    }

    /// Decodes a prefix of `bytes`, returning its length. With `last`
    /// everything is consumed; otherwise decoding stops before a sequence
    /// that may continue in the next chunk (always fewer than 4 bytes).
    fn step(
        &mut self,
        page: &'static PageDef,
        bytes: &[u8],
        last: bool,
        sink: &mut DecodeSink<'_>,
    ) -> Result<usize, Error> {
        match self {
            DecState::Table => single::decode(page, bytes, last, sink),
            DecState::Utf8 => utf::utf8_decode(bytes, last, sink),
            DecState::Utf7(s) => s.decode(bytes, last, sink),
            DecState::Utf16 { big_endian } => utf::utf16_decode(bytes, *big_endian, last, sink),
            DecState::Utf32 { big_endian } => utf::utf32_decode(bytes, *big_endian, last, sink),
            DecState::Ascii => utf::ascii_decode(bytes, sink),
            #[cfg(feature = "cjk")]
            DecState::Gb18030 => gb18030::decode(page, bytes, last, sink),
            #[cfg(feature = "cjk")]
            DecState::Jp(s) => s.decode(bytes, last, sink),
            #[cfg(feature = "cjk")]
            DecState::Kr(s) => s.decode(bytes, last, sink),
            #[cfg(feature = "cjk")]
            DecState::Cn(s) => s.decode(bytes, last, sink),
            #[cfg(feature = "cjk")]
            DecState::Hz(s) => s.decode(bytes, last, sink),
            #[cfg(feature = "iscii")]
            DecState::Iscii(s) => s.decode(bytes, last, sink),
            DecState::Unsupported => Err(Error::UnknownCodePage(u32::from(page.number))),
        }
    }
}

// ---------------------------------------------------------------- Decoder

/// An incremental decoder: bytes in a code page, in chunks, to text.
///
/// Chunks may split multi-byte sequences, escape sequences and shift
/// states anywhere; the result (text, errors and their positions) is the
/// same as decoding the whole input at once with [`CodePage::decode`]. The
/// decoder keeps at most 4 bytes of input between calls.
///
/// With [`OnError::Fail`] the first error ends the conversion: the call
/// returns it and restores `output`'s length and contents to what they
/// were before the call (text of earlier calls stays; the capacity may
/// have grown, but only for text validated before the error), and every
/// later call returns it again until
/// [`Decoder::reset`]. After a call with `last` set has succeeded, the
/// decoder starts over for a new stream.
///
/// ```
/// use utilify_codepages::{CodePage, Options};
///
/// let utf8 = CodePage::new(65001).unwrap();
/// let mut decoder = utf8.decoder(Options::STRICT);
/// let mut text = String::new();
/// decoder.decode_to_string(b"caf\xC3", &mut text, false)?;
/// decoder.decode_to_string(b"\xA9 ok", &mut text, true)?;
/// assert_eq!(text, "café ok");
/// # Ok::<(), utilify_codepages::Error>(())
/// ```
#[derive(Clone)]
pub struct Decoder {
    initial: &'static PageDef,
    page: &'static PageDef,
    options: Options,
    state: DecState,
    pending: [u8; PENDING],
    pending_len: usize,
    position: usize,
    bom_pending: bool,
    bom: Option<Bom>,
    failed: Option<Error>,
}

impl Decoder {
    pub(crate) fn new(page: &'static PageDef, options: Options) -> Self {
        Decoder {
            initial: page,
            page,
            options,
            state: DecState::new(page, options),
            pending: [0; PENDING],
            pending_len: 0,
            position: 0,
            bom_pending: !bom_candidates(page, options.bom).is_empty(),
            bom: None,
            failed: None,
        }
    }

    /// Decodes `input`, appending the text to `output`. Set `last` on the
    /// final chunk (it may be empty): the decoder then rejects any
    /// incomplete sequence at the end.
    ///
    /// # Errors
    ///
    /// With [`OnError::Fail`], [`Error::Undecodable`] for the first
    /// rejected sequence, with its stream position. `output`'s length and
    /// contents are then restored; its capacity may have grown, but only
    /// for text validated before the error (bounded by the input processed
    /// up to it): decoding goes in 16 KiB steps through a local buffer.
    pub fn decode_to_string(
        &mut self,
        input: &[u8],
        output: &mut String,
        last: bool,
    ) -> Result<(), Error> {
        // Decode in bounded steps into a local buffer and extend `output`
        // only with validated text, so that a failing call neither changes
        // `output` nor grows it ahead of real output.
        let start = output.len();
        let mut stage = String::new();
        let mut rest = input;
        loop {
            let n = rest.len().min(RESERVE);
            let (chunk, tail) = rest.split_at(n);
            let r = self.decode_partial(chunk, &mut stage, last && tail.is_empty());
            if let Err(e) = r {
                output.truncate(start);
                return Err(e);
            }
            output.push_str(&stage);
            stage.clear();
            rest = tail;
            if rest.is_empty() {
                return Ok(());
            }
        }
    }

    /// As `decode_to_string`, but on error `output` keeps the text decoded
    /// before it (for the adapters, which deliver that text first).
    pub(crate) fn decode_partial(
        &mut self,
        input: &[u8],
        output: &mut String,
        last: bool,
    ) -> Result<(), Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        output.reserve(input.len().min(RESERVE));
        match self.run(input, output, last) {
            Ok(()) => {
                if last {
                    self.restart();
                }
                Ok(())
            }
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    fn sink<'a>(&self, out: &'a mut String) -> DecodeSink<'a> {
        DecodeSink {
            out,
            code_page: self.page.number,
            on_error: self.options.on_error,
            base: self.position,
        }
    }

    fn run(&mut self, mut input: &[u8], out: &mut String, last: bool) -> Result<(), Error> {
        if self.bom_pending {
            while self.pending_len < 4 && !input.is_empty() {
                self.pending[self.pending_len] = input[0];
                self.pending_len += 1;
                input = &input[1..];
            }
            let avail = &self.pending[..self.pending_len];
            let candidates = bom_candidates(self.initial, self.options.bom);
            match check_bom(avail, last && input.is_empty(), candidates) {
                BomCheck::NeedMore => return Ok(()),
                BomCheck::Found(bom) => {
                    let n = bom.as_bytes().len();
                    self.pending.copy_within(n..self.pending_len, 0);
                    self.pending_len -= n;
                    self.position = self.position.saturating_add(n);
                    self.bom = Some(bom);
                    if self.options.bom == BomHandling::Sniff {
                        if let Some(p) = sniffed_page(bom) {
                            self.page = p;
                            self.state = DecState::new(p, self.options);
                        }
                    }
                }
                BomCheck::None => {}
            }
            self.bom_pending = false;
        }
        if self.pending_len > 0 {
            let p = self.pending_len;
            let take = input.len().min(WINDOW - p);
            let mut win = [0u8; WINDOW];
            win[..p].copy_from_slice(&self.pending[..p]);
            win[p..p + take].copy_from_slice(&input[..take]);
            let all = take == input.len();
            let mut n = {
                let mut sink = self.sink(out);
                self.state
                    .step(self.page, &win[..p + take], last && all, &mut sink)?
            };
            if n < p && !all {
                // Cannot happen (every decision needs at most 4 bytes);
                // force progress rather than lose input.
                debug_assert!(false, "decoder made no progress in its window");
                let mut sink = self.sink(out);
                n = self
                    .state
                    .step(self.page, &win[..p + take], true, &mut sink)?;
            }
            self.position = self.position.saturating_add(n);
            if n < p {
                let rest = &win[n..p + take];
                self.pending[..rest.len()].copy_from_slice(rest);
                self.pending_len = rest.len();
                return Ok(());
            }
            self.pending_len = 0;
            input = &input[n - p..];
        }
        let n = {
            let mut sink = self.sink(out);
            self.state.step(self.page, input, last, &mut sink)?
        };
        self.position = self.position.saturating_add(n);
        let mut rest = &input[n.min(input.len())..];
        if rest.len() > PENDING {
            debug_assert!(false, "decoder left too many bytes");
            let mut sink = self.sink(out);
            let m = self.state.step(self.page, rest, true, &mut sink)?;
            self.position = self.position.saturating_add(m);
            rest = &[];
        }
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_len = rest.len();
        Ok(())
    }

    fn restart(&mut self) {
        *self = Decoder::new(self.initial, self.options);
    }

    /// Back to the initial state for a new stream, clearing any error.
    pub fn reset(&mut self) {
        self.restart();
    }

    /// The code page being decoded: the decoder's own, or the one a BOM
    /// selected with [`BomHandling::Sniff`].
    #[must_use]
    pub fn code_page(&self) -> CodePage {
        CodePage(self.page)
    }

    /// Number of input bytes consumed so far (the stream offset of the next
    /// byte to decode, not counting bytes held back for the next chunk).
    #[must_use]
    pub fn position(&self) -> usize {
        self.position
    }

    /// The byte order mark found at the start of the stream, if the
    /// options remove or sniff BOMs and there was one.
    #[must_use]
    pub fn bom(&self) -> Option<Bom> {
        self.bom
    }
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("code_page", &self.page.number)
            .field("options", &self.options)
            .field("position", &self.position)
            .field("pending", &&self.pending[..self.pending_len])
            .field("state", &self.state)
            .field("failed", &self.failed)
            .finish()
    }
}

// ------------------------------------------------------------------- BOMs

enum BomCheck {
    NeedMore,
    Found(Bom),
    None,
}

fn bom_candidates(page: &PageDef, handling: BomHandling) -> &'static [Bom] {
    match handling {
        BomHandling::Keep => &[],
        BomHandling::Sniff => &[Bom::Utf8, Bom::Utf16Be, Bom::Utf16Le],
        BomHandling::Remove => match page.kind {
            Kind::Utf8 => &[Bom::Utf8],
            Kind::Utf16 { big_endian: false } => &[Bom::Utf16Le],
            Kind::Utf16 { big_endian: true } => &[Bom::Utf16Be],
            Kind::Utf32 { big_endian: false } => &[Bom::Utf32Le],
            Kind::Utf32 { big_endian: true } => &[Bom::Utf32Be],
            _ => &[],
        },
    }
}

fn check_bom(avail: &[u8], last: bool, candidates: &[Bom]) -> BomCheck {
    let mut more = false;
    for &bom in candidates {
        let b = bom.as_bytes();
        if avail.starts_with(b) {
            return BomCheck::Found(bom);
        }
        if avail.len() < b.len() && b.starts_with(avail) {
            more = true;
        }
    }
    if more && !last {
        BomCheck::NeedMore
    } else {
        BomCheck::None
    }
}

fn sniffed_page(bom: Bom) -> Option<&'static PageDef> {
    let n = match bom {
        Bom::Utf8 => 65001,
        Bom::Utf16Le => 1200,
        Bom::Utf16Be => 1201,
        _ => return None,
    };
    crate::page::find(n)
}

/// The BOM handling of a whole input: the page to decode with and the
/// number of BOM bytes to skip.
fn whole_input_bom(
    page: &'static PageDef,
    bytes: &[u8],
    handling: BomHandling,
) -> (&'static PageDef, usize) {
    let candidates = bom_candidates(page, handling);
    let avail = &bytes[..bytes.len().min(4)];
    match check_bom(avail, true, candidates) {
        BomCheck::Found(bom) => {
            let p = if handling == BomHandling::Sniff {
                sniffed_page(bom).unwrap_or(page)
            } else {
                page
            };
            (p, bom.as_bytes().len())
        }
        _ => (page, 0),
    }
}

// ---------------------------------------------------------- encoder state

#[derive(Clone, Debug)]
enum EncState {
    Table,
    Utf8,
    Utf7(utf::Utf7Enc),
    Utf16 {
        big_endian: bool,
    },
    Utf32 {
        big_endian: bool,
    },
    Ascii,
    #[cfg(feature = "cjk")]
    Gb18030,
    #[cfg(feature = "cjk")]
    Jp(iso2022::JpEnc),
    #[cfg(feature = "cjk")]
    Kr(iso2022::KrEnc),
    #[cfg(feature = "cjk")]
    Cn(iso2022::CnEnc),
    #[cfg(feature = "cjk")]
    Hz(iso2022::HzEnc),
    #[cfg(feature = "iscii")]
    Iscii(iscii::IsciiEnc),
    #[allow(dead_code)]
    Unsupported,
}

impl EncState {
    /// Writes held-back characters, keeping the shift state.
    fn flush(&mut self, sink: &mut EncodeSink<'_>) -> Result<(), Error> {
        match self {
            EncState::Utf7(s) => {
                s.flush(sink.out);
                Ok(())
            }
            #[cfg(feature = "cjk")]
            EncState::Kr(s) => {
                s.flush(sink.out);
                Ok(())
            }
            #[cfg(feature = "iscii")]
            EncState::Iscii(s) => s.flush_pending(sink),
            _ => Ok(()),
        }
    }

    fn new(page: &'static PageDef) -> Self {
        match page.kind {
            Kind::Table => EncState::Table,
            Kind::Utf8 => EncState::Utf8,
            Kind::Utf7 => EncState::Utf7(utf::Utf7Enc::default()),
            Kind::Utf16 { big_endian } => EncState::Utf16 { big_endian },
            Kind::Utf32 { big_endian } => EncState::Utf32 { big_endian },
            Kind::Ascii => EncState::Ascii,
            #[cfg(feature = "cjk")]
            Kind::Gb18030 => EncState::Gb18030,
            #[cfg(feature = "cjk")]
            Kind::Iso2022Jp(v) => EncState::Jp(iso2022::JpEnc::new(v)),
            #[cfg(feature = "cjk")]
            Kind::Iso2022Kr => EncState::Kr(iso2022::KrEnc::default()),
            #[cfg(feature = "cjk")]
            Kind::Iso2022Cn => EncState::Cn(iso2022::CnEnc::default()),
            #[cfg(feature = "cjk")]
            Kind::Hz => EncState::Hz(iso2022::HzEnc::default()),
            #[cfg(feature = "iscii")]
            Kind::Iscii(script) => EncState::Iscii(iscii::IsciiEnc::new(script)),
            #[allow(unreachable_patterns)]
            _ => EncState::Unsupported,
        }
    }

    fn step(
        &mut self,
        page: &'static PageDef,
        text: &str,
        last: bool,
        sink: &mut EncodeSink<'_>,
    ) -> Result<(), Error> {
        match self {
            EncState::Table => single::encode(page, text, sink),
            EncState::Utf8 => {
                sink.out.extend_from_slice(text.as_bytes());
                Ok(())
            }
            EncState::Utf7(s) => {
                s.encode(text, last, sink.out);
                Ok(())
            }
            EncState::Utf16 { big_endian } => {
                utf::utf16_encode(text, *big_endian, sink.out);
                Ok(())
            }
            EncState::Utf32 { big_endian } => {
                utf::utf32_encode(text, *big_endian, sink.out);
                Ok(())
            }
            EncState::Ascii => utf::ascii_encode(text, sink),
            #[cfg(feature = "cjk")]
            EncState::Gb18030 => gb18030::encode(page, text, sink),
            #[cfg(feature = "cjk")]
            EncState::Jp(s) => s.encode(text, last, sink),
            #[cfg(feature = "cjk")]
            EncState::Kr(s) => s.encode(text, last, sink),
            #[cfg(feature = "cjk")]
            EncState::Cn(s) => s.encode(text, last, sink),
            #[cfg(feature = "cjk")]
            EncState::Hz(s) => s.encode(text, last, sink),
            #[cfg(feature = "iscii")]
            EncState::Iscii(s) => s.encode(text, last, sink),
            EncState::Unsupported => Err(Error::UnknownCodePage(u32::from(page.number))),
        }
    }
}

// ---------------------------------------------------------------- Encoder

/// An incremental encoder: text, in chunks, to bytes in a code page.
///
/// The result is the same as encoding the whole text at once with
/// [`CodePage::encode`]. Stateful pages (ISO-2022, HZ, UTF-7, ISCII) keep
/// their shift state between chunks and return to their initial state on
/// the final chunk (`last`), which may be empty.
///
/// With [`OnError::Fail`] the first error ends the conversion: the call
/// returns it and restores `output`'s length and contents to what they
/// were before the call (the capacity may have grown, but only for bytes
/// validated before the error), and every later call returns it again
/// until [`Encoder::reset`]. After a call with
/// `last` set has succeeded, the encoder starts over.
///
/// ```
/// use utilify_codepages::{CodePage, Options};
///
/// let utf7 = CodePage::new(65000).unwrap();
/// let mut encoder = utf7.encoder(Options::STRICT);
/// let mut bytes = Vec::new();
/// encoder.encode_to_vec("Hi Mom -", &mut bytes, false)?;
/// encoder.encode_to_vec("☺-!", &mut bytes, true)?;
/// assert_eq!(bytes, b"Hi Mom -+Jjo--!");
/// # Ok::<(), utilify_codepages::Error>(())
/// ```
#[derive(Clone)]
pub struct Encoder {
    page: &'static PageDef,
    options: Options,
    state: EncState,
    position: usize,
    failed: Option<Error>,
}

impl Encoder {
    pub(crate) fn new(page: &'static PageDef, options: Options) -> Self {
        Encoder {
            page,
            options,
            state: EncState::new(page),
            position: 0,
            failed: None,
        }
    }

    /// Encodes `input`, appending the bytes to `output`. Set `last` on the
    /// final chunk (it may be empty) to end any shift state.
    ///
    /// # Errors
    ///
    /// With [`OnError::Fail`], [`Error::Unencodable`] for the first
    /// unencodable character, with its stream position;
    /// [`Error::UnencodableReplacement`] when the replacement itself cannot
    /// be encoded. `output`'s length and contents are then restored; its
    /// capacity may have grown, but only for bytes validated before the
    /// error (bounded by the input processed up to it).
    pub fn encode_to_vec(
        &mut self,
        input: &str,
        output: &mut Vec<u8>,
        last: bool,
    ) -> Result<(), Error> {
        // As `Decoder::decode_to_string`: bounded steps through a local
        // buffer; `output` only grows with validated bytes.
        let start = output.len();
        let mut stage = Vec::new();
        let mut rest = input;
        loop {
            let mut n = rest.len().min(RESERVE);
            while !rest.is_char_boundary(n) {
                n += 1;
            }
            let (chunk, tail) = rest.split_at(n);
            let r = self.encode_partial(chunk, &mut stage, last && tail.is_empty());
            if let Err(e) = r {
                output.truncate(start);
                return Err(e);
            }
            output.extend_from_slice(&stage);
            stage.clear();
            rest = tail;
            if rest.is_empty() {
                return Ok(());
            }
        }
    }

    /// Writes the characters the encoder still holds (UTF-7 closes its
    /// base64 sequence; ISCII writes its held-back character, which will
    /// then not join with a later one into a two-character code;
    /// ISO-2022-KR writes the held-back line, designating at its start)
    /// without ending the stream: the shift state is kept. After `flush`
    /// the output so far decodes to all the text so far.
    ///
    /// # Errors
    ///
    /// As [`Encoder::encode_to_vec`] (a held-back character may be
    /// unencodable); `output` is then unchanged (length, contents and
    /// capacity).
    pub fn flush(&mut self, output: &mut Vec<u8>) -> Result<(), Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let mut stage = Vec::new();
        let mut sink = EncodeSink {
            out: &mut stage,
            code_page: self.page.number,
            on_error: self.options.on_error,
            base: self.position,
        };
        match self.state.flush(&mut sink) {
            Ok(()) => {
                output.extend_from_slice(&stage);
                Ok(())
            }
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    /// As `encode_to_vec`, but on error `output` keeps the bytes encoded
    /// before it.
    pub(crate) fn encode_partial(
        &mut self,
        input: &str,
        output: &mut Vec<u8>,
        last: bool,
    ) -> Result<(), Error> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        output.reserve(input.len().min(RESERVE));
        let mut sink = EncodeSink {
            out: output,
            code_page: self.page.number,
            on_error: self.options.on_error,
            base: self.position,
        };
        match self.state.step(self.page, input, last, &mut sink) {
            Ok(()) => {
                self.position = self.position.saturating_add(input.len());
                if last {
                    self.reset();
                }
                Ok(())
            }
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    /// Back to the initial state for a new stream, clearing any error.
    pub fn reset(&mut self) {
        *self = Encoder::new(self.page, self.options);
    }

    /// The code page being encoded.
    #[must_use]
    pub fn code_page(&self) -> CodePage {
        CodePage(self.page)
    }

    /// Number of text bytes consumed so far.
    #[must_use]
    pub fn position(&self) -> usize {
        self.position
    }
}

impl fmt::Debug for Encoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("code_page", &self.page.number)
            .field("options", &self.options)
            .field("position", &self.position)
            .field("state", &self.state)
            .field("failed", &self.failed)
            .finish()
    }
}

// --------------------------------------------------------------- one-shot

/// Bit n of `.0`: byte n (< 0x80) decodes to U+00n in the initial state
/// and changes no state. Bit n of `.1`: U+00n encodes to the byte n alone
/// and changes no state.
fn ascii_masks(page: &'static PageDef) -> (u128, u128) {
    *page.cache.ascii.get_or_init(|| {
        let all = u128::MAX;
        let without = |bytes: &[u8]| bytes.iter().fold(all, |m, &b| m & !(1u128 << b));
        match page.kind {
            Kind::Table => {
                let (Some(t), Some(e)) = (spec_table(page), encoder(page)) else {
                    return (0, 0);
                };
                let mut d = 0u128;
                let mut n = 0u128;
                for b in 0u8..0x80 {
                    if t.single[usize::from(b)] == u16::from(b) {
                        d |= 1 << b;
                    }
                    if e.get(char::from(b)) == Some(Code::One(b)) {
                        n |= 1 << b;
                    }
                }
                (d, n)
            }
            Kind::Utf8 | Kind::Ascii | Kind::Gb18030 | Kind::Iscii(_) => (all, all),
            Kind::Utf7 => {
                let mut m = 0u128;
                for b in 0u8..0x80 {
                    if b != b'+' && utf::is_direct(char::from(b)) {
                        m |= 1 << b;
                    }
                }
                (m, m)
            }
            Kind::Iso2022Jp(_) | Kind::Iso2022Cn => {
                let m = without(&[0x0E, 0x0F, 0x1B]);
                (m, m)
            }
            // The encoder may hold back a long line and designate before
            // it, so its output is never borrowed.
            Kind::Iso2022Kr => (without(&[0x0E, 0x0F, 0x1B]), 0),
            Kind::Hz => {
                let m = without(b"~");
                (m, m)
            }
            Kind::Utf16 { .. } | Kind::Utf32 { .. } => (0, 0),
        }
    })
}

fn all_in(mask: u128, bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b < 0x80 && mask & (1 << b) != 0)
}

pub(crate) fn decode<'a>(
    page: &'static PageDef,
    bytes: &'a [u8],
    options: &Options,
) -> Result<Cow<'a, str>, Error> {
    let (p, skip) = whole_input_bom(page, bytes, options.bom);
    let body = &bytes[skip..];
    if p.kind == Kind::Utf8 || all_in(ascii_masks(p).0, body) {
        if let Ok(s) = core::str::from_utf8(body) {
            return Ok(Cow::Borrowed(s));
        }
    }
    let mut out = String::new();
    Decoder::new(page, *options).decode_to_string(bytes, &mut out, true)?;
    Ok(Cow::Owned(out))
}

pub(crate) fn decode_into(
    page: &'static PageDef,
    bytes: &[u8],
    out: &mut String,
    options: &Options,
) -> Result<(), Error> {
    Decoder::new(page, *options).decode_to_string(bytes, out, true)
}

pub(crate) fn encode<'a>(
    page: &'static PageDef,
    text: &'a str,
    options: &Options,
) -> Result<Cow<'a, [u8]>, Error> {
    if page.kind == Kind::Utf8 || all_in(ascii_masks(page).1, text.as_bytes()) {
        return Ok(Cow::Borrowed(text.as_bytes()));
    }
    let mut out = Vec::new();
    Encoder::new(page, *options).encode_to_vec(text, &mut out, true)?;
    Ok(Cow::Owned(out))
}

pub(crate) fn encode_into(
    page: &'static PageDef,
    text: &str,
    out: &mut Vec<u8>,
    options: &Options,
) -> Result<(), Error> {
    Encoder::new(page, *options).encode_to_vec(text, out, true)
}
