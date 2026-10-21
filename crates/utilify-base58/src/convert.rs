//! Radix conversion between big-endian bytes and big-endian base-58 digits.
//!
//! Both directions treat the input as one unsigned integer (draft-msporny-base58-03
//! §3 and §4; Bitcoin Core `src/base58.h`). Leading-zero handling is done by the
//! callers; these functions only see the significant part.
//!
//! Encoding uses `num-bigint`'s `to_radix_be`, which is sub-quadratic.
//! Decoding builds the integer with a balanced product tree (each level
//! combines `high * 58^(10 * 2^k) + low`), so the cost is dominated by a few
//! large multiplications (Karatsuba / Toom-3 in `num-bigint`) instead of the
//! quadratic digit-by-digit Horner scheme.

use alloc::vec::Vec;

use num_bigint::BigUint;

/// Base-58 digits packed into one `u64` leaf (58^10 < 2^64).
const LEAF_DIGITS: usize = 10;
/// 58^10.
const LEAF_BASE: u64 = 430_804_206_899_405_824;
/// Below this many digits a plain Horner loop over `BigUint` is cheap enough.
const SMALL_DIGITS: usize = 64;
/// Below this many bytes, encode with an in-place schoolbook division.
const SMALL_BYTES: usize = 64;

/// Converts a big-endian byte string (any length, may start with zeros) to
/// big-endian base-58 digit values `0..58` without leading zero digits.
/// The integer zero (including the empty input) yields no digits.
pub(crate) fn bytes_to_digits(bytes: &[u8]) -> Vec<u8> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    if bytes.is_empty() {
        return Vec::new();
    }
    if bytes.len() <= SMALL_BYTES {
        return small_bytes_to_digits(bytes);
    }
    BigUint::from_bytes_be(bytes).to_radix_be(58)
}

/// Schoolbook conversion for short inputs: repeated division by 58 of the
/// byte string viewed as a base-256 number.
fn small_bytes_to_digits(bytes: &[u8]) -> Vec<u8> {
    let mut num = bytes.to_vec();
    let mut start = 0;
    let mut out = Vec::with_capacity(bytes.len() * 138 / 100 + 1);
    while start < num.len() {
        let mut rem: u32 = 0;
        for b in &mut num[start..] {
            let cur = (rem << 8) | u32::from(*b);
            // cur < 58 * 256, so the quotient fits in a byte.
            *b = (cur / 58) as u8;
            rem = cur % 58;
        }
        out.push(rem as u8);
        while start < num.len() && num[start] == 0 {
            start += 1;
        }
    }
    out.reverse();
    out
}

/// Converts big-endian base-58 digit values (each `< 58`, leading zero digits
/// allowed) to the minimal big-endian byte string of the same integer.
/// The integer zero yields an empty vector.
pub(crate) fn digits_to_bytes(digits: &[u8]) -> Vec<u8> {
    let start = digits.iter().position(|&d| d != 0).unwrap_or(digits.len());
    let digits = &digits[start..];
    if digits.is_empty() {
        return Vec::new();
    }
    let value = if digits.len() <= SMALL_DIGITS {
        horner(digits)
    } else {
        product_tree(digits)
    };
    value.to_bytes_be()
}

/// Value of at most `LEAF_DIGITS` digits.
fn leaf(digits: &[u8]) -> u64 {
    digits.iter().fold(0u64, |acc, &d| acc * 58 + u64::from(d))
}

fn horner(digits: &[u8]) -> BigUint {
    let mut value = BigUint::from(0u32);
    for chunk in digits.chunks(LEAF_DIGITS) {
        value *= 58u64.pow(chunk.len() as u32);
        value += leaf(chunk);
    }
    value
}

fn product_tree(digits: &[u8]) -> BigUint {
    // Leaves are cut from the least significant end, so every leaf except the
    // leftmost holds exactly LEAF_DIGITS digits. Pairing from the right keeps
    // that invariant at every level: each right-hand node at level k spans
    // exactly LEAF_DIGITS * 2^k digits.
    let mut nodes: Vec<BigUint> = Vec::with_capacity(digits.len() / LEAF_DIGITS + 1);
    let mut end = digits.len();
    while end > 0 {
        let start = end.saturating_sub(LEAF_DIGITS);
        nodes.push(BigUint::from(leaf(&digits[start..end])));
        end = start;
    }
    nodes.reverse();

    let mut weight = BigUint::from(LEAF_BASE);
    while nodes.len() > 1 {
        let mut next = Vec::with_capacity(nodes.len() / 2 + 1);
        while nodes.len() >= 2 {
            let (Some(low), Some(high)) = (nodes.pop(), nodes.pop()) else {
                break;
            };
            next.push(high * &weight + low);
        }
        next.extend(nodes.pop());
        next.reverse();
        nodes = next;
        if nodes.len() > 1 {
            weight = &weight * &weight;
        }
    }
    nodes.pop().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn product_tree_matches_horner() {
        let mut x: u32 = 12345;
        for len in [65usize, 99, 100, 101, 640, 1000, 1281] {
            let digits: Vec<u8> = (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    ((x >> 16) % 58) as u8
                })
                .collect();
            assert_eq!(product_tree(&digits), horner(&digits), "len {len}");
        }
    }

    #[test]
    fn small_and_big_encoders_agree() {
        let bytes: Vec<u8> = (1..=SMALL_BYTES as u8).collect();
        assert_eq!(
            small_bytes_to_digits(&bytes),
            BigUint::from_bytes_be(&bytes).to_radix_be(58)
        );
    }
}
