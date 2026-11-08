//! Resource contracts: what readers may read, what decoders may allocate,
//! how much work one async poll does, what writers buffer, and that the
//! encoder never writes what the decoder rejects.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::io::{self, Read};

use utilify_alloc_counter::Counting;
#[cfg(any(feature = "serde", feature = "tokio"))]
use utilify_alloc_counter::measure;
use utilify_msgpack::{
    DecodeErrorKind, DecodeOptions, EncodeErrorKind, EncodeOptions, Extension, Value, encode,
};

#[global_allocator]
static ALLOC: Counting = Counting;

/// Counts the bytes taken from the inner data.
struct Counted<'a> {
    data: &'a [u8],
    read: usize,
    chunk: usize,
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.chunk).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        self.read += n;
        Ok(n)
    }
}

/// `max_message_len` is checked before reading a byte that a message within
/// it could not contain: header ends, and one byte per pending object.
#[test]
fn readers_stop_before_the_limit() {
    let mut array32 = vec![0xdd, 0xff, 0xff, 0xff, 0xff];
    array32.resize(105, 0xc0);
    for (data, limit, may_read) in [
        (&[0xc6, 0, 0, 0, 0][..], 4, 1), // bin 32 header is 5 bytes
        (&[0xc7, 0, 1][..], 2, 1),       // ext 8 header is 3 bytes
        (&array32[..], 100, 5),          // 2^32-1 items cannot fit
        (&[0x93, 1, 2, 3][..], 3, 1),    // 3 items need 3 more bytes
    ] {
        for chunk in [1, 64] {
            let mut r = Counted {
                data,
                read: 0,
                chunk,
            };
            let e = DecodeOptions::new()
                .max_message_len(limit)
                .decode_from_reader(&mut r)
                .unwrap_err();
            assert_eq!(e.kind(), DecodeErrorKind::MessageTooLong { limit });
            assert_eq!(e.offset(), Some(0));
            assert!(
                r.read <= may_read,
                "{data:02x?} limit {limit}: read {}",
                r.read
            );
        }
    }
}

/// `ExtensionType` payloads and `collect_str` are measured and streamed,
/// never built in memory, and stop at the staging budget.
#[cfg(feature = "serde")]
#[test]
fn extension_payloads_and_strings_are_streamed() {
    use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload};
    struct Big(usize);
    impl ExtensionType for Big {
        const TYPE_ID: i8 = 7;
        fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
            let piece = [0u8; 1024];
            for _ in 0..self.0 / 1024 {
                out.write(&piece)?;
            }
            Ok(())
        }
        fn from_payload(d: &[u8]) -> Result<Self, ExtensionError> {
            Ok(Big(d.len()))
        }
    }
    struct Text(usize);
    impl core::fmt::Display for Text {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            for _ in 0..self.0 {
                f.write_str("x")?;
            }
            Ok(())
        }
    }
    struct Collect(Text);
    impl serde::Serialize for Collect {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(&self.0)
        }
    }
    // In memory with a 16-byte budget: refused, nothing big allocated.
    let small = EncodeOptions::new().max_message_len(16);
    let (r, stats) = measure(|| {
        tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(
            &mut Vec::new(),
            &Ext(Big(32 << 20)),
            &small,
        ))
    });
    assert_eq!(
        r.unwrap_err().kind(),
        EncodeErrorKind::MessageTooLong { limit: 16 }
    );
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let (r, stats) = measure(|| {
        tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(
            &mut Vec::new(),
            &Collect(Text(1 << 20)),
            &small,
        ))
    });
    assert_eq!(
        r.unwrap_err().kind(),
        EncodeErrorKind::MessageTooLong { limit: 16 }
    );
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // To a writer: the payload is staged once (bounded by
    // `max_message_len`), then written; nothing is written on an error.
    let mut out = Vec::with_capacity(5 << 20);
    let (r, stats) = measure(|| utilify_msgpack::to_writer(&mut out, &Ext(Big(4 << 20))));
    r.unwrap();
    assert!(stats.peak <= (4 << 20) + 4096, "{stats:?}");
    let mut short = b"prefix".to_vec();
    let three = EncodeOptions::new().max_message_len(3 << 20);
    assert!(utilify_msgpack::to_writer_with(&mut short, &Ext(Big(4 << 20)), &three).is_err());
    assert_eq!(short, b"prefix");
    let ext = Extension::from_typed(&Big(4 << 20)).unwrap();
    assert_eq!(out, encode(&Value::Extension(ext)).unwrap());
    let back: Ext<Big> = utilify_msgpack::from_slice(&out).unwrap();
    assert_eq!(back.0.0, 4 << 20);
    let mut out = Vec::with_capacity(2 << 20);
    let (r, stats) = measure(|| utilify_msgpack::to_writer(&mut out, &Collect(Text(1 << 20))));
    r.unwrap();
    assert!(stats.peak < 4096, "{stats:?}");
    assert_eq!(out, encode(&Value::from("x".repeat(1 << 20))).unwrap());
    // Other formats see (type, [pieces]) and read it back.
    let j = serde_json::to_string(&Ext(Big(2048))).unwrap();
    let back: Ext<Big> = serde_json::from_str(&j).unwrap();
    assert_eq!(back.0.0, 2048);
}

/// Producers that are not repeatable are detected (length, or a hash of
/// equal-length content), and timestamp payloads are checked in a fixed
/// buffer before anything is written.
#[cfg(feature = "serde")]
#[test]
fn non_repeatable_producers_are_detected() {
    use std::cell::Cell;
    use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload};
    /// Writes `first` on the first call, `then` on later ones.
    struct Flaky {
        calls: Cell<usize>,
        first: Vec<u8>,
        then: Vec<u8>,
        type_id: i8,
    }
    struct Typed<const T: i8>(Flaky);
    impl<const T: i8> ExtensionType for Typed<T> {
        const TYPE_ID: i8 = T;
        fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
            let f = &self.0;
            assert_eq!(f.type_id, T);
            let n = f.calls.get();
            f.calls.set(n + 1);
            out.write(if n == 0 { &f.first } else { &f.then })
        }
        fn from_payload(_: &[u8]) -> Result<Self, ExtensionError> {
            Err(ExtensionError::new("unused"))
        }
    }
    let flaky = |first: Vec<u8>, then: Vec<u8>, type_id| Flaky {
        calls: Cell::new(0),
        first,
        then,
        type_id,
    };
    // Same length, other content: caught by the hash.
    let e = utilify_msgpack::to_vec(&Ext(Typed::<5>(flaky(vec![1, 2, 3], vec![1, 2, 4], 5))))
        .unwrap_err();
    assert!(e.to_string().contains("different bytes"), "{e}");
    // A timestamp producer: valid while measured, then invalid; then huge.
    let valid = vec![0, 0, 0, 1, 0, 0, 0, 2];
    let mut out = Vec::new();
    let e = utilify_msgpack::to_writer(
        &mut out,
        &Ext(Typed::<-1>(flaky(valid.clone(), vec![0xff; 8], -1))),
    )
    .unwrap_err();
    assert!(
        e.kind() == EncodeErrorKind::InvalidTimestamp || e.to_string().contains("different"),
        "{e}"
    );
    assert!(out.is_empty(), "{out:02x?}");
    let small = EncodeOptions::new().max_message_len(16);
    let huge = Ext(Typed::<-1>(flaky(valid.clone(), vec![0; 32 << 20], -1)));
    let (r, stats) = measure(|| utilify_msgpack::to_vec_with(&huge, &small));
    assert!(r.is_err());
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // collect_str: same length, other text.
    struct FlakyText(Cell<bool>);
    impl core::fmt::Display for FlakyText {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let first = !self.0.replace(true);
            f.write_str(if first { "abc" } else { "abd" })
        }
    }
    struct Collect(FlakyText);
    impl serde::Serialize for Collect {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(&self.0)
        }
    }
    assert!(utilify_msgpack::to_vec(&Collect(FlakyText(Cell::new(false)))).is_err());
}

