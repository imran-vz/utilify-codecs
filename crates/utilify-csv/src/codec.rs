//! [`tokio_util::codec`] support: [`CsvCodec`] decodes a byte stream into
//! records and encodes records into bytes; [`CsvFrameCodec`] only frames
//! the stream into the raw bytes of each record, for callers who parse
//! elsewhere.
//!
//! `Decoder::decode` and `Encoder::encode` are synchronous: each call
//! handles at most one record (one frame). That work is bounded by the
//! codec's limits — [`ReadOptions::max_record_len`] for the record,
//! [`ReadOptions::max_skip_len`] for the comment and empty lines skipped
//! before it, [`WriteOptions::max_record_len`] for an encoded record —
//! whose codec defaults are 256 KiB ([`CODEC_MAX_RECORD_LEN`]), so that a
//! call stays in the low milliseconds; larger limits mean longer calls.

use alloc::vec::Vec;

use bytes::{Buf, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use crate::engine::Core;
use crate::error::{Error, ErrorKind, Result};
use crate::read::{ReadOptions, Terminator};
use crate::record::{ByteRecord, StringRecord};
use crate::write::{LineEnding, WriteOptions, WriterCore};

/// The codecs' default record and skip limit: 256 KiB, so that one
/// `decode` or `encode` call does a few milliseconds of work at most (in
/// release, about 3 ms for the slowest 256 KiB record and as much for the
/// slowest skipped input; plain ASCII is many times faster).
pub const CODEC_MAX_RECORD_LEN: usize = 256 << 10;

/// The codecs' default reader options: [`ReadOptions::RFC4180`] with
/// [`max_record_len`](ReadOptions::max_record_len) and
/// [`max_skip_len`](ReadOptions::max_skip_len) at [`CODEC_MAX_RECORD_LEN`].
#[must_use]
pub fn default_read_options() -> ReadOptions {
    ReadOptions::RFC4180
        .max_record_len(CODEC_MAX_RECORD_LEN)
        .max_skip_len(CODEC_MAX_RECORD_LEN)
}

/// The codecs' default writer options: [`WriteOptions::RFC4180`] with
/// [`max_record_len`](WriteOptions::max_record_len) at
/// [`CODEC_MAX_RECORD_LEN`].
#[must_use]
pub const fn default_write_options() -> WriteOptions {
    WriteOptions::RFC4180.max_record_len(CODEC_MAX_RECORD_LEN)
}

/// A CSV codec: [`Decoder`] with `Item = StringRecord`, and [`Encoder`] for
/// any iterable of fields (`&StringRecord`, `&ByteRecord`, `Vec<String>`,
/// `[&str; N]`, …).
///
/// With [`Terminator::Any`] (or a terminator set holding CR and LF), a
/// record ending in a lone CR is not complete
/// until the next byte arrives (to see whether it is an LF): `decode`
/// returns `Ok(None)` until then, and `decode_eof` returns the record at
/// the end of the stream. Use [`Terminator::CrLf`] or a custom terminator
/// when that latency matters on a live stream.
///
/// **One record per call.** `decode` frames, checks and converts at most
/// one record, skipping at most [`max_skip_len`](ReadOptions::max_skip_len)
/// bytes of comment and empty lines before it; `encode` encodes and checks
/// one record. The work of a call is bounded by the limits (256 KiB each
/// by default, see the [module documentation](self)). To keep `decode` to
/// framing only, use [`CsvFrameCodec`] and parse the frames elsewhere.
///
/// The decoder yields every record, the header included
/// ([`ReadOptions::has_headers`] is not used), with the same checks,
/// errors and positions as `Reader`; it consumes all the bytes it is given
/// and keeps the partial record itself. An error other than
/// `ErrorKind::FieldCount` (which concerns
/// one record) is sticky: every later call returns it again.
///
/// The encoder writes each record as `Writer::write_record` does, then
/// checks it reads back with the codec's own decoder settings (UTF-8,
/// limits, field counts): a record the decoder would refuse is an error
/// and nothing is appended to `dst`. Encoder errors are sticky. The
/// writer's line ending must end a record for the decoder, and records
/// must end with it ([`WriteOptions::final_line_ending`]), so that every
/// encoded frame is whole; [`CsvCodec::new`] checks this.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::{Decoder, Encoder};
/// use utilify_csv::codec::CsvCodec;
///
/// let mut codec = CsvCodec::default();
/// let mut buf = BytesMut::new();
/// codec.encode(["a", "b,c"], &mut buf)?;
/// assert_eq!(&buf[..], b"a,\"b,c\"\r\n");
/// let rec = codec.decode(&mut buf)?.unwrap();
/// assert_eq!(rec, ["a", "b,c"]);
/// assert!(codec.decode_eof(&mut buf)?.is_none());
/// // The encoder never writes what its decoder refuses.
/// let mut out = BytesMut::new();
/// assert!(codec.encode([&b"\xff"[..]], &mut out).is_err());
/// assert!(out.is_empty());
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct CsvCodec {
    core: Core,
    record: ByteRecord,
    done: bool,
    /// A data error after which nothing can be decoded; returned again.
    failed: Option<Error>,
    writer: WriterCore,
    /// The decoder's settings, fed each encoded record to check it.
    check: Core,
}

impl Default for CsvCodec {
    /// [`default_read_options`] and [`default_write_options`]: RFC 4180
    /// with 256 KiB limits.
    fn default() -> Self {
        let read = default_read_options();
        CsvCodec::unchecked(&read, default_write_options())
    }
}

impl CsvCodec {
    /// A codec with the given reader and writer options. Both are
    /// validated, and they must agree on framing: the writer's line ending
    /// must end a record for the reader (CRLF for [`Terminator::CrLf`]; CRLF
    /// or LF for [`Terminator::Any`]; the same character for
    /// [`Terminator::Char`]; the same string for a
    /// [`ReadOptions::terminator_str`]; for a
    /// [terminator set](ReadOptions#terminator-sets), one of its members,
    /// CRLF being CR and LF together or the string `"\r\n"`, and a lone CR
    /// only without LF), and [`final_line_ending`](WriteOptions::final_line_ending)
    /// must be on; otherwise [`ErrorKind::InvalidOptions`].
    pub fn new(read: &ReadOptions, write: &WriteOptions) -> Result<CsvCodec> {
        read.validate()?;
        write.validate()?;
        if !write.has_final_line_ending() {
            return Err(Error::invalid_options(
                "a codec's records must end with a line ending",
            ));
        }
        let set_chars = read.terminator_set_chars();
        let set_strs = read.terminator_set_strings();
        let in_set = |c: char| set_chars.contains(&c);
        let ok = if !set_chars.is_empty() || !set_strs.is_empty() {
            match (write.line_ending_is_string(), write.record_line_ending()) {
                (Some(w), _) => set_strs.iter().any(|s| s == w),
                (None, LineEnding::CrLf) => {
                    (in_set('\r') && in_set('\n')) || set_strs.iter().any(|s| s == "\r\n")
                }
                (None, LineEnding::Lf) => in_set('\n'),
                // A lone CR waits for the next byte when LF is in the set.
                (None, LineEnding::Char(w)) => in_set(w) && !(w == '\r' && in_set('\n')),
            }
        } else {
            match (write.line_ending_is_string(), read.terminator_string()) {
                (Some(w), Some(r)) => w == r,
                (None, None) => match (write.record_line_ending(), read.record_terminator()) {
                    (LineEnding::CrLf, Terminator::CrLf | Terminator::Any) => true,
                    (LineEnding::Lf, Terminator::Any) => true,
                    (LineEnding::Char(w), Terminator::Char(r)) => w == r,
                    _ => false,
                },
                _ => false,
            }
        };
        if !ok {
            return Err(Error::invalid_options(
                "the writer's line ending does not end a record for the reader",
            ));
        }
        Ok(CsvCodec::unchecked(read, *write))
    }

    fn unchecked(read: &ReadOptions, write: WriteOptions) -> CsvCodec {
        CsvCodec {
            core: Core::new(read),
            record: ByteRecord::new(),
            done: false,
            failed: None,
            writer: WriterCore::new(write),
            check: Core::new(read),
        }
    }

    fn take(&mut self) -> Result<StringRecord> {
        let rec = core::mem::take(&mut self.record);
        StringRecord::from_byte_record(rec)
    }

    fn fail(&mut self, e: Error) -> Error {
        self.record.clear();
        if !e.is_recoverable() {
            self.failed = Some(e.clone());
        }
        e
    }
}

impl Decoder for CsvCodec {
    type Item = StringRecord;
    type Error = Error;

    /// Decodes at most one record (see the type's documentation).
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<StringRecord>> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.done {
            return Ok(None);
        }
        self.core.strict_utf8 = true;
        let fed = self.core.feed(src, &mut self.record);
        src.advance(fed.used);
        match fed.result {
            Ok(true) => self.take().map(Some),
            Ok(false) => Ok(None),
            Err(e) => Err(self.fail(e)),
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<StringRecord>> {
        if let Some(r) = self.decode(src)? {
            return Ok(Some(r));
        }
        if self.done {
            return Ok(None);
        }
        self.done = true;
        match self.core.finish(&mut self.record) {
            Ok(true) => self.take().map(Some),
            Ok(false) => Ok(None),
            Err(e) => Err(self.fail(e)),
        }
    }
}

impl<I, T> Encoder<I> for CsvCodec
where
    I: IntoIterator<Item = T>,
    T: AsRef<[u8]>,
{
    type Error = Error;

    /// Encodes one record, checked against the codec's decoder; on an error
    /// `dst` is left as it was (and the error is sticky). The caller's
    /// iterator runs synchronously: the limits bound what is accepted, not
    /// the work it does.
    fn encode(&mut self, record: I, dst: &mut BytesMut) -> Result<()> {
        // The record is encoded (within `WriteOptions::max_record_len`)
        // and checked before anything is appended.
        let mut out = Vec::new();
        self.writer.record(&mut out, record)?;
        let mut probe = self.check.clone();
        probe.strict_utf8 = true;
        let mut scratch = ByteRecord::new();
        let fed = probe.feed(&out, &mut scratch);
        match fed.result {
            Ok(true) if fed.used == out.len() => {}
            Ok(_) => {
                let e = Error::new(ErrorKind::InvalidOptions {
                    reason: "the encoded record does not read back as one record",
                });
                return Err(self.writer.fail(e));
            }
            Err(e) => return Err(self.writer.fail(e)),
        }
        self.check = probe;
        dst.extend_from_slice(&out);
        Ok(())
    }
}

/// A frame-only CSV decoder: each item is the raw bytes of one record as
/// they appear in the input (quotes and doubled quotes included, its whole
/// line ending included, preceded by any comment or empty lines skipped
/// before it; the stream's leading BOM is left out of the first frame), for
/// callers who parse records elsewhere — with [`ReadOptions::read_bytes`]
/// or [`SliceReader`](crate::SliceReader) on the frame, using
/// [`frame_options`](Self::frame_options), on a blocking thread for
/// example. Parsed so, each frame gives exactly the record the stream's
/// reader gives.
///
/// With [`Terminator::Any`] (or a terminator set holding CR and LF), a
/// record ending in a lone CR is not complete
/// until the next byte arrives (to see whether it is an LF): `decode`
/// returns `Ok(None)` until then, and `decode_eof` returns the record at
/// the end of the stream. Use [`Terminator::CrLf`] or a custom terminator
/// when that latency matters on a live stream.
///
/// Framing still follows the reader's rules (quotes, line endings,
/// comments, the field-count check and the limits) but neither converts
/// the record to text nor checks its UTF-8. **One frame per call**, at most
/// [`max_record_len`](ReadOptions::max_record_len) bytes plus
/// [`max_skip_len`](ReadOptions::max_skip_len) bytes skipped before it
/// (256 KiB each by default). Errors are sticky, except
/// `ErrorKind::FieldCount`, after which the
/// offending frame is dropped.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::Decoder;
/// use utilify_csv::codec::CsvFrameCodec;
///
/// let mut codec = CsvFrameCodec::default();
/// let mut buf = BytesMut::from(&b"a,\"b\r\nc\"\r\nd,e"[..]);
/// assert_eq!(&codec.decode(&mut buf)?.unwrap()[..], b"a,\"b\r\nc\"\r\n");
/// assert!(codec.decode(&mut buf)?.is_none());
/// assert_eq!(&codec.decode_eof(&mut buf)?.unwrap()[..], b"d,e");
/// # Ok::<(), utilify_csv::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct CsvFrameCodec {
    core: Core,
    /// The options, for [`frame_options`](Self::frame_options).
    read: ReadOptions,
    /// No frame has been returned yet (the stream's BOM is in the first).
    first: bool,
    scratch: ByteRecord,
    /// Bytes at the front of the buffer already framed (the record in
    /// progress).
    pending: usize,
    done: bool,
    failed: Option<Error>,
}

impl Default for CsvFrameCodec {
    /// [`default_read_options`]: RFC 4180 with 256 KiB limits.
    fn default() -> Self {
        CsvFrameCodec::unchecked(&default_read_options())
    }
}

impl CsvFrameCodec {
    /// A frame codec with the given reader options (validated).
    pub fn new(read: &ReadOptions) -> Result<CsvFrameCodec> {
        read.validate()?;
        Ok(CsvFrameCodec::unchecked(read))
    }

    fn unchecked(read: &ReadOptions) -> CsvFrameCodec {
        let mut core = Core::new(read);
        core.strict_utf8 = false;
        CsvFrameCodec {
            core,
            read: read.clone(),
            first: true,
            scratch: ByteRecord::new(),
            pending: 0,
            done: false,
            failed: None,
        }
    }

    /// Options to parse one frame on its own (with
    /// [`ReadOptions::read_bytes`] or a [`SliceReader`](crate::SliceReader)):
    /// the codec's, without BOM stripping (the codec drops the stream's BOM
    /// from the first frame, and a later frame starting with U+FEFF is
    /// data), without a header (each frame is one record) and flexible
    /// (the codec already checked the field counts across frames).
    #[must_use]
    pub fn frame_options(&self) -> ReadOptions {
        self.read
            .clone()
            .strip_bom(false)
            .has_headers(false)
            .flexible(true)
    }

    fn frame(&mut self, src: &mut BytesMut) -> BytesMut {
        let n = self.pending.min(src.len());
        self.pending = 0;
        self.scratch.clear();
        let mut frame = src.split_to(n);
        if self.first {
            self.first = false;
            // The stream's BOM is not part of any record.
            if self.read.strip_bom && frame.starts_with("\u{feff}".as_bytes()) {
                frame.advance("\u{feff}".len());
            }
        }
        frame
    }

    fn fail(&mut self, e: Error, src: &mut BytesMut) -> Error {
        // The offending input is consumed.
        let n = self.pending.min(src.len());
        src.advance(n);
        self.pending = 0;
        self.scratch.clear();
        if !e.is_recoverable() {
            self.failed = Some(e.clone());
        }
        e
    }
}

impl Decoder for CsvFrameCodec {
    type Item = BytesMut;
    type Error = Error;

    /// Frames at most one record (see the type's documentation).
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.done {
            return Ok(None);
        }
        let start = self.pending.min(src.len());
        let fed = self.core.feed(&src[start..], &mut self.scratch);
        self.pending = start + fed.used;
        match fed.result {
            Ok(true) => Ok(Some(self.frame(src))),
            Ok(false) => Ok(None),
            Err(e) => Err(self.fail(e, src)),
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>> {
        if let Some(f) = self.decode(src)? {
            return Ok(Some(f));
        }
        if self.done {
            return Ok(None);
        }
        self.done = true;
        match self.core.finish(&mut self.scratch) {
            Ok(true) => Ok(Some(self.frame(src))),
            Ok(false) => {
                // Only skipped input (comments, empty lines) was left.
                let n = self.pending.min(src.len());
                src.advance(n);
                self.pending = 0;
                Ok(None)
            }
            Err(e) => Err(self.fail(e, src)),
        }
    }
}
