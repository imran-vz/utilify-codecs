//! The encoder: BER (definite or indefinite lengths), CER and DER.

use alloc::vec::Vec;

use crate::check::{self, CER_FRAGMENT};
use crate::element::Element;
use crate::error::{Error, ErrorKind, Result};
use crate::header::Length;
use crate::options::{DEFAULT_MAX_DEPTH, DEFAULT_MAX_ELEMENT_LEN, DecodeOptions, Rules};
use crate::reader::Reader;
use crate::tag::{Class, Tag, universal};
use crate::types::bitstring::BitString;
use crate::types::integer::Integer;
use crate::types::oid::Oid;
use crate::types::real::Real;
use crate::types::strings::{CharString, StringType, TextChunks};
use crate::types::time::{Time, TimeFields, TimeKind};

/// Encoder options. Start from a preset ([`EncodeOptions::der`],
/// [`EncodeOptions::cer`], [`EncodeOptions::ber`]) and adjust with the
/// `const` builder methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// The rules to produce.
    pub rules: Rules,
    /// Under [`Rules::Ber`], write constructed elements with the indefinite
    /// length form (8.1.3.6), so they stream without buffering. CER always
    /// uses it (9.1) and DER never (10.1).
    pub indefinite_length: bool,
    /// Maximum nesting depth of constructed elements (default
    /// [`DEFAULT_MAX_DEPTH`]).
    pub max_depth: usize,
    /// The most bytes the encoder holds at once (default
    /// [`DEFAULT_MAX_ELEMENT_LEN`], 16 MiB). An element whose length must be
    /// known before it is written (any constructed element under DER and
    /// definite-length BER, a sorted SET under CER) is buffered until it
    /// ends; exceeding the limit is
    /// [`ErrorKind::LengthLimit`](crate::ErrorKind::LengthLimit) and the call
    /// has no effect. Primitive values, and CER / indefinite-BER structure
    /// outside such elements, stream straight to the output.
    pub max_buffered_len: usize,
    /// Under CER and DER, write non-empty TeletexString, VideotexString,
    /// GraphicString, GeneralString and ObjectDescriptor values, whose
    /// contents are not validated (off by default, like
    /// [`DecodeOptions::allow_unvalidated_strings`], so that the decoder
    /// with the same setting accepts everything the encoder writes).
    pub allow_unvalidated_strings: bool,
}

impl EncodeOptions {
    /// DER.
    pub const DER: EncodeOptions = EncodeOptions::with_rules(Rules::Der);
    /// CER.
    pub const CER: EncodeOptions = EncodeOptions::with_rules(Rules::Cer);
    /// BER with definite lengths.
    pub const BER: EncodeOptions = EncodeOptions::with_rules(Rules::Ber);

    /// The given rules, definite lengths for BER, the default limits.
    #[must_use]
    pub const fn with_rules(rules: Rules) -> EncodeOptions {
        EncodeOptions {
            rules,
            indefinite_length: false,
            max_depth: DEFAULT_MAX_DEPTH,
            max_buffered_len: DEFAULT_MAX_ELEMENT_LEN,
            allow_unvalidated_strings: false,
        }
    }

    /// Same as [`EncodeOptions::DER`].
    #[must_use]
    pub const fn der() -> EncodeOptions {
        EncodeOptions::DER
    }

    /// Same as [`EncodeOptions::CER`].
    #[must_use]
    pub const fn cer() -> EncodeOptions {
        EncodeOptions::CER
    }

    /// Same as [`EncodeOptions::BER`].
    #[must_use]
    pub const fn ber() -> EncodeOptions {
        EncodeOptions::BER
    }

    /// Set the rules.
    #[must_use]
    pub const fn rules(mut self, rules: Rules) -> EncodeOptions {
        self.rules = rules;
        self
    }

    /// Use the indefinite length form under BER.
    #[must_use]
    pub const fn indefinite_length(mut self, on: bool) -> EncodeOptions {
        self.indefinite_length = on;
        self
    }

    /// Set the depth limit.
    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> EncodeOptions {
        self.max_depth = depth;
        self
    }

    /// Set the buffering limit (see
    /// [`max_buffered_len`](EncodeOptions#structfield.max_buffered_len)).
    #[must_use]
    pub const fn max_buffered_len(mut self, len: usize) -> EncodeOptions {
        self.max_buffered_len = len;
        self
    }

    /// Write the ISO 2022 string types under CER and DER (see
    /// [`allow_unvalidated_strings`](EncodeOptions#structfield.allow_unvalidated_strings)).
    #[must_use]
    pub const fn allow_unvalidated_strings(mut self, on: bool) -> EncodeOptions {
        self.allow_unvalidated_strings = on;
        self
    }

    fn indefinite(&self) -> bool {
        match self.rules {
            Rules::Cer => true,
            Rules::Der => false,
            Rules::Ber => self.indefinite_length,
        }
    }

    fn decode_options(&self) -> DecodeOptions {
        DecodeOptions::with_rules(self.rules)
            .allow_unvalidated_strings(self.allow_unvalidated_strings)
    }
}

impl Default for EncodeOptions {
    fn default() -> EncodeOptions {
        EncodeOptions::DER
    }
}

/// Where an [`Encoder`] writes finished bytes.
///
/// The contract is that of [`std::io::Write::write`]: `write` accepts a
/// prefix of `bytes` and returns its length, at least one for non-empty
/// input; an `Err` means none of this call's bytes were accepted. The
/// encoder retries only the bytes not yet accepted.
///
/// Implemented for `Vec<u8>`, `&mut O`, [`IoOutput`](crate::IoOutput)
/// (`std`) and `bytes::BytesMut` (`bytes`).
pub trait Output {
    /// Accept a non-empty prefix of `bytes` and return its length.
    fn write(&mut self, bytes: &[u8]) -> Result<usize>;
}

impl Output for Vec<u8> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

impl<O: Output + ?Sized> Output for &mut O {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        (**self).write(bytes)
    }
}

#[cfg(feature = "bytes")]
impl Output for bytes::BytesMut {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        bytes::BufMut::put_slice(self, bytes);
        Ok(bytes.len())
    }
}

/// Largest slice handed to the output in one call.
const WRITE_CHUNK: usize = 64 * 1024;

/// Characters per transcoded chunk of BMP / Universal text.
const TEXT_CHUNK_CHARS: usize = 1024;