/// Other formats see an `Ext<T>` payload as a length-known `u8`
/// sequence, whatever pieces the producer writes: the same as a raw
/// `Extension`.
#[cfg(feature = "serde")]
#[test]
fn foreign_ext_form_is_chunk_independent() {
    use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload};
    struct Split(Vec<Vec<u8>>);
    impl ExtensionType for Split {
        const TYPE_ID: i8 = 7;
        fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
            for p in &self.0 {
                out.write(p)?;
            }
            Ok(())
        }
        fn from_payload(d: &[u8]) -> Result<Self, ExtensionError> {
            Ok(Split(vec![d.to_vec()]))
        }
    }
    let one = serde_json::to_string(&Ext(Split(vec![vec![1, 2, 3]]))).unwrap();
    let two = serde_json::to_string(&Ext(Split(vec![vec![1], vec![2, 3]]))).unwrap();
    let raw = serde_json::to_string(&Extension::new(7, vec![1, 2, 3])).unwrap();
    assert_eq!((one.as_str(), two.as_str()), ("[7,[1,2,3]]", "[7,[1,2,3]]"));
    assert_eq!(raw, one);
    let back: Ext<Split> = serde_json::from_str(&two).unwrap();
    assert_eq!(back.0.0, [vec![1, 2, 3]]);
    // And MessagePack is chunk-independent too.
    assert_eq!(
        utilify_msgpack::to_vec(&Ext(Split(vec![vec![1], vec![2, 3]]))).unwrap(),
        [0xc7, 3, 7, 1, 2, 3]
    );
}

