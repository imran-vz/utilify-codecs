//! Streaming over [`std::io::Read`] and [`std::io::Write`]: single items
//! and CBOR sequences (RFC 8742).
//!
//! Readers read exactly the bytes of each data item (never past its end),
//! hold at most one item in memory (bounded by
//! [`DecodeOptions::max_item_size`]) and give the same values and errors as
//! the slice decoder, with offsets counted from the start of the stream —
//! with one exception: a head showing that its item cannot fit
//! `max_item_size` (a string length, or a declared item count with what the
//! enclosing items still need) fails with
//! [`ErrorKind::ItemTooLarge`] before more
//! is read, where the slice decoder, which already holds the following
//! bytes, reports the first error it meets at or after that point.
//! Writers encode and write in pieces of at most 64 KiB.
//! Wrap unbuffered sources (files, sockets) in a [`std::io::BufReader`]:
//! heads are read a few bytes at a time.
//!
//! ```
//! use utilify_cbor::io::{SequenceReader, SequenceWriter};
//! use utilify_cbor::{EncodeOptions, Value};
//!
//! let mut w = SequenceWriter::new(Vec::new(), EncodeOptions::PREFERRED);
//! w.write_value(&Value::from(1))?;
//! w.write_value(&Value::from("two"))?;
//! let bytes = w.into_inner();
//!
//! let mut r = SequenceReader::new(&bytes[..]);
//! assert_eq!(r.read_value()?, Some(Value::from(1)));
//! assert_eq!(r.read_value()?, Some(Value::from("two")));
//! assert_eq!(r.read_value()?, None);
//! # Ok::<(), utilify_cbor::Error>(())
//! ```

use std::io::{ErrorKind as IoErrorKind, Read, Write};
use std::vec::Vec;

use crate::decode::DecodeOptions;
use crate::encode::EncodeOptions;
use crate::error::{Error, ErrorKind};
use crate::framer::{Progress, Pump, decode_item};
use crate::value::Value;

/// Reads bytes until the pump has a complete item. `Ok(None)` at a clean
/// end of the stream.
fn next_item<R: Read + ?Sized>(
    reader: &mut R,
    pump: &mut Pump,
    opts: &DecodeOptions,
) -> Result<Option<(Vec<u8>, u64)>, Error> {
    loop {
        match pump.progress(opts)? {
            Progress::Done(n) => return Ok(Some(pump.take(n))),
            // (Not returned without a work limit.)
            Progress::Pending => continue,
            Progress::Need(need) => {
                let len = pump.buf.len();
                pump.buf.resize(len + Pump::read_size(need), 0);
                let got = loop {
                    match reader.read(&mut pump.buf[len..]) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == IoErrorKind::Interrupted => continue,
                        Err(e) => {
                            pump.buf.truncate(len);
                            return Err(Error::from(e).or_at(pump.offset + len as u64));
                        }
                    }
                };
                pump.buf.truncate(len + got);
                if got == 0 {
                    pump.eof(opts)?;
                    return Ok(None);
                }
            }
        }
    }
}

/// Reads exactly one data item from `reader`, then requires the end of the
/// stream (trailing bytes are [`ErrorKind::TrailingData`]).
///
/// ```
/// use utilify_cbor::{io, DecodeOptions, Value};
///
/// let v = io::read_value(&[0x82, 0x01, 0x02][..], &DecodeOptions::STRICT)?;
/// assert_eq!(v, Value::from(vec![Value::from(1), Value::from(2)]));
/// # Ok::<(), utilify_cbor::Error>(())
/// ```
pub fn read_value<R: Read>(reader: R, opts: &DecodeOptions) -> Result<Value, Error> {
    let mut r = SequenceReader::with_options(reader, opts.clone());
    let Some(v) = r.read_value()? else {
        return Err(Error::new(ErrorKind::UnexpectedEof, 0));
    };
    r.expect_end()?;
    Ok(v)
}

/// Writes `value` to `writer`.
///
/// Output is produced and written in pieces of at most 64 KiB.
pub fn write_value<W: Write>(
    mut writer: W,
    value: &Value,
    opts: &EncodeOptions,
) -> Result<(), Error> {
    opts.encode_to_writer(value, &mut writer)
}

/// Reads a CBOR sequence (RFC 8742) item by item.
#[derive(Debug)]
pub struct SequenceReader<R> {
    reader: R,
    opts: DecodeOptions,
    pump: Pump,
    failed: bool,
}

