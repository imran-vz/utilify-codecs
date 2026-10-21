//! Lazy encoding through `Display`.

use core::fmt;

use crate::options::Options;

/// Formats bytes as Base45 when displayed, without allocating: the result of
/// [`display`](crate::display) and [`Options::display`].
///
/// ```
/// let shown = format!("id={}", utilify_base45::display(b"Hello!!"));
/// assert_eq!(shown, "id=%69 VD92EX0");
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Base45Display<'a> {
    input: &'a [u8],
    options: &'a Options,
}

impl<'a> Base45Display<'a> {
    pub(crate) const fn new(input: &'a [u8], options: &'a Options) -> Base45Display<'a> {
        Base45Display { input, options }
    }
}

impl fmt::Display for Base45Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.options.encode_to_fmt(self.input, f)
    }
}
