//! Regression tests for library review round 11: a CER BIT STRING whose last
//! fragment holds only the unused-bits octet is valid (X.690 9.2).
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use utilify_asn1::serde::{Implicit, from_slice_with};
use utilify_asn1::{
    BitString, DecodeOptions, EncodeOptions, Encoder, Event, StreamReader, Value, parse,
};

/// Two full 1000-octet fragments (999 data octets each), then `03 01 00`.
fn cer_with_empty_last(first: u8) -> (Vec<u8>, Vec<u8>) {
    let data: Vec<u8> = (0..1998u32).map(|i| (i % 251) as u8).collect();
    let mut v = vec![first, 0x80];
    for chunk in data.chunks(999) {
        v.extend([0x03, 0x82, 0x03, 0xe8, 0x00]);
        v.extend(chunk);
    }
    v.extend([0x03, 0x01, 0x00, 0x00, 0x00]);
    (v, data)
}

#[test]
fn final_fragment_with_only_the_unused_bits_octet() {
    let (cer, data) = cer_with_empty_last(0x23);
    let want = BitString::from_bytes(data.clone());
    for opts in [DecodeOptions::cer(), DecodeOptions::ber()] {
        // Slice reader / tree.
        let el = parse(&cer, &opts).unwrap();
        match el.value() {
            Some(Value::BitString(b)) => assert_eq!(b, want),
            other => panic!("{other:?}"),
        }
        // Streaming, with small buffers.
        let mut r = StreamReader::new(&cer[..], &opts.max_buffered_len(16));
        while let Some(e) = r.next().unwrap() {
            let _ = matches!(e, Event::Chunk(_));
        }
        // Codec.
        use tokio_util::codec::Decoder;
        let mut codec = utilify_asn1::codec::ElementCodec::new(opts);
        let mut buf = bytes::BytesMut::from(&cer[..]);
        assert_eq!(codec.decode(&mut buf).unwrap().as_deref(), Some(&cer[..]));
        // serde, plain and implicitly tagged.
        let b: BitString<'_> = from_slice_with(&cer, &opts).unwrap();
        assert_eq!(b, want);
        let (imp, _) = cer_with_empty_last(0xa0);
        let b: Implicit<BitString<'_>, 0> = from_slice_with(&imp, &opts).unwrap();
        assert_eq!(b.0, want);
    }
    // An OCTET STRING fragment with no contents octets is still refused, as
    // is a BIT STRING too short for the constructed form.
    let mut empty_octets = vec![0x24, 0x80, 0x04, 0x82, 0x03, 0xe8];
    empty_octets.extend([0u8; 1000]);
    empty_octets.extend([0x04, 0x01, 0x00, 0x04, 0x00, 0x00, 0x00]);
    assert!(parse(&empty_octets, &DecodeOptions::cer()).is_err());
    // Our CER encoder writes the canonical form: the last fragment carries
    // data whenever there is any.
    let mut e = Encoder::new(EncodeOptions::cer());
    e.bit_string(&want).unwrap();
    let ours = e.finish().unwrap();
    let el = parse(&ours, &DecodeOptions::cer()).unwrap();
    let lens: Vec<usize> = el
        .children()
        .iter()
        .map(|c| c.primitive_bytes().unwrap().len())
        .collect();
    assert_eq!(lens, [1000, 1000]);
    assert_ne!(ours, cer);
    assert!(matches!(el.value(), Some(Value::BitString(b)) if b == want));
}
