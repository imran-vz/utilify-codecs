#![no_main]
//! RFC 1924 address decoding never panics and round-trips.

use libfuzzer_sys::fuzz_target;
use utilify_base85::rfc1924;

fuzz_target!(|data: &[u8]| {
    if let Ok(addr) = rfc1924::decode(data) {
        assert_eq!(rfc1924::encode(addr).as_bytes(), data);
    }
});
