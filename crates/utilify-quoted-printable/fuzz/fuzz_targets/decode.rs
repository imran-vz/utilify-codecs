//! Every Quoted-Printable decoder on arbitrary bytes: no panics; lenient
//! decoding fails only on the white-space limit, and never without it;
//! strict success implies lenient agrees; errors leave buffers unchanged.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_quoted_printable::{
    DecodeOptions, ErrorKind, LineEnding, decode, decode_into, decode_with,
};

fuzz_target!(|data: &[u8]| {
    let unlimited = DecodeOptions::LENIENT.max_whitespace_segments(usize::MAX);
    let lenient = decode_with(data, &unlimited).expect("lenient without limit never fails");
    match decode_with(data, &DecodeOptions::LENIENT) {
        Ok(limited) => assert_eq!(limited, lenient),
        Err(e) => assert_eq!(e.kind(), ErrorKind::WhitespaceLimit),
    }
    if let Ok(strict) = decode(data) {
        assert_eq!(strict, lenient);
    }
    let mut out = b"prefix".to_vec();
    if decode_into(data, &DecodeOptions::STRICT, &mut out).is_err() {
        assert_eq!(out, b"prefix");
    }
    let _ = decode_with(data, &DecodeOptions::STRICT.line_ending(LineEnding::Lf));
    decode_with(data, &unlimited.line_ending(LineEnding::Lf)).expect("never fails");
});
