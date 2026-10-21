//! AMF 3 over `std::io`.

use super::{Machine, Value};
use crate::stream::{Pending, read_sync};
use crate::write::IoOut;
use crate::{DecodeOptions, EncodeOptions, Result};

/// Reads one AMF 3 value from `reader`, or `None` if the reader is at its
/// end before the first byte.
///
/// Reads exactly the bytes of the value, so values can follow each other
/// on one stream (each with its own reference tables). Reads are as small
/// as the format's fields: wrap unbuffered readers in a
/// [`BufReader`](std::io::BufReader). Memory grows only with the bytes
/// actually read, whatever lengths the input declares.
///
/// ```
/// use utilify_amf::{amf3, DecodeOptions};
///
/// let mut input: &[u8] = b"\x06\x03a\x04\x01";
/// let opts = DecodeOptions::STRICT;
/// assert_eq!(amf3::read_value(&mut input, &opts)?, Some(amf3::Value::from("a")));
/// assert_eq!(amf3::read_value(&mut input, &opts)?, Some(amf3::Value::Integer(1)));
/// assert_eq!(amf3::read_value(&mut input, &opts)?, None);
/// # Ok::<(), utilify_amf::Error>(())
/// ```
pub fn read_value<R: std::io::Read + ?Sized>(
    reader: &mut R,
    options: &DecodeOptions,
) -> Result<Option<Value>> {
    read_sync(
        reader,
        &mut Machine::new(options.clone()),
        &mut Pending::new(false),
    )
}

/// Writes one AMF 3 value to `writer` (without flushing it). The value is
/// checked first, so one that cannot be encoded writes nothing; then it is
/// written straight to the writer in bounded pieces (wrap unbuffered
/// writers in a [`BufWriter`](std::io::BufWriter)).
pub fn write_value<W: std::io::Write + ?Sized>(
    writer: &mut W,
    value: &Value,
    options: &EncodeOptions,
) -> Result<()> {
    // Checked first, so an unencodable value writes nothing.
    super::encode::check(value, options)?;
    super::Encoder::new(*options).write_value(IoOut(writer), value)
}

/// Reads the bytes of one value (and nothing more), within
/// [`DecodeOptions::max_message_len`], with the externalizable decisions
/// made while reading it.
#[cfg(feature = "serde")]
pub(crate) fn read_value_bytes<R: std::io::Read + ?Sized>(
    reader: &mut R,
    options: &DecodeOptions,
) -> Result<Option<(alloc::vec::Vec<u8>, crate::stream::Decisions)>> {
    let mut pending = Pending::recording(options.max_message_len);
    let mut machine = Machine::new(options.clone());
    machine.record_decisions(true);
    let read = read_sync(reader, &mut machine, &mut pending)?;
    Ok(read.map(|_| (pending.buf, machine.take_decisions())))
}
