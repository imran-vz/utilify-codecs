//! Output sinks shared by the encoders and serialisers.

use alloc::vec::Vec;

use crate::Result;

/// Where encoded bytes go: a `Vec<u8>` or (with `std`) a writer.
pub(crate) trait Out {
    fn put(&mut self, bytes: &[u8]) -> Result<()>;

    fn byte(&mut self, b: u8) -> Result<()> {
        self.put(&[b])
    }

    /// AMF 3 U29 (AMF 3 §1.3.1); `value` must be below 2^29.
    fn u29(&mut self, value: u32) -> Result<()> {
        let mut buf = [0u8; 4];
        let n = u29_bytes(value, &mut buf);
        self.put(&buf[..n])
    }
}

impl Out for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.extend_from_slice(bytes);
        Ok(())
    }

    fn byte(&mut self, b: u8) -> Result<()> {
        self.push(b);
        Ok(())
    }
}

/// Counts bytes and drops them (validation passes).
pub(crate) struct Count(pub(crate) usize);

impl Out for Count {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(())
    }
}

/// Counts bytes, failing as soon as they pass `limit` (so measuring a
/// value past a frame limit stops early).
#[cfg(feature = "tokio-util")]
pub(crate) struct CountWithin {
    pub(crate) n: usize,
    pub(crate) limit: usize,
}

#[cfg(feature = "tokio-util")]
impl Out for CountWithin {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.n = self.n.saturating_add(bytes.len());
        if self.n > self.limit {
            return Err(crate::Error::new(crate::ErrorKind::MessageTooLong {
                limit: self.limit,
            }));
        }
        Ok(())
    }
}

impl<O: Out + ?Sized> Out for &mut O {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        (**self).put(bytes)
    }

    fn byte(&mut self, b: u8) -> Result<()> {
        (**self).byte(b)
    }
}

/// The bytes the serialisers may still hold in memory
/// ([`EncodeOptions::max_buffered_bytes`](crate::EncodeOptions::max_buffered_bytes)),
/// shared by every temporary buffer of one serialisation.
#[cfg(feature = "serde")]
pub(crate) type Budget = alloc::sync::Arc<core::sync::atomic::AtomicUsize>;

/// Takes `n` bytes from `budget`, or fails before anything grows.
#[cfg(feature = "serde")]
pub(crate) fn take(budget: &Budget, n: usize) -> Result<()> {
    use core::sync::atomic::Ordering::Relaxed;
    let left = budget.load(Relaxed);
    if n > left {
        return Err(crate::Error::unencodable(
            "more buffered bytes than EncodeOptions::max_buffered_bytes",
        ));
    }
    budget.store(left - n, Relaxed);
    Ok(())
}

/// Returns `n` bytes to `budget`.
#[cfg(feature = "serde")]
pub(crate) fn refund(budget: &Budget, n: usize) {
    budget.fetch_add(n, core::sync::atomic::Ordering::Relaxed);
}

/// A `Vec<u8>` that charges a [`Budget`] as it grows and fails before
/// growing past it.
#[cfg(feature = "serde")]
pub(crate) struct Buffered {
    buf: Vec<u8>,
    budget: Budget,
}

#[cfg(feature = "serde")]
impl Buffered {
    pub(crate) fn new(budget: Budget) -> Self {
        Buffered {
            buf: Vec::new(),
            budget,
        }
    }

    /// The bytes, returned to the budget (the caller writes them on).
    pub(crate) fn finish(self) -> Vec<u8> {
        self.budget
            .fetch_add(self.buf.len(), core::sync::atomic::Ordering::Relaxed);
        self.buf
    }
}

#[cfg(feature = "serde")]
impl Out for Buffered {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        take(&self.budget, bytes.len())?;
        self.buf.extend_from_slice(bytes);
        Ok(())
    }
}

/// Writes straight to a [`std::io::Write`]: no intermediate buffer (wrap
/// unbuffered writers in a `BufWriter`).
#[cfg(feature = "std")]
pub(crate) struct IoOut<W>(pub(crate) W);

#[cfg(feature = "std")]
impl<W: std::io::Write> Out for IoOut<W> {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.write_all(bytes).map_err(crate::Error::io)
    }
}

/// Writes the U29 encoding of `value` (< 2^29) into `buf`, returning its
/// length.
pub(crate) fn u29_bytes(value: u32, buf: &mut [u8; 4]) -> usize {
    debug_assert!(value < 1 << 29);
    if value < 0x80 {
        buf[0] = value as u8;
        1
    } else if value < 0x4000 {
        buf[0] = (value >> 7) as u8 | 0x80;
        buf[1] = (value & 0x7F) as u8;
        2
    } else if value < 0x20_0000 {
        buf[0] = (value >> 14) as u8 | 0x80;
        buf[1] = (value >> 7) as u8 | 0x80;
        buf[2] = (value & 0x7F) as u8;
        3
    } else {
        buf[0] = (value >> 22) as u8 | 0x80;
        buf[1] = (value >> 15) as u8 | 0x80;
        buf[2] = (value >> 8) as u8 | 0x80;
        buf[3] = value as u8;
        4
    }
}

/// Appends an AMF 3 U29 (tests and helpers).
#[cfg(test)]
pub(crate) fn write_u29(out: &mut Vec<u8>, value: u32) {
    let mut buf = [0u8; 4];
    let n = u29_bytes(value, &mut buf);
    out.extend_from_slice(&buf[..n]);
}
