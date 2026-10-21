//! Helpers shared by the integration tests.
#![allow(dead_code)]

pub mod strategies;

use utilify_amf::{Error, ErrorKind};

/// An error of `kind` at `offset`.
pub fn err(kind: ErrorKind, offset: impl Into<Option<u64>>) -> Error {
    match offset.into() {
        Some(o) => Error::new(kind).with_offset(o),
        None => Error::new(kind),
    }
}

/// The kind of an error, for `matches!`.
pub fn kinds<T>(r: Result<T, Error>) -> Result<T, ErrorKind> {
    r.map_err(|e| e.kind().clone())
}
