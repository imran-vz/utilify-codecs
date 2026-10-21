//! Extension types (spec "Extension types"): the [`ExtensionType`] trait
//! for application types, implemented here by [`Timestamp`].

use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::fmt;

use crate::error::{DecodeError, DecodeErrorKind};
use crate::time::Timestamp;
use crate::value::Extension;

/// A Rust type stored as a MessagePack extension of one type id.
///
/// Implement it for an application type to get [`Extension::to_typed`] /
/// [`Extension::from_typed`] and, with the `serde` feature, the
/// [`Ext`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/struct.Ext.html) wrapper and the [`ext`](https://docs.rs/utilify-msgpack/latest/utilify_msgpack/ext/index.html) field helper.
/// Application types use ids `0..=127`; `-128..=-1` are reserved by the
/// spec (`-1` is [`Timestamp`]).
///
/// ```
/// use utilify_msgpack::{Extension, ExtensionError, ExtensionType, Payload};
///
/// /// A 2-D point as two big-endian `i16`s in extension type 5.
/// #[derive(Debug, PartialEq)]
/// struct Point(i16, i16);
///
/// impl ExtensionType for Point {
///     const TYPE_ID: i8 = 5;
///     fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
///         out.write(&self.0.to_be_bytes())?;
///         out.write(&self.1.to_be_bytes())
///     }
///     fn from_payload(data: &[u8]) -> Result<Self, ExtensionError> {
///         match data {
///             [a, b, c, d] => Ok(Point(i16::from_be_bytes([*a, *b]), i16::from_be_bytes([*c, *d]))),
///             _ => Err(ExtensionError::new("a point is 4 bytes")),
///         }
///     }
/// }
///
/// let e = Extension::from_typed(&Point(1, -1)).unwrap();
/// assert_eq!(e, Extension::new(5, vec![0, 1, 0xff, 0xff]));
/// assert_eq!(e.to_typed::<Point>().unwrap(), Point(1, -1));
/// assert!(Extension::new(5, vec![1]).to_typed::<Point>().is_err());
/// ```
pub trait ExtensionType: Sized {
    /// The extension type id.
    const TYPE_ID: i8;

    /// Writes the payload (the extension's data bytes) to `out`, in as
    /// many pieces as convenient, propagating its errors (a write fails
    /// once a size limit is reached).
    ///
    /// Serializing an `Ext` (serde feature) calls this twice, once to measure
    /// and hash the payload (nothing is stored) and once to emit it, so it
    /// must write the same bytes every time. This crate's serializer stages
    /// the emitted payload (within `EncodeOptions::max_message_len`) and
    /// writes the extension once it is complete and checked.
    fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError>;

    /// Parses a payload of this type.
    fn from_payload(data: &[u8]) -> Result<Self, ExtensionError>;
}

/// Where an [`ExtensionType`] writes its payload: a sink that may refuse
/// bytes beyond a size limit (an extension holds at most `2^32 - 1`).
pub struct Payload<'a> {
    sink: &'a mut dyn FnMut(&[u8]) -> Result<(), ExtensionError>,
    len: usize,
}

impl<'a> Payload<'a> {
    pub(crate) fn new(sink: &'a mut dyn FnMut(&[u8]) -> Result<(), ExtensionError>) -> Self {
        Payload { sink, len: 0 }
    }

    /// Writes `bytes`; an error means the payload cannot be accepted (stop
    /// and return it).
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), ExtensionError> {
        (self.sink)(bytes)?;
        self.len += bytes.len();
        Ok(())
    }

    /// Bytes written so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// `true` before anything is written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl core::fmt::Debug for Payload<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Payload").field("len", &self.len).finish()
    }
}

/// An extension payload that its [`ExtensionType`] rejected.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExtensionError {
    message: Box<str>,
}

impl ExtensionError {
    /// An error with a message.
    #[must_use]
    pub fn new(message: impl fmt::Display) -> Self {
        ExtensionError {
            message: message.to_string().into_boxed_str(),
        }
    }

    /// The message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for ExtensionError {}

impl Extension {
    /// An extension of `type_id` with `data`.
    #[must_use]
    pub fn new(type_id: i8, data: Vec<u8>) -> Self {
        Extension { type_id, data }
    }

    /// The extension as `T`: a [`DecodeErrorKind::InvalidExtension`] error
    /// (no offset) if the type id differs or `T` rejects the payload.
    pub fn to_typed<T: ExtensionType>(&self) -> Result<T, DecodeError> {
        typed(self.type_id, &self.data)
    }

    /// `value` as an extension of type `T::TYPE_ID`, or the error of its
    /// [`ExtensionType::write_payload`] (including a payload beyond the
    /// spec's `2^32 - 1` bytes).
    pub fn from_typed<T: ExtensionType>(value: &T) -> Result<Self, ExtensionError> {
        let mut data = Vec::new();
        let mut sink = |bytes: &[u8]| {
            if data.len() + bytes.len() > u32::MAX as usize {
                return Err(ExtensionError::new(
                    "extension payload longer than 2^32-1 bytes",
                ));
            }
            data.extend_from_slice(bytes);
            Ok(())
        };
        value.write_payload(&mut Payload::new(&mut sink))?;
        Ok(Extension {
            type_id: T::TYPE_ID,
            data,
        })
    }
}

/// `data` of extension `type_id` as `T`.
pub(crate) fn typed<T: ExtensionType>(type_id: i8, data: &[u8]) -> Result<T, DecodeError> {
    let invalid = |msg: &dyn fmt::Display| DecodeError::invalid_extension(type_id, msg);
    if type_id != T::TYPE_ID {
        return Err(invalid(&format_args!(
            "expected extension type {}",
            T::TYPE_ID
        )));
    }
    T::from_payload(data).map_err(|e| invalid(&e))
}

/// The spec's timestamp extension (type -1, 4, 8 or 12 bytes).
impl ExtensionType for Timestamp {
    const TYPE_ID: i8 = -1;

    fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
        let mut buf = [0u8; 12];
        out.write(crate::encode::timestamp_payload(*self, &mut buf))
    }

    fn from_payload(data: &[u8]) -> Result<Self, ExtensionError> {
        crate::decode::parse_timestamp(data, 0).map_err(|e| match e.kind() {
            DecodeErrorKind::TimestampNanosecondsOutOfRange { nanoseconds } => ExtensionError::new(
                format_args!("timestamp nanoseconds {nanoseconds} exceed 999999999"),
            ),
            _ => ExtensionError::new(format_args!(
                "timestamp payload of {} bytes; expected 4, 8 or 12",
                data.len()
            )),
        })
    }
}