/// One piece of an element.
enum Piece<'a> {
    Small([u8; 20], usize),
    Data(&'a [u8]),
    Owned(Vec<u8>),
}

impl Piece<'_> {
    fn header(tag: Tag, length: Length) -> Piece<'static> {
        let mut b = [0u8; 20];
        let t = tag.to_bytes();
        let l = length.to_bytes();
        b[..t.len()].copy_from_slice(&t);
        b[t.len()..t.len() + l.len()].copy_from_slice(&l);
        Piece::Small(b, t.len() + l.len())
    }

    fn small(bytes: &[u8]) -> Piece<'static> {
        let mut b = [0u8; 20];
        b[..bytes.len()].copy_from_slice(bytes);
        Piece::Small(b, bytes.len())
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Piece::Small(b, n) => &b[..*n],
            Piece::Data(d) => d,
            Piece::Owned(v) => v,
        }
    }
}

/// Length of the header for `tag` and `length`.
fn header_len(tag: Tag, length: Length) -> usize {
    tag.encoded_len() + length.to_bytes().len()
}

/// The contents of a primitive value, in the form the caller gave them.
#[derive(Clone, Copy)]
enum Contents<'a> {
    /// Contents octets.
    Bytes(&'a [u8]),
    /// BIT STRING: the unused-bits count and the bits.
    Bits(u8, &'a [u8]),
    /// BMPString / UniversalString text, transcoded while it is written.
    Text(usize, &'a str),
}

impl Contents<'_> {
    fn len(&self) -> usize {
        match self {
            Contents::Bytes(b) => b.len(),
            Contents::Bits(_, b) => b.len() + 1,
            Contents::Text(w, t) => w * t.chars().count(),
        }
    }
}

/// How the components of a constructed element are ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    /// As written.
    None,
    /// SET: by tag (X.690 9.3, 10.3).
    Tag,
    /// SET OF: by encoding (11.6).
    Encoding,
}

#[derive(Clone, Debug)]
struct Frame {
    /// Index in `buf` of the identifier octets and of the first contents
    /// octet; `None` once those bytes have been written out (only frames
    /// that do not buffer are written before they end).
    start: Option<usize>,
    body: Option<usize>,
    definite: bool,
    sort: Sort,
    /// Ranges in `buf` of the components (sorting frames, which buffer).
    children: Vec<(usize, usize)>,
    /// Completed direct components.
    count: usize,
    /// An EXPLICIT tag: exactly one component (8.14.3).
    explicit: bool,
}

impl Frame {
    fn buffers(&self) -> bool {
        self.definite || self.sort != Sort::None
    }
}

/// Encoder state saved before a group of operations (see
/// [`Encoder::rollback`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Checkpoint {
    depth: usize,
    len: usize,
    flushes: u64,
    written: u64,
    parent: Option<(usize, usize)>,
    implicit: Option<Tag>,
}

/// A streamed write the output interrupted, whose remainder was too large
/// to keep: the same call must be repeated to finish it.
#[derive(Clone, Copy, Debug)]
struct Resume {
    total: usize,
    done: usize,
    /// FNV-1a hash of the `done` bytes already written.
    hash: u64,
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Writes ASN.1 encodings under BER, CER or DER.
///
/// Typed methods write one element each; [`sequence`](Encoder::sequence),
/// [`set`](Encoder::set), [`set_of`](Encoder::set_of),
/// [`explicit`](Encoder::explicit) and [`constructed`](Encoder::constructed)
/// take a closure that writes the components (or use
/// [`begin`](Encoder::begin) and [`end`](Encoder::end)).
/// [`implicit`](Encoder::implicit) replaces the tag of the next element.
///
/// The rules decide the form: DER writes definite lengths in the fewest
/// octets and primitive strings; CER writes constructed elements with the
/// indefinite form and splits strings longer than 1000 octets into
/// 1000-octet fragments (9.2); BER writes definite lengths or, with
/// [`EncodeOptions::indefinite_length`], indefinite ones. Under CER and DER
/// [`set`](Encoder::set) sorts its components by tag and
/// [`set_of`](Encoder::set_of) by encoding. Everything is checked against
/// the tag actually written (after [`implicit`](Encoder::implicit)): contents
/// of universal types follow the same rules as the decoder; a SET cannot be
/// opened with the generic [`begin`](Encoder::begin) under CER and DER;
/// constructed strings are written only by the string methods; an IMPLICIT
/// tag of the UNIVERSAL class must be the type's own; tag 0 is reserved;
/// an EXPLICIT tag holds exactly one element. So everything the encoder
/// writes decodes under the same rules and limits (the rules that need the
/// schema — DEFAULT values, named-bit trailing zeros, the CER order of
/// untagged CHOICE components in a SET — remain the caller's
/// responsibility).
///
/// **Output.** Bytes reach the [`Output`] as soon as the rules allow:
/// elements whose length comes first (DER, definite BER) and sorted SETs
/// are buffered until they end, within
/// [`EncodeOptions::max_buffered_len`]; everything else streams, primitive
/// contents straight from the caller's data in chunks of at most 64 KiB.
///
/// **Errors.** A method that returns an error has no effect, with one
/// exception below. An output error never loses or duplicates bytes: what
/// the output has not accepted stays pending (within `max_buffered_len`),
/// and [`flush`](Encoder::flush) / [`close`](Encoder::close) report the
/// error and retry only the unaccepted bytes. The exception: if the output
/// fails part-way through a streamed value and the rest of it does not fit
/// in `max_buffered_len`, the call returns the output's error and must be
/// repeated, until it succeeds, with a value that encodes to identical
/// bytes (it then resumes where the output stopped); until it is, other
/// calls fail. The encoder checks the repeated value's length and a 64-bit
/// FNV-1a hash of the part already written, and poisons itself on a
/// mismatch; this detects mistakes but is not a proof of identity. Call `close` (or `finish`) to
/// learn whether everything was written.
///
/// ```
/// use utilify_asn1::{EncodeOptions, Encoder};
/// // X.690 8.9.3: SEQUENCE { name IA5String "Smith", ok BOOLEAN TRUE }
/// let mut enc = Encoder::new(EncodeOptions::der());
/// enc.sequence(|e| {
///     e.ia5_string("Smith")?;
///     e.boolean(true)
/// })?;
/// assert_eq!(enc.finish()?, b"\x30\x0a\x16\x05Smith\x01\x01\xff");
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Debug)]
pub struct Encoder<O: Output = Vec<u8>> {
    opts: EncodeOptions,
    out: O,
    buf: Vec<u8>,
    stack: Vec<Frame>,
    implicit: Option<Tag>,
    flushes: u64,
    poisoned: bool,
    /// Bytes at the start of `buf` the output has already accepted.
    sent: usize,
    /// The last output error, while bytes are pending because of it.
    io_error: Option<Error>,
    /// A streamed value to be finished by repeating its call.
    resume: Option<Resume>,
    /// Frames below this depth belong to an enclosing closure and cannot
    /// be ended or cancelled from inside it.
    floor: usize,
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    written: u64,
}

