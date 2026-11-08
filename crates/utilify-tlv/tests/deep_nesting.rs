//! Deep nesting on a small (512 KiB) stack: parsing and dropping never recurse.
#![allow(clippy::unwrap_used)]

use utilify_tlv::ber::{self, BerOptions, BerWriter, Tag, encode_length_into};
#[cfg(feature = "std")]
use utilify_tlv::io::BerReader;

/// `levels` nested constructed objects (tag A0) around an empty primitive (04 00),
/// built in linear time from the inside out.
fn nested(levels: usize) -> Vec<u8> {
    let mut headers = Vec::with_capacity(levels);
    let mut size = 2usize; // 04 00
    for _ in 0..levels {
        let mut h = vec![0xA0];
        encode_length_into(size, &mut h);
        size += h.len();
        headers.push(h);
    }
    let mut out = Vec::with_capacity(size);
    for h in headers.iter().rev() {
        out.extend_from_slice(h);
    }
    out.extend_from_slice(&[0x04, 0x00]);
    out
}

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn default_depth_limit_on_small_stack() {
    on_small_stack(|| {
        // 63 constructed levels + the primitive = 64 levels (the default limit).
        let data = nested(63);
        let tree = ber::parse(&data, &BerOptions::default()).unwrap();
        assert_eq!(tree.len(), 64);
        assert_eq!(tree.iter().next_back().unwrap().depth(), 63);
        assert_eq!(tree.reencode(), data);
        drop(tree);
        assert!(ber::parse(&nested(64), &BerOptions::default()).is_err());
        // The other entry points check nesting the same way.
        assert!(ber::validate(&data, &BerOptions::default()).is_ok());
        assert!(ber::validate(&nested(64), &BerOptions::default()).is_err());
        #[cfg(feature = "std")]
        {
            let rec = BerReader::new(&data[..], &BerOptions::default())
                .read_record()
                .unwrap()
                .unwrap();
            assert_eq!(rec.to_vec(), data);
            let err = BerReader::new(&nested(64)[..], &BerOptions::default())
                .read_record()
                .unwrap_err();
            assert!(matches!(
                err.kind(),
                utilify_tlv::ErrorKind::DepthLimit { limit: 64 }
            ));
        }
    });
}

#[test]
fn very_deep_tree_with_raised_limit_on_small_stack() {
    on_small_stack(|| {
        let levels = 200_000;
        let data = nested(levels);
        let tree = ber::parse(&data, &BerOptions::default().max_depth(levels + 1)).unwrap();
        assert_eq!(tree.len(), levels + 1);
        let mut n = tree.roots().next().unwrap();
        for _ in 0..levels {
            n = n.children().next().unwrap();
        }
        assert_eq!(n.depth(), levels);
        // Re-encoding is linear in the output (no length insertion per level).
        assert_eq!(tree.reencode(), data);
        drop(tree);
        let opts = BerOptions::default().max_depth(levels + 1);
        assert!(ber::validate(&data, &opts).is_ok());
        #[cfg(feature = "std")]
        {
            let mut reader = BerReader::new(&data[..], &opts);
            assert_eq!(reader.read_record().unwrap().unwrap().to_vec(), data);
            assert!(reader.read_record().unwrap().is_none());
        }
        // The lazy API descends without recursion too.
        let mut t = ber::iter(&data, &opts).next().unwrap().unwrap();
        for _ in 0..levels {
            t = t.children().next().unwrap().unwrap();
        }
        assert_eq!(t.depth(), levels);
    });
}

#[test]
fn writer_is_linear_in_depth() {
    // A quadratic writer (inserting each length before an already written
    // subtree) takes minutes here; the linear one takes milliseconds.
    on_small_stack(|| {
        let levels = 1_000_000;
        let mut w = BerWriter::new();
        let tag = Tag::from_raw(0xA0).unwrap();
        for _ in 0..levels {
            w.begin(tag);
        }
        w.primitive(Tag::from_raw(0x04).unwrap(), &[]);
        for _ in 0..levels {
            w.end().unwrap();
        }
        let start = std::time::Instant::now();
        let out = w.finish().unwrap();
        assert_eq!(out, nested(levels));
        // Generous bound; only catches a return to quadratic behaviour.
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    });
}

#[cfg(feature = "tokio-util")]
#[test]
fn codec_deep_nesting_on_small_stack() {
    use tokio_util::codec::Decoder;
    on_small_stack(|| {
        let levels = 100_000;
        let data = nested(levels);
        let opts = BerOptions::default().max_depth(levels + 1);
        let mut codec = utilify_tlv::codec::BerCodec::new(&opts);
        let mut buf = bytes::BytesMut::from(&data[..]);
        let rec = codec.decode_eof(&mut buf).unwrap().unwrap();
        assert_eq!(rec.to_vec(), data);
        let mut codec = utilify_tlv::codec::BerCodec::new(&BerOptions::default());
        let mut buf = bytes::BytesMut::from(&data[..]);
        assert!(codec.decode_eof(&mut buf).is_err());
    });
}
