//! Property tests: round trips and "never panics" on arbitrary input.
#![allow(clippy::unwrap_used, clippy::panic)]

use proptest::prelude::*;
mod common;
#[cfg(feature = "std")]
use common::OneByte;
use common::{parse_ber, parse_fixed};
use utilify_tlv::ber::{self, BerOptions, BerTree, BerWriter, Length, Padding, Tag};
use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding};

/// An owned BER object for generating trees.
#[derive(Debug, Clone, PartialEq)]
enum Obj {
    Prim(Tag, Vec<u8>),
    Cons(Tag, Vec<Obj>),
}

fn tag_strategy(constructed: bool) -> impl Strategy<Value = Tag> {
    let c = if constructed { 0x20u8 } else { 0 };
    prop_oneof![
        // One-byte tags (number 0..=30), any class except universal 0
        // (reserved, X.680 §8.6).
        (0u8..4, 0u8..31)
            .prop_filter("universal 0 is reserved", |&(cls, n)| cls != 0 || n != 0)
            .prop_map(move |(cls, n)| Tag::from_raw(u32::from((cls << 6) | c | n)).unwrap()),
        // Two-byte tags (number 31..=127).
        (0u8..4, 31u8..128)
            .prop_map(move |(cls, n)| Tag::from_bytes(&[(cls << 6) | c | 0x1F, n]).unwrap()),
        // Three-byte tags (number >= 128).
        (0u8..4, 0x81u8..=0xFF, 0u8..0x80).prop_map(move |(cls, a, b)| Tag::from_bytes(&[
            (cls << 6) | c | 0x1F,
            a,
            b
        ])
        .unwrap()),
    ]
}

fn obj_strategy() -> impl Strategy<Value = Obj> {
    let leaf = (
        tag_strategy(false),
        prop::collection::vec(any::<u8>(), 0..300),
    )
        .prop_map(|(t, v)| Obj::Prim(t, v));
    leaf.prop_recursive(6, 64, 5, |inner| {
        (tag_strategy(true), prop::collection::vec(inner, 0..5)).prop_map(|(t, c)| Obj::Cons(t, c))
    })
}

fn write(w: &mut BerWriter, o: &Obj) {
    match o {
        Obj::Prim(t, v) => w.primitive(*t, v),
        Obj::Cons(t, c) => {
            w.begin(*t);
            for x in c {
                write(w, x);
            }
            w.end().unwrap();
        }
    }
}

fn read(tree: &BerTree<'_>) -> Vec<Obj> {
    fn go(n: utilify_tlv::ber::Node<'_, '_>) -> Obj {
        if n.has_parsed_children() {
            Obj::Cons(n.tag(), n.children().map(go).collect())
        } else {
            Obj::Prim(n.tag(), n.value().to_vec())
        }
    }
    tree.roots().map(go).collect()
}

