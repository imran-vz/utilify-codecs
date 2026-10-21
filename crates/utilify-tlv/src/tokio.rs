//! Record streams over tokio's [`AsyncRead`] and [`AsyncWrite`]: the async
//! mirror of [`crate::io`], name for name, with the same options, limits
//! and checks.
//!
//! Built on `core::future::poll_fn` and the tokio I/O traits only: no
//! runtime features, no spawned tasks. [`BerReader::read_record`] and
//! [`FixedReader::read_record`] are cancel-safe: all progress is kept in
//! the reader, so a cancelled call (for example in `tokio::select!`) loses
//! nothing and the next call resumes.
//!
//! Every poll does a bounded amount of work: it yields to the executor
//! (wakes itself and returns `Pending`, keeping all progress) after 128
//! inner reads or write attempts (including `Interrupted` retries), or once
//! its share of element-wise work is spent: checking about 32 Ki nested
//! objects of a constructed value (on both reads and writes), or zeroing
//! 2 MiB of new value buffer (initialised at most 64 KiB at a time). So
//! always-ready input, long padding runs and large constructed values
//! cannot starve other tasks. The write functions are not cancel-safe
//! (like `AsyncWriteExt::write_all`).
//!
//! ```
//! use utilify_tlv::ber::{BerOptions, Tag};
//! use utilify_tlv::tokio::{BerReader, write_ber};
//!
//! # tokio_test::block_on(async {
//! let mut stream = Vec::new();
//! write_ber(&mut stream, Tag::from_raw(0x5A).unwrap(), &[0x47, 0x61], &BerOptions::EMV).await?;
//! let mut reader = BerReader::new(&stream[..], &BerOptions::EMV);
//! let pan = reader.read_record().await?.unwrap();
//! assert_eq!(pan.value, [0x47, 0x61]);
//! assert!(reader.read_record().await?.is_none());
//! # Ok::<(), utilify_tlv::Error>(())
//! # }).unwrap();
//! ```

use crate::ber::{self, BerOptions, ChildCheck, Record, Tag};
use crate::error::Error;
use crate::fixed::{self, FixedOptions};
use crate::framer::{BerFramer, Budget, FixedFramer, Framer};
use crate::io::{ber_header, reader_common};
use ::tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use core::future::poll_fn;
use core::pin::Pin;
use std::io::ErrorKind as IoKind;

/// Wakes the task and returns `Pending` once.
async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            core::task::Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            core::task::Poll::Pending
        }
    })
    .await;
}

async fn read_with<F: Framer, R: AsyncRead + Unpin>(
    framer: &mut F,
    inner: &mut R,
) -> Result<Option<F::Output>, Error> {
    if let Some(e) = framer.failed() {
        return Err(e.clone());
    }
    let mut budget = Budget::new();
    loop {
        if budget.is_spent() {
            // Cooperative: always-ready input that yields no record (long
            // runs of padding, one-byte reads), buffer initialisation and
            // the check of a large constructed value must not monopolise
            // the task. All progress is kept in the framer.
            yield_now().await;
            budget = Budget::new();
        }
        if !framer.wants_input() {
            if let Some(rec) = framer.work(&mut budget)? {
                return Ok(Some(rec));
            }
            continue;
        }
        budget.charge_call();
        let read = poll_fn(|cx| {
            let mut buf = ReadBuf::new(framer.buf(&mut budget));
            Pin::new(&mut *inner)
                .poll_read(cx, &mut buf)
                .map_ok(|()| buf.filled().len())
        })
        .await;
        let n = match read {
            Ok(n) => n,
            Err(e) if e.kind() == IoKind::Interrupted => continue,
            Err(e) => return Err(Error::io(e, framer.position())),
        };
        if n == 0 {
            return framer.eof();
        }
        if let Some(rec) = framer.advance(n)? {
            return Ok(Some(rec));
        }
    }
}