/// Untagged enums buffer every extension in the `(type, data)` form, and
/// `Extension`, `Ext<T>`, `Ext<Timestamp>` and `Timestamp` all read it.
#[cfg(feature = "serde")]
#[test]
fn extensions_in_untagged_enums() {
    use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload, Timestamp};
    #[derive(Debug, PartialEq)]
    struct Two([u8; 2]);
    impl ExtensionType for Two {
        const TYPE_ID: i8 = 4;
        fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
            out.write(&self.0)
        }
        fn from_payload(d: &[u8]) -> Result<Self, ExtensionError> {
            d.try_into()
                .map(Two)
                .map_err(|_| ExtensionError::new("2 bytes"))
        }
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum A {
        N(u8),
        E(Extension),
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum B {
        N(u8),
        T(Timestamp),
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum C {
        N(u8),
        X(Ext<Two>),
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum D {
        N(u8),
        T(Ext<Timestamp>),
    }
    let ts = b"\xd6\xff\x00\x00\x00\x01";
    let one = Timestamp::from_seconds(1);
    assert_eq!(
        utilify_msgpack::from_slice::<A>(ts).unwrap(),
        A::E(Extension::new(-1, vec![0, 0, 0, 1]))
    );
    assert_eq!(utilify_msgpack::from_slice::<B>(ts).unwrap(), B::T(one));
    assert_eq!(
        utilify_msgpack::from_slice::<D>(ts).unwrap(),
        D::T(Ext(one))
    );
    assert_eq!(
        utilify_msgpack::from_slice::<C>(b"\xd5\x04\x01\x02").unwrap(),
        C::X(Ext(Two([1, 2])))
    );
    assert_eq!(utilify_msgpack::from_slice::<B>(b"\x05").unwrap(), B::N(5));
    // The pair form still works everywhere, and bad payloads are refused.
    assert_eq!(
        utilify_msgpack::from_slice::<B>(b"\x92\x01\x00").unwrap(),
        B::T(one)
    );
    assert!(utilify_msgpack::from_slice::<B>(b"\xd5\xff\x00\x00").is_err());
    assert!(utilify_msgpack::from_slice::<Timestamp>(b"\xd6\x05\x00\x00\x00\x01").is_err());
}

/// A `Value` holding extensions and timestamps survives serde's buffering
/// (untagged enums, flatten) unchanged on the wire.
#[cfg(feature = "serde")]
#[test]
fn values_survive_serde_buffering() {
    use std::collections::BTreeMap;
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum Loose {
        N(u8),
        V(Value),
    }
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct Outer {
        id: u8,
        #[serde(flatten)]
        rest: BTreeMap<String, Value>,
    }
    let wires: [&[u8]; 5] = [
        b"\xd5\x04\x01\x02",                                 // ext 4
        b"\xd6\xff\x00\x00\x00\x01",                         // timestamp 32
        b"\xd5\xff\x00\x00",                                 // ext -1, not a timestamp
        b"\x92\xd4\x05\x00\x92\x01\xd6\xff\x00\x00\x00\x02", // nested
        b"\x92\x04\xc4\x02\x01\x02",                         // a plain array, kept
    ];
    for wire in wires {
        let lenient = DecodeOptions::new().timestamps(wire != b"\xd5\xff\x00\x00");
        let direct: Value = utilify_msgpack::from_slice_with(wire, &lenient).unwrap();
        let loose: Loose = utilify_msgpack::from_slice_with(wire, &lenient).unwrap();
        assert_eq!(loose, Loose::V(direct.clone()), "{wire:02x?}");
        let raw = EncodeOptions::new().timestamps(false);
        assert_eq!(
            utilify_msgpack::to_vec_with(&loose, &raw).unwrap(),
            wire,
            "{wire:02x?}"
        );
        // Flatten: {"id": 1, "x": <wire>}.
        let mut map = vec![0x82, 0xa2, b'i', b'd', 0x01, 0xa1, b'x'];
        map.extend_from_slice(wire);
        let outer: Outer = utilify_msgpack::from_slice_with(&map, &lenient).unwrap();
        assert_eq!(outer.rest["x"], direct, "{wire:02x?}");
        assert_eq!(utilify_msgpack::to_vec_with(&outer, &raw).unwrap(), map);
    }
}

/// Codec encoders never emit a frame their decoder (same settings) rejects,
/// and leave `dst` unchanged when they refuse.
#[cfg(feature = "tokio-util")]
#[test]
fn codec_encoders_match_their_decoders() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_msgpack::codec::{DEFAULT_MAX_FRAME_LEN, MessageCodec, ValueCodec};
    let refuse = |codec: &mut ValueCodec, v: &Value| {
        let mut dst = BytesMut::from(&b"keep"[..]);
        let e = codec.encode(v, &mut dst).unwrap_err();
        assert_eq!(&dst[..], b"keep");
        e.kind()
    };
    // Length: the decoder's frame limit applies to the encoder.
    let mut eight =
        ValueCodec::with_options(DecodeOptions::new().max_message_len(8), Default::default());
    assert_eq!(
        refuse(&mut eight, &Value::from("12345678")),
        EncodeErrorKind::MessageTooLong { limit: 8 }
    );
    let mut dst = BytesMut::new();
    eight.encode(&Value::from("1234567"), &mut dst).unwrap();
    assert_eq!(
        eight.decode(&mut dst).unwrap(),
        Some(Value::from("1234567"))
    );
    // Depth: 1025 levels against the default 1024.
    let mut deep = Value::Nil;
    for _ in 0..1025 {
        deep = Value::from(vec![deep]);
    }
    let mut codec = ValueCodec::new();
    assert_eq!(
        refuse(&mut codec, &deep),
        EncodeErrorKind::DepthLimitExceeded { limit: 1024 }
    );
    // UTF-8 / timestamps: the stricter of the two settings.
    let mut lenient_enc = ValueCodec::with_options(
        DecodeOptions::new(),
        EncodeOptions::new()
            .allow_invalid_utf8(true)
            .timestamps(false),
    );
    let bad = Value::String(utilify_msgpack::Str::from_bytes(vec![0xff]));
    assert_eq!(refuse(&mut lenient_enc, &bad), EncodeErrorKind::InvalidUtf8);
    assert_eq!(
        refuse(
            &mut lenient_enc,
            &Value::Extension(Extension::new(-1, vec![]))
        ),
        EncodeErrorKind::InvalidTimestamp
    );
    // The default frame limit is small.
    assert_eq!(DEFAULT_MAX_FRAME_LEN, 64 * 1024);
    let big = Value::Binary(vec![0; DEFAULT_MAX_FRAME_LEN]);
    assert!(matches!(
        refuse(&mut codec, &big),
        EncodeErrorKind::MessageTooLong { .. }
    ));
    // Frame-only codec: raw frames out, exactly one valid message in.
    let mut raw = MessageCodec::new();
    let mut src = BytesMut::from(&b"\x92\x01\xa1\xff\xc0"[..]);
    assert_eq!(
        &raw.decode(&mut src).unwrap().unwrap()[..],
        b"\x92\x01\xa1\xff"
    );
    for bad in [&b"\x92\x01"[..], b"\xc0\xc0", b"\xa1\xff", b"\xc1", b""] {
        let mut dst = BytesMut::from(&b"keep"[..]);
        assert!(raw.encode(bad, &mut dst).is_err(), "{bad:02x?}");
        assert_eq!(&dst[..], b"keep");
    }
    let mut dst = BytesMut::new();
    raw.encode(&b"\x92\x01\xc0"[..], &mut dst).unwrap();
    assert_eq!(&dst[..], b"\x92\x01\xc0");
    #[cfg(feature = "serde")]
    {
        use utilify_msgpack::codec::SerdeCodec;
        let mut c = SerdeCodec::<String>::with_options(
            DecodeOptions::new().max_message_len(8),
            Default::default(),
        );
        let mut dst = BytesMut::from(&b"keep"[..]);
        assert!(c.encode(&"12345678".to_string(), &mut dst).is_err());
        assert_eq!(&dst[..], b"keep");
        c.encode(&"1234567".to_string(), &mut dst).unwrap();
        let _ = dst.split_to(4);
        assert_eq!(c.decode(&mut dst).unwrap().as_deref(), Some("1234567"));
    }
}

/// Rejecting an oversized or too deep value costs at most about a frame's
/// worth of work: the preflight stops at the limits (a full traversal of a
/// million-deep value would allocate a stack of a million frames).
#[cfg(feature = "tokio-util")]
#[test]
fn codec_preflight_is_bounded() {
    use bytes::BytesMut;
    use tokio_util::codec::Encoder;
    use utilify_msgpack::codec::ValueCodec;
    let mut deep = Value::Nil;
    for _ in 0..1_000_000 {
        deep = Value::from(vec![deep]);
    }
    let mut codec = ValueCodec::with_options(
        DecodeOptions::new()
            .max_depth(usize::MAX)
            .max_message_len(64 * 1024),
        Default::default(),
    );
    let mut dst = BytesMut::new();
    // Depth unlimited: the preflight stops at the 64 KiB length limit,
    // having opened at most 64 Ki levels (a full traversal would open 1 Mi).
    let (r, stats) = measure(|| codec.encode(&deep, &mut dst));
    assert!(matches!(
        r.unwrap_err().kind(),
        EncodeErrorKind::MessageTooLong { .. }
    ));
    assert!(stats.peak < 64 * 1024 * 40, "{stats:?}");
    let mut codec = ValueCodec::new();
    let (r, stats) = measure(|| codec.encode(&deep, &mut dst));
    assert!(matches!(
        r.unwrap_err().kind(),
        EncodeErrorKind::DepthLimitExceeded { limit: 1024 }
    ));
    assert!(stats.largest < 64 * 1024, "{stats:?}");
    let wide = Value::from(vec![Value::Nil; 4_000_000]);
    let (r, stats) = measure(|| codec.encode(&wide, &mut dst));
    assert!(matches!(
        r.unwrap_err().kind(),
        EncodeErrorKind::MessageTooLong { .. }
    ));
    assert!(stats.peak < 1024, "{stats:?}");
    assert!(dst.is_empty());
}

/// Raw reserved payloads are checked on the borrowed bytes before they are
/// staged: an invalid one is refused without a copy.
#[cfg(feature = "serde")]
#[test]
fn reserved_payloads_check_before_copying() {
    let mut bad = vec![b'a'; 8 << 20];
    bad.push(0xff);
    let text = Value::String(utilify_msgpack::Str::from_bytes(bad));
    let ext = Value::Extension(Extension::new(-1, vec![0; 8 << 20]));
    for v in [&text, &ext] {
        let mut out = Vec::new();
        let (r, stats) = measure(|| utilify_msgpack::to_writer(&mut out, v));
        assert!(r.is_err());
        assert!(stats.largest < 64 * 1024, "{stats:?}");
        assert!(out.is_empty());
    }
}

/// A reserved payload is staged and written only once complete: a
/// `Serialize` impl failing after sending it, or wrapping it in another
/// newtype, leaves the output as it was.
#[cfg(feature = "serde")]
#[test]
fn reserved_payloads_are_staged() {
    use serde::ser::{Error as _, SerializeTuple};
    struct FailsAfter;
    impl serde::Serialize for FailsAfter {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            struct T;
            impl serde::Serialize for T {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    let mut t = s.serialize_tuple(2)?;
                    t.serialize_element(&7i8)?;
                    t.serialize_element(serde_bytes::Bytes::new(b"abc"))?;
                    Err(S::Error::custom("reject after payload"))
                }
            }
            s.serialize_newtype_struct("$utilify_msgpack::Extension", &T)
        }
    }
    #[derive(serde::Serialize)]
    struct Wrapped<'a>(&'a serde_bytes::Bytes);
    struct Nested;
    impl serde::Serialize for Nested {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_struct(
                "$utilify_msgpack::Extension",
                &(7i8, Wrapped(serde_bytes::Bytes::new(b"abc"))),
            )
        }
    }
    let mut out = b"prefix".to_vec();
    assert!(
        serde::Serialize::serialize(&FailsAfter, &mut utilify_msgpack::Serializer::new(&mut out))
            .is_err()
    );
    assert_eq!(out, b"prefix");
    let mut out = b"prefix".to_vec();
    assert!(
        serde::Serialize::serialize(&Nested, &mut utilify_msgpack::Serializer::new(&mut out))
            .is_err()
    );
    assert_eq!(out, b"prefix");
}

