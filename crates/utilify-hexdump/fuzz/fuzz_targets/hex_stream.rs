#![no_main]
//! `hex::EncoderWriter` matches `hex::encode`, and `hex::DecoderReader`
//! over short reads matches `hex::decode` on arbitrary text, errors
//! included.
use std::io::{self, BufReader, Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_hexdump::Error;
use utilify_hexdump::hex::{self, DecoderReader, Delimiter, EncodeOptions, EncoderWriter};

struct Short<'a> {
    data: &'a [u8],
    step: usize,
}

impl Read for Short<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.step.min(buf.len()).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

fn stream_decode(text: &[u8], d: Option<Delimiter>, step: usize) -> Result<Vec<u8>, Error> {
    let src = Short { data: text, step };
    let mut r = DecoderReader::new(BufReader::with_capacity(1 + step / 2, src), d);
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(Error::from)?;
    Ok(out)
}

fuzz_target!(|data: &[u8]| {
    let Some((&[sel, step], rest)) = data.split_first_chunk::<2>() else {
        return;
    };
    let step = 1 + step as usize;
    let d = Delimiter::ALL.get(sel as usize % 12).copied();

    // Decoding arbitrary text.
    let text = String::from_utf8_lossy(rest);
    assert_eq!(
        stream_decode(text.as_bytes(), d, step),
        hex::decode(&text, d)
    );

    // Encoding arbitrary bytes, written in pieces.
    let opts = EncodeOptions::new(d.unwrap_or(Delimiter::Bare))
        .bytes_per_line((sel >> 4) as usize)
        .uppercase(sel & 8 != 0);
    let mut w = EncoderWriter::new(Vec::new(), opts);
    for piece in rest.chunks(step) {
        w.write_all(piece).unwrap();
    }
    let encoded = w.finish().unwrap();
    assert_eq!(encoded, hex::encode(rest, &opts).as_bytes());
    assert_eq!(stream_decode(&encoded, d, step).as_deref(), Ok(rest));
});
