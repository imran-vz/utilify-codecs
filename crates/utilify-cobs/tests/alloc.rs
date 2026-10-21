//! Allocation bounds (LIBRARY_STANDARD §3): output capacity is reserved from
//! validated work, never from the claimed size of invalid input, and errors
//! leave caller buffers unchanged.

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_alloc_counter::{Counting, measure};
use utilify_cobs::{ErrorKind, Options, decode_into, decode_with};

#[global_allocator]
static A: Counting = Counting;

const BIG: usize = 16 << 20;

#[test]
fn invalid_input_allocates_nothing() {
    // A zero byte at offset 0 of a 16 MiB input.
    let mut bad = vec![0x05u8; BIG];
    bad[0] = 0;
    let (r, stats) = measure(|| decode_with(&bad, &Options::STANDARD));
    assert_eq!(r.unwrap_err().kind(), ErrorKind::ZeroByte);
    assert_eq!(stats.total, 0, "{stats:?}");

    // Missing delimiter.
    let unframed = vec![0x05u8; BIG];
    let (r, stats) = measure(|| decode_with(&unframed, &Options::STANDARD.delimiter(true)));
    assert_eq!(r.unwrap_err().kind(), ErrorKind::MissingDelimiter);
    assert_eq!(stats.total, 0, "{stats:?}");

    // Truncated at the very end: fully scanned, still nothing reserved.
    let mut cut = vec![0x01u8; BIG];
    cut[BIG - 1] = 0x09;
    let (r, stats) = measure(|| decode_with(&cut, &Options::STANDARD));
    assert!(matches!(r.unwrap_err().kind(), ErrorKind::Truncated { .. }));
    assert_eq!(stats.total, 0, "{stats:?}");

    // The caller's buffer is untouched: same length and capacity.
    let mut out = Vec::with_capacity(3);
    out.extend_from_slice(b"abc");
    let cap = out.capacity();
    let (r, stats) = measure(|| decode_into(&bad, &mut out, &Options::STANDARD));
    assert!(r.is_err());
    assert_eq!(stats.total, 0);
    assert_eq!((out.as_slice(), out.capacity()), (&b"abc"[..], cap));
}

#[test]
fn valid_input_reserves_exactly_once() {
    // 16 MiB of zeros encodes to 16 MiB + 1 of 0x01; it decodes to 16 MiB.
    let enc = vec![0x01u8; BIG + 1];
    let (r, stats) = measure(|| decode_with(&enc, &Options::STANDARD));
    assert_eq!(r.unwrap().len(), BIG);
    assert_eq!((stats.count, stats.largest), (1, BIG), "{stats:?}");

    // Mostly code bytes: the reservation follows the decoded size, not the
    // input size.
    let enc = vec![0xFFu8; 255 * 1000];
    let (r, stats) = measure(|| decode_with(&enc, &Options::STANDARD.lenient(true)));
    let n = r.unwrap().len();
    assert_eq!(stats.largest, n);
}

#[cfg(feature = "std")]
#[test]
fn streaming_memory_is_bounded_by_the_limit() {
    use utilify_cobs::FrameReader;
    // An endless-looking frame with no delimiter, 16 MiB long.
    let wire = vec![0x05u8; BIG];
    let opts = Options::STANDARD.max_frame_len(4096);
    let (frames, stats) = measure(|| {
        FrameReader::new(&wire[..], opts)
            .map(|r| r.map_err(|e| e.kind()))
            .collect::<Vec<_>>()
    });
    assert_eq!(frames, [Err(ErrorKind::FrameTooLong { limit: 4096 })]);
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}
