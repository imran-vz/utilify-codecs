use utilify_cobs::{Options, Variant};

/// Options selected by the low five bits of `b`, with a frame limit from
/// `limit` (0 means the default).
#[allow(dead_code)]
pub fn options(b: u8) -> Options {
    Options::STANDARD
        .variant(if b & 1 == 0 {
            Variant::Cobs
        } else {
            Variant::CobsR
        })
        .delimiter(b & 2 != 0)
        .always_append_phantom(b & 4 != 0)
        .lenient(b & 8 != 0)
        .skip_empty_frames(b & 16 != 0)
}

/// Chunk sizes (1..=64) taken from `seed`, for splitting input.
#[allow(dead_code)]
pub fn chunks(seed: &[u8]) -> Vec<usize> {
    let v: Vec<usize> = seed.iter().map(|&b| usize::from(b % 64) + 1).collect();
    if v.is_empty() { vec![7] } else { v }
}
