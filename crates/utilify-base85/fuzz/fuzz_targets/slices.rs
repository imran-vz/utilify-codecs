#![no_main]
//! `_to_slice`, `_into`, `Display` and the length functions agree with the
//! owned APIs for fuzzer-chosen output sizes.

use libfuzzer_sys::fuzz_target;
use utilify_base85::{ErrorKind, Options};

const PRESETS: [Options; 8] = [
    Options::ASCII85,
    Options::ASCII85_BARE,
    Options::BTOA,
    Options::Z85,
    Options::Z85_PADDED,
    Options::RFC1924,
    Options::ADOBE.line_width(3),
    Options::BTOA.line_width(80),
];

fuzz_target!(|input: &[u8]| {
    let Some((&ctl, data)) = input.split_first() else {
        return;
    };
    let opts = PRESETS[usize::from(ctl & 7)];
    let size = usize::from(ctl >> 3) * 4;

    let decoded = opts.decode(data);
    assert_eq!(
        opts.decoded_len(data),
        decoded.as_ref().map(Vec::len).map_err(|e| *e)
    );
    let mut out = vec![0u8; size];
    match (opts.decode_to_slice(data, &mut out), &decoded) {
        (Ok(n), Ok(v)) => assert_eq!(&out[..n], v.as_slice()),
        (Err(e), Ok(v)) => {
            assert_eq!(e.kind(), ErrorKind::OutputTooSmall);
            assert!(v.len() > size);
        }
        (Err(e), Err(d)) => assert!(e == *d || e.kind() == ErrorKind::OutputTooSmall),
        (Ok(_), Err(d)) => panic!("slice accepted, owned rejected with {d}"),
    }
    let mut v = vec![7u8];
    match opts.decode_into(data, &mut v) {
        Ok(n) => assert_eq!(n + 1, v.len()),
        Err(_) => assert_eq!(v, [7]),
    }

    let encoded = opts.encode(data);
    if let Ok(s) = &encoded {
        assert_eq!(opts.encoded_len(data).ok(), Some(s.len()));
        assert!(
            opts.max_encoded_len(data.len())
                .is_some_and(|m| m >= s.len())
        );
        assert_eq!(
            opts.display(data).map(|d| d.to_string()).ok().as_ref(),
            Some(s)
        );
        assert_eq!(opts.decode(s).as_deref(), Ok(data));
        let mut out = vec![0u8; size];
        match opts.encode_to_slice(data, &mut out) {
            Ok(n) => assert_eq!(&out[..n], s.as_bytes()),
            Err(e) => {
                assert_eq!(e.kind(), ErrorKind::OutputTooSmall);
                assert!(s.len() > size);
            }
        }
    }
});
