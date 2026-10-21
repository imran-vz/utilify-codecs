//! Base64, base64url and base16 (RFC 4648) for tags 21-23, 33 and 34.

use alloc::string::String;

const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// RFC 4648 §4 (`url == false`, with padding when `pad`) or §5.
pub(crate) fn encode(bytes: &[u8], url: bool, pad: bool) -> String {
    let alpha = if url { URL } else { STD };
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        let chars = chunk.len() + 1;
        for i in 0..4 {
            if i < chars {
                out.push(alpha[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else if pad {
                out.push('=');
            }
        }
    }
    out
}

/// Base16 with uppercase digits (RFC 4648 §8), as tag 23 asks.
pub(crate) fn encode_hex_upper(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}

pub(crate) fn sextet(c: u8, url: bool) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' if !url => 62,
        b'/' if !url => 63,
        b'-' if url => 62,
        b'_' if url => 63,
        _ => return None,
    } as u32)
}

/// Whether `s` is canonical base64 (with padding) or base64url (without),
/// as tags 34 and 33 require (RFC 8949 §3.4.5.3).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_valid(s: &str, url: bool) -> bool {
    let b = s.as_bytes();
    let data = if url {
        b
    } else {
        if b.len() % 4 != 0 {
            return false;
        }
        let pad = b.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 {
            return false;
        }
        &b[..b.len() - pad]
    };
    if data.len() % 4 == 1 {
        return false;
    }
    if !url && !b.is_empty() && b.len() - data.len() != (4 - data.len() % 4) % 4 {
        return false;
    }
    let mut last = 0;
    for &c in data {
        match sextet(c, url) {
            Some(v) => last = v,
            None => return false,
        }
    }
    // Padding bits in the last character must be zero (RFC 4648 §3.5).
    match data.len() % 4 {
        2 => last & 0x0f == 0,
        3 => last & 0x03 == 0,
        _ => true,
    }
}
