//! Large inputs: 100 KB round trips and agreement with a naive reference.
#![cfg(feature = "std")]

use utilify_base58::{decode, encode};

fn data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Digit-by-digit encoder straight from draft-msporny-base58-03 §3.
fn naive_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    let mut digits: Vec<u8> = Vec::new(); // little-endian base 58
    for &b in &bytes[zeros..] {
        let mut carry = u32::from(b);
        for d in &mut digits {
            carry += u32::from(*d) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let mut out = "1".repeat(zeros);
    out.extend(
        digits
            .iter()
            .rev()
            .map(|&d| char::from(ALPHABET[usize::from(d)])),
    );
    out
}

#[test]
fn agrees_with_naive_reference() {
    for (len, seed) in [(65, 1), (100, 2), (257, 3), (1000, 4), (3000, 5)] {
        let mut bytes = data(len, seed);
        bytes[0] = 0;
        let text = encode(&bytes);
        assert_eq!(text, naive_encode(&bytes), "len {len}");
        assert_eq!(decode(&text), Ok(bytes), "len {len}");
    }
}

#[test]
fn round_trip_100_kb() {
    let mut bytes = vec![0u8; 3];
    bytes.extend(data(100 * 1024, 42));
    let text = encode(&bytes);
    assert!(text.starts_with("111"));
    // log(256) / log(58) ~= 1.3657 characters per byte.
    assert!((139_000..141_000).contains(&text.len()), "{}", text.len());
    assert_eq!(decode(&text), Ok(bytes));
}

#[test]
fn round_trip_on_small_stack() {
    // Utilify runs codecs on 512 KiB threads; nothing here recurses.
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let bytes = data(50 * 1024, 7);
            decode(encode(&bytes)) == Ok(bytes)
        })
        .expect("spawn");
    assert!(handle.join().expect("no panic"));
}

#[test]
fn slice_and_io_apis_on_large_input() {
    use utilify_base58::{Alphabet, Limits};
    let a = Alphabet::BITCOIN;
    let bytes = data(100 * 1024, 9);
    let text = encode(&bytes);
    let mut buf = vec![0u8; a.max_encoded_len(bytes.len())];
    let n = a.encode_to_slice(&bytes, &mut buf).expect("fits");
    assert_eq!(&buf[..n], text.as_bytes());
    let mut out = vec![0u8; text.len()];
    let m = a.decode_to_slice(&text, &mut out).expect("valid");
    assert_eq!(&out[..m], &bytes[..]);
    assert_eq!(a.display(&bytes).to_string(), text);
    assert_eq!(
        a.decode_from_reader(text.as_bytes(), Limits::DEFAULT)
            .as_deref()
            .ok(),
        Some(&bytes[..])
    );
}

#[test]
fn every_api_on_small_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let a = utilify_base58::Alphabet::RIPPLE;
            let bytes = data(20 * 1024, 11);
            let text = a.encode(&bytes);
            let mut s = String::new();
            a.encode_into(&bytes[..200], &mut s);
            let mut buf = vec![0u8; a.max_encoded_len(bytes.len())];
            let n = a.encode_to_slice(&bytes, &mut buf).ok();
            let mut out = vec![0u8; text.len()];
            let m = a.decode_to_slice(&text, &mut out).ok();
            let mut v = Vec::new();
            let ok = a.decode_into(&s, &mut v).is_ok();
            n == Some(text.len())
                && m == Some(bytes.len())
                && ok
                && a.display(&bytes).to_string() == text
        })
        .expect("spawn");
    assert!(handle.join().expect("no panic"));
}