impl Encoder<Vec<u8>> {
    /// An encoder that collects the output in a `Vec<u8>`.
    #[must_use]
    pub fn new(options: EncodeOptions) -> Encoder<Vec<u8>> {
        Encoder::with_output(Vec::new(), options)
    }
}

fn input_err(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, None, reason)
}

fn depth_err() -> Error {
    Error::new(
        ErrorKind::DepthLimit,
        None,
        "nesting deeper than EncodeOptions::max_depth",
    )
}

fn write_zero() -> Error {
    #[cfg(feature = "std")]
    {
        Error::io(std::io::Error::from(std::io::ErrorKind::WriteZero), None)
    }
    #[cfg(not(feature = "std"))]
    {
        Error::new(ErrorKind::Io, None, "output accepted no bytes")
    }
}

impl<O: Output> Encoder<O> {
    /// An encoder writing to `out`.
    pub fn with_output(out: O, options: EncodeOptions) -> Encoder<O> {
        Encoder {
            opts: options,
            out,
            buf: Vec::new(),
            stack: Vec::new(),
            implicit: None,
            flushes: 0,
            poisoned: false,
            sent: 0,
            io_error: None,
            resume: None,
            floor: 0,
            written: 0,
        }
    }

    /// The options in use.
    #[must_use]
    pub fn options(&self) -> &EncodeOptions {
        &self.opts
    }

    /// The rules in use.
    #[must_use]
    pub fn rules(&self) -> Rules {
        self.opts.rules
    }

    /// The output (finished bytes only; see the type docs). With a
    /// `Vec<u8>` output, `core::mem::take(enc.output_mut())` drains what is
    /// finished, for example to hand it to an async writer.
    pub fn output_mut(&mut self) -> &mut O {
        &mut self.out
    }

    /// Number of constructed elements currently open.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// [`close`](Encoder::close), then return the output.
    pub fn finish(mut self) -> Result<O> {
        self.close()?;
        Ok(self.out)
    }

    /// The output, whatever state the encoder is in (bytes not yet written
    /// are dropped).
    pub fn into_output(self) -> O {
        self.out
    }

    /// Check that every constructed element is closed and write every
    /// pending byte. A data error (an open element, a dangling implicit
    /// tag, an interrupted value not yet repeated) fails again on every
    /// retry; an output error may be retried, and the retry writes only the
    /// bytes not yet accepted.
    pub fn close(&mut self) -> Result<()> {
        self.check_idle()?;
        if !self.stack.is_empty() {
            return Err(input_err("constructed element not ended"));
        }
        if self.implicit.is_some() {
            return Err(input_err("implicit tag set but no element written"));
        }
        self.flush()
    }

    /// Write every byte no open element still needs to change, retrying
    /// bytes left pending by an earlier output error (only the bytes the
    /// output has not accepted). Returns the output's error, if any.
    pub fn flush(&mut self) -> Result<()> {
        self.check_idle()?;
        match self.try_flush() {
            Ok(()) => {
                self.io_error = None;
                Ok(())
            }
            Err(e) => {
                self.io_error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn check_usable(&self) -> Result<()> {
        if self.poisoned {
            return Err(input_err(
                "encoder unusable after an error inside a streamed element",
            ));
        }
        Ok(())
    }

    /// Usable, and no interrupted value waiting to be repeated.
    fn check_idle(&self) -> Result<()> {
        self.check_usable()?;
        if self.resume.is_some() {
            return Err(input_err(
                "a value interrupted by an output error must be written again first",
            ));
        }
        Ok(())
    }

    /// `true` while an element is open whose bytes cannot be written yet.
    fn buffering(&self) -> bool {
        self.stack.iter().any(Frame::buffers)
    }

    /// A length-limit error if `extra` more held bytes are too many (the
    /// pending output error instead, if the output is what is stuck).
    fn room(&self, extra: usize) -> Result<()> {
        if (self.buf.len() - self.sent).saturating_add(extra) > self.opts.max_buffered_len {
            if let Some(e) = &self.io_error {
                return Err(e.clone());
            }
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "an element that must be buffered exceeds EncodeOptions::max_buffered_len",
            ));
        }
        Ok(())
    }

    /// Hand pending bytes to the output, keeping track of what it accepted:
    /// everything when no buffering element is open, otherwise the completed
    /// bytes before the first buffering element.
    fn try_flush(&mut self) -> Result<()> {
        let limit = self
            .stack
            .iter()
            .filter(|f| f.buffers())
            .filter_map(|f| f.start)
            .min()
            .unwrap_or(self.buf.len());
        while self.sent < limit {
            let end = limit.min(self.sent + WRITE_CHUNK);
            let n = self.out.write(&self.buf[self.sent..end])?;
            if n == 0 {
                return Err(write_zero());
            }
            self.flushes += 1;
            self.sent += n.min(end - self.sent);
        }
        if limit == 0 {
            return Ok(());
        }
        // Drop the written prefix and shift the bookkeeping after it.
        self.buf.drain(..limit);
        self.sent = 0;
        let shift = |i: Option<usize>| i.and_then(|i| i.checked_sub(limit));
        for f in &mut self.stack {
            f.start = shift(f.start);
            f.body = shift(f.body);
            for c in &mut f.children {
                c.0 -= limit;
                c.1 -= limit;
            }
        }
        Ok(())
    }

    /// A component of the innermost frame is complete.
    fn count_child(&mut self) {
        self.written += 1;
        if let Some(parent) = self.stack.last_mut() {
            parent.count += 1;
        }
    }

    /// Record a finished element `start..buf.len()` in its parent and
    /// write what can be written (an output error leaves the bytes
    /// pending).
    fn finished(&mut self, start: usize) {
        let end = self.buf.len();
        if let Some(parent) = self.stack.last_mut() {
            if parent.sort != Sort::None {
                parent.children.push((start, end));
            }
        }
        self.count_child();
        if let Err(e) = self.try_flush() {
            self.io_error = Some(e);
        }
    }

    fn hold<'p>(&mut self, pieces: impl Iterator<Item = Piece<'p>>, skip: usize) {
        let mut skip = skip;
        for p in pieces {
            let b = p.bytes();
            if skip >= b.len() {
                skip -= b.len();
                continue;
            }
            self.buf.extend_from_slice(&b[skip..]);
            skip = 0;
        }
    }