/// Types that use the reserved names with any other shape are refused
/// before a byte is written; the output stays as it was.
#[cfg(feature = "serde")]
#[test]
fn reserved_protocols_check_exact_shapes() {
    use serde::ser::{SerializeSeq, SerializeTuple, Serializer as _};
    struct Bad(u8);
    impl serde::Serialize for Bad {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            struct Inner(u8);
            impl serde::Serialize for Inner {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    match self.0 {
                        // (i8, (bytes, bool)): data nested in a tuple.
                        0 => {
                            let mut t = s.serialize_tuple(2)?;
                            t.serialize_element(&7i8)?;
                            t.serialize_element(&(serde_bytes::Bytes::new(b"*"), true))?;
                            t.end()
                        }
                        // (i8, bytes, extra): three elements.
                        1 => {
                            let mut t = s.serialize_tuple(3)?;
                            t.serialize_element(&7i8)?;
                            t.serialize_element(serde_bytes::Bytes::new(b"*"))?;
                            t.serialize_element(&1u8)?;
                            t.end()
                        }
                        // A sequence instead of a tuple.
                        2 => {
                            let mut q = s.serialize_seq(Some(2))?;
                            q.serialize_element(&7i8)?;
                            q.serialize_element(serde_bytes::Bytes::new(b"*"))?;
                            q.end()
                        }
                        // ((seconds, nanoseconds)): a nested timestamp.
                        3 => {
                            let mut t = s.serialize_tuple(2)?;
                            t.serialize_element(&(1i64, 0u32))?;
                            t.serialize_element(&0u32)?;
                            t.end()
                        }
                        // A raw string as a tuple.
                        4 => (serde_bytes::Bytes::new(b"x"), 1u8).serialize(s),
                        // Payload of an ExtensionType with nested sequences.
                        _ => {
                            let mut t = s.serialize_tuple(2)?;
                            t.serialize_element(&7i8)?;
                            t.serialize_element(&Payload)?;
                            t.end()
                        }
                    }
                }
            }
            struct Payload;
            impl serde::Serialize for Payload {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    s.serialize_newtype_struct("$utilify_msgpack::Payload", &[[1u8, 2]])
                }
            }
            let name = match self.0 {
                3 => "$utilify_msgpack::Timestamp",
                4 => "$utilify_msgpack::RawStr",
                _ => "$utilify_msgpack::Extension",
            };
            s.serialize_newtype_struct(name, &Inner(self.0))
        }
    }
    for case in 0..6 {
        let mut out = vec![0x01];
        let mut ser = utilify_msgpack::Serializer::new(&mut out);
        assert!(
            serde::Serialize::serialize(&Bad(case), &mut ser).is_err(),
            "case {case}"
        );
        assert_eq!(out, [0x01], "case {case}: output changed");
    }
    // The genuine shapes still work.
    let mut out = Vec::new();
    let mut ser = utilify_msgpack::Serializer::new(&mut out);
    ser.serialize_newtype_struct(
        "$utilify_msgpack::Extension",
        &(7i8, serde_bytes::Bytes::new(b"*")),
    )
    .unwrap();
    assert_eq!(out, [0xd4, 7, b'*']);
}

/// The serde forms work with a non-self-describing format (bincode), and
/// the typed-extension precheck charges the real header length.
#[cfg(feature = "serde")]
#[test]
fn serde_forms_round_trip_through_bincode() {
    use utilify_msgpack::{Ext, ExtensionError, ExtensionType, Payload, Timestamp};
    #[derive(Debug, PartialEq)]
    struct Three([u8; 3]);
    impl ExtensionType for Three {
        const TYPE_ID: i8 = 7;
        fn write_payload(&self, out: &mut Payload<'_>) -> Result<(), ExtensionError> {
            out.write(&self.0[..1])?;
            out.write(&self.0[1..])
        }
        fn from_payload(d: &[u8]) -> Result<Self, ExtensionError> {
            d.try_into()
                .map(Three)
                .map_err(|_| ExtensionError::new("3 bytes"))
        }
    }
    for t in [
        Timestamp::new(123, 456).unwrap(),
        Timestamp::from_seconds(-1),
        Timestamp::new(i64::MAX, 999_999_999).unwrap(),
    ] {
        let b = bincode::serialize(&t).unwrap();
        assert_eq!(bincode::deserialize::<Timestamp>(&b).unwrap(), t);
        let j = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Timestamp>(&j).unwrap(), t);
        // And in MessagePack, through the extension and the pair forms.
        let m = utilify_msgpack::to_vec(&t).unwrap();
        assert_eq!(utilify_msgpack::from_slice::<Timestamp>(&m).unwrap(), t);
    }
    assert!(
        bincode::deserialize::<Timestamp>(&bincode::serialize(&(1i64, 1_000_000_000u32)).unwrap())
            .is_err()
    );
    let e = Extension::new(7, vec![1, 2, 3]);
    let b = bincode::serialize(&e).unwrap();
    assert_eq!(bincode::deserialize::<Extension>(&b).unwrap(), e);
    let typed = bincode::serialize(&Ext(Three([1, 2, 3]))).unwrap();
    assert_eq!(typed, b, "same form as a raw Extension");
    assert_eq!(
        bincode::deserialize::<Ext<Three>>(&typed).unwrap().0,
        Three([1, 2, 3])
    );
    // A timestamp extension read as a `Timestamp`, and a wrong type refused.
    assert_eq!(
        utilify_msgpack::from_slice::<Timestamp>(b"\xd6\xff\x00\x00\x00\x01").unwrap(),
        Timestamp::from_seconds(1)
    );
    let err = utilify_msgpack::from_slice::<Timestamp>(b"\xd6\x05\x00\x00\x00\x01").unwrap_err();
    assert_eq!(err.kind(), DecodeErrorKind::InvalidExtension { type_id: 5 });
    // Untagged enums buffer a timestamp as its pair and still read it.
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum Loose {
        T(Timestamp),
        N(u8),
    }
    assert_eq!(
        utilify_msgpack::from_slice::<Loose>(b"\xd6\xff\x00\x00\x00\x01").unwrap(),
        Loose::T(Timestamp::from_seconds(1))
    );
    // Header length: a 3-byte payload is 6 bytes on the wire either way.
    #[cfg(feature = "tokio")]
    {
        let six = EncodeOptions::new().max_message_len(6);
        let mut out = Vec::new();
        tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(&mut out, &e, &six)).unwrap();
        tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(
            &mut out,
            &Ext(Three([1, 2, 3])),
            &six,
        ))
        .unwrap();
        assert_eq!(out, [0xc7, 3, 7, 1, 2, 3, 0xc7, 3, 7, 1, 2, 3]);
        let five = EncodeOptions::new().max_message_len(5);
        assert!(
            tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(
                &mut Vec::new(),
                &Ext(Three([1, 2, 3])),
                &five
            ))
            .is_err()
        );
    }
}

/// After an object that is framed but does not decode, every reader moves
/// past it, reporting the same offsets.
#[test]
fn decode_errors_consume_the_object_everywhere() {
    let input = [0xa1, 0xff, 0xa1, 0xff, 0x01];
    let mut sync = utilify_msgpack::ValueReader::new(&input[..]);
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push(sync.read_value().map_err(|e| e.offset()));
    }
    let want = vec![Err(Some(1)), Err(Some(3)), Ok(Some(Value::from(1)))];
    assert_eq!(seen, want);
    assert_eq!(sync.position(), 5);
    #[cfg(feature = "tokio")]
    {
        let mut r = utilify_msgpack::tokio::ValueReader::new(&input[..]);
        let seen: Vec<_> = (0..3)
            .map(|_| tokio_test::block_on(r.read_value()).map_err(|e| e.offset()))
            .collect();
        assert_eq!(seen, want);
        assert_eq!(r.position(), 5);
    }
    #[cfg(feature = "futures-io")]
    {
        let mut r = utilify_msgpack::futures_io::ValueReader::new(&input[..]);
        let seen: Vec<_> = (0..3)
            .map(|_| tokio_test::block_on(r.read_value()).map_err(|e| e.offset()))
            .collect();
        assert_eq!(seen, want);
        assert_eq!(r.position(), 5);
    }
    #[cfg(feature = "tokio-util")]
    {
        use tokio_util::codec::Decoder;
        let mut codec = utilify_msgpack::codec::ValueCodec::new();
        let mut buf = bytes::BytesMut::from(&input[..]);
        let seen: Vec<_> = (0..3)
            .map(|_| {
                codec
                    .decode(&mut buf)
                    .map(|v| v.unwrap())
                    .map_err(|e| e.offset())
            })
            .collect();
        assert_eq!(seen, [Err(Some(1)), Err(Some(3)), Ok(Value::from(1))]);
    }
}

