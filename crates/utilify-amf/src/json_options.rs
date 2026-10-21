//! JSON in and out for a chosen format (feature `utilify-js-json`).

use alloc::vec::Vec;

use crate::{DecodeOptions, EncodeOptions, Format, Result, amf0, amf3, json};

/// Options for [`decode_to_json`] and [`encode_from_json`]: the format and
/// the decoder, encoder and JSON-conversion options.
///
/// ```
/// use utilify_amf::{decode_to_json, encode_from_json, JsonOptions};
///
/// let json = utilify_js_json::parse(r#"{"list":[1,2,"x"],"ok":true}"#)?;
/// let bytes = encode_from_json(&json, &JsonOptions::AMF3)?;
/// assert_eq!(decode_to_json(&bytes, &JsonOptions::AMF3)?, json);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct JsonOptions {
    format: Format,
    decode: DecodeOptions,
    encode: EncodeOptions,
    to_json: json::ToJsonOptions,
}

impl JsonOptions {
    /// AMF 0, strict decoding, data as JSON.
    pub const AMF0: JsonOptions = JsonOptions::new(Format::Amf0);
    /// AMF 3, strict decoding, data as JSON.
    pub const AMF3: JsonOptions = JsonOptions::new(Format::Amf3);

    /// Options for a format: [`DecodeOptions::STRICT`],
    /// [`EncodeOptions::DEFAULT`] and [`json::ToJsonOptions::DEFAULT`].
    #[must_use]
    pub const fn new(format: Format) -> JsonOptions {
        JsonOptions {
            format,
            decode: DecodeOptions::STRICT,
            encode: EncodeOptions::DEFAULT,
            to_json: json::ToJsonOptions::DEFAULT,
        }
    }

    /// Decoder options.
    #[must_use]
    pub fn decode_options(mut self, options: DecodeOptions) -> Self {
        self.decode = options;
        self
    }

    /// Encoder options.
    #[must_use]
    pub const fn encode_options(mut self, options: EncodeOptions) -> Self {
        self.encode = options;
        self
    }

    /// Limits of the AMF-to-JSON conversion.
    #[must_use]
    pub const fn to_json_options(mut self, options: json::ToJsonOptions) -> Self {
        self.to_json = options;
        self
    }

    /// The format.
    #[must_use]
    pub const fn format(&self) -> Format {
        self.format
    }
}

/// Decodes one AMF value (the whole input) and converts it to JSON
/// ([`json::amf0_to_json_with`], [`json::amf3_to_json_with`]).
pub fn decode_to_json(input: &[u8], options: &JsonOptions) -> Result<utilify_js_json::Value> {
    match options.format {
        Format::Amf0 => json::amf0_to_json_with(
            &amf0::decode_with(input, &options.decode)?,
            &options.to_json,
        ),
        Format::Amf3 => json::amf3_to_json_with(
            &amf3::decode_with(input, &options.decode)?,
            &options.to_json,
        ),
    }
}

/// Converts JSON to AMF ([`json::amf0_from_json`], [`json::amf3_from_json`])
/// and encodes it.
pub fn encode_from_json(value: &utilify_js_json::Value, options: &JsonOptions) -> Result<Vec<u8>> {
    match options.format {
        Format::Amf0 => amf0::encode_with(&json::amf0_from_json(value)?, &options.encode),
        Format::Amf3 => amf3::encode_with(&json::amf3_from_json(value)?, &options.encode),
    }
}