    /// Write one element of `total` bytes, given as a re-iterable sequence
    /// of pieces: into the buffer while a buffering element is open,
    /// otherwise straight to the output (see the type docs for errors).
    fn emit<'p, I: Iterator<Item = Piece<'p>>>(
        &mut self,
        total: usize,
        pieces: impl Fn() -> I,
    ) -> Result<()> {
        if let Some(r) = self.resume {
            // The repeated value must encode to the same bytes: checked by
            // length and a hash of the part already written.
            let mut h = FNV_OFFSET;
            let mut left = r.done;
            for p in pieces() {
                if left == 0 {
                    break;
                }
                let b = p.bytes();
                let k = left.min(b.len());
                h = fnv(h, &b[..k]);
                left -= k;
            }
            if r.total != total || h != r.hash {
                self.poisoned = true;
                return Err(input_err(
                    "the call after an interrupted value must repeat a value with the same encoding",
                ));
            }
        } else if self.buffering() {
            self.room(total)?;
            let start = self.buf.len();
            self.hold(pieces(), 0);
            self.finished(start);
            return Ok(());
        } else if let Err(e) = self.try_flush() {
            // The output is stuck: keep the element pending if it fits.
            self.io_error = Some(e);
            self.room(total)?;
            self.hold(pieces(), 0);
            self.count_child();
            return Ok(());
        }
        let start_done = self.resume.map_or(0, |r| r.done);
        let mut done = 0usize;
        for piece in pieces() {
            let b = piece.bytes();
            let mut rest = b;
            if done + rest.len() <= start_done {
                done += rest.len();
                continue;
            }
            if done < start_done {
                rest = &rest[start_done - done..];
                done = start_done;
            }
            while !rest.is_empty() {
                let chunk = &rest[..rest.len().min(WRITE_CHUNK)];
                let r = match self.out.write(chunk) {
                    Ok(0) => Err(write_zero()),
                    other => other,
                };
                match r {
                    Ok(n) => {
                        let n = n.min(rest.len());
                        self.flushes += 1;
                        done += n;
                        rest = &rest[n..];
                    }
                    Err(e) => return self.interrupted(e, total, done, &pieces),
                }
            }
        }
        self.resume = None;
        self.count_child();
        Ok(())
    }

    /// The output failed after `done` of `total` bytes of a streamed value.
    fn interrupted<'p, I: Iterator<Item = Piece<'p>>>(
        &mut self,
        e: Error,
        total: usize,
        done: usize,
        pieces: &impl Fn() -> I,
    ) -> Result<()> {
        self.io_error = Some(e.clone());
        if self.room(total - done).is_ok() {
            // The rest fits: keep it pending; the element is accepted.
            self.hold(pieces(), done);
            self.resume = None;
            self.count_child();
            return Ok(());
        }
        if done == 0 && self.resume.is_none() {
            // Nothing written: the call has no effect.
            return Err(e);
        }
        let mut hash = FNV_OFFSET;
        let mut left = done;
        for p in pieces() {
            if left == 0 {
                break;
            }
            let b = p.bytes();
            let k = left.min(b.len());
            hash = fnv(hash, &b[..k]);
            left -= k;
        }
        self.resume = Some(Resume { total, done, hash });
        Err(e)
    }

    /// Replace the tag of the next element written (IMPLICIT tagging,
    /// X.680 31.2.7): its class and number become `tag`'s, its form stays.
    /// A UNIVERSAL tag here must be the element's own (checked when the
    /// element is written).
    pub fn implicit(&mut self, tag: Tag) -> &mut Encoder<O> {
        self.implicit = Some(tag);
        self
    }

    /// The tag written for an element whose own tag is `own`, after a
    /// pending IMPLICIT tag, checked (X.680 31.2.7; X.690 8.1.5, 8.14).
    fn effective_tag(&self, own: Tag) -> Result<Tag> {
        let tag = match self.implicit {
            Some(t) => {
                if t.class == Class::Universal && !own.is_universal(t.number) {
                    return Err(input_err(
                        "an IMPLICIT UNIVERSAL tag must be the type's own tag",
                    ));
                }
                Tag::new(t.class, own.constructed, t.number)
            }
            None => own,
        };
        if tag.is_universal(universal::END_OF_CONTENTS) {
            return Err(input_err("tag 0 is reserved for end-of-contents (8.1.5)"));
        }
        check::check_form(tag).map_err(|v| Error::new(ErrorKind::InvalidInput, None, v.reason))?;
        Ok(tag)
    }

    /// Open a constructed element with `tag` (forced constructed). Close it
    /// with [`Encoder::end`]. Under CER and DER a universal SET must be
    /// opened with [`begin_set`](Encoder::begin_set) or
    /// [`begin_set_of`](Encoder::begin_set_of); constructed string
    /// encodings are written by the string methods only.
    pub fn begin(&mut self, tag: Tag) -> Result<()> {
        self.begin_frame(tag, Sort::None, false)
    }

    /// Open a SET whose components [`Encoder::end`] sorts by tag under CER
    /// and DER.
    pub fn begin_set(&mut self) -> Result<()> {
        self.begin_frame(Tag::SET, Sort::Tag, false)
    }

    /// Open a SET OF whose components [`Encoder::end`] sorts by encoding
    /// under CER and DER.
    pub fn begin_set_of(&mut self) -> Result<()> {
        self.begin_frame(Tag::SET, Sort::Encoding, false)
    }

    /// Open an EXPLICIT tag (serde).
    #[cfg(feature = "serde")]
    pub(crate) fn begin_explicit(&mut self, tag: Tag) -> Result<()> {
        self.begin_frame(tag, Sort::None, true)
    }

