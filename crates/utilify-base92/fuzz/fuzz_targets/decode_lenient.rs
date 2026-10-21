#![no_main]
//! Lenient decoding never panics, agrees with strict decoding wherever that
//! succeeds, and fails only on a bad character or an out-of-range group.

use libfuzzer_sys::fuzz_target;
use utilify_base92::{ErrorKind, Options, decode, decode_with};

fuzz_target!(|data: &[u8]| {
    for opts in [Options::SPEC.strict(false), Options::LENIENT] {
        match decode_with(data, opts) {
            Ok(bytes) => {
                assert!(bytes.len() <= data.len());
                if let Ok(strict) = decode(data) {
                    assert_eq!(strict, bytes);
                }
            }
            Err(e) => {
                assert!(matches!(
                    e.kind(),
                    ErrorKind::InvalidCharacter { .. }
                        | ErrorKind::MisplacedEmptyMarker
                        | ErrorKind::GroupOutOfRange { .. }
                ));
                assert!((e.position() as usize) < data.len());
                assert!(decode(data).is_err());
            }
        }
    }
});
