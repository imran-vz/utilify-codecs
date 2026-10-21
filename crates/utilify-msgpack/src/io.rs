//! Reading MessagePack objects from [`std::io::Read`] streams.

use std::io::{ErrorKind, Read};

use alloc::vec::Vec;

use crate::decode::DecodeOptions;
use crate::error::{DecodeError, DecodeErrorKind};
use crate::frame::MessageBuf;
use crate::value::Value;

/// Reads the bytes of exactly one object, or `None` at a clean end of
/// input. Offsets in errors are relative to the object's start.
pub(crate) fn read_message<R: Read + ?Sized>(
    r: &mut R,
    opts: &DecodeOptions,
) -> Result<Option<Vec<u8>>, DecodeError> {
    let mut msg = MessageBuf::new(opts);
    loop {
        let at = msg.len();
        let Some(buf) = msg.want()? else {
            return Ok(Some(msg.into_bytes()));
        };
        let got = loop {
            match r.read(buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(DecodeError::io(e, at)),
            }
        };
        msg.got(got);
        if got == 0 {
            return match msg.eof() {
                None => Ok(None),
                Some(e) => Err(e),
            };
        }
    }
}

impl DecodeOptions {
    /// Reads and decodes one object from `reader`, consuming exactly its
    /// bytes (nothing after it is read). At most
    /// [`max_message_len`](Self::max_message_len) bytes are buffered; an
    /// empty stream is [`DecodeErrorKind::UnexpectedEnd`].
    ///
    /// Each object header is a separate `read` call, so wrap unbuffered
    /// readers in a [`std::io::BufReader`] (which may read ahead).
    pub fn decode_from_reader<R: Read + ?Sized>(
        &self,
        reader: &mut R,
    ) -> Result<Value, DecodeError> {
        match read_message(reader, self)? {
            Some(bytes) => self.decode(&bytes),
            None => Err(DecodeError::new(DecodeErrorKind::UnexpectedEnd, 0)),
        }
    }
}

/// Reads and decodes one object from `reader` with the strict
/// [`DecodeOptions`] (see [`DecodeOptions::decode_from_reader`]).
///
/// ```
/// let mut input: &[u8] = &[0x92, 0x01, 0xc0, 0xc3];
/// let v = utilify_msgpack::decode_from_reader(&mut input).unwrap();
/// assert_eq!(v, utilify_msgpack::Value::from(vec![1.into(), utilify_msgpack::Value::Nil]));
/// assert_eq!(input, [0xc3]); // the next object is left unread
/// ```
pub fn decode_from_reader<R: Read + ?Sized>(reader: &mut R) -> Result<Value, DecodeError> {
    DecodeOptions::STRICT.decode_from_reader(reader)
}

/// A stream of concatenated MessagePack objects ("MessagePack stream")
/// read one at a time from a [`Read`]er, as an iterator of values.
///
/// Errors carry offsets from the start of the stream. A clean end of input
/// between objects ends the iteration; the first error ends it too, since
/// the stream cannot be resynchronised.
///
/// ```
/// use utilify_msgpack::{Value, ValueReader};
///
/// let input: &[u8] = &[0x01, 0xa1, b'x', 0x90];
/// let values: Vec<Value> = ValueReader::new(input).collect::<Result<_, _>>().unwrap();
/// assert_eq!(values, [Value::from(1), Value::from("x"), Value::from(Vec::<Value>::new())]);
/// ```
#[derive(Debug)]
pub struct ValueReader<R> {
    reader: R,
    opts: DecodeOptions,
    position: usize,
    done: bool,
}

impl<R: Read> ValueReader<R> {
    /// A reader with the strict [`DecodeOptions`].
    pub fn new(reader: R) -> Self {
        Self::with_options(reader, DecodeOptions::STRICT)
    }

    /// A reader with `opts` (each object is limited by
    /// [`DecodeOptions::max_message_len`]).
    pub fn with_options(reader: R, opts: DecodeOptions) -> Self {
        ValueReader {
            reader,
            opts,
            position: 0,
            done: false,
        }
    }

    /// The next object, or `None` at a clean end of input. After an error or
    /// the end, the iterator yields nothing more; this method still reads.
    pub fn read_value(&mut self) -> Result<Option<Value>, DecodeError> {
        let base = self.position;
        let r = read_message(&mut self.reader, &self.opts)
            .and_then(|m| {
                m.map(|bytes| {
                    self.position += bytes.len();
                    self.opts.decode(&bytes)
                })
                .transpose()
            })
            .map_err(|e| e.shifted(base));
        if !matches!(r, Ok(Some(_))) {
            self.done = true;
        }
        r
    }

    /// Bytes consumed from the stream so far.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.reader
    }

    /// The underlying reader, mutably (reading from it desynchronises the
    /// stream unless done between objects).
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// The underlying reader.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: Read> Iterator for ValueReader<R> {
    type Item = Result<Value, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        self.read_value().transpose()
    }
}

impl<R: Read> core::iter::FusedIterator for ValueReader<R> {}