    fn begin_frame(&mut self, tag: Tag, sort: Sort, explicit: bool) -> Result<()> {
        self.check_idle()?;
        if self.stack.len() >= self.opts.max_depth {
            return Err(depth_err());
        }
        let own = tag.with_constructed(true);
        let tag = self.effective_tag(own)?;
        for t in [own, tag] {
            if t.class != Class::Universal {
                continue;
            }
            if check::is_segmentable(t.number) {
                // The string methods split strings into CER fragments; a
                // hand-made constructed string could not be checked
                // (8.23.3, 9.2, 10.2).
                return Err(input_err(
                    "constructed string encodings are written by the string methods",
                ));
            }
            if t.number == universal::SET && sort == Sort::None && self.opts.rules.is_canonical() {
                return Err(input_err(
                    "under CER and DER a SET is written with set / set_of (or begin_set / begin_set_of), which order it (9.3, 10.3, 11.6)",
                ));
            }
        }
        let definite = !self.opts.indefinite();
        self.room(tag.encoded_len() + usize::from(!definite))?;
        let sort = if self.opts.rules.is_canonical() {
            sort
        } else {
            Sort::None
        };
        self.implicit = None;
        let start = self.buf.len();
        self.buf.extend_from_slice(&tag.to_bytes());
        if !definite {
            self.buf.push(0x80);
        }
        let body = self.buf.len();
        self.stack.push(Frame {
            start: Some(start),
            body: Some(body),
            definite,
            sort,
            children: Vec::new(),
            count: 0,
            explicit,
        });
        Ok(())
    }

    /// Close the innermost constructed element. Under the limits: the
    /// length octets (or end-of-contents) it adds must fit in
    /// `max_buffered_len`, else nothing changes.
    pub fn end(&mut self) -> Result<()> {
        self.check_idle()?;
        if self.stack.len() <= self.floor {
            return Err(input_err(
                "end of an element opened outside the current closure",
            ));
        }
        let Some(frame) = self.stack.last() else {
            return Err(input_err("end without begin"));
        };
        if frame.explicit && frame.count != 1 {
            return Err(input_err(
                "an EXPLICIT tag holds exactly one complete encoding (8.14.3)",
            ));
        }
        let (Some(start), Some(body)) = (frame.start, frame.body) else {
            // Written out already: only indefinite frames, which end with
            // end-of-contents.
            if frame.definite || frame.sort != Sort::None {
                self.poisoned = true;
                return Err(input_err("internal state lost"));
            }
            self.room(2)?;
            self.stack.pop();
            let at = self.buf.len();
            self.buf.extend_from_slice(&[0, 0]);
            self.finished(at);
            return Ok(());
        };
        let overhead = if frame.definite {
            Length::Definite(self.buf.len() - body).to_bytes().len()
        } else {
            2
        };
        self.room(overhead)?;
        if frame.sort == Sort::Tag {
            self.check_distinct_tags()?;
        }
        let Some(frame) = self.stack.pop() else {
            return Err(input_err("end without begin"));
        };
        if frame.sort != Sort::None {
            self.sort_children(&frame, body);
        }
        if frame.definite {
            let len = self.buf.len() - body;
            let octets = Length::Definite(len).to_bytes();
            self.buf.splice(body..body, octets.iter().copied());
        } else {
            self.buf.extend_from_slice(&[0, 0]);
        }
        self.finished(start);
        Ok(())
    }

    fn component_tag(&self, r: (usize, usize)) -> Tag {
        crate::header::parse_header(&self.buf[r.0..r.1], 0, Rules::Ber)
            .ok()
            .flatten()
            .map_or(Tag::SEQUENCE, |h| h.tag)
    }

    /// SET components must have distinct tags (X.680 27.3).
    fn check_distinct_tags(&self) -> Result<()> {
        let Some(frame) = self.stack.last() else {
            return Ok(());
        };
        let mut tags: Vec<Tag> = frame
            .children
            .iter()
            .map(|r| self.component_tag(*r))
            .collect();
        tags.sort_by(Tag::canonical_cmp);
        if tags
            .windows(2)
            .any(|w| w[0].canonical_cmp(&w[1]) == core::cmp::Ordering::Equal)
        {
            return Err(input_err(
                "SET components must have distinct tags (X.680 27.3); use set_of",
            ));
        }
        Ok(())
    }

    /// Reorder the components of a sorting frame in place.
    fn sort_children(&mut self, frame: &Frame, body: usize) {
        let mut parts = frame.children.clone();
        match frame.sort {
            Sort::Tag => {
                let mut keyed: Vec<(Tag, (usize, usize))> =
                    parts.iter().map(|r| (self.component_tag(*r), *r)).collect();
                keyed.sort_by(|a, b| a.0.canonical_cmp(&b.0));
                parts = keyed.into_iter().map(|k| k.1).collect();
            }
            Sort::Encoding => {
                let buf = &self.buf;
                parts.sort_by(|a, b| check::padded_cmp(&buf[a.0..a.1], &buf[b.0..b.1]));
            }
            Sort::None => return,
        }
        let mut sorted = Vec::with_capacity(self.buf.len() - body);
        for (s, e) in &parts {
            sorted.extend_from_slice(&self.buf[*s..*e]);
        }
        self.buf.truncate(body);
        self.buf.extend_from_slice(&sorted);
    }

    /// Undo a begin of an element with no components yet (serde: an absent
    /// tagged OPTIONAL component).
    #[cfg(feature = "serde")]
    pub(crate) fn cancel(&mut self) -> Result<()> {
        self.check_idle()?;
        if self.stack.len() <= self.floor {
            return Err(input_err(
                "cancel of an element opened outside the current closure",
            ));
        }
        let Some(frame) = self.stack.last() else {
            return Err(input_err("cancel without begin"));
        };
        let (Some(start), Some(body)) = (frame.start, frame.body) else {
            self.poisoned = true;
            return Err(input_err("cancel of an element already written"));
        };
        if frame.count != 0 || self.buf.len() != body {
            return Err(input_err("cancel of a non-empty element"));
        }
        self.stack.pop();
        self.buf.truncate(start);
        Ok(())
    }

