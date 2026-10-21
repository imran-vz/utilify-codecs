//! Reservations come from validated output, not from the input's length.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used)]

use utilify_html_entities::{Context, DecodeOptions, decode_report, decode_with};

#[global_allocator]
static A: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

#[test]
fn early_error_allocates_little() {
    let input = format!("&amp;&bogus;{}", "x".repeat(8 << 20));
    let (r, stats) = utilify_alloc_counter::measure(|| decode_with(&input, &DecodeOptions::STRICT));
    assert!(r.is_err());
    assert!(stats.largest <= 64 * 1024, "{stats:?}");
    // A decode that succeeds still grows as output is produced.
    let (r, _) = utilify_alloc_counter::measure(|| decode_report(&input, Context::Text));
    assert_eq!(r.0.len(), input.len() - "amp;".len());
}
