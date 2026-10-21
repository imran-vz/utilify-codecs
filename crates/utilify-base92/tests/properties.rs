//! Property tests: round trips, canonical strict decoding, and no panics.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use proptest::prelude::*;
use std::io::{Read, Write};

use utilify_base92::{
    ALPHABET, Base92Display, DecoderReader, EncoderWriter, Error, ErrorKind, Options, decode,
    decode_into, decode_to_slice, decode_with, encode, encode_into, encode_to_slice, encode_with,
    encoded_len, max_decoded_len,
};

fn alphabet_string() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(proptest::sample::select(ALPHABET.as_slice()), 0..80)
}

/// Alphabet strings, with `~` mixed in, and often exactly `"~"` or `""`.
fn marker_string() -> impl Strategy<Value = Vec<u8>> {
    let mut chars = ALPHABET.to_vec();
    chars.push(b'~');
    prop_oneof![
        1 => Just(Vec::new()),
        1 => Just(b"~".to_vec()),
        8 => proptest::collection::vec(proptest::sample::select(chars), 0..80),
    ]
}

fn lenient() -> Options {
    Options::SPEC.strict(false)
}

fn all_options() -> [Options; 8] {
    let mut out = [Options::SPEC; 8];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = Options::SPEC
            .empty_marker(i & 1 == 0)
            .strict(i & 2 == 0)
            .ignore_whitespace(i & 4 != 0);
    }
    out
}

/// Bytes the streaming reader yields, and its error.
fn read_all(input: &[u8], chunks: &[usize], opts: Options) -> (Vec<u8>, Option<Error>) {
    let mut r = DecoderReader::with_options(Chunked::new(input, chunks), opts);
    let mut out = Vec::new();
    let mut buf = [0u8; 7];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return (out, None),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => {
                let inner = e.get_ref().and_then(|i| i.downcast_ref::<Error>()).copied();
                // Sticky: the same error again.
                let again = r.read(&mut buf).unwrap_err();
                assert_eq!(
                    again
                        .get_ref()
                        .and_then(|i| i.downcast_ref::<Error>())
                        .copied(),
                    inner
                );
                return (out, inner);
            }
        }
    }
}

/// A reader that hands out its data in the given chunk sizes (cycled).
struct Chunked<'a> {
    data: &'a [u8],
    chunks: &'a [usize],
    i: usize,
}

impl<'a> Chunked<'a> {
    fn new(data: &'a [u8], chunks: &'a [usize]) -> Self {
        Self { data, chunks, i: 0 }
    }
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let size = self
            .chunks
            .get(self.i % self.chunks.len().max(1))
            .copied()
            .unwrap_or(4096);
        self.i += 1;
        let n = size.max(1).min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn round_trip_spec(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        let s = encode(&data);
        prop_assert_eq!(s.len(), encoded_len(data.len(), Options::SPEC).unwrap());
        prop_assert_eq!(decode(&s).unwrap(), data);
    }

    #[test]
    fn round_trip_all_options(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        for opts in all_options() {
            let s = encode_with(&data, opts);
            prop_assert_eq!(s.len(), encoded_len(data.len(), opts).unwrap());
            prop_assert_eq!(decode_with(&s, opts).unwrap(), data.as_slice());
        }
    }

    /// README: every non-empty byte string has exactly one accepted
    /// encoding; the empty byte string has two (`"~"` and `""`). Checked
    /// with the plain `encode`, on strings that may contain `~`.
    #[test]
    fn strict_accepts_only_canonical(s in marker_string()) {
        if let Ok(bytes) = decode(&s) {
            if bytes.is_empty() {
                prop_assert!(s.is_empty() || s == b"~", "{:?} decoded to empty", s);
            } else {
                let again = encode(&bytes);
                prop_assert_eq!(again.as_bytes(), s.as_slice());
            }
            // Lenient decoding agrees wherever strict decoding succeeds.
            prop_assert_eq!(decode_with(&s, lenient()).unwrap(), bytes);
        }
    }

    /// Lenient decoding fails on an alphabet string only for an
    /// out-of-range group, and otherwise yields every whole byte the groups
    /// carry (13 bits per pair, 6 for a final single character).
    #[test]
    fn lenient_decodes_alphabet_strings(s in alphabet_string()) {
        match decode_with(&s, lenient()) {
            Ok(bytes) => {
                let bits = 13 * (s.len() / 2) + 6 * (s.len() % 2);
                prop_assert_eq!(bytes.len(), bits / 8);
            }
            Err(e) => prop_assert!(matches!(e.kind(), ErrorKind::GroupOutOfRange { .. }), "{:?}", e),
        }
    }

