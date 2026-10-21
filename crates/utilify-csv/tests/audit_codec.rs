//! Cross-crate audit: the codec encoder never emits what its decoder
//! rejects, skipped input is bounded, codec defaults keep one call small,
//! and a frame-only codec is offered.
#![cfg(feature = "tokio-util")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use bytes::BytesMut;
use proptest::prelude::*;
use tokio_util::codec::{Decoder, Encoder};
use utilify_csv::codec::{CODEC_MAX_RECORD_LEN, CsvCodec, CsvFrameCodec};
use utilify_csv::{ErrorKind, Limit, LineEnding, ReadOptions, Terminator, WriteOptions};

#[test]
fn encoder_never_emits_what_the_decoder_rejects() {
    let mut c = CsvCodec::default();
    let mut dst = BytesMut::from(&b"keep"[..]);
    let e = c.encode([&b"\xff"[..]], &mut dst).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    assert_eq!(&dst[..], b"keep");
    // Sticky.
    assert_eq!(c.encode(["ok"], &mut dst).unwrap_err(), e);

    // Read limits stricter than the write limits.
    let read = ReadOptions::RFC4180.max_record_len(3);
    let mut c = CsvCodec::new(&read, &WriteOptions::RFC4180).unwrap();
    let mut dst = BytesMut::new();
    assert!(matches!(
        c.encode(["abcdef"], &mut dst).unwrap_err().kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::RecordLen,
            ..
        }
    ));
    assert!(dst.is_empty());
    // A ragged record the strict decoder would refuse.
    let mut c =
        CsvCodec::new(&ReadOptions::RFC4180, &WriteOptions::RFC4180.flexible(true)).unwrap();
    let mut dst = BytesMut::new();
    c.encode(["a", "b"], &mut dst).unwrap();
    let before = dst.clone();
    assert!(c.encode(["a"], &mut dst).is_err());
    assert_eq!(dst, before);
    // Framing must agree.
    assert!(
        CsvCodec::new(
            &ReadOptions::RFC4180,
            &WriteOptions::RFC4180.final_line_ending(false)
        )
        .is_err()
    );
    assert!(
        CsvCodec::new(
            &ReadOptions::RFC4180,
            &WriteOptions::RFC4180.line_ending(LineEnding::Lf)
        )
        .is_err()
    );
    assert!(
        CsvCodec::new(
            &ReadOptions::RFC4180.terminator(Terminator::Any),
            &WriteOptions::RFC4180.line_ending(LineEnding::Lf)
        )
        .is_ok()
    );
}

#[test]
fn skipped_input_is_bounded() {
    // A comment longer than the skip limit is refused after about the
    // limit's worth of input.
    let read = ReadOptions::RFC4180
        .comment(Some('#'))
        .max_record_len(1)
        .max_skip_len(1024);
    let mut c = CsvCodec::new(&read, &WriteOptions::RFC4180).unwrap();
    let mut wire = BytesMut::from(vec![b'a'; 8 << 20].as_slice());
    wire[0] = b'#';
    let e = c.decode(&mut wire).unwrap_err();
    assert_eq!(
        e.kind(),
        &ErrorKind::LimitExceeded {
            limit: Limit::SkipLen,
            max: 1024
        }
    );
    assert!(
        wire.len() >= (8 << 20) - 2048,
        "consumed {}",
        (8 << 20) - wire.len()
    );
    // Empty lines too, and for every reader.
    let read = ReadOptions::RFC4180
        .terminator(Terminator::Any)
        .skip_empty_lines(true)
        .max_skip_len(100);
    let text = "\n".repeat(1000) + "a\n";
    assert!(matches!(
        read.read(&text).unwrap_err().kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::SkipLen,
            ..
        }
    ));
    // Within the limit, and counted per record.
    let text = ("\n".repeat(50) + "a\n").repeat(10);
    assert_eq!(read.read(&text).unwrap().len(), 10);
    let commented = ReadOptions::RFC4180.comment(Some('#')).max_skip_len(8);
    assert_eq!(
        commented.read("#1234\r\na\r\n#1234\r\nb\r\n").unwrap(),
        [["a"], ["b"]]
    );
    assert!(commented.read("#12345678\r\na\r\n").is_err());
}

