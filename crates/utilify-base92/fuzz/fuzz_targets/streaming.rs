#![no_main]
//! The std and async adapters agree with the slice API, bytes and errors,
//! under fuzzed chunking: the first byte picks the options, the next two
//! the read/write chunk sizes.

use std::io::{Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_base92::{DecoderReader, EncoderWriter, Error, Options, decode_with, encode_with};

struct Chunked<'a> {
    data: &'a [u8],
    size: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn read_stream(
    input: &[u8],
    size: usize,
    out_size: usize,
    opts: Options,
) -> (Vec<u8>, Option<Error>) {
    let mut r = DecoderReader::with_options(Chunked { data: input, size }, opts);
    let mut out = Vec::new();
    let mut buf = vec![0u8; out_size];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return (out, None),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => {
                let inner = e.get_ref().and_then(|i| i.downcast_ref::<Error>()).copied();
                assert!(inner.is_some());
                return (out, inner);
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let (head, input) = data.split_at(data.len().min(3));
    let sel = head.first().copied().unwrap_or(0);
    let size = usize::from(head.get(1).copied().unwrap_or(0)) * 9 + 1;
    let out_size = usize::from(head.get(2).copied().unwrap_or(0)) % 64 + 1;
    let opts = Options::SPEC
        .empty_marker(sel & 1 == 0)
        .strict(sel & 2 == 0)
        .ignore_whitespace(sel & 4 != 0);

    // Decoding: the reader yields what decode_with returns, or the bytes
    // before the error and then the same error, whatever the chunking.
    let want = decode_with(input, opts);
    let (got, err) = read_stream(input, size, out_size, opts);
    let (whole, whole_err) = read_stream(input, input.len().max(1), 4096, opts);
    assert_eq!((&got, err), (&whole, whole_err));
    match want {
        Ok(bytes) => {
            assert_eq!(err, None);
            assert_eq!(got, bytes);
        }
        Err(e) => assert_eq!(err, Some(e)),
    }

    // Encoding: the writer matches encode_with.
    let mut w = EncoderWriter::with_options(Vec::new(), opts);
    for chunk in input.chunks(size) {
        w.write_all(chunk).unwrap();
    }
    assert_eq!(w.finish().unwrap(), encode_with(input, opts).into_bytes());

    // Async (futures-io and tokio) adapters, polled to completion.
    tokio_test::block_on(async {
        use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
        let mut out = Vec::new();
        let r = utilify_base92::futures_io::DecoderReader::with_options(input, opts)
            .read_to_end(&mut out)
            .await;
        assert_eq!(r.is_ok(), err.is_none());
        assert_eq!(out, whole);

        let mut w =
            utilify_base92::futures_io::EncoderWriter::with_options(Cursor::new(Vec::new()), opts);
        for chunk in input.chunks(size) {
            w.write_all(chunk).await.unwrap();
        }
        w.close().await.unwrap();
        assert_eq!(
            w.into_inner().into_inner(),
            encode_with(input, opts).into_bytes()
        );

        use tokio::io::AsyncReadExt as _;
        let mut out = Vec::new();
        let r = utilify_base92::tokio::DecoderReader::with_options(input, opts)
            .read_to_end(&mut out)
            .await;
        assert_eq!(r.is_ok(), err.is_none());
        assert_eq!(out, whole);
        let mut w = utilify_base92::tokio::EncoderWriter::with_options(Vec::new(), opts);
        for chunk in input.chunks(size) {
            tokio::io::AsyncWriteExt::write_all(&mut w, chunk)
                .await
                .unwrap();
        }
        tokio::io::AsyncWriteExt::shutdown(&mut w).await.unwrap();
        assert_eq!(w.into_inner(), encode_with(input, opts).into_bytes());
    });
});
