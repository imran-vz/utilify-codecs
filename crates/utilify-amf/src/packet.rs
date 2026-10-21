//! AMF packets (AMF 0 §4): the envelope of Flash Remoting requests and
//! responses over HTTP.
//!
//! ```text
//! amf-packet   = version header-count *(header-type) message-count *(message-type)
//! header-type  = header-name must-understand header-length value-type
//! message-type = target-uri response-uri message-length value-type
//! ```
//!
//! Every header and message value is an AMF 0 value (switching to AMF 3
//! with the AVM+ marker in version 3 packets) with its own reference
//! tables. The length fields are checked against the values unless they
//! are `0xFFFFFFFF` ("unknown") or
//! [`DecodeOptions::check_packet_lengths`] is off; the encoder writes the
//! real lengths.
//!
//! ```
//! use utilify_amf::packet::{self, Message, Packet};
//! use utilify_amf::amf0::Value;
//!
//! let request = Packet {
//!     version: 3,
//!     headers: vec![],
//!     messages: vec![Message {
//!         target_uri: "echo".into(),
//!         response_uri: "/1".into(),
//!         value: Value::from(vec![Value::from("hello")]),
//!     }],
//! };
//! let bytes = packet::encode(&request)?;
//! assert_eq!(packet::decode(&bytes)?, request);
//! # Ok::<(), utilify_amf::Error>(())
//! ```

use alloc::string::String;
use alloc::vec::Vec;

use crate::amf0::{self, encode::write_utf8};
use crate::read::{Cursor, Short, Step};
use crate::{DecodeOptions, EncodeOptions, Error, ErrorKind, Result};

/// The length field value meaning "unknown" (AMF 0 §4.1).
pub const UNKNOWN_LENGTH: u32 = 0xFFFF_FFFF;

/// An AMF packet.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Packet {
    /// The version: 0 (AMF 0) or 3 (AMF 3, Flash Player 9 and later).
    pub version: u16,
    /// Context headers.
    pub headers: Vec<Header>,
    /// Messages (requests or responses).
    pub messages: Vec<Message>,
}

/// A packet header.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Header {
    /// The header name.
    pub name: String,
    /// Whether the receiver must understand the header to process the
    /// packet (any non-zero byte reads as `true`).
    pub must_understand: bool,
    /// The header value.
    pub value: amf0::Value,
}

/// A packet message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    /// The target: the remote operation of a request, or
    /// `"<response URI>/onResult"` / `"/onStatus"` in a response.
    pub target_uri: String,
    /// Where the response goes (requests), often empty in responses.
    pub response_uri: String,
    /// The message body: the arguments of a request (usually a strict
    /// array) or the result.
    pub value: amf0::Value,
}

/// Decodes a packet that spans all of `input`, with
/// [`DecodeOptions::STRICT`].
pub fn decode(input: &[u8]) -> Result<Packet> {
    decode_with(input, &DecodeOptions::STRICT)
}

/// Decodes a packet that spans all of `input`.
pub fn decode_with(input: &[u8], options: &DecodeOptions) -> Result<Packet> {
    let mut cur = Cursor::new(input, 0);
    let packet = read_packet(&mut cur, options).map_err(Short::into_error)?;
    if cur.remaining() != 0 {
        return Err(Error::at(ErrorKind::TrailingBytes, cur.offset()));
    }
    Ok(packet)
}

fn read_packet(cur: &mut Cursor<'_>, options: &DecodeOptions) -> Step<Packet> {
    let lossy = options.lossy_utf8;
    let mut machine = amf0::Machine::new(options.clone());
    let at = cur.offset();
    let version = cur.u16()?;
    if version != 0 && version != 3 {
        return Err(Error::at(ErrorKind::UnsupportedVersion { version }, at).into());
    }
    let mut value = |cur: &mut Cursor<'_>| -> Step<amf0::Value> {
        let len_at = cur.offset();
        let declared = cur.u32()?;
        let start = cur.offset();
        let v = machine.run(cur);
        // Each header and body value has its own reference tables.
        machine.reset();
        let v = v?;
        let actual = cur.offset() - start;
        if options.check_packet_lengths
            && declared != UNKNOWN_LENGTH
            && u64::from(declared) != actual
        {
            return Err(Error::at(ErrorKind::LengthMismatch { declared, actual }, len_at).into());
        }
        Ok(v)
    };
    let count = cur.u16()?;
    let mut headers = Vec::with_capacity(usize::from(count).min(16));
    for _ in 0..count {
        let len = cur.u16()?;
        let name = cur.utf8_owned(len.into(), lossy)?;
        let must_understand = cur.u8()? != 0;
        headers.push(Header {
            name,
            must_understand,
            value: value(cur)?,
        });
    }
    let count = cur.u16()?;
    let mut messages = Vec::with_capacity(usize::from(count).min(16));
    for _ in 0..count {
        let len = cur.u16()?;
        let target_uri = cur.utf8_owned(len.into(), lossy)?;
        let len = cur.u16()?;
        let response_uri = cur.utf8_owned(len.into(), lossy)?;
        messages.push(Message {
            target_uri,
            response_uri,
            value: value(cur)?,
        });
    }
    Ok(Packet {
        version,
        headers,
        messages,
    })
}