#[test]
fn codec_defaults_are_small() {
    assert_eq!(CODEC_MAX_RECORD_LEN, 256 << 10);
    // A record over the default refuses after about 256 KiB of work.
    let mut c = CsvCodec::default();
    let mut wire = BytesMut::from(vec![b'a'; 4 << 20].as_slice());
    wire.extend_from_slice(b"\r\n");
    assert!(matches!(
        c.decode(&mut wire).unwrap_err().kind(),
        ErrorKind::LimitExceeded {
            limit: Limit::RecordLen,
            max: CODEC_MAX_RECORD_LEN
        }
    ));
    assert!(wire.len() > (3 << 20));
    let mut f = CsvFrameCodec::default();
    let mut wire = BytesMut::from(vec![b'a'; 2 << 20].as_slice());
    assert!(f.decode(&mut wire).is_err());
}

/// Per-call time at the default limits (run in release:
/// `cargo test --release --features tokio-util --test audit_codec -- --ignored --nocapture`).
#[test]
#[ignore]
fn measure_default_call() {
    let mut c = CsvCodec::default();
    let mut wire = BytesMut::from(vec![b'a'; CODEC_MAX_RECORD_LEN - 2].as_slice());
    wire.extend_from_slice(b"\r\n");
    let start = std::time::Instant::now();
    assert!(c.decode(&mut wire).unwrap().is_some());
    println!("CsvCodec 256 KiB record: {:?}", start.elapsed());
    let mut f = CsvFrameCodec::default();
    let mut wire = BytesMut::from(vec![b'a'; CODEC_MAX_RECORD_LEN - 2].as_slice());
    wire.extend_from_slice(b"\r\n");
    let start = std::time::Instant::now();
    assert!(f.decode(&mut wire).unwrap().is_some());
    println!("CsvFrameCodec 256 KiB record: {:?}", start.elapsed());
    let mut c = CsvCodec::default();
    let mut dst = BytesMut::new();
    let field = "a".repeat(CODEC_MAX_RECORD_LEN - 2);
    let start = std::time::Instant::now();
    c.encode([field.as_str()], &mut dst).unwrap();
    println!("CsvCodec encode 256 KiB record: {:?}", start.elapsed());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// Frames are the input's bytes, record by record (the stream's BOM
    /// aside); parsing each frame on its own with `frame_options` gives
    /// exactly the record codec's records.
    #[test]
    fn frames_agree_with_records(
        data in prop::collection::vec(prop_oneof![Just(b','), Just(b'"'), Just(b'\r'), Just(b'\n'), Just(b'#'), Just(b'a'), Just(0xEF), Just(0xBB), Just(0xBF)], 0..60),
        bom in any::<bool>(),
        sizes in prop::collection::vec(1usize..6, 1..3),
        any_terminator in any::<bool>(),
    ) {
        let mut data = data;
        if bom {
            let mut v = "\u{feff}".as_bytes().to_vec();
            v.extend(data);
            data = v;
        }
        let terminator = if any_terminator { Terminator::Any } else { Terminator::CrLf };
        let read = ReadOptions::RFC4180.terminator(terminator).comment(Some('#')).flexible(true).lenient_quotes(true);
        let mut f = CsvFrameCodec::new(&read).unwrap();
        let mut c = CsvCodec::new(&read, &WriteOptions::RFC4180).unwrap();
        let (mut fb, mut cb) = (BytesMut::new(), BytesMut::new());
        let (mut frames, mut records) = (Vec::new(), Vec::new());
        let (mut ferr, mut cerr) = (None, None);
        let mut rest = &data[..];
        let mut i = 0;
        while !rest.is_empty() {
            let n = sizes[i % sizes.len()].min(rest.len());
            i += 1;
            fb.extend_from_slice(&rest[..n]);
            cb.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            while ferr.is_none() {
                match f.decode(&mut fb) {
                    Ok(Some(fr)) => frames.push(fr.to_vec()),
                    Ok(None) => break,
                    Err(e) => ferr = Some(e),
                }
            }
            while cerr.is_none() {
                match c.decode(&mut cb) {
                    Ok(Some(r)) => records.push(r),
                    Ok(None) => break,
                    Err(e) => cerr = Some(e),
                }
            }
        }
        if ferr.is_none() {
            match f.decode_eof(&mut fb) {
                Ok(Some(fr)) => frames.push(fr.to_vec()),
                Ok(None) => {}
                Err(e) => ferr = Some(e),
            }
        }
        if cerr.is_none() {
            match c.decode_eof(&mut cb) {
                Ok(Some(r)) => records.push(r),
                Ok(None) => {}
                Err(e) => cerr = Some(e),
            }
        }
        let body: &[u8] = data.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&data);
        let joined: Vec<u8> = frames.concat();
        // Framing errors are the reader's errors.
        // (The record codec also checks UTF-8, which framing does not.)
        let utf8 = matches!(cerr.as_ref().map(|e| e.kind()), Some(ErrorKind::InvalidUtf8));
        if !utf8 {
            prop_assert_eq!(ferr.is_some(), cerr.is_some(), "{:?} vs {:?}", ferr, cerr);
        }
        if ferr.is_none() && cerr.is_none() {
            // Exactly: the frames, then only skipped input (comment lines)
            // that no record followed.
            prop_assert_eq!(frames.len(), records.len());
            prop_assert!(body.len() >= joined.len());
            let (head, tail) = body.split_at(joined.len());
            prop_assert_eq!(head, &joined[..]);
            prop_assert!(tail.is_empty() || tail[0] == b'#', "tail {:?}", tail);
            prop_assert_eq!(f.frame_options().read_bytes(tail).unwrap().len(), 0);
        } else {
            prop_assert!(body.starts_with(&joined));
        }
        // Each frame parses, on its own, to its record.
        let opts = f.frame_options();
        let parsed: Vec<Vec<String>> = frames
            .iter()
            .take(records.len())
            .map(|fr| {
                let rows = opts.read_bytes(fr).unwrap();
                prop_assert_eq!(rows.len(), 1);
                Ok(rows.into_iter().next().unwrap())
            })
            .collect::<Result<_, TestCaseError>>()?;
        let recs: Vec<Vec<String>> = records.iter().map(|r| r.iter().map(String::from).collect()).collect();
        prop_assert_eq!(parsed, recs);
    }
}

