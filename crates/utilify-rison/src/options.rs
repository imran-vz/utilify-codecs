//! Decoder and encoder settings.

use alloc::string::String;

use crate::{Error, ErrorKind, Value};

/// The three forms of the specification's "Variations" section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Form {
    /// Plain Rison: any value, e.g. `(a:1,b:!(x,y))`.
    #[default]
    Rison,
    /// O-Rison: the members of an object without the surrounding `()`, e.g.
    /// `a:1,b:!(x,y)`. The empty string is the empty object.
    ORison,
    /// A-Rison: the elements of an array without the surrounding `!()`, e.g.
    /// `x,y,(a:1)`. The empty string is the empty array.
    ARison,
}

/// The default nesting limit for decoding into a [`Value`]: 1024 objects
/// and arrays deep.
pub const DEFAULT_MAX_DEPTH: usize = 1024;

/// The default nesting limit for the serde paths (`from_str`, `to_string`,
/// …), whose `Serialize` / `Deserialize` implementations recurse on the call
/// stack: 128 levels, which fit a 512 KiB stack.
pub const DEFAULT_RECURSION_LIMIT: usize = 128;

/// The default input size limit for readers (`decode_reader`,
/// `from_reader`): 16 MiB.
pub const DEFAULT_MAX_INPUT_LEN: usize = 16 * 1024 * 1024;

/// Decoder settings. Start from [`DecodeOptions::SPEC`] (or `default()`)
/// and adjust with the builder methods.
///
/// ```
/// use utilify_rison::{DecodeOptions, Form, Value};
///
/// let opts = DecodeOptions::SPEC.form(Form::ARison).max_depth(8);
/// assert_eq!(opts.decode("1,a")?, Value::from_iter([Value::from(1), Value::from("a")]));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodeOptions {
    pub(crate) form: Form,
    pub(crate) max_depth: usize,
    pub(crate) recursion_limit: usize,
    pub(crate) max_input_len: usize,
}

impl DecodeOptions {
    /// Strict Rison per the specification, with the default limits
    /// ([`DEFAULT_MAX_DEPTH`], [`DEFAULT_RECURSION_LIMIT`],
    /// [`DEFAULT_MAX_INPUT_LEN`]).
    pub const SPEC: Self = Self {
        form: Form::Rison,
        max_depth: DEFAULT_MAX_DEPTH,
        recursion_limit: DEFAULT_RECURSION_LIMIT,
        max_input_len: DEFAULT_MAX_INPUT_LEN,
    };

    /// Same as [`DecodeOptions::SPEC`].
    #[must_use]
    pub const fn new() -> Self {
        Self::SPEC
    }

    /// Sets the form (Rison, O-Rison or A-Rison).
    #[must_use]
    pub const fn form(mut self, form: Form) -> Self {
        self.form = form;
        self
    }

    /// Sets the maximum nesting depth of objects and arrays (the implied
    /// container of O-Rison and A-Rison counts as one level). Decoding into
    /// a [`Value`] never uses the call stack for nesting, so any limit is
    /// safe there; the limit bounds the work done on hostile input. The
    /// serde paths use the smaller of this and
    /// [`recursion_limit`](Self::recursion_limit).
    #[must_use]
    pub const fn max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Sets the nesting limit for serde deserialisation, which recurses on
    /// the call stack (default [`DEFAULT_RECURSION_LIMIT`]). Raise it only
    /// with a stack to match.
    #[must_use]
    pub const fn recursion_limit(mut self, limit: usize) -> Self {
        self.recursion_limit = limit;
        self
    }

    /// Sets the most bytes the reader entry points read before failing with
    /// [`ErrorKind::InputTooLarge`] (default [`DEFAULT_MAX_INPUT_LEN`]).
    #[must_use]
    pub const fn max_input_len(mut self, len: usize) -> Self {
        self.max_input_len = len;
        self
    }

    /// The configured form.
    #[must_use]
    pub const fn get_form(&self) -> Form {
        self.form
    }

    /// The depth limit for serde paths.
    #[cfg(feature = "serde")]
    pub(crate) const fn serde_depth(&self) -> usize {
        if self.max_depth < self.recursion_limit {
            self.max_depth
        } else {
            self.recursion_limit
        }
    }

    /// Decodes `input` into a [`Value`].
    pub fn decode(&self, input: &str) -> Result<Value, Error> {
        crate::decode::decode(input, self)
    }

    /// Decodes UTF-8 bytes into a [`Value`]; fails with
    /// [`ErrorKind::InvalidUtf8`] at the first bad byte.
    pub fn decode_slice(&self, input: &[u8]) -> Result<Value, Error> {
        self.decode(crate::utf8(input)?)
    }

    /// Reads all of `reader` (at most [`max_input_len`](Self::max_input_len)
    /// bytes) and decodes it into a [`Value`].
    #[cfg(feature = "std")]
    pub fn decode_reader<R: std::io::Read>(&self, reader: R) -> Result<Value, Error> {
        let buf = crate::read_limited(reader, self.max_input_len)?;
        self.decode_slice(&buf)
    }
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self::SPEC
    }
}

/// Encoder settings. Start from [`EncodeOptions::SPEC`] (or `default()`)
/// and adjust with the builder methods.
///
/// ```
/// use utilify_rison::{EncodeOptions, Form, Value};
///
/// let v: Value = "(q:'a b',start:10)".parse()?;
/// let opts = EncodeOptions::SPEC.form(Form::ORison);
/// assert_eq!(opts.encode(&v)?, "q:'a b',start:10");
/// assert_eq!(opts.uri(true).encode(&v)?, "q:'a+b',start:10");
/// # Ok::<(), utilify_rison::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncodeOptions {
    pub(crate) form: Form,
    pub(crate) sort_keys: bool,
    pub(crate) uri: bool,
    pub(crate) max_depth: usize,
    pub(crate) recursion_limit: usize,
}

