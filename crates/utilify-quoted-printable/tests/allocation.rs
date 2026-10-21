//! Decoders reserve from decoded output, not from the input's length.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use utilify_alloc_counter::{Counting, measure};
use utilify_quoted_printable::{DecodeOptions, Decoder, Strictness, decode_into, decode_q_into};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const BIG: usize = 32 * 1024 * 1024;
/// Generous bound for allocations that do not depend on the input length.
const SMALL: usize = 256 * 1024;

#[test]
fn invalid_first_byte_allocates_little() {
    let mut input = vec![b'a'; BIG];
    input[0] = 0;
    let (result, stats) = measure(|| {
        let mut out = Vec::new();
        decode_into(&input, &DecodeOptions::STRICT, &mut out)
    });
    assert!(result.is_err());
    assert!(stats.largest < SMALL, "{stats:?}");
    let (result, stats) = measure(|| {
        let mut out = Vec::new();
        decode_q_into(&input, Strictness::Strict, &mut out)
    });
    assert!(result.is_err());
    assert!(stats.largest < SMALL, "{stats:?}");
}

#[test]
fn padding_allocates_little() {
    let input = vec![b' '; BIG];
    for options in [DecodeOptions::STRICT, DecodeOptions::LENIENT] {
        let (result, stats) = measure(|| {
            let mut out = Vec::new();
            decode_into(&input, &options, &mut out).map(|()| out.len())
        });
        assert_eq!(result, Ok(0));
        assert!(stats.peak < SMALL, "{stats:?}");
        let (result, stats) = measure(|| {
            let mut decoder = Decoder::new(options);
            let mut out = Vec::new();
            for chunk in input.chunks(1 << 20) {
                decoder.decode_chunk(chunk, &mut out).unwrap();
            }
            decoder.finish(&mut out).map(|()| out.len())
        });
        assert_eq!(result, Ok(0));
        assert!(stats.peak < SMALL, "{stats:?}");
    }
}

#[cfg(feature = "serde")]
#[test]
fn serde_invalid_allocates_little() {
    #[derive(serde::Deserialize, Debug)]
    struct Body(#[serde(with = "utilify_quoted_printable::serde")] Vec<u8>);
    let mut text = "a".repeat(BIG);
    text.replace_range(0..1, "\u{1}");
    let json = serde_json::to_string(&text).unwrap();
    let (result, stats) = measure(|| serde_json::from_str::<Body>(&json).map(|b| b.0.len()));
    assert!(result.is_err());
    // serde_json itself may copy the string; the decoder must not add a
    // second input-sized buffer.
    assert!(stats.largest <= json.len() + SMALL, "{stats:?}");
    assert!(stats.total < 2 * json.len(), "{stats:?}");
}

/// A full, populated caller buffer is not grown before output is validated.
#[test]
fn populated_buffer_is_not_grown_on_error() {
    let mut out = vec![7u8; BIG];
    out.shrink_to_fit();
    let capacity = out.capacity();
    let (_, stats) = measure(|| {
        assert!(decode_into(b"\0", &DecodeOptions::STRICT, &mut out).is_err());
        assert!(decode_q_into(b"\0", Strictness::Strict, &mut out).is_err());
        let mut decoder = Decoder::new(DecodeOptions::STRICT);
        assert!(decoder.decode_chunk(b"\0", &mut out).is_err());
        // Padding only: nothing to write, nothing to grow.
        decode_into(&[b' '; 4096], &DecodeOptions::STRICT, &mut out).unwrap();
    });
    assert_eq!(out.len(), BIG);
    assert_eq!(out.capacity(), capacity);
    assert!(stats.largest < SMALL, "{stats:?}");
}

/// Readers keep a long data run as a count: 32 MiB of spaces then "x",
/// read through a 1-byte buffer, allocates nothing input-sized.
#[test]
fn reader_long_run_allocates_little() {
    use std::io::Read;
    let mut input = vec![b' '; BIG];
    input.push(b'x');
    let (first, stats) = measure(|| {
        let mut reader = utilify_quoted_printable::DecoderReader::with_options(
            &input[..],
            DecodeOptions::LENIENT,
        );
        let mut one = [0u8; 1];
        let n = reader.read(&mut one).unwrap();
        (n, one[0])
    });
    assert_eq!(first, (1, b' '));
    assert!(stats.largest < SMALL, "{stats:?}");
}

#[cfg(feature = "tokio")]
#[test]
fn tokio_reader_long_run_allocates_little() {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use tokio::io::{AsyncRead, ReadBuf};
    let mut input = vec![b' '; BIG];
    input.push(b'x');
    let (got, stats) = measure(|| {
        let mut reader = utilify_quoted_printable::tokio::DecoderReader::with_options(
            &input[..],
            DecodeOptions::LENIENT,
        );
        let mut cx = Context::from_waker(Waker::noop());
        let mut one = [0u8; 1];
        loop {
            let mut buf = ReadBuf::new(&mut one);
            if let Poll::Ready(result) = Pin::new(&mut reader).poll_read(&mut cx, &mut buf) {
                result.unwrap();
                break buf.filled().to_vec();
            }
        }
    });
    assert_eq!(got, b" ");
    assert!(stats.largest < SMALL, "{stats:?}");
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_reader_long_run_allocates_little() {
    use futures_util::io::AsyncRead;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    let mut input = vec![b' '; BIG];
    input.push(b'x');
    let (got, stats) = measure(|| {
        let mut reader = utilify_quoted_printable::futures_io::DecoderReader::with_options(
            &input[..],
            DecodeOptions::LENIENT,
        );
        let mut cx = Context::from_waker(Waker::noop());
        let mut one = [0u8; 1];
        loop {
            if let Poll::Ready(result) = Pin::new(&mut reader).poll_read(&mut cx, &mut one) {
                break result.unwrap();
            }
        }
    });
    assert_eq!(got, 1);
    assert!(stats.largest < SMALL, "{stats:?}");
}