#[test]
fn any_terminator_frames_include_the_whole_line_ending() {
    let read = ReadOptions::RFC4180.terminator(Terminator::Any);
    // The codec encodes under Any.
    let mut c = CsvCodec::new(&read, &WriteOptions::RFC4180).unwrap();
    let mut dst = BytesMut::new();
    c.encode(["a"], &mut dst).unwrap();
    c.encode(["b"], &mut dst).unwrap();
    assert_eq!(&dst[..], b"a\r\nb\r\n");
    // Frames carry their CRLF; CR alone ends a record at the next byte or
    // at the end.
    let mut f = CsvFrameCodec::new(&read).unwrap();
    let mut wire = BytesMut::from(&b"a\r\nb\r"[..]);
    assert_eq!(&f.decode(&mut wire).unwrap().unwrap()[..], b"a\r\n");
    assert!(f.decode(&mut wire).unwrap().is_none());
    wire.extend_from_slice(b"c\n");
    assert_eq!(&f.decode(&mut wire).unwrap().unwrap()[..], b"b\r");
    assert_eq!(&f.decode(&mut wire).unwrap().unwrap()[..], b"c\n");
    let mut wire = BytesMut::from(&b"d\r"[..]);
    assert!(f.decode(&mut wire).unwrap().is_none());
    assert_eq!(&f.decode_eof(&mut wire).unwrap().unwrap()[..], b"d\r");
    // Limits count the LF once, in the record.
    assert_eq!(
        read.clone().max_skip_len(0).read("a\r\nb\r\n").unwrap(),
        [["a"], ["b"]]
    );
    assert!(read.clone().max_record_len(2).read("a\r\n").is_err());
    assert!(read.clone().max_record_len(3).read("a\r\n").is_ok());
    assert_eq!(read.read("a\rb\n\rc").unwrap(), [["a"], ["b"], [""], ["c"]]);
}

#[test]
fn frames_keep_the_stream_bom_context() {
    let mut f = CsvFrameCodec::default();
    let mut wire = BytesMut::from("\u{feff}x\r\n\u{feff}b\r\n".as_bytes());
    let a = f.decode(&mut wire).unwrap().unwrap();
    let b = f.decode(&mut wire).unwrap().unwrap();
    let opts = f.frame_options();
    assert_eq!(opts.read_bytes(&a).unwrap(), [["x"]]);
    assert_eq!(opts.read_bytes(&b).unwrap(), [["\u{feff}b"]]);
    assert_eq!(
        ReadOptions::RFC4180
            .read("\u{feff}x\r\n\u{feff}b\r\n")
            .unwrap(),
        [["x"], ["\u{feff}b"]]
    );
}

