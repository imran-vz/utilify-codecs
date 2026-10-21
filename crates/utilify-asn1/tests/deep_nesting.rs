//! Nesting to the depth limit on a thread with a 512 KiB stack (the stack
//! size Utilify runs decoders on).
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use common::is_err;
use utilify_asn1::{
    DEFAULT_MAX_DEPTH, DecodeOptions as Options, DumpOptions, ErrorKind, dump, encode_length, parse,
};

const STACK: usize = 512 * 1024;

fn on_small_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// `levels` nested SEQUENCEs (definite) around a NULL.
fn nested_definite(levels: usize) -> Vec<u8> {
    let mut v = vec![0x05, 0x00];
    for _ in 0..levels {
        let mut outer = vec![0x30];
        encode_length(v.len(), &mut outer);
        outer.extend(v);
        v = outer;
    }
    v
}

/// `levels` nested indefinite-length SEQUENCEs around a NULL.
fn nested_indefinite(levels: usize) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(std::iter::repeat_n([0x30, 0x80], levels).flatten());
    v.extend([0x05, 0x00]);
    v.extend(std::iter::repeat_n([0x00, 0x00], levels).flatten());
    v
}

/// OCTET STRINGs each encapsulating the next.
fn nested_octets(levels: usize) -> Vec<u8> {
    let mut v = vec![0x05, 0x00];
    for _ in 0..levels {
        let mut outer = vec![0x04];
        encode_length(v.len(), &mut outer);
        outer.extend(v);
        v = outer;
    }
    v
}

#[test]
fn der_to_the_limit() {
    on_small_stack(|| {
        // The NULL sits at depth DEFAULT_MAX_DEPTH: allowed.
        let ok = nested_definite(DEFAULT_MAX_DEPTH);
        let e = parse(common::lk(&ok), &Options::der()).unwrap();
        let text = dump(&e, &DumpOptions::default());
        assert_eq!(text.lines().count(), DEFAULT_MAX_DEPTH + 1);
        assert_eq!(e.to_vec(), ok);
        drop(e);
        let too_deep = nested_definite(DEFAULT_MAX_DEPTH + 1);
        assert!(is_err(
            &parse(common::lk(&too_deep), &Options::der()),
            ErrorKind::DepthLimit,
            None
        ));
    });
}

#[test]
fn ber_indefinite_to_the_limit() {
    on_small_stack(|| {
        let ok = nested_indefinite(DEFAULT_MAX_DEPTH);
        let e = parse(common::lk(&ok), &Options::ber()).unwrap();
        assert_eq!(e.encoded_len(), ok.len());
        assert_eq!(e.to_vec(), ok);
        drop(e);
        let too_deep = nested_indefinite(DEFAULT_MAX_DEPTH + 1);
        assert!(is_err(
            &parse(common::lk(&too_deep), &Options::ber()),
            ErrorKind::DepthLimit,
            None
        ));
    });
}

#[test]
fn encapsulation_to_the_limit() {
    on_small_stack(|| {
        let opts = Options::der().detect_encapsulated(true);
        let bytes = nested_octets(DEFAULT_MAX_DEPTH);
        let e = parse(&bytes, &opts).unwrap();
        assert_eq!(e.to_vec(), bytes);
        let mut depth = 0;
        e.walk(|_, d| depth = depth.max(d));
        assert_eq!(depth, DEFAULT_MAX_DEPTH);
        drop(e);
        // One level more: the innermost OCTET STRING stays opaque.
        let bytes = nested_octets(DEFAULT_MAX_DEPTH + 2);
        let e = parse(&bytes, &opts).unwrap();
        let mut depth = 0;
        e.walk(|_, d| depth = depth.max(d));
        assert_eq!(depth, DEFAULT_MAX_DEPTH);
    });
}
