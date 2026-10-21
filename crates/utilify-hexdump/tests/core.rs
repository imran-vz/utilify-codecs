//! The `no_std` core without `alloc`: plain hex into a `fmt::Write` and a
//! fixed slice. Runs in every feature configuration.
#![allow(clippy::unwrap_used)]

use core::fmt::Write;

use utilify_hexdump::ErrorKind;
use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};

/// A fixed-size `fmt::Write`.
struct Fixed {
    buf: [u8; 64],
    len: usize,
}

impl Write for Fixed {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        self.buf
            .get_mut(self.len..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[test]
fn encode_and_decode_without_alloc() {
    let mut out = Fixed {
        buf: [0; 64],
        len: 0,
    };
    let opts = EncodeOptions::new(Delimiter::Colon).uppercase(true);
    hex::encode_to(b"\xde\xad\xbe\xef", &opts, &mut out).unwrap();
    let text = core::str::from_utf8(&out.buf[..out.len]).unwrap();
    assert_eq!(text, "DE:AD:BE:EF");
    assert_eq!(hex::detect_delimiter(text), Some(Delimiter::Colon));

    let mut bytes = [0u8; 4];
    assert_eq!(hex::decode_to_slice(text, None, &mut bytes), Ok(4));
    assert_eq!(bytes, *b"\xde\xad\xbe\xef");
    let mut short = [0u8; 3];
    let e = hex::decode_to_slice(text, None, &mut short).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::BufferTooSmall);
}
