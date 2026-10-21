//! Allocation behaviour: borrowing decoders allocate nothing when there is
//! nothing to do, tokens of unstructured text allocate nothing, and
//! reservations stay capped.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, missing_docs)]

use std::borrow::Cow;

use utilify_alloc_counter::{Counting, measure};
use utilify_rfc2047::{Context, DecodeOptions, decode_with, tokens, unfold};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn nothing_to_decode_allocates_nothing() {
    let text = "Re: plain text, (a comment) <a@b.example>".repeat(100);
    for context in [
        Context::Unstructured,
        Context::Structured,
        Context::AddressList,
        Context::Phrase,
        Context::Literal,
    ] {
        for base in [DecodeOptions::STRICT, DecodeOptions::LENIENT] {
            let opts = base.with_context(context);
            let (result, stats) =
                measure(|| decode_with(&text, &opts).map(|c| matches!(c, Cow::Borrowed(_))));
            assert!(result.unwrap());
            assert_eq!(stats.count, 0, "{context:?}");
        }
    }
    let (r, stats) = measure(|| matches!(unfold("a\r\nb"), Cow::Borrowed(_)));
    assert!(r);
    assert_eq!(stats.count, 0);
}

#[test]
fn unstructured_tokens_allocate_nothing() {
    let text = "a =?UTF-8?Q?b?= c =?x?Q?d?= ".repeat(50);
    let (n, stats) = measure(|| tokens(&text, &DecodeOptions::STRICT).count());
    assert_eq!(n, 201);
    assert_eq!(stats.count, 0);
}

/// Decoding output is reserved up to a cap, not from the input length.
#[test]
fn reservations_are_capped() {
    // Lenient, one huge malformed-but-word-shaped run: nothing decodes.
    let text = format!("=?UTF-8?B?{}?=", "!".repeat(4 << 20));
    let (r, stats) = measure(|| decode_with(&text, &DecodeOptions::LENIENT).unwrap().len());
    assert_eq!(r, text.len());
    assert!(stats.largest <= text.len() + 64 * 1024, "{stats:?}");
}
