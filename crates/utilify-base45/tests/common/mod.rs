//! Helpers: run every decoder and encoder entry point and check they agree.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::io::{self, Read, Write};

use utilify_base45::{
    DecoderReader, EncoderWriter, Error, ErrorKind, Options, decoded_len_estimate,
};

/// A reader that returns at most `chunk` bytes per call.
pub struct Chunked<'a> {
    pub data: &'a [u8],
    pub chunk: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.data.len().min(self.chunk).min(buf.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// A writer that accepts at most `chunk` bytes per call.
pub struct ChunkedWriter {
    pub out: Vec<u8>,
    pub chunk: usize,
}

impl Write for ChunkedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(self.chunk);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Decodes through a `DecoderReader` reading `chunk` bytes at a time.
pub fn stream_decode(input: &[u8], opts: &Options, chunk: usize) -> Result<Vec<u8>, Error> {
    let mut r = DecoderReader::with_options(
        Chunked {
            data: input,
            chunk: chunk.max(1),
        },
        *opts,
    );
    let mut out = Vec::new();
    match r.read_to_end(&mut out) {
        Ok(_) => Ok(out),
        Err(e) => Err(*e
            .get_ref()
            .and_then(|e| e.downcast_ref::<Error>())
            .expect("a decoding error")),
    }
}

/// Encodes through an `EncoderWriter`, writing `chunk` bytes at a time.
pub fn stream_encode(input: &[u8], opts: &Options, chunk: usize) -> Vec<u8> {
    let mut w = EncoderWriter::with_options(
        ChunkedWriter {
            out: Vec::new(),
            chunk: 7,
        },
        *opts,
    );
    for piece in input.chunks(chunk.max(1)) {
        w.write_all(piece).unwrap();
    }
    w.finish().unwrap().out
}

/// Decodes with every entry point and checks they agree.
pub fn decode_all(input: &[u8], opts: &Options) -> Result<Vec<u8>, Error> {
    let vec = opts.decode(input);
    // `decode_into` appends and restores on error.
    let mut appended = b"prefix".to_vec();
    match opts.decode_into(input, &mut appended) {
        Ok(n) => {
            assert_eq!(appended[..6], *b"prefix");
            assert_eq!(n, appended.len() - 6);
            assert_eq!(Ok(&appended[6..]), vec.as_deref());
        }
        Err(e) => {
            assert_eq!(appended, b"prefix");
            assert_eq!(Err(e), vec);
        }
    }
    // Slice with exactly the estimate.
    let mut buf = vec![0u8; decoded_len_estimate(input.len())];
    let slice = opts
        .decode_to_slice(input, &mut buf)
        .map(|n| buf[..n].to_vec());
    assert_eq!(slice, vec, "slice vs vec for {input:?}");
    // Streams with several chunkings.
    for chunk in [1, 2, 3, 5, 768, 1000] {
        assert_eq!(
            stream_decode(input, opts, chunk),
            vec,
            "stream({chunk}) vs vec for {input:?}"
        );
    }
    if let Ok(v) = &vec {
        // Too small an output slice.
        if !v.is_empty() {
            let mut small = vec![0u8; v.len() - 1];
            let e = opts.decode_to_slice(input, &mut small).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::OutputTooSmall);
        }
    }
    vec
}

/// Encodes with every entry point and checks they agree.
pub fn encode_all(input: &[u8], opts: &Options) -> String {
    let s = opts.encode(input);
    let mut appended = String::from("x");
    opts.encode_into(input, &mut appended);
    assert_eq!(appended[1..], s);
    assert_eq!(Some(s.len()), opts.encoded_byte_len(input));
    let mut buf = vec![0u8; s.len()];
    assert_eq!(opts.encode_to_slice(input, &mut buf), Ok(s.len()));
    assert_eq!(buf, s.as_bytes());
    if !s.is_empty() {
        let mut small = vec![0u8; s.len() - 1];
        let e = opts.encode_to_slice(input, &mut small).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::OutputTooSmall);
    }
    let mut f = String::new();
    opts.encode_to_fmt(input, &mut f).unwrap();
    assert_eq!(f, s);
    assert_eq!(opts.display(input).to_string(), s);
    for chunk in [1, 2, 3, 1000] {
        assert_eq!(stream_encode(input, opts, chunk), s.as_bytes());
    }
    s
}

/// `(kind, position)` of an error result.
pub fn ek<T: std::fmt::Debug>(r: Result<T, Error>) -> (ErrorKind, usize) {
    let e = r.unwrap_err();
    (e.kind(), e.position())
}
