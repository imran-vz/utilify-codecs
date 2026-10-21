//! Streaming APIs against a model built from the slice API: the incremental
//! `Encoder` equals `encode_with`; `Decoder`, `FrameDecoder`, `FrameReader`
//! and `CobsCodec` produce, frame by frame, what `decode_with` gives on each
//! `0x00`-separated segment, under every option combination and any input
//! chunking, valid or not.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Read};

use proptest::prelude::*;
use utilify_cobs::{
    Decoder, Encoder, ErrorKind, Event, FrameDecoder, FrameReader, FrameWriter, Options, Result,
    Variant, decode_with, decoded_len, encode_with,
};

/// One frame's outcome: the decoded bytes, or the error kind and position
/// (position `None` for `FrameTooLong`, whose offset differs by API).
type Outcome = core::result::Result<Vec<u8>, (ErrorKind, Option<usize>)>;

fn outcome(r: Result<Vec<u8>>) -> Outcome {
    r.map_err(|e| match e.kind() {
        ErrorKind::FrameTooLong { .. } => (e.kind(), None),
        k => (k, e.position()),
    })
}

fn too_long(o: &Options) -> Outcome {
    Err((
        ErrorKind::FrameTooLong {
            limit: o.get_max_frame_len(),
        },
        None,
    ))
}

/// Decoded bytes produced before the end of a frame body (what a streaming
/// decoder has emitted when the delimiter arrives).
fn before_end(body: &[u8]) -> usize {
    decoded_len(body, &Options::STANDARD.lenient(true)).unwrap()
}

/// The specified per-frame behaviour of the streaming decoders.
fn model(stream: &[u8], o: &Options) -> Vec<Outcome> {
    let max = o.get_max_frame_len();
    let mut out = Vec::new();
    let mut segments: Vec<&[u8]> = stream.split(|&b| b == 0).collect();
    let last = segments.pop().unwrap_or_default();
    for body in segments {
        if body.is_empty() && o.is_skip_empty_frames() {
            continue;
        }
        if !body.is_empty() && before_end(body) > max {
            out.push(too_long(o));
            continue;
        }
        out.push(match decode_with(body, &o.delimiter(false)) {
            Ok(v) if v.len() > max => too_long(o),
            r => outcome(r),
        });
    }
    if !last.is_empty() {
        if before_end(last) > max {
            out.push(too_long(o));
        } else if o.is_lenient() {
            out.push(match decode_with(last, &o.delimiter(false)) {
                Ok(v) if v.len() > max => too_long(o),
                r => outcome(r),
            });
        } else {
            out.push(Err((ErrorKind::MissingDelimiter, Some(last.len()))));
        }
    }
    out
}

fn by_push(stream: &[u8], o: &Options) -> Vec<Outcome> {
    let mut dec = Decoder::new(*o);
    let mut frame = Vec::new();
    let mut out = Vec::new();
    let handle = |r: Result<Event>, frame: &mut Vec<u8>, out: &mut Vec<Outcome>| match r {
        Ok(Event::Pending) => {}
        Ok(Event::Byte(b)) => frame.push(b),
        Ok(Event::FrameEnd { trailing }) => {
            frame.extend(trailing);
            out.push(Ok(core::mem::take(frame)));
        }
        Err(e) => {
            frame.clear();
            out.push(outcome(Err(e)));
        }
    };
    for &b in stream {
        handle(dec.push(b), &mut frame, &mut out);
    }
    handle(dec.finish(), &mut frame, &mut out);
    assert!(dec.is_idle());
    out
}

