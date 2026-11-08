//! Allocation bounds of the readers and codecs, measured with a counting
//! allocator.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_alloc_counter::{Counting, measure};
use utilify_tlv::ber::BerOptions;
use utilify_tlv::fixed::FixedOptions;
use utilify_tlv::io::{BerReader, FixedReader};

#[global_allocator]
static A: Counting = Counting;

#[test]
fn header_only_allocates_at_most_one_chunk() {
    // 04 84 00 FF FF FF announces 16 MiB - 1 bytes; nothing follows.
    let data = [0x04, 0x84, 0x00, 0xFF, 0xFF, 0xFF];
    let (r, stats) = measure(|| BerReader::new(&data[..], &BerOptions::STRICT).read_record());
    assert!(r.is_err());
    assert!(stats.peak <= 8 * 1024 + 512, "{stats:?}");
    // A short declared length allocates only that much.
    let data = [0x04, 0x05, 1];
    let (_, stats) = measure(|| BerReader::new(&data[..], &BerOptions::STRICT).read_record());
    assert!(stats.largest <= 64, "{stats:?}");
}

#[test]
fn value_buffer_never_exceeds_declared_length() {
    for len in [8193usize, 100_000, 1 << 20] {
        let mut data = vec![0x01, 0x00, 0x00, 0x00];
        data[1..4].copy_from_slice(&(len as u32).to_be_bytes()[1..]);
        data.extend(std::iter::repeat_n(7u8, len));
        let opts = FixedOptions::new(1, 3).max_value_len(len);
        let (rec, stats) = measure(|| {
            FixedReader::new(&data[..], &opts)
                .read_record()
                .unwrap()
                .unwrap()
        });
        assert_eq!(rec.value.len(), len);
        assert!(rec.value.capacity() <= len);
        assert!(stats.largest <= len, "{len}: {stats:?}");
        // Doubling growth: the copies stay within twice the value.
        assert!(stats.peak <= 2 * len + 1024, "{len}: {stats:?}");
    }
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_does_not_reserve_for_declared_lengths() {
    use bytes::BytesMut;
    use tokio_util::codec::Decoder;
    let mut codec = utilify_tlv::codec::BerCodec::new(&BerOptions::STRICT.max_value_len(100_000));
    let mut buf = BytesMut::with_capacity(70_000);
    buf.extend_from_slice(&[0x04, 0x83, 0x01, 0x86, 0xA0]); // 100000-byte value
    buf.extend(std::iter::repeat_n(0u8, 60_000));
    let cap = buf.capacity();
    let (r, stats) = measure(|| codec.decode(&mut buf));
    assert!(r.unwrap().is_none());
    assert_eq!(buf.capacity(), cap);
    assert_eq!(stats.total, 0, "{stats:?}");
}
