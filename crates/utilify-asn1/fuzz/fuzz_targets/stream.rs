#![no_main]
//! The streaming reader (reading a few bytes at a time, small buffers) and
//! the slice reader accept the same inputs and produce the same events; the
//! codec frames what the slice reader accepts.
use std::io::Read;

use libfuzzer_sys::fuzz_target;
use utilify_asn1::{DecodeOptions, Event, Reader, Rules, StreamReader, read_element};

struct Pieces<'a>(&'a [u8], usize);

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.1.min(buf.len()).min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[derive(Debug, PartialEq)]
enum Ev {
    Start(u64),
    End(u64),
    Prim(u64, Vec<u8>),
}

fuzz_target!(|input: &[u8]| {
    let Some((&sel, data)) = input.split_first() else {
        return;
    };
    let rules = [Rules::Ber, Rules::Cer, Rules::Der][usize::from(sel % 3)];
    let piece = usize::from(sel >> 2 & 7) + 1;
    let buffered = [4096usize, 3, 17, 64][usize::from(sel >> 5 & 3)];
    let opts = DecodeOptions::with_rules(rules).max_depth(30);

    let mut slice = Vec::new();
    let mut r = Reader::new(data, &opts);
    let slice_ok = loop {
        match r.next() {
            Ok(None) => break true,
            Ok(Some(Event::Start(h))) => slice.push(Ev::Start(h.offset)),
            Ok(Some(Event::End(h))) => slice.push(Ev::End(h.offset)),
            Ok(Some(Event::Primitive(h, c))) => slice.push(Ev::Prim(h.offset, c.to_vec())),
            Ok(Some(_)) => unreachable!(),
            Err(_) => break false,
        }
    };

    let sopts = opts.max_buffered_len(buffered);
    let mut s = StreamReader::new(Pieces(data, piece), &sopts);
    let mut stream = Vec::new();
    let mut acc: Option<(u64, Vec<u8>)> = None;
    let stream_res = loop {
        match s.next() {
            Ok(None) => break Ok(()),
            Ok(Some(Event::Start(h))) => stream.push(Ev::Start(h.offset)),
            Ok(Some(Event::End(h))) => stream.push(Ev::End(h.offset)),
            Ok(Some(Event::Primitive(h, c))) => stream.push(Ev::Prim(h.offset, c.to_vec())),
            Ok(Some(Event::PrimitiveStart(h))) => acc = Some((h.offset, Vec::new())),
            Ok(Some(Event::Chunk(c))) => acc.as_mut().expect("chunk").1.extend_from_slice(c),
            Ok(Some(Event::PrimitiveEnd(_))) => {
                let (o, c) = acc.take().expect("end");
                stream.push(Ev::Prim(o, c));
            }
            Ok(Some(_)) => unreachable!(),
            Err(e) => break Err(e.kind()),
        }
    };
    match stream_res {
        Ok(()) => {
            assert!(slice_ok, "stream accepted, slice rejected");
            assert_eq!(stream, slice);
        }
        Err(utilify_asn1::ErrorKind::LengthLimit) => {}
        Err(_) => assert!(!slice_ok, "slice accepted, stream rejected"),
    }

    // Whole-element reads agree with the slice reader on the first element.
    let mut rd = Pieces(data, piece);
    if let Ok(Some(first)) = read_element(&mut rd, &opts) {
        let mut r = Reader::new(data, &opts);
        assert_eq!(r.read_raw().ok().flatten(), Some(&first[..]));
    }
});
