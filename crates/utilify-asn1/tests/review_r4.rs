//! Regression tests for library review round 4.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use common::is_err;
use utilify_asn1::serde::to_vec_with;
use utilify_asn1::{
    BitString, CharString, DecodeOptions, EncodeOptions, Encoder, ErrorKind, IoOutput, StringType,
    Tag,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// The start of a long element, then an endless stream of zeros (one
/// OCTET STRING of 2^31 octets), then pending.
struct Endless {
    sent_header: bool,
    remaining: usize,
}

impl tokio::io::AsyncRead for Endless {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.sent_header {
            self.sent_header = true;
            buf.put_slice(&[0x04, 0x84, 0x80, 0, 0, 0]);
            return Poll::Ready(Ok(()));
        }
        if self.remaining == 0 {
            return Poll::Pending;
        }
        let n = buf.remaining().min(self.remaining);
        buf.put_slice(&vec![0u8; n]);
        self.remaining -= n;
        Poll::Ready(Ok(()))
    }
}

// Finding 1: next() is refused while read_element is unfinished, and the
// capture stays within max_element_len.
#[test]
fn cancelled_read_element_blocks_next() {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let opts = DecodeOptions::der()
        .max_buffered_len(64)
        .max_element_len(128);
    let src = Endless {
        sent_header: false,
        remaining: 1 << 20,
    };
    let mut r = utilify_asn1::tokio::StreamReader::new(src, &opts);
    let (_, stats) = utilify_alloc_counter::measure(|| {
        {
            let mut f = Box::pin(r.read_element());
            let _ = f.as_mut().poll(&mut cx);
        }
        let mut f = Box::pin(r.next());
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(Err(e)) => assert_eq!(e.kind(), ErrorKind::InvalidInput),
            other => panic!("{other:?}"),
        }
        drop(f);
        // Finishing read_element hits the element limit.
        let mut f = Box::pin(r.read_element());
        let res = loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                break v;
            }
        };
        assert!(is_err(&res, ErrorKind::LengthLimit, None), "{res:?}");
    });
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

// Finding 2: serde BitString and CharString stream like the encoder.
#[test]
fn serde_bits_and_text_stream() {
    let bits = vec![0u8; 4 << 20];
    let text = "a".repeat(1 << 20);
    for opts in [EncodeOptions::der(), EncodeOptions::cer()] {
        let opts = opts.max_buffered_len(1024).allow_unvalidated_strings(true);
        let ((), stats) = utilify_alloc_counter::measure(|| {
            let mut sink = std::io::sink();
            utilify_asn1::serde::to_writer_with(&mut sink, &BitString::from_bytes(&bits[..]), opts)
                .unwrap();
            for kind in [StringType::Bmp, StringType::Universal, StringType::Teletex] {
                let s = CharString::new(kind, text.as_str()).unwrap();
                utilify_asn1::serde::to_writer_with(&mut sink, &s, opts).unwrap();
            }
        });
        assert!(stats.peak < 64 * 1024, "{opts:?} {stats:?}");
    }
    // Same bytes as the direct encoder.
    for kind in [StringType::Bmp, StringType::Universal, StringType::Teletex] {
        let s = CharString::new(kind, "é".repeat(700)).unwrap();
        let cer = EncodeOptions::cer().allow_unvalidated_strings(true);
        let via_serde = to_vec_with(&s, cer).unwrap();
        let mut e = Encoder::new(cer);
        e.char_string(&s).unwrap();
        assert_eq!(via_serde, e.finish().unwrap());
    }
    let b = BitString::from_bits(&[0xa0], 3).unwrap();
    assert_eq!(
        to_vec_with(&b, EncodeOptions::der()).unwrap(),
        [3, 2, 5, 0xa0]
    );
}

// Finding 3: a closure cannot end frames it did not open; never a panic.
#[test]
fn closures_cannot_close_outer_frames() {
    let mut e = Encoder::new(EncodeOptions::der());
    e.begin(Tag::SEQUENCE).unwrap();
    e.begin_set_of().unwrap();
    let r = e.sequence(|e| {
        assert!(e.end().is_err()); // the sequence itself
        e.begin(Tag::SEQUENCE)?;
        e.end()?;
        e.string(StringType::Printable, "@")
    });
    assert!(r.is_err());
    assert_eq!(e.depth(), 2);
    e.integer(1).unwrap();
    e.end().unwrap();
    e.end().unwrap();
    assert_eq!(e.finish().unwrap(), [0x30, 5, 0x31, 3, 2, 1, 1]);
}

/// Blocks until `open`.
struct Gate {
    out: Vec<u8>,
    open: bool,
}

impl std::io::Write for Gate {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if !self.open {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        self.out.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// Finding 4: flush writes completed bytes ahead of an open buffering frame.
#[test]
fn flush_drains_completed_prefix() {
    let mut e = Encoder::with_output(
        IoOutput(Gate {
            out: Vec::new(),
            open: false,
        }),
        EncodeOptions::der(),
    );
    e.integer(7).unwrap(); // pending
    e.begin(Tag::SEQUENCE).unwrap();
    e.output_mut().0.open = true;
    e.flush().unwrap();
    assert_eq!(e.output_mut().0.out, [2, 1, 7]);
    e.integer(1).unwrap();
    e.end().unwrap();
    assert_eq!(e.finish().unwrap().0.out, [2, 1, 7, 0x30, 3, 2, 1, 1]);
    // With the output still blocked, flush reports the error.
    let mut e = Encoder::with_output(
        IoOutput(Gate {
            out: Vec::new(),
            open: false,
        }),
        EncodeOptions::der(),
    );
    e.integer(7).unwrap();
    e.begin(Tag::SEQUENCE).unwrap();
    assert!(is_err(&e.flush(), ErrorKind::Io, None));
}

/// Accepts `budget` bytes, then WouldBlock.
struct Valve {
    out: Vec<u8>,
    budget: usize,
}

impl std::io::Write for Valve {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = b.len().min(self.budget.saturating_sub(self.out.len()));
        if n == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        self.out.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// Retry contract: a repeated value with different bytes is detected.
#[test]
fn resumed_value_must_match() {
    let a = vec![1u8; 4096];
    let mut b = a.clone();
    b[10] = 2;
    let opts = EncodeOptions::der().max_buffered_len(16);
    let mut e = Encoder::with_output(
        IoOutput(Valve {
            out: Vec::new(),
            budget: 100,
        }),
        opts,
    );
    assert!(e.octet_string(&a).is_err());
    e.output_mut().0.budget = usize::MAX;
    assert!(is_err(&e.octet_string(&b), ErrorKind::InvalidInput, None));
    assert!(e.close().is_err()); // poisoned
    let mut e = Encoder::with_output(
        IoOutput(Valve {
            out: Vec::new(),
            budget: 100,
        }),
        opts,
    );
    assert!(e.octet_string(&a).is_err());
    e.output_mut().0.budget = usize::MAX;
    e.octet_string(&a).unwrap();
    let out = e.finish().unwrap().0.out;
    assert_eq!(out.len(), 4 + 4096);
}