/// All staging buffers of the serializer share one budget, refused
/// before allocating; captured payloads are not copied.
#[cfg(feature = "serde")]
#[test]
fn serializer_staging_is_budgeted() {
    struct Unknown(usize, std::cell::Cell<usize>);
    impl serde::Serialize for Unknown {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut seq = s.serialize_seq(None)?;
            for _ in 0..self.0 {
                self.1.set(self.1.get() + 1);
                seq.serialize_element(&Unknown(0, std::cell::Cell::new(0)))?;
            }
            seq.end()
        }
    }
    let opts = EncodeOptions::new().max_message_len(16);
    let value = Unknown(1_000_000, std::cell::Cell::new(0));
    let (r, stats) = measure(|| utilify_msgpack::to_vec_with(&value, &opts));
    assert_eq!(
        r.unwrap_err().kind(),
        EncodeErrorKind::MessageTooLong { limit: 16 }
    );
    assert!(value.1.get() <= 17, "{} items visited", value.1.get());
    assert!(stats.peak < 4096, "{stats:?}");
    // Nested unknown lengths draw on the same budget.
    let nested = vec![
        Unknown(10, std::cell::Cell::new(0)),
        Unknown(10, std::cell::Cell::new(0)),
    ];
    struct Outer<'a>(&'a [Unknown]);
    impl serde::Serialize for Outer<'_> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut seq = s.serialize_seq(None)?;
            for u in self.0 {
                seq.serialize_element(u)?;
            }
            seq.end()
        }
    }
    let ok = EncodeOptions::new().max_message_len(24);
    assert_eq!(
        utilify_msgpack::to_vec_with(&Outer(&nested), &ok)
            .unwrap()
            .len(),
        23
    );
    // Exactly 22 bytes are staged at once (two inner buffers of 11).
    assert!(
        utilify_msgpack::to_vec_with(&Outer(&nested), &EncodeOptions::new().max_message_len(22))
            .is_ok()
    );
    let tight = EncodeOptions::new().max_message_len(21);
    assert!(utilify_msgpack::to_vec_with(&Outer(&nested), &tight).is_err());
    // A 1 MB extension is staged once (within the budget) and written.
    let ext = Extension::new(1, vec![0; 1_000_000]);
    let mut out = Vec::with_capacity(1_000_010);
    let (r, stats) = measure(|| utilify_msgpack::to_writer(&mut out, &ext));
    r.unwrap();
    assert!(stats.peak <= 1_000_000 + 4096, "{stats:?}");
    assert_eq!(out, encode(&Value::Extension(ext.clone())).unwrap());
    let mut short = vec![9];
    let small = EncodeOptions::new().max_message_len(999_999);
    let e = utilify_msgpack::to_writer_with(&mut short, &ext, &small).unwrap_err();
    assert_eq!(e.kind(), EncodeErrorKind::MessageTooLong { limit: 999_999 });
    assert_eq!(short, [9]);
}

#[cfg(feature = "serde")]
#[test]
fn nested_declared_lengths_do_not_multiply_allocations() {
    #[derive(serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct Node(Vec<Node>);
    for depth in [1, 64, 128] {
        let mut data = [0xdd, 0xff, 0xff, 0xff, 0xff].repeat(depth);
        data.push(0xc1);
        data.resize(data.len() + 100_000, 0);
        let (r, stats) = measure(|| utilify_msgpack::from_slice::<Node>(&data));
        assert_eq!(r.unwrap_err().kind(), DecodeErrorKind::ReservedMarker);
        assert!(stats.total < 64 * 1024, "depth {depth}: {stats:?}");
    }
}

/// Every Integer format holding a non-negative value reads the same,
/// variant indexes included (the spec has one Integer type).
#[cfg(feature = "serde")]
#[test]
fn variant_indexes_in_any_integer_format() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    enum E {
        A,
        B,
    }
    for b in [
        &[0x01][..],
        &[0xcc, 1],
        &[0xcd, 0, 1],
        &[0xd0, 1],
        &[0xd1, 0, 1],
        &[0xd2, 0, 0, 0, 1],
        &[0xd3, 0, 0, 0, 0, 0, 0, 0, 1],
        &[0x81, 0xd0, 1, 0xc0],
    ] {
        assert_eq!(
            utilify_msgpack::from_slice::<E>(b).unwrap(),
            E::B,
            "{b:02x?}"
        );
    }
    assert!(utilify_msgpack::from_slice::<E>(&[0xd0, 0xff]).is_err());
    let _ = E::A;
    assert_eq!(
        utilify_msgpack::from_slice::<u8>(&[0xd3, 0, 0, 0, 0, 0, 0, 0, 7]).unwrap(),
        7
    );
}

/// The encoder never writes what the default decoder rejects.
#[test]
fn encoder_refuses_what_the_decoder_rejects() {
    for data in [vec![], vec![0; 3], vec![0xff; 8]] {
        let v = Value::Extension(Extension::new(-1, data));
        let e = encode(&v).unwrap_err();
        assert_eq!(e.kind(), EncodeErrorKind::InvalidTimestamp);
        // Pass-through only when asked, matching `timestamps(false)`.
        let bytes = EncodeOptions::new().timestamps(false).encode(&v).unwrap();
        assert_eq!(
            DecodeOptions::new()
                .timestamps(false)
                .decode(&bytes)
                .unwrap(),
            v
        );
        assert!(utilify_msgpack::decode(&bytes).is_err());
        #[cfg(feature = "serde")]
        {
            assert_eq!(
                utilify_msgpack::to_vec(&v).unwrap_err().kind(),
                EncodeErrorKind::InvalidTimestamp
            );
            let raw = EncodeOptions::new().timestamps(false);
            assert_eq!(utilify_msgpack::to_vec_with(&v, &raw).unwrap(), bytes);
        }
    }
    // A valid type -1 payload is a timestamp, written as given.
    let v = Value::Extension(Extension::new(-1, vec![0, 0, 0, 1]));
    assert_eq!(encode(&v).unwrap(), [0xd6, 0xff, 0, 0, 0, 1]);
    // Nothing reaches a writer before the value is checked.
    let mut out = Vec::new();
    let bad = Value::from(vec![
        Value::from("ok"),
        Value::Extension(Extension::new(-1, vec![])),
    ]);
    assert!(utilify_msgpack::encode_to_writer(&mut out, &bad).is_err());
    assert!(out.is_empty());
}

#[cfg(feature = "tokio")]
mod asynchronous {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    /// Always ready, one byte at a time is all a nil needs.
    struct Ready {
        data: Vec<u8>,
        pos: usize,
        calls: usize,
    }

