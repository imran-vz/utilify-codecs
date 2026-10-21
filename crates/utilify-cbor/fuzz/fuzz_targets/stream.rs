//! Readers (sync, in small pieces) and the tokio-util codec (at a split
//! point) agree with slice decoding of the sequence.
#![no_main]

use std::io::Read;

use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use tokio_util::codec::{Decoder, Encoder};
use utilify_cbor::codec::{CborCodec, RawCodec};
use utilify_cbor::io::SequenceReader;
use utilify_cbor::{DecodeOptions, ErrorKind, Value};

struct Trickle<'a>(&'a [u8], usize);

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.1.min(buf.len()).min(self.0.len());
        buf[..k].copy_from_slice(&self.0[..k]);
        self.0 = &self.0[k..];
        Ok(k)
    }
}

fn same(a: &Result<Vec<Value>, utilify_cbor::Error>, b: &Result<Vec<Value>, utilify_cbor::Error>) {
    match (a, b) {
        (Ok(x), Ok(y)) => assert_eq!(x, y),
        (Err(x), Err(y)) if x == y => {}
        // A stream fails as soon as a head shows the item cannot fit the
        // size limit; slice decoding of the same bytes fails too, at or
        // after that point (it has the following bytes to look at).
        (Err(x), Err(y))
            if matches!(y.kind(), ErrorKind::ItemTooLarge { .. }) && x.offset() >= y.offset() => {}
        _ => panic!("{a:?} vs {b:?}"),
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&ctl, data)) = input.split_first() else {
        return;
    };
    let opts = if ctl & 1 == 0 {
        DecodeOptions::STRICT
    } else {
        DecodeOptions::LENIENT
    }
    .max_item_size(4096);
    let want = opts.decode_sequence(data);

    let mut r = SequenceReader::with_options(Trickle(data, 1 + (ctl as usize >> 4)), opts.clone());
    let mut got = Vec::new();
    let res = loop {
        match r.read_value() {
            Ok(Some(v)) => got.push(v),
            Ok(None) => break Ok(got),
            Err(e) => break Err(e),
        }
    };
    same(&want, &res);

    // The async reader (cooperative decoding), polled to completion.
    {
        use std::task::{Context, Poll, Waker};
        let mut r = utilify_cbor::tokio::SequenceReader::with_options(data, opts.clone());
        let mut cx = Context::from_waker(Waker::noop());
        let mut got = Vec::new();
        let res = loop {
            let p = {
                let mut f = Box::pin(r.read_value());
                // Drop the future after one poll every other time
                // (cancel safety).
                loop {
                    match f.as_mut().poll(&mut cx) {
                        Poll::Ready(v) => break Some(v),
                        Poll::Pending if ctl & 2 == 0 => break None,
                        Poll::Pending => {}
                    }
                }
            };
            match p {
                None => continue,
                Some(Ok(Some(v))) => got.push(v),
                Some(Ok(None)) => break Ok(got),
                Some(Err(e)) => break Err(e),
            }
        };
        same(&want, &res);
    }

    let split = (ctl as usize * 7) % (data.len() + 1);

    // The frame-only codec: frames decode to the sequence's items, and its
    // encoder accepts each frame; a valid sequence always frames.
    {
        let mut raw = RawCodec::with_options(opts.clone());
        let mut buf = BytesMut::new();
        let mut frames = Vec::new();
        let mut res = Ok(());
        'raw: for piece in [&data[..split], &data[split..]] {
            buf.extend_from_slice(piece);
            loop {
                match raw.decode(&mut buf) {
                    Ok(Some(f)) => frames.push(f),
                    Ok(None) => break,
                    Err(e) => {
                        res = Err(e);
                        break 'raw;
                    }
                }
            }
        }
        let res = res.and_then(|()| {
            loop {
                match raw.decode_eof(&mut buf)? {
                    Some(f) => frames.push(f),
                    None => break Ok(()),
                }
            }
        });
        if let Ok(items) = &want {
            assert!(res.is_ok(), "{res:?}");
            assert_eq!(frames.len(), items.len());
            for (f, v) in frames.iter().zip(items) {
                assert_eq!(&opts.decode(f).unwrap(), v);
                let mut out = BytesMut::new();
                raw.encode(&f[..], &mut out).unwrap();
                assert_eq!(&out[..], &f[..]);
            }
        }
    }

    // What the value codec encodes, it decodes (its frame checks match).
    if let Ok(items) = &want {
        let enc = utilify_cbor::EncodeOptions::PREFERRED.self_described(ctl & 4 != 0);
        let mut c = CborCodec::with_options(opts.clone(), enc).max_frame_size(64 + data.len());
        for v in items {
            let mut out = BytesMut::new();
            if c.encode(v, &mut out).is_ok() {
                let got = c.decode(&mut out).unwrap().unwrap();
                assert!(out.is_empty());
                let _ = got;
            }
        }
    }

    let mut codec = CborCodec::with_options(opts, utilify_cbor::EncodeOptions::PREFERRED);
    let mut buf = BytesMut::new();
    let mut got = Vec::new();
    let mut res = Ok(());
    'outer: for piece in [&data[..split], &data[split..]] {
        buf.extend_from_slice(piece);
        loop {
            match codec.decode(&mut buf) {
                Ok(Some(v)) => got.push(v),
                Ok(None) => break,
                Err(e) => {
                    res = Err(e);
                    break 'outer;
                }
            }
        }
    }
    let res = res.and_then(|()| {
        loop {
            match codec.decode_eof(&mut buf)? {
                Some(v) => got.push(v),
                None => break Ok(()),
            }
        }
    });
    same(&want, &res.map(|()| got));
});
