//! Spec vectors: Cheshire & Baker, "Consistent Overhead Byte Stuffing",
//! IEEE/ACM ToN 7(2), 1999; the Wikipedia "Encoding examples" table; and the
//! COBS/R examples from McQueen's COBS/R description.

#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_cobs::{ErrorKind, Options, Result, Variant, decode, decode_with, encode, encode_with};

/// Kind and position of an error, for compact assertions.
fn err<T: std::fmt::Debug>(r: Result<T>) -> (ErrorKind, Option<usize>) {
    let e = r.unwrap_err();
    (e.kind(), e.position())
}

fn seq(from: u8, to_inclusive: u8) -> Vec<u8> {
    (from..=to_inclusive).collect()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn both_ways(raw: &[u8], encoded: &[u8], opts: &Options) {
    assert_eq!(encode_with(raw, opts), encoded, "encode {raw:02x?}");
    assert_eq!(
        decode_with(encoded, opts).unwrap(),
        raw,
        "decode {encoded:02x?}"
    );
}

/// §III.A, Fig. 1: example code blocks and the zero-terminated chunks they
/// represent. A chunk is a packet whose last byte is the phantom zero, so
/// the packet is the chunk without that zero.
#[test]
fn paper_fig1_code_blocks() {
    both_ways(b"", b"\x01", &Options::STANDARD);
    both_ways(b"x", b"\x02x", &Options::STANDARD);
    both_ways(b"xy", b"\x03xy", &Options::STANDARD);
    both_ways(b"Hello World", b"\x0cHello World", &Options::STANDARD);
}

/// §III.A, Table 1: code 0x00 is not allowed.
#[test]
fn paper_table1_code_zero_not_allowed() {
    assert_eq!(err(decode(b"\x00")), (ErrorKind::ZeroByte, Some(0)));
    assert_eq!(err(decode(b"\x02x\x00")), (ErrorKind::ZeroByte, Some(2)));
}

/// §III.A, Table 1: 0xFF carries 254 data bytes with no implied zero; 0x01
/// is a single zero.
#[test]
fn paper_table1_code_meanings() {
    let d = seq(1, 254);
    assert_eq!(
        decode(&cat(&[b"\xff", &d, b"\x02z"])).unwrap(),
        cat(&[&d, b"z"])
    );
    assert_eq!(decode(b"\x01\x01").unwrap(), b"\x00");
}

/// §III.A, Fig. 2: a 680-byte zero-terminated chunk (679 non-zero bytes and
/// a zero) is encoded as FF, FF, AC code blocks: 682 bytes.
#[test]
fn paper_fig2_oversized_chunk() {
    let raw: Vec<u8> = (0..679).map(|i| (i % 255 + 1) as u8).collect();
    let enc = encode(&raw);
    assert_eq!(enc.len(), 682);
    assert_eq!(enc[0], 0xFF);
    assert_eq!(enc[255], 0xFF);
    assert_eq!(enc[510], 0xAC);
    assert_eq!(&enc[1..255], &raw[..254]);
    assert_eq!(&enc[256..510], &raw[254..508]);
    assert_eq!(&enc[511..], &raw[508..]);
    assert_eq!(decode(&enc).unwrap(), raw);
    // The same chunk followed by more data: the AC block's implied zero is
    // then a real zero.
    let mut longer = raw.clone();
    longer.extend_from_slice(b"\x00\x05");
    let enc = encode(&longer);
    assert_eq!(
        &enc[510..],
        cat(&[b"\xac", &raw[508..], b"\x02\x05"]).as_slice()
    );
}

/// §III.B, Fig. 3: example packet encoding.
#[test]
fn paper_fig3_packet() {
    let raw = [
        0x45, 0x00, 0x00, 0x2C, 0x4C, 0x79, 0x00, 0x00, 0x40, 0x06, 0x4F, 0x37,
    ];
    let enc = [
        0x02, 0x45, 0x01, 0x04, 0x2C, 0x4C, 0x79, 0x01, 0x05, 0x40, 0x06, 0x4F, 0x37,
    ];
    both_ways(&raw, &enc, &Options::STANDARD);
    both_ways(&raw, &enc, &Options::PAPER_LISTING);
}

/// §III.B: the optimization for a packet ending in a 0xFF block, and
/// Listing 1, which always encodes the phantom zero. Both decode the same.
#[test]
fn paper_final_max_block_optimization() {
    let d = seq(1, 254);
    let optimized = cat(&[b"\xff", &d]);
    let listing = cat(&[b"\xff", &d, b"\x01"]);
    assert_eq!(encode(&d), optimized);
    assert_eq!(encode_with(&d, &Options::PAPER_LISTING), listing);
    assert_eq!(decode(&optimized).unwrap(), d);
    assert_eq!(decode(&listing).unwrap(), d);
    let two = [d.clone(), d.clone()].concat();
    assert_eq!(encode(&two), cat(&[b"\xff", &d, b"\xff", &d]));
    assert_eq!(
        encode_with(&two, &Options::PAPER_LISTING),
        cat(&[b"\xff", &d, b"\xff", &d, b"\x01"])
    );
}

/// §III.C: every packet of 254 bytes or fewer incurs exactly one byte of
/// overhead; §IV.B: at most one byte per 254.
#[test]
fn paper_overhead_bounds() {
    for n in 0..=254usize {
        let raw = vec![0x55u8; n];
        assert_eq!(encode(&raw).len(), n + 1);
        assert_eq!(encode(&vec![0u8; n]).len(), n + 1);
    }
    assert_eq!(utilify_cobs::max_overhead(254 * 7), 7);
    assert_eq!(encode(&vec![7u8; 254 * 7]).len(), 255 * 7);
}

/// Wikipedia, "Consistent Overhead Byte Stuffing", Encoding examples table
/// (examples 1–11). The table shows the frame delimiter, so these use
/// `delimiter(true)`, and also check the bare form.
#[test]
fn wikipedia_examples() {
    let framed = Options::STANDARD.delimiter(true);
    let cases: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (vec![0x00], vec![0x01, 0x01, 0x00]),
        (vec![0x00, 0x00], vec![0x01, 0x01, 0x01, 0x00]),
        (vec![0x00, 0x11, 0x00], vec![0x01, 0x02, 0x11, 0x01, 0x00]),
        (
            vec![0x11, 0x22, 0x00, 0x33],
            vec![0x03, 0x11, 0x22, 0x02, 0x33, 0x00],
        ),
        (
            vec![0x11, 0x22, 0x33, 0x44],
            vec![0x05, 0x11, 0x22, 0x33, 0x44, 0x00],
        ),
        (
            vec![0x11, 0x00, 0x00, 0x00],
            vec![0x02, 0x11, 0x01, 0x01, 0x01, 0x00],
        ),
        (seq(0x01, 0xFE), cat(&[b"\xff", &seq(0x01, 0xFE), b"\x00"])),
        (
            cat(&[b"\x00", &seq(0x01, 0xFE)]),
            cat(&[b"\x01\xff", &seq(0x01, 0xFE), b"\x00"]),
        ),
        (
            seq(0x01, 0xFF),
            cat(&[b"\xff", &seq(0x01, 0xFE), b"\x02\xff\x00"]),
        ),
        (
            cat(&[&seq(0x02, 0xFF), b"\x00"]),
            cat(&[b"\xff", &seq(0x02, 0xFF), b"\x01\x01\x00"]),
        ),
        (
            cat(&[&seq(0x03, 0xFF), b"\x00\x01"]),
            cat(&[b"\xfe", &seq(0x03, 0xFF), b"\x02\x01\x00"]),
        ),
    ];
    #[cfg(feature = "std")]
    {
        // The same examples as one framed stream.
        let wire: Vec<u8> = cases.iter().flat_map(|(_, enc)| enc.clone()).collect();
        let frames: Vec<Vec<u8>> = utilify_cobs::FrameReader::new(&wire[..], Options::STANDARD)
            .collect::<Result<_>>()
            .unwrap();
        let raws: Vec<Vec<u8>> = cases.iter().map(|(raw, _)| raw.clone()).collect();
        assert_eq!(frames, raws);
    }
    for (raw, enc) in &cases {
        both_ways(raw, enc, &framed);
        both_ways(raw, &enc[..enc.len() - 1], &Options::STANDARD);
        both_ways(raw, &enc[..enc.len() - 1], &Options::STANDARD.lenient(true));
    }
}

