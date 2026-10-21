//! Property tests: round trips, "never panics", and agreement between
//! every entry point (slices, `_into`, `_to_slice`, lengths, streams).

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::Ipv6Addr;

use proptest::prelude::*;
use utilify_base85::{Alphabet, DecoderReader, Delimiters, EncoderWriter, Error, Options, rfc1924};

const PRESETS: [Options; 7] = [
    Options::ASCII85_BARE,
    Options::ASCII85,
    Options::ADOBE,
    Options::BTOA,
    Options::Z85,
    Options::Z85_PADDED,
    Options::RFC1924,
];

fn shuffled_alphabet() -> impl Strategy<Value = Alphabet> {
    Just((0x21u8..0x7F).collect::<Vec<u8>>())
        .prop_shuffle()
        .prop_map(|v| Alphabet::new(&v[..85]).unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn round_trip_presets(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        for opts in PRESETS {
            match opts.encode(&data) {
                Ok(s) => prop_assert_eq!(opts.decode(s.as_bytes()).unwrap(), data.clone()),
                Err(_) => prop_assert!(opts == Options::Z85 && data.len() % 4 != 0),
            }
        }
    }

    #[test]
    fn round_trip_zero_heavy(data in proptest::collection::vec(prop_oneof![Just(0u8), Just(b' '), any::<u8>()], 0..64)) {
        for opts in [Options::ASCII85_BARE, Options::BTOA, Options::ADOBE] {
            let s = opts.encode(&data).unwrap();
            prop_assert_eq!(opts.decode(s.as_bytes()).unwrap(), data.clone());
        }
    }

    #[test]
    fn round_trip_custom(alphabet in shuffled_alphabet(), data in proptest::collection::vec(any::<u8>(), 0..100)) {
        let opts = Options::Z85_PADDED.alphabet(alphabet);
        let s = opts.encode(&data).unwrap();
        prop_assert_eq!(opts.decode(s.as_bytes()).unwrap(), data);
    }

    #[test]
    fn rfc1924_round_trip(v: u128) {
        let addr = Ipv6Addr::from(v);
        let s = rfc1924::encode(addr);
        prop_assert_eq!(s.len(), 20);
        prop_assert_eq!(rfc1924::decode(s.as_bytes()).unwrap(), addr);
    }

    #[test]
    fn decoders_never_panic(input in proptest::collection::vec(any::<u8>(), 0..200)) {
        for opts in PRESETS {
            let _ = opts.decode(&input);
            let _ = opts.skip_invalid(true).decode(&input);
            let _ = opts.ignore_whitespace(false).decode(&input);
        }
        let _ = rfc1924::decode(&input);
        let _ = Options::ADOBE.line_width(5).decode(&input);
        let _ = Options::ASCII85_BARE.delimiters(Delimiters::Required).ignore_whitespace(false).decode(&input);
    }

    #[test]
    fn ascii85_text_never_panics(input in "[!-~ \n<>]{0,80}") {
        for opts in [Options::ASCII85_BARE, Options::BTOA, Options::ADOBE] {
            let _ = opts.decode(input.as_bytes());
        }
        for opts in [Options::ASCII85_BARE.skip_invalid(true), Options::ASCII85_BARE.delimiters(Delimiters::None)] {
            let _ = opts.decode(input.as_bytes());
        }
    }

    /// Strict decoding is a refinement: when it accepts, the lenient
    /// skip-invalid mode gives the same bytes.
    #[test]
    fn skip_invalid_agrees(input in "[!-u z\n]{0,60}") {
        if let Ok(strict) = Options::ASCII85_BARE.decode(input.as_bytes()) {
            prop_assert_eq!(Options::ASCII85_BARE.skip_invalid(true).decode(input.as_bytes()).unwrap(), strict);
        }
    }

    /// Every decoding entry point gives the same result, Ok or Err.
    #[test]
    fn decoders_agree(
        input in prop_oneof![
            proptest::collection::vec(any::<u8>(), 0..120),
            "[!-u z~<>\n ]{0,80}".prop_map(String::into_bytes),
        ],
        preset in 0usize..7,
        chunk in 1usize..9,
        buf in 1usize..9,
    ) {
        let opts = PRESETS[preset];
        let slice = opts.decode(&input);
        prop_assert_eq!(opts.decoded_len(&input), slice.as_ref().map(Vec::len).map_err(|e| *e));
        let mut out = vec![0u8; opts.max_decoded_len(input.len())];
        match opts.decode_to_slice(&input, &mut out) {
            Ok(n) => prop_assert_eq!(Ok(out[..n].to_vec()), slice.clone()),
            Err(e) => prop_assert_eq!(Err(e), slice.clone()),
        }
        let mut r = DecoderReader::new(Chunks { data: &input, chunk }, opts).unwrap();
        let mut got = Vec::new();
        let mut b = vec![0u8; buf];
        let streamed = loop {
            match r.read(&mut b) {
                Ok(0) => break Ok(got),
                Ok(n) => got.extend_from_slice(&b[..n]),
                Err(e) => break Err(Error::try_from(e).unwrap()),
            }
        };
        prop_assert_eq!(streamed, slice);
    }

    /// Every encoding entry point gives the same text, and the length
    /// functions are exact / upper bounds.
    #[test]
    fn encoders_agree(
        data in proptest::collection::vec(prop_oneof![Just(0u8), Just(b' '), any::<u8>()], 0..100),
        preset in 0usize..7,
        width in 0usize..12,
        chunk in 1usize..9,
    ) {
        let mut opts = PRESETS[preset];
        if opts.get_ignore_whitespace() {
            opts = opts.line_width(width);
        }
        let Ok(text) = opts.encode(&data) else {
            prop_assert!(opts == Options::Z85 && data.len() % 4 != 0);
            return Ok(());
        };
        prop_assert_eq!(opts.encoded_len(&data).unwrap(), text.len());
        prop_assert!(opts.max_encoded_len(data.len()).unwrap() >= text.len());
        prop_assert_eq!(opts.display(&data).unwrap().to_string(), text.clone());
        let mut buf = vec![0u8; text.len()];
        prop_assert_eq!(opts.encode_to_slice(&data, &mut buf).unwrap(), text.len());
        prop_assert_eq!(&buf, text.as_bytes());
        let mut w = EncoderWriter::new(Vec::new(), opts).unwrap();
        for c in data.chunks(chunk) {
            w.write_all(c).unwrap();
        }
        prop_assert_eq!(w.finish().unwrap(), text.as_bytes());
        prop_assert!(opts.max_decoded_len(text.len()) >= data.len());
        prop_assert_eq!(opts.decode(&text).unwrap(), data);
    }
}

struct Chunks<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Chunks<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunk.min(out.len()).min(self.data.len());
        out[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}