fn by_frame_decoder(stream: &[u8], o: &Options, chunks: &[usize]) -> Vec<Outcome> {
    let mut dec = FrameDecoder::new(vec![0u8; o.get_max_frame_len()], *o);
    let mut out = Vec::new();
    let mut rest = stream;
    let mut sizes = chunks.iter().cycle();
    while !rest.is_empty() {
        let n = (*sizes.next().unwrap()).clamp(1, rest.len());
        let mut chunk = &rest[..n];
        rest = &rest[n..];
        while !chunk.is_empty() {
            let (used, r) = dec.feed(chunk);
            assert!(used >= 1 && used <= chunk.len());
            chunk = &chunk[used..];
            if let Some(r) = r {
                out.push(outcome(r.map(<[u8]>::to_vec)));
            } else {
                assert!(chunk.is_empty());
            }
        }
    }
    match dec.finish() {
        Ok(Some(f)) => out.push(Ok(f.to_vec())),
        Ok(None) => {}
        Err(e) => out.push(outcome(Err(e))),
    }
    out
}

/// A reader that returns the input in the given chunk sizes, with an
/// `Interrupted` error before every other chunk.
struct Chunked<'a> {
    data: &'a [u8],
    sizes: Vec<usize>,
    i: usize,
    interrupt: bool,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let want = self.sizes[self.i % self.sizes.len()].max(1);
        self.i += 1;
        let n = want.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn by_reader(stream: &[u8], o: &Options, chunks: &[usize]) -> Vec<Outcome> {
    let src = Chunked {
        data: stream,
        sizes: chunks.to_vec(),
        i: 0,
        interrupt: false,
    };
    let mut reader = FrameReader::new(src, *o);
    let mut out = Vec::new();
    loop {
        match reader.read_frame() {
            Ok(Some(f)) => out.push(Ok(f.to_vec())),
            Ok(None) => break,
            Err(e) => out.push(outcome(Err(e))),
        }
    }
    // A finished reader stays finished.
    assert_eq!(reader.read_frame().unwrap(), None);
    out
}

#[cfg(feature = "tokio-util")]
fn by_codec(stream: &[u8], o: &Options, chunks: &[usize]) -> Vec<Outcome> {
    use bytes::BytesMut;
    use tokio_util::codec::Decoder as _;
    let mut codec = utilify_cobs::CobsCodec::new(*o);
    let mut buf = BytesMut::new();
    let mut out = Vec::new();
    let mut rest = stream;
    let mut sizes = chunks.iter().cycle();
    let push = |r: Result<Option<BytesMut>>, out: &mut Vec<Outcome>| match r {
        Ok(Some(f)) => {
            out.push(Ok(f.to_vec()));
            true
        }
        Ok(None) => false,
        Err(e) => {
            out.push(outcome(Err(e)));
            true
        }
    };
    while !rest.is_empty() {
        let n = (*sizes.next().unwrap()).clamp(1, rest.len());
        buf.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        while push(codec.decode(&mut buf), &mut out) {}
        // Memory bound: an unfinished frame never holds much more than the
        // limit.
        let max = o.get_max_frame_len();
        assert!(buf.len() <= max + max / 254 + 3, "{} > {max}", buf.len());
    }
    while push(codec.decode_eof(&mut buf), &mut out) {}
    out
}

fn options() -> impl Strategy<Value = Options> {
    (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        prop_oneof![Just(0usize), Just(1), 2usize..40, Just(300), Just(1 << 20)],
    )
        .prop_map(|(r, phantom, lenient, skip, max)| {
            Options::STANDARD
                .variant(if r { Variant::CobsR } else { Variant::Cobs })
                .always_append_phantom(phantom)
                .lenient(lenient)
                .skip_empty_frames(skip)
                .max_frame_len(max)
        })
}

fn frames() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(
        prop_oneof![
            proptest::collection::vec(any::<u8>(), 0..40),
            proptest::collection::vec(prop_oneof![9 => 1u8..=255, 1 => Just(0u8)], 240..600),
            proptest::collection::vec(prop_oneof![Just(0u8), Just(1), Just(0xFF)], 0..12),
        ],
        0..6,
    )
}