impl EncodeOptions {
    /// Rison per the specification: keys sorted, no URI encoding, nesting
    /// limits [`DEFAULT_MAX_DEPTH`] (values) and [`DEFAULT_RECURSION_LIMIT`]
    /// (serde) — the same as [`DecodeOptions::SPEC`], so the output always
    /// decodes with the default decoder.
    pub const SPEC: Self = Self {
        form: Form::Rison,
        sort_keys: true,
        uri: false,
        max_depth: DEFAULT_MAX_DEPTH,
        recursion_limit: DEFAULT_RECURSION_LIMIT,
    };

    /// Same as [`EncodeOptions::SPEC`].
    #[must_use]
    pub const fn new() -> Self {
        Self::SPEC
    }

    /// Sets the form (Rison, O-Rison or A-Rison).
    #[must_use]
    pub const fn form(mut self, form: Form) -> Self {
        self.form = form;
        self
    }

    /// Whether to write object keys sorted (UTF-16 code unit order, as the
    /// specification's "object keys should be lexically sorted when
    /// encoding" is done by JavaScript's `sort()`). On by default.
    ///
    /// A [`Map`](crate::Map) is always kept sorted, so this only changes
    /// [`Value`] output for keys with supplementary-plane characters. For
    /// serde, off means keys are written in the order `Serialize` gives
    /// them, streaming, without building a [`Value`] first. The output is
    /// valid Rison either way.
    #[must_use]
    pub const fn sort_keys(mut self, sort_keys: bool) -> Self {
        self.sort_keys = sort_keys;
        self
    }

    /// Whether to percent-encode the output for a URI query component (see
    /// [`uri_encode`](crate::uri_encode)).
    #[must_use]
    pub const fn uri(mut self, uri: bool) -> Self {
        self.uri = uri;
        self
    }

    /// Sets the nesting limit for encoding a [`Value`] (default
    /// [`DEFAULT_MAX_DEPTH`], the decoder's default): a deeper value fails
    /// with [`ErrorKind::DepthLimitExceeded`] before anything is written,
    /// rather than producing text the decoder would reject. Encoding is
    /// iterative, so any limit is stack-safe.
    #[must_use]
    pub const fn max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Sets the nesting limit for serde serialisation, whose `Serialize`
    /// implementations recurse on the call stack (default
    /// [`DEFAULT_RECURSION_LIMIT`], the serde deserialiser's default). serde
    /// paths use the smaller of this and [`max_depth`](Self::max_depth).
    #[must_use]
    pub const fn recursion_limit(mut self, limit: usize) -> Self {
        self.recursion_limit = limit;
        self
    }

    /// The configured form.
    #[must_use]
    pub const fn get_form(&self) -> Form {
        self.form
    }

    /// The nesting limit for serde paths: the smaller of `max_depth` and
    /// `recursion_limit` (as [`DecodeOptions`] uses).
    #[cfg(feature = "serde")]
    pub(crate) const fn serde_depth(&self) -> usize {
        if self.max_depth < self.recursion_limit {
            self.max_depth
        } else {
            self.recursion_limit
        }
    }

    /// Encodes `value`. Fails, before writing anything, for the O-Rison /
    /// A-Rison shape check ([`ErrorKind::NotAnObject`],
    /// [`ErrorKind::NotAnArray`]) and for nesting deeper than
    /// [`max_depth`](Self::max_depth).
    pub fn encode(&self, value: &Value) -> Result<String, Error> {
        let mut out = String::new();
        self.encode_into(value, &mut out)?;
        Ok(out)
    }

    /// [`encode`](Self::encode), appending to `out`; on error `out` is
    /// unchanged.
    pub fn encode_into(&self, value: &Value, out: &mut String) -> Result<(), Error> {
        self.encode_fmt(value, out)
    }

    /// [`encode`](Self::encode) into any `core::fmt::Write`.
    pub fn encode_fmt<W: core::fmt::Write + ?Sized>(
        &self,
        value: &Value,
        out: &mut W,
    ) -> Result<(), Error> {
        self.check_form(value)?;
        crate::encode::check_depth(value, self.max_depth)?;
        let r = if self.uri {
            self.write(value, &mut crate::uri::UriWriter(out))
        } else {
            self.write(value, out)
        };
        r.map_err(|_| Error::new(ErrorKind::Fmt))
    }

    /// [`encode`](Self::encode) into a `std::io::Write`.
    #[cfg(feature = "std")]
    pub fn encode_to_writer<W: std::io::Write>(
        &self,
        value: &Value,
        writer: W,
    ) -> Result<(), Error> {
        let mut w = crate::IoFmt::new(writer);
        let r = self.encode_fmt(value, &mut w);
        w.finish(r)
    }

    fn check_form(&self, value: &Value) -> Result<(), Error> {
        match (self.form, value) {
            (Form::ORison, Value::Object(_))
            | (Form::ARison, Value::Array(_))
            | (Form::Rison, _) => Ok(()),
            (Form::ORison, _) => Err(Error::new(ErrorKind::NotAnObject)),
            (Form::ARison, _) => Err(Error::new(ErrorKind::NotAnArray)),
        }
    }

    fn write<W: core::fmt::Write + ?Sized>(&self, value: &Value, w: &mut W) -> core::fmt::Result {
        match (self.form, value) {
            (Form::ORison, Value::Object(m)) => {
                crate::encode::write_map(w, m, self.sort_keys, false)
            }
            (Form::ARison, Value::Array(a)) => {
                crate::encode::write_array(w, a, self.sort_keys, false)
            }
            _ => crate::encode::write_value(w, value, self.sort_keys),
        }
    }
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::SPEC
    }
}
