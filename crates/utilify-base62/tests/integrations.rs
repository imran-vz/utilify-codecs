//! serde helpers, `std::io` helpers and standard traits.

#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_base62::{
    Alphabet, EncodedInt, Error, ErrorKind, InvalidSymbols, LeadingZeros, Options,
};

fn assert_traits<T: Send + Sync + Clone + core::fmt::Debug + PartialEq + Eq + core::hash::Hash>() {}

#[test]
fn public_types_are_send_sync_and_comparable() {
    assert_traits::<Alphabet>();
    assert_traits::<Options>();
    assert_traits::<Error>();
    assert_traits::<ErrorKind>();
    assert_traits::<EncodedInt>();
    assert_traits::<LeadingZeros>();
    assert_traits::<InvalidSymbols>();
    fn error<E: std::error::Error + Send + Sync + 'static>() {}
    error::<Error>();
    assert_eq!(Options::default(), Options::new());
    assert_eq!(Alphabet::default(), Alphabet::GMP);
    assert_eq!(
        format!("{:?}", Alphabet::GMP),
        "Alphabet(\"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz\")"
    );
    let id = utilify_base62::encode_u64(62);
    assert_eq!(format!("{id:?}"), "\"10\"");
    #[cfg(feature = "alloc")]
    assert_eq!(String::from(id), "10");
    assert!(utilify_base62::encode_u64(9) < utilify_base62::encode_u64(10));
}

#[cfg(feature = "std")]
mod io {
    use super::*;
    use std::io::{self, Read};

    /// Counts bytes handed out, to check the reader is not drained.
    struct Counting<'a> {
        data: &'a [u8],
        read: usize,
    }

    impl Read for Counting<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.data.len().min(buf.len()).min(3);
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            self.read += n;
            Ok(n)
        }
    }

    #[test]
    fn reader_and_writer_helpers() {
        let opts = Options::new();
        assert_eq!(
            opts.encode_from_reader(&b"\0Hello"[..]).unwrap(),
            "05TP3P3v"
        );
        assert_eq!(
            opts.decode_from_reader(&b"05TP3P3v"[..]).unwrap(),
            b"\0Hello"
        );
        let mut out = Vec::new();
        opts.encode_to_writer(b"Hello", &mut out).unwrap();
        assert_eq!(out, b"5TP3P3v");
        out.clear();
        opts.decode_to_writer("5TP3P3v", &mut out).unwrap();
        assert_eq!(out, b"Hello");
    }

    #[test]
    fn reader_helpers_are_bounded() {
        let opts = Options::new().with_max_input_len(5);
        let data = [b'1'; 1000];
        let mut reader = Counting {
            data: &data,
            read: 0,
        };
        let e = opts.decode_from_reader(&mut reader).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(reader.read <= 6, "read {} bytes", reader.read);
        let inner = e.get_ref().and_then(|e| e.downcast_ref::<Error>()).unwrap();
        assert_eq!(inner.kind(), ErrorKind::InputTooLong { limit: 5 });

        let mut reader = Counting {
            data: &data,
            read: 0,
        };
        assert!(opts.encode_from_reader(&mut reader).is_err());
        assert!(reader.read <= 6);
        // Five bytes encode to seven symbols, more than the text limit.
        let e = opts.encode_from_reader(&data[..5]).unwrap_err();
        let inner = e.get_ref().and_then(|e| e.downcast_ref::<Error>()).unwrap();
        assert_eq!(inner.kind(), ErrorKind::OutputTooLong { limit: 5 });
        let roomy = opts.clone().with_max_input_len(7);
        assert_eq!(roomy.encode_from_reader(&data[..5]).unwrap().len(), 7);
    }

    #[test]
    fn decoding_errors_convert_to_io() {
        let e = Options::new().decode_from_reader(&b"12!"[..]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert_eq!(e.to_string(), "invalid Base62 symbol '!' at byte 2");
        assert_eq!(
            e.get_ref()
                .and_then(|e| e.downcast_ref::<Error>())
                .map(Error::position),
            Some(Some(2))
        );
        let inner = e.into_inner().unwrap().downcast::<Error>().unwrap();
        assert_eq!(inner.kind(), ErrorKind::InvalidSymbol('!'));
        let mut out = Vec::new();
        assert!(Options::new().decode_to_writer("1!", &mut out).is_err());
        assert!(out.is_empty());
        let converted: io::Error = utilify_base62::decode("!").unwrap_err().into();
        assert_eq!(converted.kind(), io::ErrorKind::InvalidData);
    }

    /// Review round 2: the limited encoders never produce text that the
    /// decoder with the same options rejects, and write nothing when they
    /// refuse.
    #[test]
    fn limited_encoders_match_the_decoder() {
        let one = Options::new().with_max_input_len(1);
        assert_eq!(utilify_base62::encode(&[255]), "47");
        let mut out = Vec::new();
        assert!(one.encode_to_writer(&[255], &mut out).is_err());
        assert!(out.is_empty());
        assert!(one.encode_from_reader(&[255][..]).is_err());
        let mut buf = [0u8; 8];
        assert_eq!(
            one.encode_to_slice(&[255], &mut buf).unwrap_err().kind(),
            ErrorKind::OutputTooLong { limit: 1 }
        );
        assert_eq!(buf, [0; 8]);
        assert_eq!(one.encode_to_slice(&[9], &mut buf), Ok(1));

        let ff = vec![0xff; 65_536];
        let default = Options::new();
        assert!(default.encode_from_reader(&ff[..]).is_err());
        out.clear();
        assert!(default.encode_to_writer(&ff, &mut out).is_err());
        assert!(out.is_empty());
        // Whatever the limited encoders accept, the decoder accepts.
        for opts in [Options::new(), Options::INTEGER, Options::FIXED_WIDTH] {
            for limit in 0..40 {
                let opts = opts.clone().with_max_input_len(limit);
                for len in 0..32 {
                    for fill in [0u8, 1, 0xff] {
                        let data = vec![fill; len];
                        if let Ok(text) = opts.encode_from_reader(&data[..]) {
                            assert!(opts.decode(&text).is_ok(), "{limit} {len} {fill}");
                        }
                        let mut w = Vec::new();
                        if opts.encode_to_writer(&data, &mut w).is_ok() {
                            assert!(opts.decode(&w).is_ok());
                        } else {
                            assert!(w.is_empty());
                            assert!(opts.encode(&data).len() > limit, "{limit} {len} {fill}");
                        }
                    }
                }
            }
        }
    }

    /// Reader errors pass through unchanged.
    #[test]
    fn reader_errors_pass_through() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("boom"))
            }
        }
        let e = Options::new().decode_from_reader(Broken).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Other);
        assert_eq!(e.to_string(), "boom");
    }
}

