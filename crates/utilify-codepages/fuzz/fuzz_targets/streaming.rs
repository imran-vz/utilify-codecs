//! Chunked conversion equals one-shot conversion, for every page and error
//! policy, through `Decoder` / `Encoder` and the std adapters: same output,
//! same error at the same position.
#![no_main]

use std::io::{Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_codepages::{
    BomHandling, CodePage, DecodeReader, EncodeWriter, Error, OnError, Options,
};

fn options(sel: u8) -> Options {
    let on_error = [
        OnError::Fail,
        OnError::Replace,
        OnError::ReplaceWith('\n'),
        OnError::CharRef,
    ][usize::from(sel & 3)];
    let bom = [
        BomHandling::Keep,
        BomHandling::Remove,
        BomHandling::Sniff,
        BomHandling::Keep,
    ][usize::from((sel >> 2) & 3)];
    Options::new().with_on_error(on_error).with_bom(bom)
}

/// Chunk lengths from the fuzzer's bytes (1-16).
fn chunks<'a>(data: &'a [u8], sizes: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut rest = data;
    let mut k = 0;
    while !rest.is_empty() {
        let n = usize::from(sizes.get(k % sizes.len().max(1)).copied().unwrap_or(7) % 16) + 1;
        let n = n.min(rest.len());
        out.push(&rest[..n]);
        rest = &rest[n..];
        k += 1;
    }
    out
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }
    let pages: Vec<CodePage> = CodePage::all().collect();
    let cp = pages[usize::from(data[0]) % pages.len()];
    let opts = options(data[1]);
    let (sizes, bytes) = data[2..].split_at(data.len().min(10) - 2);

    // Decoding.
    let want: Result<String, Error> = cp.decode(bytes, &opts).map(|c| c.into_owned());
    let mut d = cp.decoder(opts);
    let mut got = String::new();
    let mut r = Ok(());
    for c in chunks(bytes, sizes) {
        r = d.decode_to_string(c, &mut got, false);
        if r.is_err() {
            break;
        }
    }
    if r.is_ok() {
        r = d.decode_to_string(&[], &mut got, true);
    }
    match (&want, r) {
        (Ok(w), Ok(())) => assert_eq!(w, &got, "{cp} {opts:?}"),
        (Err(w), Err(e)) => assert_eq!(w, &e, "{cp} {opts:?}"),
        (w, e) => panic!("{cp} {opts:?}: one-shot {w:?}, chunked {e:?}"),
    }
    let mut reader = DecodeReader::with_capacity(16, bytes, cp.decoder(opts));
    let mut via_reader = String::new();
    match (reader.read_to_string(&mut via_reader), &want) {
        (Ok(_), Ok(w)) => assert_eq!(w, &via_reader),
        (Err(e), Err(w)) => {
            assert_eq!(e.get_ref().and_then(|i| i.downcast_ref::<Error>()), Some(w));
        }
        (a, b) => panic!("{cp} {opts:?}: reader {a:?}, one-shot {b:?}"),
    }
    // A capacity above the conversion step, read through small buffers: the
    // read input is converted in several steps per buffer.
    let mut reader = DecodeReader::with_capacity(64, bytes, cp.decoder(opts));
    let mut via_small = Vec::new();
    let mut k = 0;
    let small = loop {
        let n = usize::from(sizes.get(k % sizes.len().max(1)).copied().unwrap_or(7) % 16) + 1;
        k += 1;
        let mut buf = [0; 16];
        match reader.read(&mut buf[..n]) {
            Ok(0) => break Ok(()),
            Ok(got) => via_small.extend_from_slice(&buf[..got]),
            Err(e) => break Err(e),
        }
    };
    match (small, &want) {
        (Ok(()), Ok(w)) => assert_eq!(w.as_bytes(), &via_small[..]),
        (Err(e), Err(w)) => {
            assert_eq!(e.get_ref().and_then(|i| i.downcast_ref::<Error>()), Some(w));
        }
        (a, b) => panic!("{cp} {opts:?}: small reads {a:?}, one-shot {b:?}"),
    }

    // Encoding: the bytes as text (lossy), split at arbitrary byte offsets
    // (the writer) and at character boundaries (the encoder).
    let text = String::from_utf8_lossy(bytes);
    let want = cp.encode(&text, &opts).map(|c| c.into_owned());
    let mut e = cp.encoder(opts);
    let mut got = Vec::new();
    let mut r = Ok(());
    let mut start = 0;
    for c in chunks(text.as_bytes(), sizes) {
        let mut end = (start + c.len()).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        if end <= start {
            continue;
        }
        r = e.encode_to_vec(&text[start..end], &mut got, false);
        start = end;
        if r.is_err() {
            break;
        }
    }
    if r.is_ok() {
        r = e.encode_to_vec(&text[start..], &mut got, true);
    }
    match (&want, r) {
        (Ok(w), Ok(())) => assert_eq!(w, &got, "{cp} {opts:?}"),
        (Err(w), Err(e)) => assert_eq!(w, &e, "{cp} {opts:?}"),
        (w, e) => panic!("{cp} {opts:?}: one-shot {w:?}, chunked {e:?}"),
    }
    // Flushing after every chunk: the stream still decodes to the same text
    // as the one-shot encoding does (flush only moves output earlier).
    if let Ok(one_shot) = &want {
        let mut e = cp.encoder(opts);
        let mut flushed = Vec::new();
        let mut start = 0;
        for c in chunks(text.as_bytes(), sizes) {
            let mut end = (start + c.len()).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            if end <= start {
                continue;
            }
            e.encode_to_vec(&text[start..end], &mut flushed, false)
                .unwrap();
            e.flush(&mut flushed).unwrap();
            start = end;
        }
        e.encode_to_vec(&text[start..], &mut flushed, true).unwrap();
        let strict = Options::STRICT;
        assert_eq!(
            cp.decode(&flushed, &strict).ok(),
            cp.decode(one_shot, &strict).ok(),
            "{cp} {opts:?} flushed {flushed:02X?}"
        );
    }
    let mut w = EncodeWriter::with_capacity(16, Vec::new(), cp.encoder(opts));
    let mut ok = true;
    for c in chunks(text.as_bytes(), sizes) {
        if w.write_all(c).is_err() {
            ok = false;
            break;
        }
    }
    let via_writer = if ok { w.finish().ok() } else { None };
    match &want {
        Ok(bytes) => assert_eq!(via_writer.as_ref(), Some(bytes), "{cp} {opts:?}"),
        Err(_) => assert!(via_writer.is_none(), "{cp} {opts:?}"),
    }
});
