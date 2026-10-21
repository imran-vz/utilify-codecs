//! Shared test helpers.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

/// The JSON text rendering, parsed by serde_json (an independent JSON
/// parser).
pub fn to_value(
    s: &utilify_avro::Schema,
    ty: utilify_avro::TypeId,
    d: &utilify_avro::Datum,
    o: &utilify_avro::JsonOptions,
) -> Result<serde_json::Value, utilify_avro::Error> {
    let mut text = String::new();
    utilify_avro::write_json(&mut text, s, ty, d, o)?;
    Ok(serde_json::from_str(&text).unwrap())
}

pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Standard base64 (RFC 4648 §4) decoding, for fixture transport.
pub fn base64(s: &str) -> Vec<u8> {
    fn val(c: u8) -> u32 {
        match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("bad base64 {c}"),
        }
    }
    let s: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    out
}

/// Builds a container file: header with `avro.schema` (+ optional codec), the
/// given blocks (count, raw data) and a fixed sync marker.
pub fn container(schema: &str, codec: Option<&str>, blocks: &[(i64, &[u8])]) -> Vec<u8> {
    let mut f = b"Obj\x01".to_vec();
    let mut meta: Vec<(&str, &[u8])> = vec![("avro.schema", schema.as_bytes())];
    if let Some(c) = codec {
        meta.push(("avro.codec", c.as_bytes()));
    }
    f.extend(zz(meta.len() as i64));
    for (k, v) in meta {
        f.extend(zz(k.len() as i64));
        f.extend(k.as_bytes());
        f.extend(zz(v.len() as i64));
        f.extend(v);
    }
    f.push(0);
    f.extend(SYNC);
    for (count, data) in blocks {
        f.extend(zz(*count));
        f.extend(zz(data.len() as i64));
        f.extend(*data);
        f.extend(SYNC);
    }
    f
}

pub const SYNC: [u8; 16] = *b"0123456789abcdef";

/// Zig-zag varint encoding of a long (§ Binary Encoding).
pub fn zz(n: i64) -> Vec<u8> {
    let mut u = ((n << 1) ^ (n >> 63)) as u64;
    let mut out = Vec::new();
    loop {
        let b = (u & 0x7f) as u8;
        u >>= 7;
        if u == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

/// A string/bytes value: length then bytes.
pub fn bstr(b: &[u8]) -> Vec<u8> {
    let mut v = zz(b.len() as i64);
    v.extend(b);
    v
}