/// Streams: valid frames, then optionally damaged (bytes flipped, cut).
fn stream() -> impl Strategy<Value = (Vec<u8>, Options)> {
    (
        frames(),
        options(),
        proptest::collection::vec((any::<usize>(), any::<u8>()), 0..4),
        any::<Option<usize>>(),
    )
        .prop_map(|(frames, o, flips, cut)| {
            let mut s = Vec::new();
            for f in &frames {
                s.extend(encode_with(f, &o.delimiter(true)));
            }
            if !s.is_empty() {
                for (at, b) in flips {
                    let i = at % s.len();
                    s[i] = b;
                }
                if let Some(c) = cut {
                    s.truncate(c % (s.len() + 1));
                }
            }
            (s, o)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn encoder_matches_slice(
        data in proptest::collection::vec(prop_oneof![9 => 1u8..=255, 1 => Just(0u8)], 0..800),
        o in options(),
        delimiter in any::<bool>(),
        chunks in proptest::collection::vec(1usize..300, 1..5),
        fail_every in prop_oneof![Just(0usize), 2usize..6],
    ) {
        let limited = o.delimiter(delimiter);
        let o = limited.max_frame_len(1 << 20);
        let mut enc = Encoder::new(o);
        let mut out = Vec::new();
        let mut calls = 0usize;
        // A sink that fails every `fail_every`-th call, accepting nothing
        // then (the `Write` contract); the encoder must make retries exact.
        let mut sink = |b: &[u8]| -> Result<()> {
            calls += 1;
            if fail_every != 0 && calls % fail_every == 0 {
                return Err(utilify_cobs::Error::from(std::io::Error::from(
                    std::io::ErrorKind::WouldBlock,
                )));
            }
            out.extend_from_slice(b);
            Ok(())
        };
        // Two frames through the same encoder: it resets after `finish`.
        for _ in 0..2 {
            let mut rest = &data[..];
            let mut sizes = chunks.iter().cycle();
            while !rest.is_empty() {
                let n = (*sizes.next().unwrap()).min(rest.len());
                let (used, r) = enc.encode(&rest[..n], &mut sink);
                prop_assert!(used <= n);
                prop_assert_eq!(used == n, r.is_ok());
                rest = &rest[used..];
            }
            while enc.finish(&mut sink).is_err() {}
        }
        let one = encode_with(&data, &o);
        prop_assert_eq!(out, [one.clone(), one].concat());

        // The frame limit: bytes past it are refused before any output.
        let mut enc = Encoder::new(limited);
        let mut sink = |_: &[u8]| -> Result<()> { Ok(()) };
        let (used, r) = enc.encode(&data, &mut sink);
        let max = limited.get_max_frame_len();
        prop_assert_eq!(used, data.len().min(max));
        prop_assert_eq!(r.is_err(), data.len() > max);
        if let Err(e) = r {
            prop_assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: max });
        }
    }

    #[test]
    fn streaming_decoders_match_model(
        (s, o) in stream(),
        chunks in proptest::collection::vec(1usize..50, 1..5),
    ) {
        let want = model(&s, &o);
        prop_assert_eq!(&by_push(&s, &o), &want, "push");
        prop_assert_eq!(&by_frame_decoder(&s, &o, &chunks), &want, "FrameDecoder");
        prop_assert_eq!(&by_reader(&s, &o, &chunks), &want, "FrameReader");
        #[cfg(feature = "tokio-util")]
        prop_assert_eq!(&by_codec(&s, &o, &chunks), &want, "CobsCodec");
    }

    #[test]
    fn streaming_decoders_match_model_on_noise(
        s in proptest::collection::vec(prop_oneof![3 => any::<u8>(), 1 => Just(0u8)], 0..700),
        o in options(),
        chunks in proptest::collection::vec(1usize..50, 1..5),
    ) {
        let want = model(&s, &o);
        prop_assert_eq!(&by_push(&s, &o), &want, "push");
        prop_assert_eq!(&by_frame_decoder(&s, &o, &chunks), &want, "FrameDecoder");
        prop_assert_eq!(&by_reader(&s, &o, &chunks), &want, "FrameReader");
        #[cfg(feature = "tokio-util")]
        prop_assert_eq!(&by_codec(&s, &o, &chunks), &want, "CobsCodec");
    }

    #[test]
    fn writer_round_trips(frames in frames(), o in options()) {
        let o = o.max_frame_len(1 << 20);
        let mut w = FrameWriter::new(Vec::new(), o);
        for f in &frames {
            w.write_frame(f).unwrap();
        }
        w.flush().unwrap();
        let wire = w.into_inner();
        let mut expect = Vec::new();
        for f in &frames {
            expect.extend(encode_with(f, &o.delimiter(true)));
        }
        prop_assert_eq!(&wire, &expect);
        // Every frame, even an empty payload, is at least `01 00` on the wire.
        let back: Vec<Vec<u8>> = FrameReader::new(&wire[..], o).collect::<Result<_>>().unwrap();
        prop_assert_eq!(back, frames);
    }
}

