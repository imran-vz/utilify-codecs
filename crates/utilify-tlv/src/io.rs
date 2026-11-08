//! Record streams over [`std::io::Read`] and [`std::io::Write`].
//!
//! [`BerReader`] and [`FixedReader`] read one top-level record at a time
//! with exactly the checks of [`ber::parse`] and [`fixed::parse`], in
//! bounded memory:
//!
//! * they never read past the end of the record being returned, so the
//!   inner reader is left positioned exactly after it (wrap unbuffered
//!   sources such as files or sockets in a [`std::io::BufReader`]: headers
//!   are read a byte or a few bytes at a time);
//! * a value buffer is allocated only once the header passed the limits,
//!   and its capacity stays within `min(declared length, max(8 KiB,
//!   2 × bytes received))` (so never beyond `max_value_len`), and new
//!   buffer space is zeroed (and offered to the inner reader) at most
//!   64 KiB at a time;
//! * I/O errors, including [`std::io::ErrorKind::WouldBlock`], leave the
//!   reader ready to resume where it stopped; `Interrupted` is retried.
//!   A format error is final: it is returned again by later calls.
//!
//! ```
//! use utilify_tlv::ber::{BerOptions, Tag};
//! use utilify_tlv::io::{BerReader, write_ber};
//!
//! let mut stream = Vec::new();
//! write_ber(&mut stream, Tag::from_raw(0x5A).unwrap(), &[0x47, 0x61], &BerOptions::EMV)?;
//! write_ber(&mut stream, Tag::from_raw(0x9F02).unwrap(), &[0, 0, 0, 1, 0, 0], &BerOptions::EMV)?;
//!
//! let mut reader = BerReader::new(&stream[..], &BerOptions::EMV);
//! let pan = reader.read_record()?.unwrap();
//! assert_eq!((pan.tag.raw(), pan.offset), (0x5A, 0));
//! let amount = reader.read_record()?.unwrap();
//! assert_eq!((amount.tag.to_string().as_str(), amount.offset), ("9F02", 4));
//! assert!(reader.read_record()?.is_none());
//! # Ok::<(), utilify_tlv::Error>(())
//! ```

use crate::ber::{self, BerOptions, Record, Tag};
use crate::error::Error;
use crate::fixed::{self, FixedOptions};
use crate::framer::{BerFramer, Budget, FixedFramer, Framer};
use std::io::{ErrorKind as IoKind, Read, Write};

fn read_with<F: Framer, R: Read>(
    framer: &mut F,
    inner: &mut R,
) -> Result<Option<F::Output>, Error> {
    if let Some(e) = framer.failed() {
        return Err(e.clone());
    }
    // Blocking reads never yield: the budget only paces the steps.
    let mut budget = Budget::new();
    loop {
        if budget.is_spent() {
            budget = Budget::new();
        }
        if !framer.wants_input() {
            if let Some(rec) = framer.work(&mut budget)? {
                return Ok(Some(rec));
            }
            continue;
        }
        budget.charge_call();
        let buf = framer.buf(&mut budget);
        let want = buf.len();
        let n = match inner.read(buf) {
            Ok(n) => n.min(want),
            Err(e) if e.kind() == IoKind::Interrupted => continue,
            Err(e) => return Err(Error::io(e, framer.position())),
        };
        if n == 0 {
            return framer.eof();
        }
        if let Some(rec) = framer.advance(n)? {
            return Ok(Some(rec));
        }
    }
}

macro_rules! reader_common {
    ($name:ident) => {
        impl<R> $name<R> {
            /// Stream offset of the next byte to be read (bytes consumed so
            /// far).
            #[must_use]
            pub fn position(&self) -> u64 {
                self.framer.position()
            }

            /// The inner reader.
            #[must_use]
            pub fn get_ref(&self) -> &R {
                &self.inner
            }

            /// The inner reader. Reading from it directly while a record is
            /// half read corrupts the stream.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner
            }

            /// Returns the inner reader, positioned after the last byte
            /// consumed.
            #[must_use]
            pub fn into_inner(self) -> R {
                self.inner
            }
        }
    };
}
#[allow(unused_imports)]
pub(crate) use reader_common;

