//! Times encoding and decoding of large random inputs.
//!
//! `cargo run --release --example bench -p utilify-base58 [bytes...]`

use std::time::Instant;

fn main() {
    let sizes: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let sizes = if sizes.is_empty() {
        vec![1024, 10 * 1024, 100 * 1024, 1024 * 1024]
    } else {
        sizes
    };
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for size in sizes {
        let data: Vec<u8> = (0..size)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let t = Instant::now();
        let text = utilify_base58::encode(&data);
        let encode = t.elapsed();
        let t = Instant::now();
        let back = utilify_base58::decode(&text);
        let decode = t.elapsed();
        assert_eq!(back.as_deref(), Ok(&data[..]));
        println!("{size:>8} bytes: encode {encode:>10.2?}  decode {decode:>10.2?}");
    }
}