#[test]
fn decoder_events_for_cobsr_and_limits() {
    let mut d = Decoder::new(Options::COBS_R);
    // 03 2F A2 26 92 73 00: final code 26 is the last data byte.
    let events: Vec<Event> = [0x03, 0x2F, 0xA2, 0x26, 0x92, 0x73, 0x00]
        .iter()
        .map(|&b| d.push(b).unwrap())
        .collect();
    assert_eq!(
        events,
        [
            Event::Pending,
            Event::Byte(0x2F),
            Event::Byte(0xA2),
            Event::Byte(0x00),
            Event::Byte(0x92),
            Event::Byte(0x73),
            Event::FrameEnd {
                trailing: Some(0x26)
            },
        ]
    );

    // Limit: reported at the first byte past it, then resynchronised.
    let mut d = Decoder::new(Options::STANDARD.max_frame_len(2));
    assert_eq!(d.push(0x05).unwrap(), Event::Pending);
    assert_eq!(d.push(b'a').unwrap(), Event::Byte(b'a'));
    assert_eq!(d.push(b'b').unwrap(), Event::Byte(b'b'));
    let e = d.push(b'c').unwrap_err();
    assert_eq!(
        (e.kind(), e.position()),
        (ErrorKind::FrameTooLong { limit: 2 }, Some(3))
    );
    assert!(!d.is_idle());
    assert_eq!(d.push(b'd').unwrap(), Event::Pending);
    assert_eq!(d.push(0).unwrap(), Event::Pending);
    assert!(d.is_idle());
    assert_eq!(d.push(0x02).unwrap(), Event::Pending);
    assert_eq!(d.push(b'z').unwrap(), Event::Byte(b'z'));
    assert_eq!(d.push(0).unwrap(), Event::FrameEnd { trailing: None });

    // End of input inside a frame.
    let mut d = Decoder::new(Options::STANDARD);
    d.push(0x03).unwrap();
    d.push(b'x').unwrap();
    let e = d.finish().unwrap_err();
    assert_eq!(
        (e.kind(), e.position()),
        (ErrorKind::MissingDelimiter, Some(2))
    );
    let mut d = Decoder::new(Options::STANDARD.lenient(true));
    d.push(0x03).unwrap();
    d.push(b'x').unwrap();
    assert_eq!(d.finish().unwrap(), Event::FrameEnd { trailing: None });
}