impl<R: Read> SequenceReader<R> {
    /// A reader with [`DecodeOptions::STRICT`].
    pub fn new(reader: R) -> Self {
        SequenceReader::with_options(reader, DecodeOptions::STRICT)
    }

    /// A reader with `opts`.
    pub fn with_options(reader: R, opts: DecodeOptions) -> Self {
        let pump = Pump::new(&opts);
        SequenceReader {
            reader,
            opts,
            pump,
            failed: false,
        }
    }

    /// The bytes of the next data item, with its stream offset; `None` at
    /// the end of the stream. Only well-formedness and the limits are
    /// checked.
    pub fn read_raw(&mut self) -> Result<Option<(Vec<u8>, u64)>, Error> {
        next_item(&mut self.reader, &mut self.pump, &self.opts)
    }

    /// The next data item, or `None` at the end of the stream.
    pub fn read_value(&mut self) -> Result<Option<Value>, Error> {
        match self.read_raw()? {
            Some((item, at)) => decode_item(&self.opts, &item, at).map(Some),
            None => Ok(None),
        }
    }

    /// The next data item deserialized as `T`, or `None` at the end of the
    /// stream.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn deserialize<T: serde::de::DeserializeOwned>(&mut self) -> Result<Option<T>, Error> {
        match self.read_raw()? {
            Some((item, at)) => crate::serde_impl::from_slice_with(&item, &self.opts)
                .map(Some)
                .map_err(|e| e.shifted(at)),
            None => Ok(None),
        }
    }

    /// Requires the end of the stream.
    /// Bytes already buffered are trailing data; a trailing byte read here
    /// is kept for the next read.
    pub fn expect_end(&mut self) -> Result<(), Error> {
        if !self.pump.buf.is_empty() {
            return Err(Error::new(ErrorKind::TrailingData, self.pump.offset));
        }
        let mut b = [0u8; 1];
        loop {
            match self.reader.read(&mut b) {
                Ok(0) => return Ok(()),
                Ok(_) => {
                    self.pump.buf.push(b[0]);
                    return Err(Error::new(ErrorKind::TrailingData, self.pump.offset));
                }
                Err(e) if e.kind() == IoErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::from(e).or_at(self.pump.offset)),
            }
        }
    }

    /// The stream offset of the next item.
    pub fn offset(&self) -> u64 {
        self.pump.offset
    }

    /// The options.
    pub fn options(&self) -> &DecodeOptions {
        &self.opts
    }

    /// The reader.
    pub fn get_ref(&self) -> &R {
        &self.reader
    }

    /// The reader. Reading from it directly desynchronizes the sequence.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// The reader, positioned after the last complete item read (bytes of
    /// a partly read item are lost).
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: Read> Iterator for SequenceReader<R> {
    type Item = Result<Value, Error>;

    /// The next item; after an error, `None` (the position in the stream
    /// is no longer known).
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let r = self.read_value().transpose();
        self.failed = matches!(r, Some(Err(_)));
        r
    }
}

/// Writes a CBOR sequence (RFC 8742) item by item.
#[derive(Debug)]
pub struct SequenceWriter<W> {
    writer: W,
    opts: EncodeOptions,
    buf: Vec<u8>,
}

impl<W: Write> SequenceWriter<W> {
    /// A writer encoding with `opts`.
    pub fn new(writer: W, opts: EncodeOptions) -> Self {
        SequenceWriter {
            writer,
            opts,
            buf: Vec::new(),
        }
    }

    /// Writes one item, encoding and writing it in pieces of at most
    /// 64 KiB.
    pub fn write_value(&mut self, value: &Value) -> Result<(), Error> {
        let mut e = crate::encode::ValueEncoder::new(&self.opts, value);
        loop {
            self.buf.clear();
            let done = e.fill(&mut self.buf, crate::encode::STREAM_CHUNK);
            self.writer.write_all(&self.buf)?;
            if done {
                return Ok(());
            }
        }
    }

    /// Serializes one item. With preferred serialization it is written
    /// as it is serialized; other options (deterministic key order,
    /// definite lengths) re-encode it through [`Value`] in memory.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    pub fn serialize<T: serde::Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        crate::serde_impl::to_sink(value, &self.opts, &mut self.writer).map(drop)
    }

    /// Flushes the writer.
    pub fn flush(&mut self) -> Result<(), Error> {
        self.writer.flush()?;
        Ok(())
    }

    /// The writer.
    pub fn get_ref(&self) -> &W {
        &self.writer
    }

    /// The writer.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// The writer.
    pub fn into_inner(self) -> W {
        self.writer
    }
}