/// The skip limit's error is at the first byte past it, however the input
/// is chunked (the comment fast path and byte-by-byte reading agree).
#[test]
fn skip_error_position_is_chunk_independent() {
    struct Chunks<'a>(&'a [u8], usize);
    impl std::io::Read for Chunks<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.1.min(buf.len()).min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    for text in [
        "#123456789\r\na\r\n",
        "#1234\r\n#5678\r\na\r\n",
        "\r\n#1234567\r\na\r\n",
    ] {
        for max in [0usize, 1, 5, 8, 9] {
            let opts = ReadOptions::RFC4180
                .comment(Some('#'))
                .max_skip_len(max)
                .has_headers(false)
                .flexible(true);
            let want = opts.read(text);
            for size in 1..6 {
                let mut r = utilify_csv::Reader::new(Chunks(text.as_bytes(), size), &opts).unwrap();
                let got: Result<Vec<Vec<String>>, _> = r
                    .records()
                    .map(|r| r.map(|r| r.iter().map(String::from).collect()))
                    .collect();
                assert_eq!(got, want, "{text:?} max {max} chunk {size}");
            }
        }
    }
    let e = ReadOptions::RFC4180
        .comment(Some('#'))
        .max_skip_len(8)
        .read("#123456789\r\na\r\n")
        .unwrap_err();
    assert_eq!(
        (e.position().unwrap().byte, e.position().unwrap().column),
        (8, 9)
    );
}

/// Slow-path worst cases at the default limits (release, `--ignored`).
#[test]
#[ignore]
fn measure_worst_cases() {
    let l = CODEC_MAX_RECORD_LEN;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("commas", vec![b','; l - 2]),
        ("doubled quotes", {
            let mut v = vec![b'"'];
            v.extend(std::iter::repeat_n(b'"', l - 4));
            v.push(b'"');
            v
        }),
        ("non-ASCII", "é".repeat((l - 2) / 2).into_bytes()),
        ("quoted ASCII with delimiters", {
            let mut v = vec![b'"'];
            v.extend(
                std::iter::repeat_n(b'a', l - 4)
                    .enumerate()
                    .map(|(i, b)| if i % 2 == 0 { b',' } else { b }),
            );
            v.push(b'"');
            v
        }),
    ];
    for (name, mut data) in cases {
        data.extend_from_slice(b"\r\n");
        let mut c = CsvCodec::new(
            &utilify_csv::codec::default_read_options().flexible(true),
            &utilify_csv::codec::default_write_options(),
        )
        .unwrap();
        let mut wire = BytesMut::from(data.as_slice());
        let start = std::time::Instant::now();
        let r = c.decode(&mut wire);
        println!("{name}: {:?} ok={}", start.elapsed(), r.is_ok());
        let mut f = CsvFrameCodec::default();
        let mut wire = BytesMut::from(data.as_slice());
        let start = std::time::Instant::now();
        let r = f.decode(&mut wire);
        println!("{name} (frame): {:?} ok={}", start.elapsed(), r.is_ok());
    }
}

/// A skipped comment at the default limit (release, `--ignored`).
#[test]
#[ignore]
fn measure_comment() {
    let read = utilify_csv::codec::default_read_options().comment(Some('#'));
    let mut c = CsvCodec::new(&read, &utilify_csv::codec::default_write_options()).unwrap();
    let mut data = vec![b'#'];
    data.extend(vec![b'x'; CODEC_MAX_RECORD_LEN - 3]);
    data.extend_from_slice(b"\r\n");
    data.extend(vec![b'a'; CODEC_MAX_RECORD_LEN - 2]);
    data.extend_from_slice(b"\r\n");
    let mut wire = BytesMut::from(data.as_slice());
    let start = std::time::Instant::now();
    let r = c.decode(&mut wire);
    println!(
        "1 MiB comment + 256 KiB record: {:?} ok={}",
        start.elapsed(),
        matches!(r, Ok(Some(_)))
    );
}