/// McQueen, COBS/R, "Examples": first and second example.
#[test]
fn cobsr_examples() {
    let raw1 = [0x2F, 0xA2, 0x00, 0x92, 0x73, 0x02];
    let enc1 = [0x03, 0x2F, 0xA2, 0x04, 0x92, 0x73, 0x02];
    both_ways(&raw1, &enc1, &Options::STANDARD);
    both_ways(&raw1, &enc1, &Options::COBS_R);

    let raw2 = [0x2F, 0xA2, 0x00, 0x92, 0x73, 0x26];
    both_ways(
        &raw2,
        &[0x03, 0x2F, 0xA2, 0x04, 0x92, 0x73, 0x26],
        &Options::STANDARD,
    );
    both_ways(
        &raw2,
        &[0x03, 0x2F, 0xA2, 0x26, 0x92, 0x73],
        &Options::COBS_R,
    );
}

/// COBS/R: "greater than or equal" — equality also replaces the code; a
/// trailing zero or empty packet never does.
#[test]
fn cobsr_edges() {
    let r = Options::COBS_R;
    both_ways(b"\x01\x03", b"\x03\x01", &r); // final code 03, last byte 03
    both_ways(b"\x01\x02", b"\x03\x01\x02", &r); // 02 < 03: unchanged
    both_ways(b"\x05", b"\x05", &r);
    both_ways(b"\x01", b"\x02\x01", &r);
    both_ways(b"", b"\x01", &r);
    both_ways(b"\x09\x00", b"\x02\x09\x01", &r);
    // Final 0xFF block whose last byte is 0xFF.
    let mut d = seq(1, 253);
    d.push(0xFF);
    both_ways(&d, &cat(&[b"\xff", &seq(1, 253)]), &r);
    assert_eq!(r.get_variant(), Variant::CobsR);
    // In plain COBS these are truncation errors.
    assert!(matches!(
        err(decode(b"\x03\x01")).0,
        ErrorKind::Truncated { .. }
    ));
}