    /// `true` if the innermost open element has no components yet.
    #[cfg(feature = "serde")]
    pub(crate) fn top_is_empty(&self) -> bool {
        self.stack.last().is_some_and(|f| f.count == 0)
    }

    /// Number of elements finished so far (serde bookkeeping).
    #[cfg(feature = "serde")]
    pub(crate) fn written(&self) -> u64 {
        self.written
    }

    /// `true` if an implicit tag is pending.
    #[cfg(feature = "serde")]
    pub(crate) fn has_implicit(&self) -> bool {
        self.implicit.is_some()
    }

    /// Drop a pending implicit tag.
    #[cfg(feature = "serde")]
    pub(crate) fn clear_implicit(&mut self) {
        self.implicit = None;
    }

    /// Check contents of universal type `number` as [`Encoder::universal`]
    /// would, without writing (serde stages small payloads after this).
    #[cfg(feature = "serde")]
    pub(crate) fn check_universal(&self, number: u64, contents: &[u8]) -> Result<()> {
        if crate::core::scalar(number) && contents.len() > crate::core::MAX_SCALAR_LEN {
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "REAL and time contents are limited to 64 KiB",
            ));
        }
        check::check_primitive(number, contents, &self.opts.decode_options())
            .map_err(|v| Error::new(v.kind, None, v.reason))
    }

    /// A value of universal type `number` from contents octets.
    #[cfg(feature = "serde")]
    pub(crate) fn universal_value(&mut self, number: u64, contents: &[u8]) -> Result<()> {
        self.universal(number, contents)
    }

    /// The state to roll back to if what follows fails.
    #[cfg_attr(not(feature = "serde"), allow(dead_code))]
    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            depth: self.stack.len(),
            len: self.buf.len(),
            flushes: self.flushes,
            written: self.written,
            parent: self.stack.last().map(|p| (p.children.len(), p.count)),
            implicit: self.implicit,
        }
    }

    /// Restore `cp`, or poison the encoder if that is impossible (bytes
    /// went to the output, frames below it were closed, or a streamed value
    /// is interrupted).
    pub(crate) fn rollback(&mut self, cp: &Checkpoint) {
        if self.flushes != cp.flushes || self.stack.len() < cp.depth || self.resume.is_some() {
            self.poisoned = true;
            return;
        }
        self.stack.truncate(cp.depth);
        if let (Some(p), Some((children, count))) = (self.stack.last_mut(), cp.parent) {
            p.children.truncate(children);
            p.count = count;
        }
        self.buf.truncate(cp.len);
        self.written = cp.written;
        self.implicit = cp.implicit;
    }

    fn scoped(
        &mut self,
        tag: Tag,
        sort: Sort,
        explicit: bool,
        f: impl FnOnce(&mut Encoder<O>) -> Result<()>,
    ) -> Result<()> {
        let cp = self.checkpoint();
        let depth = cp.depth;
        self.begin_frame(tag, sort, explicit)?;
        // Inside `f`, the frame just opened (and those around it) cannot be
        // ended: only frames `f` opens itself.
        let floor = core::mem::replace(&mut self.floor, depth + 1);
        let r = f(self);
        self.floor = floor;
        let r = match r {
            Ok(()) if self.stack.len() != depth + 1 => {
                Err(input_err("unbalanced begin/end inside a closure"))
            }
            Ok(()) => self.end(),
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            // The implicit tag (if any) was consumed by the frame.
            let cp = Checkpoint {
                implicit: None,
                ..cp
            };
            self.rollback(&cp);
            return Err(e);
        }
        Ok(())
    }

    /// A constructed element with `tag`; `f` writes the contents.
    pub fn constructed(
        &mut self,
        tag: Tag,
        f: impl FnOnce(&mut Encoder<O>) -> Result<()>,
    ) -> Result<()> {
        self.scoped(tag, Sort::None, false, f)
    }

    /// A SEQUENCE (or SEQUENCE OF); `f` writes the components in order.
    pub fn sequence(&mut self, f: impl FnOnce(&mut Encoder<O>) -> Result<()>) -> Result<()> {
        self.scoped(Tag::SEQUENCE, Sort::None, false, f)
    }

    /// A SET; under CER and DER the components are sorted by tag (9.3,
    /// 10.3), which must be distinct.
    pub fn set(&mut self, f: impl FnOnce(&mut Encoder<O>) -> Result<()>) -> Result<()> {
        self.scoped(Tag::SET, Sort::Tag, false, f)
    }

    /// A SET OF; under CER and DER the components are sorted by their
    /// encodings (11.6).
    pub fn set_of(&mut self, f: impl FnOnce(&mut Encoder<O>) -> Result<()>) -> Result<()> {
        self.scoped(Tag::SET, Sort::Encoding, false, f)
    }

    /// An EXPLICIT tag (X.690 8.14): a constructed element with `tag`
    /// around what `f` writes, which must be exactly one element (8.14.3).
    pub fn explicit(
        &mut self,
        tag: Tag,
        f: impl FnOnce(&mut Encoder<O>) -> Result<()>,
    ) -> Result<()> {
        self.scoped(tag.with_constructed(true), Sort::None, true, f)
    }

    /// A primitive element with `tag` and `contents`. If the tag is
    /// universal its contents are checked against the type's rules; under
    /// CER a long string becomes 1000-octet fragments (9.2).
    pub fn primitive(&mut self, tag: Tag, contents: &[u8]) -> Result<()> {
        let tag = tag.with_constructed(false);
        if tag.class == Class::Universal {
            return self.universal(tag.number, contents);
        }
        self.check_usable()?;
        let tag = self.effective_tag(tag)?;
        self.write_value(tag, false, Contents::Bytes(contents))
    }

    /// A value of universal type `number` (possibly implicitly tagged).
    fn universal(&mut self, number: u64, contents: &[u8]) -> Result<()> {
        self.check_usable()?;
        let own = Tag::universal(number, false);
        let tag = self.effective_tag(own)?;
        if crate::core::scalar(number) && contents.len() > crate::core::MAX_SCALAR_LEN {
            // The same limit as every decoder.
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "REAL and time contents are limited to 64 KiB",
            ));
        }
        let opts = self.opts.decode_options();
        check::check_primitive(number, contents, &opts)
            .map_err(|v| Error::new(v.kind, None, v.reason))?;
        let fragment = check::is_segmentable(number);
        if number == universal::BIT_STRING {
            // BIT STRING fragments are BIT STRINGs with their own
            // unused-bits octet (8.6.4.1, 9.2), unlike the other string
            // types, whose fragments are OCTET STRINGs (8.7.3, 8.23.3).
            let (unused, bits) = contents.split_first().unwrap_or((&0, &[]));
            return self.write_value(tag, true, Contents::Bits(*unused, bits));
        }
        self.write_value(tag, fragment, Contents::Bytes(contents))
    }

    /// Write a checked primitive value (fragmented under CER when
    /// `fragment` and long), then consume the implicit tag.
    fn write_value(&mut self, tag: Tag, fragment: bool, c: Contents<'_>) -> Result<()> {
        let len = c.len();
        if self.opts.rules == Rules::Cer && fragment && len > CER_FRAGMENT {
            // The fragments nest one level deeper (9.2).
            if self.stack.len() >= self.opts.max_depth {
                return Err(depth_err());
            }
            self.cer_fragments(tag, c)?;
        } else {
            let total = header_len(tag, Length::Definite(len)) + len;
            self.emit(total, || {
                core::iter::once(Piece::header(tag, Length::Definite(len))).chain(pieces_of(c))
            })?;
        }
        self.implicit = None;
        Ok(())
    }

    /// X.690 9.2: a constructed encoding of 1000-octet primitive fragments,
    /// generated lazily (nothing proportional to the contents is held).
    fn cer_fragments(&mut self, tag: Tag, c: Contents<'_>) -> Result<()> {
        let open = tag.with_constructed(true);
        let open_len = header_len(open, Length::Indefinite);
        match c {
            Contents::Bits(unused, bits) => {
                let per = CER_FRAGMENT - 1;
                let count = bits.len().div_ceil(per);
                let frag_total: usize = bits
                    .chunks(per)
                    .map(|ch| {
                        header_len(Tag::BIT_STRING, Length::Definite(ch.len() + 1)) + ch.len() + 1
                    })
                    .sum();
                self.emit(open_len + frag_total + 2, move || {
                    core::iter::once(Piece::header(open, Length::Indefinite))
                        .chain(bits.chunks(per).enumerate().flat_map(move |(i, chunk)| {
                            let last = i + 1 == count;
                            [
                                Piece::header(Tag::BIT_STRING, Length::Definite(chunk.len() + 1)),
                                Piece::small(&[if last { unused } else { 0 }]),
                                Piece::Data(chunk),
                            ]
                        }))
                        .chain(core::iter::once(Piece::small(&[0, 0])))
                })
            }
            Contents::Bytes(data) => {
                let frag_total: usize = data
                    .chunks(CER_FRAGMENT)
                    .map(|ch| header_len(Tag::OCTET_STRING, Length::Definite(ch.len())) + ch.len())
                    .sum();
                self.emit(open_len + frag_total + 2, move || {
                    core::iter::once(Piece::header(open, Length::Indefinite))
                        .chain(data.chunks(CER_FRAGMENT).flat_map(|chunk| {
                            [
                                Piece::header(Tag::OCTET_STRING, Length::Definite(chunk.len())),
                                Piece::Data(chunk),
                            ]
                        }))
                        .chain(core::iter::once(Piece::small(&[0, 0])))
                })
            }
            Contents::Text(width, text) => {
                let chars = text.chars().count();
                let per = CER_FRAGMENT / width;
                let full = chars / per;
                let rest = (chars % per) * width;
                let frag =
                    header_len(Tag::OCTET_STRING, Length::Definite(CER_FRAGMENT)) + CER_FRAGMENT;
                let mut frag_total = full * frag;
                if rest > 0 {
                    frag_total += header_len(Tag::OCTET_STRING, Length::Definite(rest)) + rest;
                }
                self.emit(open_len + frag_total + 2, move || {
                    core::iter::once(Piece::header(open, Length::Indefinite))
                        .chain(TextChunks::new(text, width, per).flat_map(|v| {
                            [
                                Piece::header(Tag::OCTET_STRING, Length::Definite(v.len())),
                                Piece::Owned(v),
                            ]
                        }))
                        .chain(core::iter::once(Piece::small(&[0, 0])))
                })
            }
        }
    }

    /// A complete encoding written as it is, after checking that it is
    /// exactly one element valid under the encoder's rules and within the
    /// remaining depth budget.
    pub fn raw(&mut self, encoding: &[u8]) -> Result<()> {
        self.check_usable()?;
        if self.implicit.is_some() {
            return Err(input_err("implicit tag cannot apply to a raw element"));
        }
        // The element nests inside what is open: it gets the depth budget
        // that remains (its own top level is at depth `self.depth()`).
        let Some(budget) = self.opts.max_depth.checked_sub(self.stack.len()) else {
            return Err(depth_err());
        };
        let mut r = Reader::new(encoding, &self.opts.decode_options().max_depth(budget));
        let ok = r.read_raw()?.is_some_and(|e| e.len() == encoding.len());
        if !ok {
            return Err(input_err("raw input is not exactly one element"));
        }
        self.emit(encoding.len(), || core::iter::once(Piece::Data(encoding)))
    }

    /// An element of a decoded tree, written as its original encoding (see
    /// [`Encoder::raw`]).
    pub fn element(&mut self, element: &Element<'_>) -> Result<()> {
        self.raw(element.raw)
    }

    /// BOOLEAN (8.2; TRUE as `FF`, 11.1).
    pub fn boolean(&mut self, v: bool) -> Result<()> {
        self.universal(universal::BOOLEAN, &[if v { 0xff } else { 0 }])
    }

    /// INTEGER (8.3) from any integer type or an [`Integer`].
    pub fn integer<'i>(&mut self, v: impl Into<Integer<'i>>) -> Result<()> {
        let v = v.into();
        self.universal(universal::INTEGER, v.as_bytes())
    }

    /// ENUMERATED (8.4).
    pub fn enumerated<'i>(&mut self, v: impl Into<Integer<'i>>) -> Result<()> {
        let v = v.into();
        self.universal(universal::ENUMERATED, v.as_bytes())
    }

    /// REAL (8.5) from an `f64`, in the canonical form (11.3.1).
    pub fn real(&mut self, v: f64) -> Result<()> {
        self.universal(universal::REAL, Real::from_f64(v).as_bytes())
    }

    /// REAL (8.5) as given.
    pub fn real_value(&mut self, v: &Real<'_>) -> Result<()> {
        self.universal(universal::REAL, v.as_bytes())
    }

    /// NULL (8.8).
    pub fn null(&mut self) -> Result<()> {
        self.universal(universal::NULL, &[])
    }

    /// OCTET STRING (8.7).
    pub fn octet_string(&mut self, v: &[u8]) -> Result<()> {
        self.universal(universal::OCTET_STRING, v)
    }

    /// BIT STRING (8.6), streamed from the value's own bytes. Under CER and
    /// DER the unused bits must be zero (11.2.1; [`BitString::from_bits`]
    /// clears them).
    pub fn bit_string(&mut self, v: &BitString<'_>) -> Result<()> {
        self.bits(v.unused_bits(), v.as_bytes())
    }

    /// BIT STRING from its parts, streamed (serde passes them borrowed).
    pub(crate) fn bits(&mut self, unused: u8, bits: &[u8]) -> Result<()> {
        self.check_usable()?;
        let tag = self.effective_tag(Tag::BIT_STRING)?;
        let canonical = self.opts.rules.is_canonical();
        check::check_bit_string_initial(Some(unused), bits.len() + 1)
            .and_then(|()| {
                check::check_bit_string_final(
                    unused,
                    bits.last().copied().unwrap_or(unused),
                    canonical,
                )
            })
            .map_err(|v| Error::new(v.kind, None, v.reason))?;
        self.write_value(tag, true, Contents::Bits(unused, bits))
    }

    /// OBJECT IDENTIFIER or RELATIVE-OID (8.19, 8.20).
    pub fn oid(&mut self, v: &Oid<'_>) -> Result<()> {
        let number = if v.is_relative() {
            universal::RELATIVE_OID
        } else {
            universal::OBJECT_IDENTIFIER
        };
        self.universal(number, v.as_bytes())
    }

    /// A character string of type `kind` from text (repertoire checked).
    /// BMPString and UniversalString text is transcoded while it is
    /// written, in bounded chunks.
    pub fn string(&mut self, kind: StringType, text: &str) -> Result<()> {
        let Some(width) = kind.transcoded_width() else {
            let contents = kind.encode(text)?;
            return self.universal(kind.tag_number(), &contents);
        };
        self.check_usable()?;
        let tag = self.effective_tag(Tag::universal(kind.tag_number(), false))?;
        if !kind.text_is_valid(text) {
            return Err(input_err(
                "character outside the string type's repertoire (X.680 41)",
            ));
        }
        self.write_value(tag, true, Contents::Text(width, text))
    }

    /// A character string of type `kind` from its contents octets (the only
    /// way to write the ISO 2022 types, which are written unchecked).
    pub fn string_bytes(&mut self, kind: StringType, contents: &[u8]) -> Result<()> {
        self.universal(kind.tag_number(), contents)
    }

    /// A [`CharString`], streamed from its text.
    pub fn char_string(&mut self, v: &CharString<'_>) -> Result<()> {
        self.text(v.kind(), v.as_str())
    }

    /// A character string of `kind` from text, streamed: the ISO 2022
    /// types take characters up to U+00FF as those octets (unchecked, like
    /// [`string_bytes`](Encoder::string_bytes)).
    pub(crate) fn text(&mut self, kind: StringType, text: &str) -> Result<()> {
        if kind.checks_contents() {
            return self.string(kind, text);
        }
        self.check_usable()?;
        let tag = self.effective_tag(Tag::universal(kind.tag_number(), false))?;
        if text.chars().any(|c| u32::from(c) > 0xff) {
            return Err(input_err(
                "ISO 2022 string types hold octets; characters above U+00FF cannot be encoded",
            ));
        }
        if !text.is_empty()
            && self.opts.rules.is_canonical()
            && !self.opts.allow_unvalidated_strings
        {
            return Err(Error::new(
                ErrorKind::NotCanonical,
                None,
                "ISO 2022 string contents are not validated (8.23.5, 11.4); set EncodeOptions::allow_unvalidated_strings to write them",
            ));
        }
        self.write_value(tag, true, Contents::Text(1, text))
    }

    /// UTF8String.
    pub fn utf8_string(&mut self, text: &str) -> Result<()> {
        self.string(StringType::Utf8, text)
    }

    /// PrintableString.
    pub fn printable_string(&mut self, text: &str) -> Result<()> {
        self.string(StringType::Printable, text)
    }

    /// IA5String.
    pub fn ia5_string(&mut self, text: &str) -> Result<()> {
        self.string(StringType::Ia5, text)
    }

    /// UTCTime (canonical rules: `Z` and seconds, 11.8).
    pub fn utc_time(&mut self, fields: &TimeFields) -> Result<()> {
        self.time(&Time::from_fields(TimeKind::UtcTime, fields)?)
    }

    /// GeneralizedTime (canonical rules: `Z`, seconds, no trailing zero in
    /// the fraction, 11.7).
    pub fn generalized_time(&mut self, fields: &TimeFields) -> Result<()> {
        self.time(&Time::from_fields(TimeKind::GeneralizedTime, fields)?)
    }

    /// A UTCTime or GeneralizedTime value.
    pub fn time(&mut self, v: &Time<'_>) -> Result<()> {
        self.universal(v.kind.tag_number(), &v.raw)
    }
}

/// The contents pieces of a primitive value (no header).
fn pieces_of(c: Contents<'_>) -> impl Iterator<Item = Piece<'_>> {
    let (head, data, text) = match c {
        Contents::Bytes(b) => (None, Some(b), None),
        Contents::Bits(u, b) => (Some(Piece::small(&[u])), Some(b), None),
        Contents::Text(w, t) => (None, None, Some(TextChunks::new(t, w, TEXT_CHUNK_CHARS))),
    };
    head.into_iter()
        .chain(data.map(Piece::Data))
        .chain(text.into_iter().flatten().map(Piece::Owned))
}

/// [`Output`] for any [`std::io::Write`]: one `write` call per
/// [`Output::write`], retrying [`std::io::ErrorKind::Interrupted`].
#[cfg(feature = "std")]
#[derive(Debug)]
pub struct IoOutput<W>(pub W);

#[cfg(feature = "std")]
impl<W: std::io::Write> Output for IoOutput<W> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        loop {
            match self.0.write(bytes) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::io(e, None)),
            }
        }
    }
}