    impl tokio::io::AsyncRead for Ready {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            out: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.calls += 1;
            let n = out.remaining().min(self.data.len() - self.pos);
            let pos = self.pos;
            out.put_slice(&self.data[pos..pos + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn readers_yield_on_always_ready_input() {
        let mut data = vec![0xdd];
        data.extend(1_000_000u32.to_be_bytes());
        data.resize(1_000_005, 0xc0);
        let mut r = Ready {
            data,
            pos: 0,
            calls: 0,
        };
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = Box::pin(utilify_msgpack::tokio::decode_from_reader(&mut r));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        let mut polls = 1;
        let v = loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                break v.unwrap();
            }
            polls += 1;
        };
        drop(fut);
        assert!(r.calls / polls <= 64, "{} reads in {polls} polls", r.calls);
        assert_eq!(v.as_array().unwrap().len(), 1_000_000);
    }

    /// Never accepts a byte.
    struct Stuck;

    impl tokio::io::AsyncWrite for Stuck {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    #[test]
    fn value_writers_stream() {
        let v = Value::from(vec![Value::from(0); 8_000_000]);
        let mut cx = Context::from_waker(Waker::noop());
        let mut sink = Stuck;
        let (pending, stats) = measure(|| {
            let mut fut = Box::pin(utilify_msgpack::tokio::encode_to_writer(&mut sink, &v));
            fut.as_mut().poll(&mut cx).is_pending()
        });
        assert!(pending);
        assert!(stats.peak < 64 * 1024, "{stats:?}");
        // And the bytes are right.
        let mut out = Vec::new();
        tokio_test::block_on(utilify_msgpack::tokio::encode_to_writer(&mut out, &v)).unwrap();
        assert_eq!(out, encode(&v).unwrap());
    }

    /// Accepts at most `gate` bytes in total, `step` per call, after
    /// returning `Interrupted` `interrupted` times.
    struct Gated {
        bytes: Vec<u8>,
        gate: usize,
        step: usize,
        interrupted: usize,
        calls: usize,
    }

    impl Gated {
        fn new(gate: usize, step: usize, interrupted: usize) -> Self {
            Gated {
                bytes: Vec::new(),
                gate,
                step,
                interrupted,
                calls: 0,
            }
        }
    }

    impl tokio::io::AsyncWrite for Gated {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.calls += 1;
            if self.interrupted > 0 {
                self.interrupted -= 1;
                return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
            }
            if self.bytes.len() >= self.gate {
                return Poll::Pending;
            }
            let n = b.len().min(self.step).min(self.gate - self.bytes.len());
            self.bytes.extend_from_slice(&b[..n]);
            Poll::Ready(Ok(n))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Every inner call is charged: one-byte writes and `Interrupted` too.
    #[test]
    fn writers_charge_every_inner_call() {
        let mut cx = Context::from_waker(Waker::noop());
        let v = Value::Binary(vec![0; 1_000_000]);
        let mut w = Gated::new(usize::MAX, 1, 0);
        let mut fut = Box::pin(utilify_msgpack::tokio::encode_to_writer(&mut w, &v));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        drop(fut);
        assert!(w.calls <= 64, "{} calls in one poll", w.calls);
        let mut w = Gated::new(usize::MAX, usize::MAX, 1000);
        let one = Value::from(1);
        let mut fut = Box::pin(utilify_msgpack::tokio::encode_to_writer(&mut w, &one));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        drop(fut);
        assert!(w.calls <= 64, "{} calls in one poll", w.calls);
        // Driven to the end, the output is complete and correct.
        let mut w = Gated::new(usize::MAX, 7, 3);
        tokio_test::block_on(utilify_msgpack::tokio::encode_to_writer(&mut w, &v)).unwrap();
        assert_eq!(w.bytes, encode(&v).unwrap());
    }

    /// Progress lives in `ValueWriter`: a dropped future resumes, a
    /// different value is refused.
    #[test]
    fn writer_resumes_after_cancellation() {
        use utilify_msgpack::tokio::ValueWriter;
        let mut cx = Context::from_waker(Waker::noop());
        let v = Value::from("abc");
        let mut w = ValueWriter::new(Gated::new(1, usize::MAX, 0));
        assert!(
            Box::pin(w.write_value(&v))
                .as_mut()
                .poll(&mut cx)
                .is_pending()
        );
        assert_eq!(w.partial(), Some(1));
        w.get_mut().gate = usize::MAX;
        // A value whose encoding does not start with the written byte.
        for other in [Value::from("ab"), Value::from(1), Value::Nil] {
            let e = tokio_test::block_on(w.write_value(&other)).unwrap_err();
            assert_eq!(e.kind(), EncodeErrorKind::ResumeMismatch { written: 1 });
            assert_eq!(w.partial(), Some(1));
        }
        tokio_test::block_on(w.write_value(&v)).unwrap();
        assert_eq!(w.partial(), None);
        tokio_test::block_on(w.write_value(&Value::from(1))).unwrap();
        assert_eq!(w.get_ref().bytes, [0xa3, b'a', b'b', b'c', 0x01]);
        // Cancelling at every byte of a larger object always resumes.
        let big = Value::from(vec![
            Value::from("x".repeat(20_000)),
            Value::Binary(vec![9; 9000]),
        ]);
        let want = encode(&big).unwrap();
        let mut w = ValueWriter::new(Gated::new(0, 997, 0));
        while w.get_ref().bytes.len() < want.len() {
            w.get_mut().gate += 1500;
            let _ = Box::pin(w.write_value(&big)).as_mut().poll(&mut cx);
        }
        assert_eq!(w.get_ref().bytes, want);
        assert_eq!(w.partial(), None);
    }

    /// Reader progress lives in `ValueReader`.
    #[test]
    fn reader_resumes_after_cancellation() {
        struct GatedRead {
            data: Vec<u8>,
            pos: usize,
            gate: usize,
        }
        impl tokio::io::AsyncRead for GatedRead {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
                b: &mut tokio::io::ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                if self.pos >= self.gate {
                    return Poll::Pending;
                }
                let n = b
                    .remaining()
                    .min(self.data.len() - self.pos)
                    .min(self.gate - self.pos);
                let pos = self.pos;
                b.put_slice(&self.data[pos..pos + n]);
                self.pos += n;
                Poll::Ready(Ok(()))
            }
        }
        let mut cx = Context::from_waker(Waker::noop());
        let mut r = utilify_msgpack::tokio::ValueReader::new(GatedRead {
            data: vec![0x92, 1, 2, 3],
            pos: 0,
            gate: 1,
        });
        assert!(Box::pin(r.read_value()).as_mut().poll(&mut cx).is_pending());
        assert_eq!(r.position(), 0);
        r.get_mut().gate = usize::MAX;
        let v = tokio_test::block_on(r.read_value()).unwrap();
        assert_eq!(v, Some(Value::from(vec![Value::from(1), Value::from(2)])));
        assert_eq!(r.position(), 3);
        assert_eq!(
            tokio_test::block_on(r.read_value()).unwrap(),
            Some(Value::from(3))
        );
    }

    /// Always ready, accepting or giving one byte per call.
    struct OneByte {
        data: Vec<u8>,
        pos: usize,
        out: Vec<u8>,
    }

    impl tokio::io::AsyncRead for OneByte {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.pos < self.data.len() && b.remaining() > 0 {
                let byte = self.data[self.pos];
                b.put_slice(&[byte]);
                self.pos += 1;
            }
            Poll::Ready(Ok(()))
        }
    }

    impl tokio::io::AsyncWrite for OneByte {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.out.push(b[0]);
            Poll::Ready(Ok(1))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[cfg(feature = "futures-io")]
    impl futures_io::AsyncRead for OneByte {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            if self.pos < self.data.len() && !b.is_empty() {
                b[0] = self.data[self.pos];
                self.pos += 1;
                return Poll::Ready(Ok(1));
            }
            Poll::Ready(Ok(0))
        }
    }

