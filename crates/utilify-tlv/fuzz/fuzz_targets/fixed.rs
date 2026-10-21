//! Fixed-size TLV: no panic; parse/encode round trip in every length mode.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_tlv::fixed::{self, Endian, FixedOptions};

fuzz_target!(|data: &[u8]| {
    let Some((&cfg, data)) = data.split_first() else {
        return;
    };
    let opts = FixedOptions::new(usize::from(cfg & 7) + 1, usize::from(cfg >> 3 & 7) + 1)
        .endian(if cfg & 0x40 != 0 {
            Endian::Little
        } else {
            Endian::Big
        })
        .length_includes_header(cfg & 0x80 != 0);
    if let Ok(recs) = fixed::parse(data, &opts) {
        let bytes =
            fixed::encode(recs.iter().map(|r| (r.tag(), r.value())), &opts).expect("encodes");
        assert_eq!(bytes, data);
    }
});