/// Encodes a packet with [`EncodeOptions::DEFAULT`].
pub fn encode(packet: &Packet) -> Result<Vec<u8>> {
    encode_with(packet, &EncodeOptions::DEFAULT)
}

/// Encodes a packet. The version must be 0 or 3, as the decoder requires
/// ([`ErrorKind::UnsupportedVersion`] otherwise).
pub fn encode_with(packet: &Packet, options: &EncodeOptions) -> Result<Vec<u8>> {
    if packet.version != 0 && packet.version != 3 {
        return Err(Error::new(ErrorKind::UnsupportedVersion {
            version: packet.version,
        }));
    }
    let mut out = Vec::new();
    let value = |out: &mut Vec<u8>, v: &amf0::Value| -> Result<()> {
        let bytes = amf0::encode_with(v, options)?;
        let len = u32::try_from(bytes.len())
            .ok()
            .filter(|&n| n != UNKNOWN_LENGTH)
            .ok_or_else(|| Error::unencodable("packet value of 2^32 - 1 bytes or more"))?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&bytes);
        Ok(())
    };
    out.extend_from_slice(&packet.version.to_be_bytes());
    let count = u16::try_from(packet.headers.len())
        .map_err(|_| Error::unencodable("more than 65535 packet headers"))?;
    out.extend_from_slice(&count.to_be_bytes());
    for h in &packet.headers {
        write_utf8(&mut out, &h.name, "header name longer than 65535 bytes")?;
        out.push(u8::from(h.must_understand));
        value(&mut out, &h.value)?;
    }
    let count = u16::try_from(packet.messages.len())
        .map_err(|_| Error::unencodable("more than 65535 packet messages"))?;
    out.extend_from_slice(&count.to_be_bytes());
    for m in &packet.messages {
        write_utf8(
            &mut out,
            &m.target_uri,
            "target URI longer than 65535 bytes",
        )?;
        write_utf8(
            &mut out,
            &m.response_uri,
            "response URI longer than 65535 bytes",
        )?;
        value(&mut out, &m.value)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn h(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn packet_layout_4_1() {
        // Version 0; header "a", must-understand, length 1, null; one
        // message "t" -> "/1", length 9, number 1.
        let bytes = h(
            "0000 0001 0001 61 01 00000001 05 0001 0001 74 0002 2F31 00000009 00 3FF0000000000000",
        );
        let p = decode(&bytes).unwrap();
        assert_eq!(p.version, 0);
        assert_eq!(p.headers[0].name, "a");
        assert!(p.headers[0].must_understand);
        assert_eq!(p.headers[0].value, amf0::Value::Null);
        assert_eq!(p.messages[0].target_uri, "t");
        assert_eq!(p.messages[0].response_uri, "/1");
        assert_eq!(p.messages[0].value, amf0::Value::Number(1.0));
        assert_eq!(encode(&p).unwrap(), bytes);
    }

    #[test]
    fn lengths_versions_and_tables() {
        // Unknown length passes; a wrong one fails unless unchecked.
        let unknown = h("0003 0000 0001 0000 0000 FFFFFFFF 05");
        assert_eq!(
            decode(&unknown).unwrap().messages[0].value,
            amf0::Value::Null
        );
        let wrong = h("0003 0000 0001 0000 0000 00000002 05");
        let e = decode(&wrong).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::LengthMismatch {
                declared: 2,
                actual: 1
            }
        );
        assert_eq!(e.offset(), Some(10));
        let lax = DecodeOptions::STRICT.check_packet_lengths(false);
        assert!(decode_with(&wrong, &lax).is_ok());
        let e = decode(&h("0001 0000 0000")).unwrap_err();
        assert_eq!(e.kind(), &ErrorKind::UnsupportedVersion { version: 1 });
        // Each message has its own tables: a reference to the first
        // message's object is invalid in the second.
        let two = h("0000 0000 0002 0000 0000 00000004 03 0000 09 0000 0000 00000003 07 0000");
        let e = decode(&two).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::InvalidReference {
                table: crate::TableKind::Amf0Object,
                index: 0
            }
        );
        assert!(decode(&h("0000 0000 0000 00")).unwrap_err().kind() == &ErrorKind::TrailingBytes);
    }
}