/// Writes all of `data`, charging every `poll_write` call (including
/// `Interrupted` retries) to `budget`, which is shared by every part of one
/// record.
async fn write_all<W: AsyncWrite + Unpin>(
    w: &mut W,
    mut data: &[u8],
    budget: &mut Budget,
) -> Result<(), Error> {
    while !data.is_empty() {
        if budget.is_spent() {
            // Cooperative: an always-ready writer that keeps failing with
            // `Interrupted` (or accepting tiny writes) must not monopolise
            // the task.
            yield_now().await;
            *budget = Budget::new();
        }
        budget.charge_call();
        match poll_fn(|cx| Pin::new(&mut *w).poll_write(cx, data)).await {
            Ok(0) => return Err(std::io::Error::from(IoKind::WriteZero).into()),
            Ok(n) => data = &data[n.min(data.len())..],
            Err(e) if e.kind() == IoKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Reads top-level BER-TLV records from an [`AsyncRead`]; the async mirror
/// of [`io::BerReader`](crate::io::BerReader).
#[derive(Debug)]
pub struct BerReader<R> {
    inner: R,
    framer: BerFramer,
}

impl<R> BerReader<R> {
    /// A reader over `inner` with the given options.
    #[must_use]
    pub fn new(inner: R, opts: &BerOptions) -> Self {
        BerReader {
            inner,
            framer: BerFramer::new(opts),
        }
    }
}

reader_common!(BerReader);

impl<R: AsyncRead + Unpin> BerReader<R> {
    /// The next record, or `None` at the end of the stream.
    ///
    /// Cancel-safe: dropping the future loses no data; bytes already
    /// consumed are kept in the reader and the next call resumes.
    pub async fn read_record(&mut self) -> Result<Option<Record>, Error> {
        read_with(&mut self.framer, &mut self.inner).await
    }
}

/// Reads fixed-size TLV records from an [`AsyncRead`]; the async mirror of
/// [`io::FixedReader`](crate::io::FixedReader).
#[derive(Debug)]
pub struct FixedReader<R> {
    inner: R,
    framer: FixedFramer,
}

impl<R> FixedReader<R> {
    /// A reader over `inner` with the given options.
    #[must_use]
    pub fn new(inner: R, opts: &FixedOptions) -> Self {
        FixedReader {
            inner,
            framer: FixedFramer::new(opts),
        }
    }
}

reader_common!(FixedReader);

impl<R: AsyncRead + Unpin> FixedReader<R> {
    /// The next record, or `None` at the end of the stream.
    ///
    /// Cancel-safe: dropping the future loses no data; bytes already
    /// consumed are kept in the reader and the next call resumes.
    pub async fn read_record(&mut self) -> Result<Option<fixed::Record>, Error> {
        read_with(&mut self.framer, &mut self.inner).await
    }
}

/// Writes one BER-TLV object (minimal length) to `w`, after checking that
/// the [`BerReader`] would accept it under `opts` (tag and length rules,
/// limits, nested objects). Nothing is written if that check fails; an I/O
/// error from `w` can leave part of the record written (as with
/// `write_all`), so the stream should then be treated as broken.
///
/// The nested objects of a constructed value are checked a bounded amount
/// per poll (see the [module docs](self)), before the first byte is
/// written.
///
/// Not cancel-safe: if the future is dropped part-way, part of the record
/// may already have been written (nothing is written while the value is
/// still being checked).
pub async fn write_ber<W: AsyncWrite + Unpin>(
    mut w: W,
    tag: Tag,
    value: &[u8],
    opts: &BerOptions,
) -> Result<(), Error> {
    let mut budget = Budget::new();
    if ber::check_header(tag, value.len(), opts)? {
        // The nested objects are checked before anything is written, a
        // budget's worth per poll.
        let mut check = ChildCheck::default();
        while !check.run(value, opts, budget.work_mut())? {
            yield_now().await;
            budget = Budget::new();
        }
    }
    let (header, len) = ber_header(tag, value.len());
    write_all(&mut w, &header[..len], &mut budget).await?;
    write_all(&mut w, value, &mut budget).await
}

/// Writes one fixed-size TLV record to `w`, after checking the options and
/// limits ([`fixed::encode_header`]). Nothing is written if that check
/// fails; an I/O error from `w` can leave part of the record written.
///
/// Not cancel-safe: if the future is dropped part-way, part of the record
/// may already have been written.
pub async fn write_fixed<W: AsyncWrite + Unpin>(
    mut w: W,
    tag: u64,
    value: &[u8],
    opts: &FixedOptions,
) -> Result<(), Error> {
    let header = fixed::encode_header(tag, value.len(), opts)?;
    let mut budget = Budget::new();
    write_all(&mut w, &header, &mut budget).await?;
    write_all(&mut w, value, &mut budget).await
}