#[test]
fn strict_errors_carry_positions() {
    assert_eq!(err(decode(b"")), (ErrorKind::Empty, Some(0)));
    let truncated = |code, available| ErrorKind::Truncated { code, available };
    assert_eq!(err(decode(b"\x02a\x05bc")), (truncated(5, 2), Some(2)));
    assert_eq!(err(decode(b"\xff")), (truncated(0xFF, 0), Some(0)));
    assert_eq!(
        err(decode(b"\x01\x01\x00\x01")),
        (ErrorKind::ZeroByte, Some(2))
    );
    let framed = Options::STANDARD.delimiter(true);
    assert_eq!(
        err(decode_with(b"\x02a", &framed)),
        (ErrorKind::MissingDelimiter, Some(2))
    );
    assert_eq!(
        err(decode_with(b"", &framed)),
        (ErrorKind::MissingDelimiter, Some(0))
    );
    assert_eq!(
        err(decode_with(b"\x00", &framed)),
        (ErrorKind::Empty, Some(0))
    );
    assert_eq!(
        err(decode_with(b"\x02a\x00\x00", &framed)),
        (ErrorKind::ZeroByte, Some(2))
    );
    assert_eq!(decode_with(b"\x00", &framed.lenient(true)).unwrap(), b"");
}

#[test]
fn slice_apis() {
    use utilify_cobs::{
        decode_in_place, decode_to_slice, decoded_len, encode_to_slice, encoded_len,
    };
    let o = Options::STANDARD;
    let too_small = |required, capacity| (ErrorKind::OutputTooSmall { required, capacity }, None);
    let mut small = [0u8; 3];
    assert_eq!(
        err(encode_to_slice(b"abc", &mut small, &o)),
        too_small(4, 3)
    );
    let mut buf = [0u8; 4];
    assert_eq!(encode_to_slice(b"abc", &mut buf, &o), Ok(4));
    assert_eq!(encoded_len(b"abc", &o), 4);
    assert_eq!(decoded_len(&buf, &o), Ok(3));
    let mut out = [0u8; 2];
    assert_eq!(err(decode_to_slice(&buf, &mut out, &o)), too_small(3, 2));
    let mut out = [0u8; 3];
    assert_eq!(decode_to_slice(&buf, &mut out, &o), Ok(3));
    assert_eq!(&out, b"abc");
    // Errors are reported before buffer size.
    assert_eq!(
        err(decode_to_slice(b"\x05", &mut [], &o)),
        (
            ErrorKind::Truncated {
                code: 5,
                available: 0
            },
            Some(0)
        )
    );
    // In place: valid input decodes to the front; invalid input is untouched.
    let mut frame = *b"\x02\x11\x01\x03ab\x00";
    let n = decode_in_place(&mut frame, &o.delimiter(true)).unwrap();
    assert_eq!(&frame[..n], b"\x11\x00\x00ab");
    let mut bad = *b"\x02\x11\x05ab";
    assert!(decode_in_place(&mut bad, &o).is_err());
    assert_eq!(&bad, b"\x02\x11\x05ab");
    let mut cobsr = [0x03, 0x2F, 0xA2, 0x26, 0x92, 0x73];
    let n = decode_in_place(&mut cobsr, &Options::COBS_R).unwrap();
    assert_eq!(&cobsr[..n], [0x2F, 0xA2, 0x00, 0x92, 0x73, 0x26]);
}

#[test]
fn into_apis_append_and_restore() {
    use utilify_cobs::{decode_into, encode_into};
    let mut v = b"prefix".to_vec();
    assert_eq!(encode_into(b"\x00", &mut v, &Options::STANDARD), 2);
    assert_eq!(v, b"prefix\x01\x01");
    let mut v = b"keep".to_vec();
    assert!(decode_into(b"\x02a\x05", &mut v, &Options::STANDARD).is_err());
    assert_eq!(v, b"keep");
    assert_eq!(decode_into(b"\x02a\x01", &mut v, &Options::STANDARD), Ok(2));
    assert_eq!(v, b"keepa\x00");
}