#[cfg(all(feature = "serde", feature = "alloc"))]
mod serde_helpers {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Record {
        #[serde(with = "utilify_base62::serde")]
        data: Vec<u8>,
        #[serde(with = "utilify_base62::serde")]
        fixed: [u8; 3],
        #[serde(with = "utilify_base62::serde::option")]
        maybe: Option<Vec<u8>>,
        #[serde(with = "utilify_base62::serde::u64")]
        id: u64,
        #[serde(with = "utilify_base62::serde::u128")]
        big: u128,
    }

    mod fixed16 {
        use utilify_base62::{LeadingZeros, Options};
        const OPTS: Options = Options::new().with_leading_zeros(LeadingZeros::FixedWidth);

        pub fn serialize<S: serde::Serializer>(v: &[u8; 16], s: S) -> Result<S::Ok, S::Error> {
            utilify_base62::serde::serialize_with(v, &OPTS, s)
        }
        pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
            utilify_base62::serde::deserialize_with(d, &OPTS)
        }
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Uuidish(#[serde(with = "fixed16")] [u8; 16]);

    fn record() -> Record {
        Record {
            data: b"\0Hello".to_vec(),
            fixed: [1, 2, 3],
            maybe: Some(vec![0xff]),
            id: 1_000_000,
            big: u128::MAX,
        }
    }

    #[test]
    fn json_round_trip() {
        let json = serde_json::to_string(&record()).unwrap();
        assert_eq!(
            json,
            r#"{"data":"05TP3P3v","fixed":"HBL","maybe":"47","id":"4C92","big":"7n42DGM5Tflk9n8mt7Fhc7"}"#
        );
        assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), record());
        let none = r#"{"data":"","fixed":"HBL","maybe":null,"id":"0","big":"0"}"#;
        let r: Record = serde_json::from_str(none).unwrap();
        assert_eq!(r.maybe, None);
        assert_eq!(r.data, b"");
        assert_eq!(serde_json::to_string(&r).unwrap(), none);
        // Owned strings (from a `Value`) also work.
        let value = serde_json::to_value(record()).unwrap();
        assert_eq!(serde_json::from_value::<Record>(value).unwrap(), record());
    }

    #[test]
    fn custom_options() {
        let v = Uuidish([0; 16]);
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, "\"0000000000000000000000\"");
        assert_eq!(serde_json::from_str::<Uuidish>(&json).unwrap(), v);
        assert!(serde_json::from_str::<Uuidish>("\"000\"").is_err());
    }

    #[test]
    fn errors() {
        let bad = r#"{"data":"5T!","fixed":"HBL","maybe":null,"id":"0","big":"0"}"#;
        let e = serde_json::from_str::<Record>(bad).unwrap_err();
        assert!(
            e.to_string()
                .contains("invalid Base62 symbol '!' at byte 2"),
            "{e}"
        );
        // Wrong length for an array.
        let bad = r#"{"data":"","fixed":"4","maybe":null,"id":"0","big":"0"}"#;
        let e = serde_json::from_str::<Record>(bad).unwrap_err();
        assert!(e.to_string().contains("invalid length 1"), "{e}");
        // Overflow of the integer helpers.
        let bad = r#"{"data":"","fixed":"HBL","maybe":null,"id":"LygHa16AHYG","big":"0"}"#;
        let e = serde_json::from_str::<Record>(bad).unwrap_err();
        assert!(e.to_string().contains("out of range"), "{e}");
        // Not a string.
        let bad = r#"{"data":5,"fixed":"HBL","maybe":null,"id":"0","big":"0"}"#;
        assert!(serde_json::from_str::<Record>(bad).is_err());
    }

    #[test]
    fn deserialisation_honours_the_limit() {
        let long = format!(
            r#"{{"data":"{}","fixed":"HBL","maybe":null,"id":"0","big":"0"}}"#,
            "1".repeat(64 * 1024 + 1)
        );
        let e = serde_json::from_str::<Record>(&long).unwrap_err();
        assert!(e.to_string().contains("limit of 65536 bytes"), "{e}");
    }
}
