//! TLV framing for `tokio_util::codec` (feature `tokio-util`).

use bytes::{Bytes, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

use crate::core::{Core, Step};
use crate::error::{Error, ErrorKind, Result};
use crate::options::DecodeOptions;
use crate::reader::Reader;

/// Frames a byte stream into complete top-level elements, each validated
/// under the options' rules (definite and, under BER and CER, indefinite
/// lengths). Each frame is the element's full encoding, at most
/// [`DecodeOptions::max_element_len`] bytes. Work is linear in the input
/// however it is split into reads.
///
/// As an `Encoder` it checks that each item is exactly one valid element
/// (within `max_element_len`, so the decoder accepts it) and appends it;
/// on error the destination is unchanged.
///
/// ```
/// use bytes::BytesMut;
/// use tokio_util::codec::Decoder;
/// use utilify_asn1::{DecodeOptions, codec::ElementCodec};
/// let mut codec = ElementCodec::new(DecodeOptions::der());
/// let mut buf = BytesMut::from(&[0x30, 0x03, 0x02][..]);
/// assert_eq!(codec.decode(&mut buf)?, None); // incomplete
/// buf.extend_from_slice(&[0x01, 0x07, 0x05]);
/// assert_eq!(codec.decode(&mut buf)?.as_deref(), Some(&[0x30, 0x03, 0x02, 0x01, 0x07][..]));
/// assert_eq!(&buf[..], [0x05]);
/// # Ok::<(), utilify_asn1::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct ElementCodec {
    opts: DecodeOptions,
    core: Option<Core>,
}

impl ElementCodec {
    /// A codec decoding and checking elements under `options`.
    #[must_use]
    pub fn new(options: DecodeOptions) -> ElementCodec {
        ElementCodec {
            opts: options,
            core: None,
        }
    }

    /// The options in use.
    #[must_use]
    pub fn options(&self) -> &DecodeOptions {
        &self.opts
    }

    fn run(&mut self, src: &mut BytesMut, eof: bool) -> Result<Option<Bytes>> {
        if eof && src.is_empty() && self.core.is_none() {
            return Ok(None);
        }
        let opts = self.opts;
        let core = self.core.get_or_insert_with(|| Core::new(opts, 0, false));
        loop {
            let step = match core.step(src, 0, eof) {
                Ok(s) => s,
                Err(e) => {
                    self.core = None;
                    return Err(e);
                }
            };
            let limit = self.opts.max_element_len as u64;
            let too_long = || {
                Error::at(
                    ErrorKind::LengthLimit,
                    0,
                    "element longer than max_element_len",
                )
            };
            match step {
                Step::Event(_) => {
                    // The limit applies to the bytes decoded so far, so it
                    // holds however the input is split.
                    if core.position() > limit {
                        self.core = None;
                        return Err(too_long());
                    }
                    if core.at_top() {
                        let n = core.position() as usize;
                        self.core = None;
                        return Ok(Some(src.split_to(n).freeze()));
                    }
                }
                Step::Need(upto) => {
                    if upto > limit {
                        self.core = None;
                        return Err(too_long());
                    }
                    // Received bytes drive the buffer's growth, not the
                    // length a header claims: nothing is reserved here.
                    return Ok(None);
                }
                Step::Busy => {}
                Step::Done => {
                    self.core = None;
                    return Ok(None);
                }
            }
        }
    }

    fn check(&self, item: &[u8]) -> Result<()> {
        // The same limit as the decoder, before touching the destination.
        if item.len() > self.opts.max_element_len {
            return Err(Error::new(
                ErrorKind::LengthLimit,
                None,
                "item longer than max_element_len",
            ));
        }
        let mut r = Reader::new(item, &self.opts);
        match r.read_raw()? {
            Some(e) if e.len() == item.len() => Ok(()),
            _ => Err(Error::new(
                ErrorKind::InvalidInput,
                None,
                "item is not exactly one element",
            )),
        }
    }
}

impl Default for ElementCodec {
    fn default() -> ElementCodec {
        ElementCodec::new(DecodeOptions::default())
    }
}

impl Decoder for ElementCodec {
    type Item = Bytes;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Bytes>> {
        self.run(src, false)
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Bytes>> {
        self.run(src, true)
    }
}

impl Encoder<&[u8]> for ElementCodec {
    type Error = Error;

    fn encode(&mut self, item: &[u8], dst: &mut BytesMut) -> Result<()> {
        self.check(item)?;
        dst.extend_from_slice(item);
        Ok(())
    }
}

impl Encoder<Bytes> for ElementCodec {
    type Error = Error;

    fn encode(&mut self, item: Bytes, dst: &mut BytesMut) -> Result<()> {
        self.encode(&item[..], dst)
    }
}

impl Encoder<alloc::vec::Vec<u8>> for ElementCodec {
    type Error = Error;

    fn encode(&mut self, item: alloc::vec::Vec<u8>, dst: &mut BytesMut) -> Result<()> {
        self.encode(&item[..], dst)
    }
}
