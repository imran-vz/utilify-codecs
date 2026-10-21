//! A `Display` wrapper that encodes while formatting.

use core::fmt;

use crate::Options;
use crate::engine::{EncState, FmtSink};

/// Formats bytes as base-85 text without allocating; made by
/// [`Options::display`], which has already checked the options and length.
///
/// ```
/// let data = b"Hello World!";
/// let shown = utilify_base85::Options::ADOBE.display(data)?;
/// assert_eq!(shown.to_string(), "<~87cURD]i,\"Ebo80~>");
/// # Ok::<(), utilify_base85::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Base85Display<'a> {
    opts: Options,
    data: &'a [u8],
}

impl<'a> Base85Display<'a> {
    pub(crate) const fn new(opts: Options, data: &'a [u8]) -> Self {
        Base85Display { opts, data }
    }

    /// The bytes being displayed.
    #[must_use]
    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The options used.
    #[must_use]
    pub const fn options(&self) -> &Options {
        &self.opts
    }
}

impl fmt::Display for Base85Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sink = FmtSink { out: f };
        // Options and length were checked by `Options::display`, so the
        // only possible failure is the formatter's.
        let res = EncState::new(&self.opts).and_then(|mut enc| {
            enc.feed(self.data, &mut sink)?;
            enc.finish(&mut sink)
        });
        res.map_err(|_| fmt::Error)
    }
}