#[test]
fn frame_decoder_with_fixed_buffer() {
    let mut d = FrameDecoder::new([0u8; 3], Options::STANDARD);
    assert_eq!(d.options().get_max_frame_len(), 3);
    let mut input: &[u8] = b"\x04abc\x00\x05abcd\x00\x02z\x00\x00";
    let mut got = Vec::new();
    while !input.is_empty() {
        let (n, r) = d.feed(input);
        input = &input[n..];
        if let Some(r) = r {
            got.push(r.map(<[u8]>::to_vec).map_err(|e| e.kind()));
        }
    }
    assert_eq!(
        got,
        [
            Ok(b"abc".to_vec()),
            Err(ErrorKind::FrameTooLong { limit: 3 }),
            Ok(b"z".to_vec()),
            Err(ErrorKind::Empty),
        ]
    );
    let mut d = FrameDecoder::new([0u8; 3], Options::STANDARD.skip_empty_frames(true));
    assert_eq!(d.push(0).unwrap(), None);
    assert_eq!(d.push(0x01).unwrap(), None);
    assert_eq!(d.push(0).unwrap(), Some(&b""[..]));
}

/// Nothing recurses and no large state lives on the stack: the streaming
/// types work on a 512 KiB thread with large frames.
#[test]
fn small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
            let mut w = FrameWriter::new(Vec::new(), Options::STANDARD);
            w.write_frame(&payload).unwrap();
            let wire = w.into_inner();
            let mut r = FrameReader::new(&wire[..], Options::STANDARD);
            assert_eq!(r.read_frame().unwrap(), Some(&payload[..]));
            let mut d = FrameDecoder::new(vec![0u8; payload.len()], Options::STANDARD);
            assert_eq!(d.feed(&wire).1.unwrap().unwrap(), &payload[..]);
            let mut enc = Encoder::new(Options::STANDARD.delimiter(true));
            let mut out = Vec::new();
            let mut sink = |b: &[u8]| -> Result<()> {
                out.extend_from_slice(b);
                Ok(())
            };
            enc.encode(&payload, &mut sink).1.unwrap();
            enc.finish(&mut sink).unwrap();
            assert_eq!(out, wire);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn finish_errors_are_terminal_until_reset() {
    let missing = (ErrorKind::MissingDelimiter, Some(2));
    let mut d = Decoder::new(Options::STANDARD);
    d.push(0x03).unwrap();
    d.push(b'x').unwrap();
    let kp = |e: utilify_cobs::Error| (e.kind(), e.position());
    assert_eq!(kp(d.finish().unwrap_err()), missing);
    assert_eq!(kp(d.finish().unwrap_err()), missing);
    assert_eq!(kp(d.push(0x01).unwrap_err()), missing);
    d.reset();
    assert_eq!(d.finish().unwrap(), Event::Pending);

    let mut fd = FrameDecoder::new([0u8; 8], Options::STANDARD);
    assert_eq!(fd.feed(b"\x03x"), (2, None));
    assert_eq!(kp(fd.finish().unwrap_err()), missing);
    assert_eq!(kp(fd.finish().unwrap_err()), missing);
    let (used, r) = fd.feed(b"\x02a\x00");
    assert_eq!((used, kp(r.unwrap().unwrap_err())), (3, missing));
    fd.reset();
    assert_eq!(fd.feed(b"\x02a\x00").1.unwrap().unwrap(), b"a");

    // Lenient COBS/R: the final code byte would push the frame past the
    // limit.
    let o = Options::COBS_R.lenient(true).max_frame_len(1);
    let mut d = Decoder::new(o);
    d.push(0x05).unwrap();
    d.push(b'a').unwrap();
    let e = d.finish().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::FrameTooLong { limit: 1 });
    assert_eq!(d.finish().unwrap_err(), e);

    // The encoder's frame-limit error is terminal for the frame too.
    let mut enc = Encoder::new(Options::STANDARD.max_frame_len(1));
    let mut sink = |_: &[u8]| -> Result<()> { Ok(()) };
    enc.push(1, &mut sink).unwrap();
    let e = enc.push(2, &mut sink).unwrap_err();
    assert_eq!(enc.finish(&mut sink).unwrap_err(), e);
    assert_eq!(enc.encode(b"", &mut sink).1.unwrap_err(), e);
    enc.reset();
    enc.push(1, &mut sink).unwrap();
    enc.finish(&mut sink).unwrap();
}
