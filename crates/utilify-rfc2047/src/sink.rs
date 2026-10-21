//! Output sinks shared by the decoder and the encoder.

use alloc::string::String;
use core::fmt;

use crate::{Error, ErrorKind};

/// Where text goes.
pub(crate) trait Sink {
    fn put(&mut self, s: &str) -> Result<(), Error>;
}

impl Sink for String {
    fn put(&mut self, s: &str) -> Result<(), Error> {
        self.push_str(s);
        Ok(())
    }
}

/// A [`fmt::Write`] sink; its errors become [`ErrorKind::Write`].
pub(crate) struct FmtSink<'w, W: fmt::Write + ?Sized>(pub(crate) &'w mut W);

impl<W: fmt::Write + ?Sized> Sink for FmtSink<'_, W> {
    fn put(&mut self, s: &str) -> Result<(), Error> {
        self.0
            .write_str(s)
            .map_err(|_| Error::new(ErrorKind::Write, 0))
    }
}