    #[cfg(feature = "futures-io")]
    impl futures_io::AsyncWrite for OneByte {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.out.push(b[0]);
            Poll::Ready(Ok(1))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn one_byte(data: Vec<u8>) -> OneByte {
        OneByte {
            data,
            pos: 0,
            out: Vec::new(),
        }
    }

    /// Polls a fresh future once and drops it, until one completes: every
    /// cancellation lands on a budget yield.
    macro_rules! poll_and_drop {
        ($make:expr) => {{
            let mut cx = Context::from_waker(Waker::noop());
            let mut polls = 0;
            loop {
                polls += 1;
                assert!(polls < 100_000);
                let mut fut = Box::pin($make);
                if let Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
                    break (r, polls);
                }
            }
        }};
    }

    /// Dropping a future exactly at a budget yield loses nothing: tokio
    /// and futures-io, reader and both writer paths.
    #[test]
    fn cancellation_at_every_yield() {
        let text = Value::from("é".repeat(100));
        let want = encode(&text).unwrap();
        let mut stream = want.clone();
        stream.extend(encode(&Value::from(vec![Value::from(1); 300])).unwrap());

        // tokio
        let mut w = utilify_msgpack::tokio::ValueWriter::new(one_byte(Vec::new()));
        let (r, polls) = poll_and_drop!(w.write_value(&text));
        r.unwrap();
        assert!(polls > 2);
        assert_eq!(w.get_ref().out, want);
        #[cfg(feature = "serde")]
        {
            let mut w = utilify_msgpack::tokio::ValueWriter::new(one_byte(Vec::new()));
            let long = "é".repeat(100);
            let (r, _) = poll_and_drop!(w.write(&long));
            r.unwrap();
            assert_eq!(w.get_ref().out, want);
        }
        let mut r = utilify_msgpack::tokio::ValueReader::new(one_byte(stream.clone()));
        let (v, _) = poll_and_drop!(r.read_value());
        assert_eq!(v.unwrap(), Some(text.clone()));
        assert_eq!(r.position(), want.len());
        let (v, _) = poll_and_drop!(r.read_value());
        assert_eq!(v.unwrap().unwrap().as_array().unwrap().len(), 300);
        assert_eq!(r.position(), stream.len());

        // futures-io
        #[cfg(feature = "futures-io")]
        {
            let mut w = utilify_msgpack::futures_io::ValueWriter::new(one_byte(Vec::new()));
            let (r, _) = poll_and_drop!(w.write_value(&text));
            r.unwrap();
            assert_eq!(w.get_ref().out, want);
            #[cfg(feature = "serde")]
            {
                let mut w = utilify_msgpack::futures_io::ValueWriter::new(one_byte(Vec::new()));
                let long = "é".repeat(100);
                let (r, _) = poll_and_drop!(w.write(&long));
                r.unwrap();
                assert_eq!(w.get_ref().out, want);
            }
            let mut r = utilify_msgpack::futures_io::ValueReader::new(one_byte(stream.clone()));
            let (v, _) = poll_and_drop!(r.read_value());
            assert_eq!(v.unwrap(), Some(text));
            assert_eq!(r.position(), want.len());
        }
    }

    /// The serde writer keeps the interrupted encoding and checks a retry
    /// byte for byte; the streamed writer documents that it cannot.
    #[cfg(feature = "serde")]
    #[test]
    fn serde_resume_is_exact() {
        use utilify_msgpack::tokio::ValueWriter;
        let mut cx = Context::from_waker(Waker::noop());
        let mut w = ValueWriter::new(Gated::new(1, usize::MAX, 0));
        assert!(
            Box::pin(w.write(&"abc"))
                .as_mut()
                .poll(&mut cx)
                .is_pending()
        );
        assert_eq!(w.partial(), Some(1));
        w.get_mut().gate = usize::MAX;
        let e = tokio_test::block_on(w.write(&"xyz")).unwrap_err();
        assert_eq!(e.kind(), EncodeErrorKind::ResumeMismatch { written: 1 });
        tokio_test::block_on(w.write(&"abc")).unwrap();
        assert_eq!(w.get_ref().bytes, [0xa3, b'a', b'b', b'c']);
        // Streamed: the same prefix is all that can be checked.
        let mut w = ValueWriter::new(Gated::new(1, usize::MAX, 0));
        assert!(
            Box::pin(w.write_value(&"abc".into()))
                .as_mut()
                .poll(&mut cx)
                .is_pending()
        );
        w.get_mut().gate = usize::MAX;
        tokio_test::block_on(w.write_value(&"xyz".into())).unwrap();
        assert_eq!(w.get_ref().bytes, [0xa3, b'x', b'y', b'z']);
    }

    /// Resuming compares the retained encoding in budgeted pieces: a retry
    /// of a large object does not compare it all in one poll.
    #[cfg(feature = "serde")]
    #[test]
    fn resume_comparison_is_chunked() {
        use utilify_msgpack::tokio::ValueWriter;
        let mut cx = Context::from_waker(Waker::noop());
        let big = serde_bytes::ByteBuf::from(vec![7u8; 4 << 20]);
        let mut w = ValueWriter::with_options(
            Gated::new(1, usize::MAX, 0),
            EncodeOptions::new().max_message_len(8 << 20),
        );
        assert!(Box::pin(w.write(&big)).as_mut().poll(&mut cx).is_pending());
        assert_eq!(w.partial(), Some(1));
        w.get_mut().gate = usize::MAX;
        let mut fut = Box::pin(w.write(&big));
        // 4 MiB compared in 8 KiB pieces, 64 per poll: several polls before
        // any new byte is written.
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        loop {
            if let Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
                r.unwrap();
                break;
            }
        }
        drop(fut);
        assert_eq!(w.get_ref().bytes, utilify_msgpack::to_vec(&big).unwrap());
    }