fn any_ber_options() -> impl Strategy<Value = BerOptions> {
    (
        0usize..8,
        1usize..=4,
        prop_oneof![1usize..=9, Just(utilify_tlv::ber::MAX_LENGTH_BYTES)],
        any::<bool>(),
        any::<bool>(),
        prop_oneof![
            Just(Padding::None),
            Just(Padding::Zero),
            Just(Padding::ZeroAndFf)
        ],
        any::<bool>(),
        any::<bool>(),
        prop_oneof![Just(usize::MAX), 0usize..64],
    )
        .prop_map(|(d, t, l, mt, ml, p, pc, pic, mv)| {
            BerOptions::default()
                .max_depth(d)
                .max_tag_len(t)
                .max_length_bytes(l)
                .require_minimal_tag(mt)
                .require_minimal_length(ml)
                .padding(p)
                .parse_constructed(pc)
                .padding_in_constructed(pic)
                .max_value_len(mv)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn ber_round_trip(objs in prop::collection::vec(obj_strategy(), 0..4)) {
        let mut w = BerWriter::new();
        for o in &objs {
            write(&mut w, o);
        }
        let bytes = w.finish().unwrap();
        // Minimal encodings: valid under the strictest options.
        let strict = BerOptions::STRICT.require_minimal_length(true).allow_ff_tags(true);
        let tree = parse_ber(&bytes, &strict).unwrap();
        prop_assert_eq!(read(&tree), objs);
        prop_assert_eq!(tree.reencode(), bytes.clone());
        // Every node's raw bytes re-parse to one object.
        for n in tree.iter() {
            prop_assert_eq!(parse_ber(n.raw(), &strict).unwrap().roots().count(), 1);
        }
    }

    #[test]
    fn ber_padding_is_transparent(objs in prop::collection::vec(obj_strategy(), 1..4), pads in prop::collection::vec(0usize..3, 4)) {
        // Padding between top-level objects (ISO/IEC 7816-4 §5.2.2). Tags
        // starting with 00 or FF are invalid there (they read as padding).
        fn pad_tag(o: &Obj) -> bool {
            let (t, kids) = match o {
                Obj::Prim(t, _) => (t, &[][..]),
                Obj::Cons(t, c) => (t, &c[..]),
            };
            matches!(t.to_bytes()[0], 0x00 | 0xFF) || kids.iter().any(pad_tag)
        }
        prop_assume!(!objs.iter().any(pad_tag));
        let mut w = BerWriter::new();
        for (o, &p) in objs.iter().zip(pads.iter().cycle()) {
            w.raw(&[0x00, 0xFF][..p.min(2)]);
            write(&mut w, o);
        }
        let bytes = w.finish().unwrap();
        let tree = parse_ber(&bytes, &BerOptions::ISO_7816).unwrap();
        prop_assert_eq!(read(&tree), objs);
    }

    #[test]
    fn ber_never_panics(data in prop::collection::vec(any::<u8>(), 0..512), opts in any_ber_options()) {
        if let Ok(tree) = parse_ber(&data, &opts) {
            // Structural invariants and a stable re-encoding.
            for n in tree.iter() {
                prop_assert!(n.offset() < n.value_offset() || n.raw().is_empty());
                prop_assert!(n.depth() < opts.max_depth);
                prop_assert_eq!(&data[n.value_offset()..n.value_offset() + n.length()], n.value());
            }
            let again = tree.reencode();
            let lenient = opts.require_minimal_length(false).padding(Padding::None);
            let t2 = parse_ber(&again, &lenient).unwrap();
            prop_assert_eq!(read(&t2), read(&tree));
        }
    }

    #[test]
    fn fixed_round_trip(
        ts in 0usize..=12,
        ls in 1usize..=12,
        little in any::<bool>(),
        ber_length in any::<bool>(),
        recs in prop::collection::vec((any::<u64>(), prop::collection::vec(any::<u8>(), 0..200)), 0..8),
    ) {
        let encoding = if ber_length { LengthEncoding::Ber } else { LengthEncoding::Fixed };
        let opts = FixedOptions::new(ts, ls)
            .endian(if little { Endian::Little } else { Endian::Big })
            .length_encoding(encoding)
            .require_minimal_length(true);
        let mask = if ts >= 8 { u64::MAX } else { (1u64 << (8 * ts)) - 1 };
        let recs: Vec<(u64, Vec<u8>)> = recs
            .into_iter()
            .map(|(t, mut v)| {
                if ls == 1 { v.truncate(255) }
                (t & mask, v)
            })
            .collect();
        let bytes = fixed::encode(recs.iter().map(|(t, v)| (*t, v.as_slice())), &opts).unwrap();
        let parsed = parse_fixed(&bytes, &opts).unwrap();
        let back: Vec<(u64, Vec<u8>)> = parsed.iter().map(|r| (r.tag(), r.value().to_vec())).collect();
        prop_assert_eq!(back, recs);
    }

    #[test]
    fn fixed_never_panics(
        data in prop::collection::vec(any::<u8>(), 0..256),
        ts in 0usize..36,
        ls in 0usize..36,
        little in any::<bool>(),
        incl in any::<bool>(),
        ber_length in any::<bool>(),
        minimal in any::<bool>(),
        mv in prop_oneof![Just(usize::MAX), 0usize..64],
    ) {
        let encoding = if ber_length { LengthEncoding::Ber } else { LengthEncoding::Fixed };
        let opts = FixedOptions::new(ts, ls)
            .endian(if little { Endian::Little } else { Endian::Big })
            .length_includes_header(incl)
            .length_encoding(encoding)
            .require_minimal_length(minimal)
            .max_value_len(mv);
        // Cross-checked against the stream reader.
        if let Ok(recs) = parse_fixed(&data, &opts) {
            let again = fixed::encode(recs.iter().map(|r| (r.tag(), r.value())), &opts).unwrap();
            // Encoders write minimal BER lengths, so non-minimal input
            // re-encodes differently; every other layout is canonical.
            if !ber_length || minimal {
                prop_assert_eq!(again, data);
            } else {
                let back: Vec<_> = fixed::parse(&again, &opts).unwrap().iter().map(|r| (r.tag(), r.value().to_vec())).collect();
                let want: Vec<_> = recs.iter().map(|r| (r.tag(), r.value().to_vec())).collect();
                prop_assert_eq!(back, want);
            }
        }
    }

    #[test]
    fn ber_length_round_trip(n in any::<u64>()) {
        let bytes = Length::Definite(n).to_bytes();
        let opts = BerOptions::STRICT.max_length_bytes(8).require_minimal_length(true);
        prop_assert_eq!(ber::decode_length(&bytes, &opts).unwrap(), (Length::Definite(n), bytes.len()));
    }

    #[test]
    fn ber_length_never_panics(data in prop::collection::vec(any::<u8>(), 0..140), k in 0usize..=130, minimal in any::<bool>()) {
        let opts = BerOptions::STRICT.max_length_bytes(k).require_minimal_length(minimal);
        if let Ok((length, used)) = ber::decode_length(&data, &opts) {
            prop_assert!(used <= data.len());
            if minimal {
                prop_assert_eq!(&*length.to_bytes(), &data[..used]);
            }
        }
    }

    #[test]
    fn fixed_length_modes_round_trip(
        ts in 1usize..=4,
        recs in prop::collection::vec((any::<u32>(), prop::collection::vec(any::<u8>(), 0..250)), 0..8),
    ) {
        let opts = FixedOptions::new(ts, 1).length_includes_header(true);
        let mask = if ts >= 4 { u64::from(u32::MAX) } else { (1u64 << (8 * ts)) - 1 };
        let recs: Vec<(u64, Vec<u8>)> = recs
            .into_iter()
            .map(|(t, mut v)| {
                v.truncate(255 - ts - 1);
                (u64::from(t) & mask, v)
            })
            .collect();
        let bytes = fixed::encode(recs.iter().map(|(t, v)| (*t, v.as_slice())), &opts).unwrap();
        let parsed = parse_fixed(&bytes, &opts).unwrap();
        let back: Vec<(u64, Vec<u8>)> = parsed.iter().map(|r| (r.tag(), r.value().to_vec())).collect();
        prop_assert_eq!(back, recs);
    }

    #[cfg(feature = "std")]
    #[test]
    fn ber_reader_with_any_chunking(
        objs in prop::collection::vec(obj_strategy(), 0..4),
        chunks in prop::collection::vec(1usize..64, 1..16),
    ) {
        let mut w = BerWriter::new();
        for o in &objs {
            write(&mut w, o);
        }
        let bytes = w.finish().unwrap();
        let mut reader = utilify_tlv::io::BerReader::new(
            Chunked { data: &bytes, chunks: &chunks, i: 0 },
            &BerOptions::STRICT.allow_ff_tags(true),
        );
        let mut n = 0;
        while let Some(rec) = reader.read_record().unwrap() {
            prop_assert_eq!(rec.to_vec(), {
                let mut w = BerWriter::new();
                write(&mut w, &objs[n]);
                w.finish().unwrap()
            });
            n += 1;
        }
        prop_assert_eq!(n, objs.len());
        let _ = OneByte(&[]);
    }
}

/// A reader returning data in the given chunk sizes (cycled).
#[cfg(feature = "std")]
struct Chunked<'a> {
    data: &'a [u8],
    chunks: &'a [usize],
    i: usize,
}

#[cfg(feature = "std")]
impl std::io::Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunks[self.i % self.chunks.len()]
            .min(buf.len())
            .min(self.data.len());
        self.i += 1;
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}
