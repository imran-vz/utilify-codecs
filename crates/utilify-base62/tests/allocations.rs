//! Allocation bounds, measured with the workspace's counting allocator:
//! nothing is reserved before the input is validated, the integer APIs
//! never allocate, and the reader helpers stay near their limit.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

use utilify_alloc_counter::{Counting, measure};
use utilify_base62::{ErrorKind, InvalidSymbols, Options};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn oversized_input_allocates_nothing() {
    let input = vec![b'1'; 64 * 1024 + 1];
    let (result, stats) = measure(|| utilify_base62::decode(&input));
    assert_eq!(
        result.unwrap_err().kind(),
        ErrorKind::InputTooLong { limit: 65536 }
    );
    assert_eq!(stats.total, 0, "{stats:?}");

    let big = Options::new().with_max_input_len(16 << 20);
    let input = vec![b'1'; (16 << 20) + 1];
    let (result, stats) = measure(|| big.decode(&input));
    assert!(result.is_err());
    assert_eq!(stats.total, 0, "{stats:?}");
}

#[test]
fn invalid_input_allocates_nothing() {
    let opts = Options::new().with_max_input_len(16 << 20);
    let mut input = vec![b'z'; 8 << 20];
    input[0] = b'!';
    let (result, stats) = measure(|| opts.decode(&input));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidSymbol('!'));
    assert_eq!(stats.total, 0, "{stats:?}");

    input[0] = b'z';
    *input.last_mut().unwrap() = 0xff;
    let (result, stats) = measure(|| opts.decode(&input));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidUtf8);
    assert_eq!(stats.total, 0, "{stats:?}");

    // Fixed-width length errors are found after validation, before any
    // conversion; only the validated digits were buffered.
    let fixed = Options::FIXED_WIDTH;
    let (result, stats) = measure(|| fixed.decode("0000"));
    assert!(result.is_err());
    assert!(stats.peak <= 64, "{stats:?}");
}

/// Review round 2: a fixed-width symbol count that is no byte length's
/// width is rejected before the digit buffer is allocated.
#[test]
fn invalid_fixed_width_length_allocates_nothing() {
    let opts = Options::FIXED_WIDTH.with_max_input_len(16 << 20);
    let input = vec![b'0'; 8_388_610];
    let (result, stats) = measure(|| opts.decode(&input));
    assert_eq!(
        result.unwrap_err().kind(),
        ErrorKind::InvalidLength { len: 8_388_610 }
    );
    assert_eq!(stats.total, 0, "{stats:?}");
}

#[test]
fn oversized_encoding_is_refused_before_converting() {
    let opts = Options::new();
    let input = vec![0xffu8; 1 << 20];
    let mut out = Vec::new();
    let (result, stats) = measure(|| opts.encode_to_writer(&input, &mut out));
    assert!(result.is_err());
    assert!(out.is_empty());
    // Only the error itself; no conversion of the megabyte.
    assert!(stats.peak <= 256, "{stats:?}");
}

#[test]
fn skipped_input_buffers_only_digits() {
    let opts = Options::new().with_invalid_symbols(InvalidSymbols::Skip);
    let mut input = vec![b' '; 60_000];
    input[30_000] = b'z';
    let (result, stats) = measure(|| opts.decode(&input));
    assert_eq!(result.unwrap(), [61]);
    assert!(stats.peak <= 256, "{stats:?}");
}

#[test]
fn integer_apis_never_allocate() {
    let opts = Options::FIXED_WIDTH;
    let (_, stats) = measure(|| {
        for v in [0u64, 1, 61, 62, u64::MAX] {
            let text = utilify_base62::encode_u64(v);
            assert_eq!(utilify_base62::decode_u64(&*text), Ok(v));
            let fixed = opts.encode_u128(u128::from(v) << 64);
            assert_eq!(opts.decode_u128(&*fixed), Ok(u128::from(v) << 64));
        }
        assert!(utilify_base62::decode_u64("!").is_err());
    });
    assert_eq!(stats.total, 0, "{stats:?}");
}

#[test]
fn valid_decoding_is_proportional() {
    let data: Vec<u8> = (0..20_000u32).map(|i| (i * 7) as u8).collect();
    let text = utilify_base62::encode(&data);
    let (result, stats) = measure(|| utilify_base62::decode(&text));
    assert_eq!(result.unwrap(), data);
    // Digits (one byte each), the big integer and the output.
    assert!(stats.peak <= 4 * text.len() + 4096, "{stats:?}");
}

#[test]
fn reader_helpers_stay_near_the_limit() {
    let limit = 10_000;
    let opts = Options::new().with_max_input_len(limit);
    let input = vec![b'1'; 1 << 20];
    let (result, stats) = measure(|| opts.decode_from_reader(&input[..]));
    assert!(result.is_err());
    assert!(stats.peak <= 2 * (limit + 1) + 4096, "{stats:?}");
    let (result, stats) = measure(|| opts.encode_from_reader(&input[..]));
    assert!(result.is_err());
    assert!(stats.peak <= 2 * (limit + 1) + 4096, "{stats:?}");
}