    /// Validation of a long string is spread over polls.
    #[test]
    fn writer_validation_is_chunked() {
        let mut cx = Context::from_waker(Waker::noop());
        let mut s = vec![b'a'; 16 << 20];
        s.push(0xff);
        let v = Value::String(utilify_msgpack::Str::from_bytes(s));
        let mut w = Gated::new(usize::MAX, usize::MAX, 0);
        let mut fut = Box::pin(utilify_msgpack::tokio::encode_to_writer(&mut w, &v));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        let e = loop {
            if let Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
                break r.unwrap_err();
            }
        };
        drop(fut);
        assert_eq!(e.kind(), EncodeErrorKind::InvalidUtf8);
        assert!(w.bytes.is_empty());
    }

    /// A message already in memory is decoded across several polls.
    #[test]
    fn reader_decoding_is_chunked() {
        let v = Value::from(vec![
            Value::Binary(vec![1; 8 << 20]),
            Value::from("é".repeat(2 << 20)),
        ]);
        let bytes = encode(&v).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut r = utilify_msgpack::tokio::ValueReader::new(&bytes[..]);
        let mut fut = Box::pin(r.read_value());
        let mut polls = 0;
        let got = loop {
            polls += 1;
            if let Poll::Ready(x) = fut.as_mut().poll(&mut cx) {
                break x.unwrap();
            }
        };
        drop(fut);
        // 8 MiB + 4 MiB in 64 KiB reads and 64 KiB decoding steps.
        assert!(polls >= 6, "{polls} polls");
        assert_eq!(got, Some(v));
    }

    /// Decode errors are found by the validation pass before anything is
    /// built; a partial tree abandoned by switching to `read_message` is
    /// dismantled in budgeted steps by the next call.
    #[test]
    fn abandoned_trees_are_dismantled_in_steps() {
        let n = 200_000;
        let mut bad = vec![0xdd];
        bad.extend((n as u32 + 1).to_be_bytes());
        for _ in 0..n {
            bad.extend([0x91, 0x01]);
        }
        bad.extend([0xa1, 0xff]); // invalid UTF-8 last
        let mut input = bad.clone();
        input.push(0x07);
        let mut cx = Context::from_waker(Waker::noop());
        let mut r = utilify_msgpack::tokio::ValueReader::new(&input[..]);
        let e = loop {
            let mut fut = Box::pin(r.read_value());
            if let Poll::Ready(x) = fut.as_mut().poll(&mut cx) {
                break x.unwrap_err();
            }
        };
        assert_eq!(e.kind(), DecodeErrorKind::InvalidUtf8);
        assert_eq!(r.position(), bad.len());
        // The validation pass found the error before anything was built:
        // nothing to clean up, the next object comes at once.
        let v = tokio_test::block_on(r.read_value()).unwrap();
        assert_eq!(v, Some(Value::from(7)));
        // Switching from a cancelled `read_value` to `read_message`.
        let good = encode(&Value::from(vec![Value::from(vec![Value::Nil]); 2 * n])).unwrap();
        let mut r = utilify_msgpack::tokio::ValueReader::new(&good[..]);
        let mut decoding = false;
        for _ in 0..100_000 {
            let mut fut = Box::pin(r.read_value());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
            drop(fut);
            if r.position() == 0 && r.get_ref().is_empty() {
                decoding = true;
                break;
            }
        }
        assert!(decoding);
        // Let decoding validate and build part of the tree, then cancel it.
        for _ in 0..25 {
            let mut fut = Box::pin(r.read_value());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
        }
        // `read_message` hands the bytes over at once and queues the
        // partial tree; the next call dismantles it over several polls.
        let m = tokio_test::block_on(r.read_message()).unwrap();
        assert_eq!(m, Some(good.clone()));
        let mut fut = Box::pin(r.read_message());
        let mut polls = 0;
        let end = loop {
            polls += 1;
            if let Poll::Ready(x) = fut.as_mut().poll(&mut cx) {
                break x.unwrap();
            }
        };
        assert!(polls > 1, "{polls} polls");
        assert_eq!(end, None);
    }

    /// Writers unwind deep values in budgeted steps too.
    #[test]
    fn deep_values_write_cooperatively() {
        let mut v = Value::Nil;
        for _ in 0..300_000 {
            v = Value::from(vec![v]);
        }
        let mut cx = Context::from_waker(Waker::noop());
        let mut w = Gated::new(usize::MAX, usize::MAX, 0);
        let mut fut = Box::pin(utilify_msgpack::tokio::encode_to_writer(&mut w, &v));
        let mut polls = 0;
        loop {
            polls += 1;
            if let Poll::Ready(x) = fut.as_mut().poll(&mut cx) {
                x.unwrap();
                break;
            }
        }
        drop(fut);
        assert!(polls > 4, "{polls} polls");
        assert_eq!(w.bytes, encode(&v).unwrap());
    }

    /// The validation pass runs before containers are reserved: a message
    /// whose first child is bad reserves nothing for its declared size; and
    /// a deep partial tree moves to the cleanup queue in O(1).
    #[test]
    fn reservations_follow_validation() {
        let n = 1_000_000u32;
        let mut msg = vec![0xdd];
        msg.extend(n.to_be_bytes());
        msg.extend([0xa1, 0xff]); // first child: invalid UTF-8
        msg.extend(core::iter::repeat_n(0xc0, n as usize - 1));
        let (r, stats) = measure(|| {
            tokio_test::block_on(utilify_msgpack::tokio::ValueReader::new(&msg[..]).read_value())
        });
        assert_eq!(r.unwrap_err().kind(), DecodeErrorKind::InvalidUtf8);
        assert!(stats.largest < 2 * msg.len(), "{stats:?}");
        // Deep nesting: cancelled while building, then switched; each poll
        // of the cleanup stays small.
        let depth = 300_000;
        let mut deep = vec![0x91; depth];
        deep.push(0xc0);
        let opts = DecodeOptions::new().max_depth(depth);
        let mut cx = Context::from_waker(Waker::noop());
        let mut r = utilify_msgpack::tokio::ValueReader::with_options(&deep[..], opts);
        for _ in 0..100_000 {
            let mut fut = Box::pin(r.read_value());
            if fut.as_mut().poll(&mut cx).is_ready() {
                panic!("finished too early");
            }
            drop(fut);
            if r.get_ref().is_empty() {
                break;
            }
        }
        for _ in 0..12 {
            let mut fut = Box::pin(r.read_value());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
        }
        let (m, stats) = measure(|| tokio_test::block_on(r.read_message()));
        assert_eq!(m.unwrap().map(|b| b.len()), Some(deep.len()));
        assert!(stats.largest < 64 * 1024, "switch: {stats:?}");
        let mut fut = Box::pin(r.read_message());
        let mut polls = 0;
        loop {
            polls += 1;
            let (p, stats) = measure(|| fut.as_mut().poll(&mut cx));
            assert!(stats.largest < 64 * 1024, "cleanup poll: {stats:?}");
            if let Poll::Ready(x) = p {
                assert_eq!(x.unwrap(), None);
                break;
            }
        }
        assert!(polls > 1);
    }

    /// The frame-only method returns the raw bytes of each object.
    #[test]
    fn read_message_frames_only() {
        let a = encode(&Value::from("hi")).unwrap();
        let b = encode(&Value::from(vec![Value::Nil; 3])).unwrap();
        let input = [a.clone(), b.clone()].concat();
        let mut r = utilify_msgpack::tokio::ValueReader::new(&input[..]);
        assert_eq!(tokio_test::block_on(r.read_message()).unwrap(), Some(a));
        assert_eq!(tokio_test::block_on(r.read_message()).unwrap(), Some(b));
        assert_eq!(tokio_test::block_on(r.read_message()).unwrap(), None);
        assert_eq!(r.position(), input.len());
    }

    /// Finishing a large map costs nothing in the last poll: its pairs are
    /// built as they decode.
    #[test]
    fn large_containers_finish_cheaply() {
        let n = 200_000u32;
        let m: utilify_msgpack::Map = (0..n).map(|i| (Value::from(i), Value::Nil)).collect();
        let v = Value::Map(m);
        let bytes = encode(&v).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut r = utilify_msgpack::tokio::ValueReader::new(&bytes[..]);
        let mut fut = Box::pin(r.read_value());
        let (got, last) = loop {
            let (p, stats) = measure(|| fut.as_mut().poll(&mut cx));
            if let Poll::Ready(x) = p {
                break (x.unwrap(), stats);
            }
        };
        drop(fut);
        assert!(last.largest < 64 * 1024, "last poll {last:?}");
        assert_eq!(got, Some(v));
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_writers_have_a_finite_buffer() {
        let big = vec![0u8; 100_000];
        let opts = EncodeOptions::new().max_message_len(50_000);
        let mut out = Vec::new();
        let e = tokio_test::block_on(utilify_msgpack::tokio::to_writer_with(
            &mut out, &big, &opts,
        ))
        .unwrap_err();
        assert_eq!(e.kind(), EncodeErrorKind::MessageTooLong { limit: 50_000 });
        assert!(out.is_empty());
        tokio_test::block_on(utilify_msgpack::tokio::to_writer(&mut out, &big)).unwrap();
        assert_eq!(out, utilify_msgpack::to_vec(&big).unwrap());
    }
}