    /// Lenient decoding ignores padding bits: setting the lowest bit of the
    /// final group of a canonical encoding (always a padding bit when there
    /// is padding) gives the same bytes, where strict decoding errors.
    #[test]
    fn lenient_ignores_padding(data in proptest::collection::vec(any::<u8>(), 1..60)) {
        let mut s = encode(&data).into_bytes();
        let total_bits = 13 * (s.len() / 2) + 6 * (s.len() % 2);
        prop_assume!(total_bits > data.len() * 8);
        let val = |c: u8| ALPHABET.iter().position(|&a| a == c).unwrap();
        let n = s.len();
        if n % 2 == 1 {
            s[n - 1] = ALPHABET[val(s[n - 1]) | 1];
        } else {
            let v = (val(s[n - 2]) * 91 + val(s[n - 1])) | 1;
            s[n - 2] = ALPHABET[v / 91];
            s[n - 1] = ALPHABET[v % 91];
        }
        prop_assume!(s != encode(&data).into_bytes());
        prop_assert_eq!(decode_with(&s, lenient()).unwrap(), data.as_slice());
        let strict = decode(&s);
        prop_assert!(matches!(strict.as_ref().map_err(|e| e.kind()), Err(ErrorKind::NonZeroPadding)), "{:?}", strict);
    }

    #[test]
    fn never_panics(input in proptest::collection::vec(any::<u8>(), 0..200)) {
        for opts in all_options() {
            let _ = decode_with(&input, opts);
        }
    }

    /// Every encoding entry point gives the same text, whatever the
    /// chunking of a streaming writer.
    #[test]
    fn encoders_agree(
        data in proptest::collection::vec(any::<u8>(), 0..3000),
        chunks in proptest::collection::vec(1usize..1500, 1..8),
    ) {
        for opts in all_options() {
            let want = encode_with(&data, opts);
            let mut s = String::from("#");
            encode_into(&data, &mut s, opts);
            prop_assert_eq!(&s[1..], want.as_str());
            let mut buf = vec![0u8; want.len()];
            prop_assert_eq!(encode_to_slice(&data, &mut buf, opts), Ok(want.len()));
            prop_assert_eq!(buf.as_slice(), want.as_bytes());
            prop_assert_eq!(Base92Display::with_options(&data, opts).to_string(), want.clone());

            let mut w = EncoderWriter::with_options(Vec::new(), opts);
            let mut rest = data.as_slice();
            let mut i = 0;
            while !rest.is_empty() {
                let n = chunks[i % chunks.len()].min(rest.len());
                let wrote = w.write(&rest[..n]).unwrap();
                prop_assert!(wrote > 0 && wrote <= n);
                rest = &rest[wrote..];
                i += 1;
            }
            prop_assert_eq!(w.finish().unwrap(), want.into_bytes());
        }
    }

    /// Every decoding entry point gives the same bytes, or the same error,
    /// on arbitrary input under every option combination. The streaming
    /// reader yields the bytes decoded before an error, a prefix of what
    /// lenient decoding of the valid part would give.
    #[test]
    fn decoders_agree(
        input in prop_oneof![
            marker_string(),
            proptest::collection::vec(any::<u8>(), 0..200),
            proptest::collection::vec(any::<u8>(), 0..200).prop_map(|d| encode(&d).into_bytes()),
            proptest::collection::vec(any::<u8>(), 0..2000).prop_map(|d| {
                let mut s = encode(&d).into_bytes();
                for i in (0..s.len()).step_by(61) { s.insert(i, b'\n'); }
                s
            }),
        ],
        chunks in proptest::collection::vec(1usize..1300, 1..8),
    ) {
        for opts in all_options() {
            let want = decode_with(&input, opts);
            let mut v = b"##".to_vec();
            let into = decode_into(&input, &mut v, opts);
            match &want {
                Ok(bytes) => {
                    prop_assert_eq!(into, Ok(bytes.len()));
                    prop_assert_eq!(&v[2..], bytes.as_slice());
                    prop_assert!(bytes.len() <= max_decoded_len(input.len()));
                    let mut buf = vec![0u8; max_decoded_len(input.len())];
                    prop_assert_eq!(decode_to_slice(&input, &mut buf, opts), Ok(bytes.len()));
                    prop_assert_eq!(&buf[..bytes.len()], bytes.as_slice());
                }
                Err(e) => {
                    prop_assert_eq!(into, Err(*e));
                    prop_assert_eq!(v.as_slice(), b"##".as_slice());
                    let mut buf = vec![0u8; input.len()];
                    prop_assert_eq!(decode_to_slice(&input, &mut buf, opts), Err(*e));
                }
            }
            let (got, err) = read_all(&input, &chunks, opts);
            match &want {
                Ok(bytes) => {
                    prop_assert_eq!(err, None);
                    prop_assert_eq!(&got, bytes);
                }
                Err(e) => {
                    prop_assert_eq!(err, Some(*e));
                    // The yielded prefix is what the input before the error
                    // decodes to, so it is the same for every chunking.
                    let (again, _) = read_all(&input, &[input.len().max(1)], opts);
                    prop_assert_eq!(got, again);
                }
            }
        }
    }
}
