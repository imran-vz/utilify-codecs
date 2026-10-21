//! Resource limits for APIs that acquire their input (readers, serde).

/// Limits applied by every API that reads its input from somewhere else:
/// the `*_from_reader` functions and the serde helpers.
///
/// Slice and `&str` APIs take input that is already in memory and apply no
/// limit; check `input.len()` before decoding untrusted text with them.
///
/// Base58 conversion is superlinear (one big integer), so the limit bounds
/// time as well as memory: in release builds 1 MiB decodes in about 0.4 s
/// and encodes in about 0.9 s.
///
/// ```
/// use utilify_base58::Limits;
///
/// const SMALL: Limits = Limits::new().with_max_input_len(128);
/// assert_eq!(SMALL.max_input_len(), 128);
/// assert_eq!(Limits::default().max_input_len(), 1 << 20);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    max_input_len: usize,
}

impl Limits {
    /// The default limits: `max_input_len` = 1 MiB (1,048,576 bytes).
    pub const DEFAULT: Self = Self {
        max_input_len: 1 << 20,
    };

    /// The default limits (same as [`Limits::DEFAULT`]).
    #[must_use]
    pub const fn new() -> Self {
        Self::DEFAULT
    }

    /// Sets the maximum input length in bytes (encoded text when decoding,
    /// raw bytes when encoding). `usize::MAX` disables the limit.
    #[must_use]
    pub const fn with_max_input_len(mut self, max_input_len: usize) -> Self {
        self.max_input_len = max_input_len;
        self
    }

    /// The maximum input length in bytes.
    #[must_use]
    pub const fn max_input_len(&self) -> usize {
        self.max_input_len
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
