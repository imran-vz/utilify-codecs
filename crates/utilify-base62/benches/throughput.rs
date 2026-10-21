//! Times encoding and decoding of 100 KB (`cargo bench -p utilify-base62`).
//!
//! No benchmark framework: a few timed repetitions with `std::time`.

use std::hint::black_box;
use std::time::Instant;

use utilify_base62::{LeadingZeros, Options};

fn main() {
    // Deterministic pseudo-random 100 KB (xorshift64).
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let data: Vec<u8> = (0..100 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    for (name, policy) in [
        ("preserve", LeadingZeros::Preserve),
        ("integer", LeadingZeros::Integer),
        ("fixed width", LeadingZeros::FixedWidth),
    ] {
        let opts = Options::new()
            .with_leading_zeros(policy)
            .with_max_input_len(usize::MAX);
        let mut text = String::new();
        let start = Instant::now();
        let reps = 3;
        for _ in 0..reps {
            text = opts.encode(black_box(&data));
        }
        let enc = start.elapsed() / reps;
        let start = Instant::now();
        let mut back = Vec::new();
        for _ in 0..reps {
            back = opts.decode(black_box(&text)).expect("valid text");
        }
        let dec = start.elapsed() / reps;
        assert_eq!(back, data);
        println!(
            "{name}: 100 KB -> {} symbols; encode {enc:?}, decode {dec:?}",
            text.len()
        );
    }
    // Decoding at the default input limit (the worst case of the defaults).
    let text = "z".repeat(utilify_base62::DEFAULT_MAX_INPUT_LEN);
    let start = Instant::now();
    let out = utilify_base62::decode(black_box(&text)).expect("valid text");
    println!(
        "decode at the 64 KiB default limit: {:?} ({} bytes)",
        start.elapsed(),
        out.len()
    );
    let start = Instant::now();
    let mut acc = 0u64;
    for i in 0..1_000_000u64 {
        let id = utilify_base62::encode_u64(black_box(i.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        acc = acc.wrapping_add(utilify_base62::decode_u64(&*id).expect("valid"));
    }
    println!("1M u64 round trips: {:?} ({acc})", start.elapsed());
}
