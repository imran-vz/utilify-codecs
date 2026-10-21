//! Base58Check: payload || first 4 bytes of SHA-256(SHA-256(payload))
//! (Bitcoin wiki "Base58Check encoding"; Bitcoin Core `base58.h`).
#![cfg(all(feature = "check", feature = "std"))]

mod common;

use common::{hex, invalid, parts};
use utilify_base58::{Alphabet, CHECKSUM_LEN, DecodeErrorKind, decode_check, encode_check};

/// (alphabet, payload hex, text). Public, widely reproduced values:
/// the Bitcoin genesis coinbase address, the Bitcoin wiki's WIF example,
/// and the XRP Ledger's special addresses ACCOUNT_ZERO and ACCOUNT_ONE.
fn vectors() -> Vec<(Alphabet, Vec<u8>, &'static str)> {
    vec![
        (
            Alphabet::BITCOIN,
            hex("0062e907b15cbf27d5425399ebf6f0fb50ebb88f18"),
            "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa",
        ),
        (
            Alphabet::BITCOIN,
            hex("800c28fca386c7a227600b2fe50b7cae11ec86d3bf1fbe471be89827e19d72aa1d"),
            "5HueCGU8rMjxEXxiPuD5BDku4MkFqeZyd4dZ1jvhTVqvbTLvyTJ",
        ),
        (Alphabet::RIPPLE, vec![0; 21], "rrrrrrrrrrrrrrrrrrrrrhoLvTp"),
        (
            Alphabet::RIPPLE,
            hex("000000000000000000000000000000000000000001"),
            "rrrrrrrrrrrrrrrrrrrrBZbvji",
        ),
    ]
}

#[test]
fn known_vectors_through_every_api() {
    for (a, payload, text) in vectors() {
        assert_eq!(a.encode_check(&payload), text);
        let mut s = String::from(">");
        assert_eq!(a.encode_check_into(&payload, &mut s), text.len());
        assert_eq!(&s[1..], text);
        let mut buf = vec![0u8; a.max_encoded_check_len(payload.len())];
        let n = a.encode_check_to_slice(&payload, &mut buf).expect("fits");
        assert_eq!(&buf[..n], text.as_bytes());

        assert_eq!(a.decode_check(text), Ok(payload.clone()));
        let mut v = vec![9];
        assert_eq!(a.decode_check_into(text, &mut v), Ok(payload.len()));
        assert_eq!(&v[1..], &payload[..]);
        let mut out = vec![0u8; text.len()];
        let m = a.decode_check_to_slice(text, &mut out).expect("valid");
        assert_eq!(&out[..m], &payload[..]);

        // The plain decoding is the payload followed by the checksum.
        let raw = a.decode(text).expect("valid");
        assert_eq!(raw.len(), payload.len() + CHECKSUM_LEN);
        assert_eq!(&raw[..payload.len()], &payload[..]);
    }
}

#[test]
fn crate_root_shortcuts_use_bitcoin() {
    let (_, payload, text) = vectors().remove(0);
    assert_eq!(encode_check(&payload), text);
    assert_eq!(decode_check(text), Ok(payload));
}

#[test]
fn empty_payload() {
    // Only the checksum of the empty string: 5df6e0e2.
    let text = encode_check(&[]);
    assert_eq!(utilify_base58::decode(&text), Ok(hex("5df6e0e2")));
    assert_eq!(decode_check(&text), Ok(vec![]));
}

#[test]
fn corrupted_checksum() {
    let e = decode_check("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNb").expect_err("bad");
    assert!(matches!(e.kind(), DecodeErrorKind::ChecksumMismatch { .. }));
    if let DecodeErrorKind::ChecksumMismatch { expected, found } = e.kind() {
        assert_ne!(expected, found);
        assert_eq!(found[..3], expected[..3]);
    }
    assert_eq!((e.index(), e.byte_offset()), (None, None));
    assert!(
        e.to_string()
            .starts_with("Base58Check checksum mismatch: expected ")
    );

    // Every single-symbol substitution in an address is detected.
    let text = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
    for i in 1..text.len() {
        for c in ['2', 'z'] {
            let mut t: Vec<u8> = text.into();
            if t[i] == c as u8 {
                continue;
            }
            t[i] = c as u8;
            assert!(decode_check(&t).is_err(), "{}", String::from_utf8_lossy(&t));
        }
    }
}

#[test]
fn too_short_for_checksum() {
    for text in ["", "1", "111", "2NE"] {
        let e = decode_check(text).expect_err("short");
        let len = utilify_base58::decode(text).expect("valid").len();
        assert_eq!(e.kind(), DecodeErrorKind::MissingChecksum { len });
        let mut buf = [0u8; 8];
        assert_eq!(
            Alphabet::BITCOIN
                .decode_check_to_slice(text, &mut buf)
                .map_err(|e| e.kind()),
            Err(DecodeErrorKind::MissingChecksum { len })
        );
    }
    assert_eq!(
        decode_check("").expect_err("empty").to_string(),
        "decoded 0 bytes, fewer than the 4-byte Base58Check checksum"
    );
}

#[test]
fn errors_keep_positions_and_buffers() {
    let e = decode_check("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfN0").expect_err("bad");
    assert_eq!(parts(&e), invalid('0', 33, 33));
    let mut v = vec![1, 2, 3];
    assert!(
        Alphabet::BITCOIN
            .decode_check_into("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNb", &mut v)
            .is_err()
    );
    assert_eq!(v, [1, 2, 3], "unchanged on checksum error");
    let mut small = [0u8; 4];
    assert_eq!(
        Alphabet::BITCOIN
            .encode_check_to_slice(&[1, 2, 3], &mut small)
            .map_err(|e| e.kind()),
        Err(utilify_base58::EncodeErrorKind::BufferTooSmall)
    );
}

#[test]
fn large_payload_uses_fast_path() {
    let payload: Vec<u8> = (0..5000u32).map(|i| (i * 7 + 3) as u8).collect();
    let text = encode_check(&payload);
    assert_eq!(decode_check(&text), Ok(payload.clone()));
    let mut buf = vec![0u8; Alphabet::BITCOIN.max_encoded_check_len(payload.len())];
    let n = Alphabet::BITCOIN
        .encode_check_to_slice(&payload, &mut buf)
        .expect("fits");
    assert_eq!(&buf[..n], text.as_bytes());
}
