//! Fixed-size TLV: no panic; parse/encode round trip in every layout
//! (tag of 0 to 16 bytes, fixed or BER length, either byte order, length of
//! the value or of the record). Also `ber::decode_length` on its own.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_tlv::ber::{self, BerOptions};
use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding};

fuzz_target!(|data: &[u8]| {
    let [cfg, cfg2, data @ ..] = data else {
        return;
    };
    let ber_length = cfg2 & 1 != 0;
    let minimal = cfg2 & 2 != 0;
    let length_size = usize::from(cfg >> 3 & 7) + 1 + usize::from(cfg2 >> 4 & 3) * 4;
    // BER lengths: also the X.690 maximum of 126 subsequent bytes.
    let length_size = if ber_length && cfg2 & 0x40 != 0 {
        ber::MAX_LENGTH_BYTES
    } else {
        length_size
    };
    let opts = FixedOptions::new(
        usize::from(cfg & 7) + usize::from(cfg2 >> 2 & 3) * 4,
        length_size,
    )
    .endian(if cfg & 0x40 != 0 {
        Endian::Little
    } else {
        Endian::Big
    })
    .length_includes_header(cfg & 0x80 != 0)
    .length_encoding(if ber_length {
        LengthEncoding::Ber
    } else {
        LengthEncoding::Fixed
    })
    .require_minimal_length(minimal);
    if let Ok(recs) = fixed::parse(data, &opts) {
        let bytes =
            fixed::encode(recs.iter().map(|r| (r.tag(), r.value())), &opts).expect("encodes");
        if !ber_length || minimal {
            assert_eq!(bytes, data);
        } else {
            let again = fixed::parse(&bytes, &opts).expect("re-parses");
            assert!(
                again
                    .iter()
                    .map(|r| (r.tag(), r.value()))
                    .eq(recs.iter().map(|r| (r.tag(), r.value())))
            );
        }
    }
    let lopts = BerOptions::STRICT
        .max_length_bytes([1, 2, 3, 4, 8, 9, 33, 126][usize::from(cfg & 7)])
        .require_minimal_length(minimal);
    if let Ok((length, used)) = ber::decode_length(data, &lopts) {
        assert!(used <= data.len());
        if minimal {
            assert_eq!(&*length.to_bytes(), &data[..used]);
        }
    }
});
