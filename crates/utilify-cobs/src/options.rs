//! Encoding and decoding options.

/// Default for [`Options::max_frame_len`]: 1 MiB of decoded data per frame
/// (or `usize::MAX` on targets where `usize` cannot hold 1 MiB).
pub const DEFAULT_MAX_FRAME_LEN: usize = if (usize::MAX as u64) >= (1u64 << 20) {
    (1u64 << 20) as usize
} else {
    usize::MAX
};

/// Which member of the COBS family to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Variant {
    /// Basic COBS (Cheshire & Baker 1999, §III.A–B).
    #[default]
    Cobs,
    /// COBS/R ("Consistent Overhead Byte Stuffing—Reduced", Craig McQueen
    /// 2010): when the final data byte is greater than or equal to the final
    /// code byte it replaces that code byte, saving one byte. Decoders detect
    /// this because the code byte then points past the end of the frame.
    CobsR,
}

/// Encoding and decoding options.
///
/// Start from a preset ([`Options::STANDARD`], [`Options::COBS_R`],
/// [`Options::PAPER_LISTING`]) and adjust it with the `const fn` builder
/// methods.
///
/// ```
/// use utilify_cobs::{Options, encode_to_slice};
/// const FRAMED: Options = Options::STANDARD.delimiter(true);
/// let mut buf = [0u8; 8];
/// let n = encode_to_slice(b"\x11\x22\x00\x33", &mut buf, &FRAMED).unwrap();
/// assert_eq!(&buf[..n], b"\x03\x11\x22\x02\x33\x00");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Options {
    pub(crate) variant: Variant,
    pub(crate) delimiter: bool,
    pub(crate) always_append_phantom: bool,
    pub(crate) lenient: bool,
    pub(crate) skip_empty_frames: bool,
    pub(crate) max_frame_len: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self::STANDARD
    }
}

impl Options {
    /// Strict basic COBS per the paper, with the §III.B optimization (a packet
    /// ending in a 254-byte `0xFF` block gets no trailing `0x01` block), no
    /// frame delimiter on the slice APIs.
    pub const STANDARD: Self = Self {
        variant: Variant::Cobs,
        delimiter: false,
        always_append_phantom: false,
        lenient: false,
        skip_empty_frames: false,
        max_frame_len: DEFAULT_MAX_FRAME_LEN,
    };

    /// Strict COBS/R, no frame delimiter on the slice APIs.
    pub const COBS_R: Self = Self::STANDARD.variant(Variant::CobsR);

    /// Byte-for-byte the output of the paper's Listing 1 (`StuffData`): the
    /// phantom zero is always encoded, so a packet ending in a 254-byte block
    /// gets an extra `0x01`. Decoding is the same as [`Options::STANDARD`].
    pub const PAPER_LISTING: Self = Self::STANDARD.always_append_phantom(true);

    /// Select basic COBS or COBS/R.
    #[must_use]
    pub const fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Frame delimiter for the slice, `Vec`, `bytes` and [`Encoder`]
    /// APIs. When `true`, encoding appends one `0x00` byte and decoding
    /// requires the input to end with exactly one `0x00` (which is removed).
    /// Default `false`.
    ///
    /// Streaming decoders ([`Decoder`], [`FrameDecoder`], the frame readers
    /// and the codec) always split frames at `0x00`, and the frame writers
    /// always append it, whatever this says.
    ///
    /// [`Encoder`]: crate::Encoder
    /// [`Decoder`]: crate::Decoder
    /// [`FrameDecoder`]: crate::FrameDecoder
    #[must_use]
    pub const fn delimiter(mut self, on: bool) -> Self {
        self.delimiter = on;
        self
    }

    /// When `true`, the encoder always encodes the phantom zero, even after a
    /// final 254-byte `0xFF` block (paper Listing 1). When `false` (default),
    /// it applies the optimization of §III.B and omits that trailing `0x01`.
    /// Decoders accept both forms regardless of this setting.
    #[must_use]
    pub const fn always_append_phantom(mut self, on: bool) -> Self {
        self.always_append_phantom = on;
        self
    }

    /// When `true`, the decoder recovers what it can from a damaged or
    /// cut-off packet instead of failing. This goes beyond the paper, which
    /// treats these inputs as invalid:
    ///
    /// - empty input (or an empty frame between two delimiters) decodes to
    ///   nothing instead of [`ErrorKind::Empty`];
    /// - a final code byte that points past the end of the frame yields the
    ///   data bytes that are present, with no implied zero, instead of
    ///   [`ErrorKind::Truncated`] (under [`Variant::CobsR`] such a code is
    ///   already valid, so this case does not arise);
    /// - in streaming decoders, a final frame cut off by the end of input
    ///   is decoded as if the delimiter were there, instead of
    ///   [`ErrorKind::MissingDelimiter`].
    ///
    /// Zero bytes inside the encoded data are still rejected, and valid
    /// input decodes the same either way. Default `false`.
    ///
    /// [`ErrorKind::Empty`]: crate::ErrorKind::Empty
    /// [`ErrorKind::Truncated`]: crate::ErrorKind::Truncated
    /// [`ErrorKind::MissingDelimiter`]: crate::ErrorKind::MissingDelimiter
    #[must_use]
    pub const fn lenient(mut self, on: bool) -> Self {
        self.lenient = on;
        self
    }

    /// When `true`, streaming decoders silently skip empty frames (two
    /// `0x00` delimiters in a row). Senders often emit an extra `0x00`
    /// before each frame to flush line noise; this accepts that. When
    /// `false` (default), an empty frame is [`ErrorKind::Empty`] (or an
    /// empty frame under [`Options::lenient`]). Not used by the slice APIs.
    ///
    /// [`ErrorKind::Empty`]: crate::ErrorKind::Empty
    #[must_use]
    pub const fn skip_empty_frames(mut self, on: bool) -> Self {
        self.skip_empty_frames = on;
        self
    }

    /// Largest decoded frame, in bytes, accepted by the streaming and
    /// framing APIs ([`Decoder`], [`FrameDecoder`], frame readers and
    /// writers, the codec). Longer frames give [`ErrorKind::FrameTooLong`]
    /// and the decoder skips to the next delimiter. Default
    /// [`DEFAULT_MAX_FRAME_LEN`] (1 MiB). Not used by the slice and `Vec`
    /// APIs, whose output is bounded by their input.
    ///
    /// [`Decoder`]: crate::Decoder
    /// [`FrameDecoder`]: crate::FrameDecoder
    /// [`ErrorKind::FrameTooLong`]: crate::ErrorKind::FrameTooLong
    #[must_use]
    pub const fn max_frame_len(mut self, bytes: usize) -> Self {
        self.max_frame_len = bytes;
        self
    }

    /// The selected variant.
    #[must_use]
    pub const fn get_variant(&self) -> Variant {
        self.variant
    }

    /// Whether a frame delimiter is appended / required by the slice APIs.
    #[must_use]
    pub const fn has_delimiter(&self) -> bool {
        self.delimiter
    }

    /// Whether the phantom zero is always encoded.
    #[must_use]
    pub const fn is_always_append_phantom(&self) -> bool {
        self.always_append_phantom
    }

    /// Whether decoding is lenient.
    #[must_use]
    pub const fn is_lenient(&self) -> bool {
        self.lenient
    }

    /// Whether streaming decoders skip empty frames.
    #[must_use]
    pub const fn is_skip_empty_frames(&self) -> bool {
        self.skip_empty_frames
    }

    /// The frame length limit for streaming and framing APIs.
    #[must_use]
    pub const fn get_max_frame_len(&self) -> usize {
        self.max_frame_len
    }
}