/// Reads top-level BER-TLV records from a [`Read`]; see the
/// [module docs](self).
///
/// Each record is checked as [`ber::parse`] checks it (header, limits,
/// padding between records and, with
/// [`BerOptions::parse_constructed`], every nested object); error offsets
/// are stream offsets.
#[derive(Debug)]
pub struct BerReader<R> {
    inner: R,
    framer: BerFramer,
    done: bool,
}

impl<R> BerReader<R> {
    /// A reader over `inner` with the given options.
    #[must_use]
    pub fn new(inner: R, opts: &BerOptions) -> Self {
        BerReader {
            inner,
            framer: BerFramer::new(opts),
            done: false,
        }
    }
}

reader_common!(BerReader);

impl<R: Read> BerReader<R> {
    /// The next record, or `None` at the end of the stream (trailing
    /// padding allowed by the options is skipped).
    pub fn read_record(&mut self) -> Result<Option<Record>, Error> {
        let r = read_with(&mut self.framer, &mut self.inner);
        self.done |= self.framer.failed().is_some();
        r
    }
}

impl<R: Read> Iterator for BerReader<R> {
    type Item = Result<Record, Error>;

    /// As [`read_record`](Self::read_record); ends once a format error has
    /// been returned.
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        self.read_record().transpose()
    }
}

/// Reads fixed-size TLV records from a [`Read`]; see the
/// [module docs](self).
#[derive(Debug)]
pub struct FixedReader<R> {
    inner: R,
    framer: FixedFramer,
    done: bool,
}

impl<R> FixedReader<R> {
    /// A reader over `inner` with the given options.
    #[must_use]
    pub fn new(inner: R, opts: &FixedOptions) -> Self {
        FixedReader {
            inner,
            framer: FixedFramer::new(opts),
            done: false,
        }
    }
}

reader_common!(FixedReader);

impl<R: Read> FixedReader<R> {
    /// The next record, or `None` at the end of the stream.
    pub fn read_record(&mut self) -> Result<Option<fixed::Record>, Error> {
        let r = read_with(&mut self.framer, &mut self.inner);
        self.done |= self.framer.failed().is_some();
        r
    }
}

impl<R: Read> Iterator for FixedReader<R> {
    type Item = Result<fixed::Record, Error>;

    /// As [`read_record`](Self::read_record); ends once a format error has
    /// been returned.
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        self.read_record().transpose()
    }
}

/// The tag and minimal length field of an object.
pub(crate) fn ber_header(tag: Tag, value_len: usize) -> ([u8; ber::MAX_ENCODED_HEADER_LEN], usize) {
    let mut out = [0u8; ber::MAX_ENCODED_HEADER_LEN];
    let t = tag.to_bytes();
    let l = ber::encode_length(value_len);
    out[..t.len()].copy_from_slice(&t);
    out[t.len()..t.len() + l.len()].copy_from_slice(&l);
    (out, t.len() + l.len())
}

/// Writes one BER-TLV object (minimal length) to `w`, after checking that
/// the [`BerReader`] would accept it under `opts` (tag and length rules,
/// limits, nested objects). Nothing is written if that check fails; an I/O
/// error from `w` can leave part of the record written (as with
/// `write_all`), so the stream should then be treated as broken.
pub fn write_ber<W: Write>(
    mut w: W,
    tag: Tag,
    value: &[u8],
    opts: &BerOptions,
) -> Result<(), Error> {
    ber::check_record(tag, value, opts)?;
    let (header, len) = ber_header(tag, value.len());
    w.write_all(&header[..len])?;
    w.write_all(value)?;
    Ok(())
}

/// Writes one fixed-size TLV record to `w`, after checking the options and
/// limits ([`fixed::encode_header`]). Nothing is written if that check
/// fails; an I/O error from `w` can leave part of the record written.
pub fn write_fixed<W: Write>(
    mut w: W,
    tag: u64,
    value: &[u8],
    opts: &FixedOptions,
) -> Result<(), Error> {
    let header = fixed::encode_header(tag, value.len(), opts)?;
    w.write_all(&header)?;
    w.write_all(value)?;
    Ok(())
}
