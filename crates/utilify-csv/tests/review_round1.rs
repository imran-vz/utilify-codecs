//! Regression tests for library review round 1: retry after inner I/O
//! errors, cancellation, cooperative polling, streaming writers, header
//! names, sticky data errors, and the smaller findings.
#![cfg(all(feature = "tokio", feature = "serde", feature = "serde_json"))]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use utilify_csv::{
    ByteRecord, ErrorKind, Limit, QuoteStyle, ReadOptions, Reader, StringRecord, WriteOptions,
    Writer,
};

fn once<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = once(f.as_mut()) {
            return v;
        }
    }
}

/// Accepts 2 bytes, then fails once, then accepts everything; or (with
/// `pending`) accepts 2 bytes, then returns `Pending` once.
#[derive(Default)]
struct Sink {
    out: Vec<u8>,
    calls: usize,
    pending: bool,
    error: bool,
    max: usize,
}

impl Sink {
    fn take(&mut self, b: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        self.max = self.max.max(b.len());
        match self.calls {
            1 if self.error || self.pending => {
                self.out.extend_from_slice(&b[..2.min(b.len())]);
                Poll::Ready(Ok(2.min(b.len())))
            }
            2 if self.error => Poll::Ready(Err(io::ErrorKind::Other.into())),
            2 if self.pending => Poll::Pending,
            _ => {
                self.out.extend_from_slice(b);
                Poll::Ready(Ok(b.len()))
            }
        }
    }
}

impl io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self.take(b) {
            Poll::Ready(r) => r,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.take(b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Finding 2: an inner I/O error keeps the unsent suffix; the retry
/// delivers everything.
#[test]
fn retry_after_inner_error() {
    let mut sink = Sink {
        error: true,
        ..Sink::default()
    };
    {
        let mut w = Writer::from_writer(&mut sink);
        w.write_record(["abcdef"]).unwrap();
        assert!(w.flush().unwrap_err().is_io());
        w.flush().unwrap();
    }
    assert_eq!(sink.out, b"abcdef\r\n");
    let out = block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink {
            error: true,
            ..Sink::default()
        });
        w.write_record(["abcdef"]).await.unwrap();
        assert!(w.flush().await.unwrap_err().is_io());
        w.flush().await.unwrap();
        w.into_inner().await.unwrap().out
    });
    assert_eq!(out, b"abcdef\r\n");
    // A non-blocking sync output (`WouldBlock`) is retried the same way.
    let mut sink = Sink {
        pending: true,
        ..Sink::default()
    };
    {
        let mut w = Writer::from_writer(&mut sink);
        w.write_record(["abcdef"]).unwrap();
        assert!(w.flush().is_err());
        w.flush().unwrap();
    }
    assert_eq!(sink.out, b"abcdef\r\n");
}

/// Finding 3: cancelling a flush or a read loses and duplicates nothing.
#[test]
fn cancellation() {
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink {
            pending: true,
            ..Sink::default()
        });
        w.write_record(["abcdef"]).await.unwrap();
        {
            let mut f = std::pin::pin!(w.flush());
            assert!(once(f.as_mut()).is_pending());
        }
        w.flush().await.unwrap();
        assert_eq!(w.get_ref().out, b"abcdef\r\n");
    });

    struct Chunks(usize);
    impl tokio::io::AsyncRead for Chunks {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.0 += 1;
            match self.0 {
                1 => b.put_slice(b"ab"),
                2 => return Poll::Pending,
                3 => b.put_slice(b"cd\r\n"),
                _ => {}
            }
            Poll::Ready(Ok(()))
        }
    }
    block_on(async {
        let opts = ReadOptions::RFC4180.has_headers(false);
        let mut r = utilify_csv::tokio::AsyncReader::new(Chunks(0), &opts).unwrap();
        let mut rec = StringRecord::new();
        {
            let mut f = std::pin::pin!(r.read_record(&mut rec));
            assert!(once(f.as_mut()).is_pending());
        }
        assert!(r.read_record(&mut rec).await.unwrap());
        assert_eq!(rec, ["abcd"]);
    });

    // A write cancelled after it started encoding poisons the writer.
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink {
            pending: true,
            ..Sink::default()
        });
        let big = "x".repeat(64 << 10);
        {
            let mut f = std::pin::pin!(w.write_record([big.as_str(), "y"]));
            assert!(once(f.as_mut()).is_pending());
        }
        assert_eq!(
            w.write_record(["z"]).await.unwrap_err().kind(),
            &ErrorKind::Cancelled
        );
        assert_eq!(w.flush().await.unwrap_err().kind(), &ErrorKind::Cancelled);
    });
}

/// Finding 4: one poll does a bounded amount of work over always-ready
/// readers and writers.
#[test]
fn cooperative_polling() {
    struct ReadyLines {
        left: usize,
        calls: usize,
    }
    impl tokio::io::AsyncRead for ReadyLines {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            b: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.calls += 1;
            if self.left > 0 {
                self.left -= 1;
                for _ in 0..b.remaining() / 2 {
                    b.put_slice(b"\r\n");
                }
            }
            Poll::Ready(Ok(()))
        }
    }
    let opts = ReadOptions::RFC4180
        .skip_empty_lines(true)
        .has_headers(false);
    let mut r = utilify_csv::tokio::AsyncReader::new(
        ReadyLines {
            left: 1000,
            calls: 0,
        },
        &opts,
    )
    .unwrap();
    let mut rec = StringRecord::new();
    {
        let mut f = std::pin::pin!(r.read_record(&mut rec));
        assert!(once(f.as_mut()).is_pending());
    }
    assert!(
        r.get_ref().calls <= 64,
        "{} inner calls in one poll",
        r.get_ref().calls
    );
    assert!(!block_on(r.read_record(&mut rec)).unwrap());

    let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink::default());
    {
        let mut f = std::pin::pin!(w.write_record(std::iter::repeat_n("abcdef", 200_000)));
        assert!(once(f.as_mut()).is_pending());
    }
    assert!(
        w.get_ref().calls <= 64,
        "{} inner writes in one poll",
        w.get_ref().calls
    );
}

/// Finding 5: async writers stream; serializing is bounded by the record
/// limit, and inner writes are at most 8 KiB.
#[test]
fn streaming_writers() {
    block_on(async {
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink::default());
        w.write_record(["x".repeat(2 << 20)]).await.unwrap();
        w.flush().await.unwrap();
        assert!(
            w.get_ref().max <= 8 << 10,
            "inner write of {}",
            w.get_ref().max
        );
        let mut w = utilify_csv::tokio::AsyncWriter::from_writer(Sink::default());
        w.ready().await.unwrap();
        w.serialize(&vec!["abcdef"; 200_000]).unwrap();
        w.flush().await.unwrap();
        assert!(
            w.get_ref().max <= 8 << 10,
            "inner write of {}",
            w.get_ref().max
        );
        // The record limit applies before the buffer grows past it.
        let opts = WriteOptions::RFC4180.max_record_len(1000);
        let mut w = utilify_csv::tokio::AsyncWriter::new(Sink::default(), &opts).unwrap();
        let e = w.serialize(&vec!["abcdef"; 200]).unwrap_err();
        assert_eq!(
            e.kind(),
            &ErrorKind::LimitExceeded {
                limit: Limit::RecordLen,
                max: 1000
            }
        );
    });
    // The sync writer streams a long field too.
    let mut sink = Sink::default();
    {
        let mut w = Writer::from_writer(&mut sink);
        w.write_record(["y".repeat(1 << 20)]).unwrap();
    }
    assert!(sink.max <= 8 << 10, "inner write of {}", sink.max);
    assert_eq!(sink.out.len(), (1 << 20) + 2);
}

/// Finding 6: later records must have the header's names.
#[test]
fn header_names_are_checked() {
    let maps = [BTreeMap::from([("a", 1)]), BTreeMap::from([("b", 2)])];
    let e = utilify_csv::to_string(&maps).unwrap_err();
    assert!(e.to_string().contains("differ from the header"), "{e}");
}

/// Finding 7: byte → text conversion checks each field.
#[test]
fn per_field_utf8() {
    let r = ByteRecord::from(vec![&b"\xc3"[..], &b"\xa9"[..]]);
    let e = StringRecord::from_byte_record(r).unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::InvalidUtf8);
    assert_eq!(e.position().unwrap().field, 0);
    let mut r = Reader::from_reader(&b"\xc3,\xa9\r\nx,y\r\n"[..]);
    assert!(r.headers().is_err());
    // A text read needs a text header.
    let mut r = Reader::from_reader(&b"\xff\r\nx\r\n"[..]);
    assert_eq!(
        r.read_record(&mut StringRecord::new()).unwrap_err().kind(),
        &ErrorKind::InvalidUtf8
    );
}

/// Finding 8: positional targets refuse extra fields.
#[test]
fn positional_extra_fields() {
    let e = utilify_csv::from_str::<Vec<(String,)>>("a,b\r\nx,y\r\n").unwrap_err();
    assert!(e.to_string().contains("2 fields"), "{e}");
    let opts = ReadOptions::RFC4180.has_headers(false);
    #[derive(serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct P {
        a: String,
    }
    let mut de = utilify_csv::Deserializer::from_str("x,y\r\n", &opts).unwrap();
    assert!(<Vec<P> as serde::Deserialize>::deserialize(&mut de).is_err());
    // Sequences take every field.
    assert_eq!(
        utilify_csv::from_str::<Vec<Vec<String>>>("a,b\r\nx,y\r\n").unwrap(),
        [["x", "y"]]
    );
}

/// Finding 9: Never cannot write a lone empty field at the very end.
#[test]
fn never_lone_empty() {
    let opts = WriteOptions::RFC4180
        .quote_style(QuoteStyle::Never)
        .final_line_ending(false);
    assert_eq!(
        opts.write(&[[""]]).unwrap_err().kind(),
        &ErrorKind::NeedsQuotes
    );
    let opts = WriteOptions::RFC4180.quote_style(QuoteStyle::Never);
    let text = opts.write(&[[""]]).unwrap();
    assert_eq!(utilify_csv::read(&text).unwrap(), [[""]]);
    let v = serde_json::json!([[""]]);
    let j = utilify_csv::JsonToCsvOptions::RFC4180.write(
        WriteOptions::RFC4180
            .quote_style(QuoteStyle::Never)
            .final_line_ending(false),
    );
    assert!(utilify_csv::json::json_to_csv(&v, &j).is_err());
}

/// Finding 10: a short record is refused before anything is emitted, and
/// stays refused.
#[test]
fn short_record_is_sticky() {
    let mut w = Writer::from_writer(Vec::new());
    w.write_record(["a", "b"]).unwrap();
    let e = w.write_record(["x"]).unwrap_err();
    assert_eq!(w.end_record().unwrap_err(), e);
    assert_eq!(w.flush().unwrap_err(), e);
    assert_eq!(w.into_inner().unwrap_err().into_error(), e);
}

/// Finding 11: JSON → CSV is rectangular unless the writer is flexible.
#[test]
fn json_ragged_rows() {
    let v = serde_json::json!([[1, 2], [3]]);
    let strict = utilify_csv::JsonToCsvOptions::RFC4180;
    assert!(matches!(
        utilify_csv::json::json_to_csv(&v, &strict)
            .unwrap_err()
            .kind(),
        ErrorKind::FieldCount {
            expected: 2,
            found: 1
        }
    ));
    let flexible = strict.write(WriteOptions::RFC4180.flexible(true));
    let text = utilify_csv::json::json_to_csv(&v, &flexible).unwrap();
    assert_eq!(text, "1,2\r\n3\r\n");
}

/// Finding 12: an I/O error mid-record reports the field being read.
#[test]
fn io_error_position() {
    struct Fail(bool);
    impl io::Read for Fail {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            if self.0 {
                return Err(io::ErrorKind::Other.into());
            }
            self.0 = true;
            b[..4].copy_from_slice(b"a,b,");
            Ok(4)
        }
    }
    let mut r = Reader::new(Fail(false), &ReadOptions::RFC4180.has_headers(false)).unwrap();
    let e = r.read_record(&mut StringRecord::new()).unwrap_err();
    assert!(e.is_io());
    let at = e.position().unwrap();
    assert_eq!((at.byte, at.field), (4, 2));
}

/// Finding 13 and the BOM probe: options that cannot work are refused.
#[test]
fn invalid_options() {
    assert!(ReadOptions::RFC4180.max_fields(0).read("x").is_err());
    assert!(WriteOptions::RFC4180.max_fields(0).validate().is_err());
    assert!(WriteOptions::RFC4180.quote('\u{feff}').validate().is_err());
    assert!(
        WriteOptions::RFC4180
            .delimiter('\u{feff}')
            .validate()
            .is_err()
    );
}

/// Finding 1: a deep value kept whole is refused (or, with an unlimited
/// depth, cloned without recursion) on a 512 KiB stack.
#[test]
fn deep_retained_values() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut v = serde_json::Value::Null;
            for _ in 0..10_000 {
                v = serde_json::Value::Array(vec![v]);
            }
            let root = serde_json::Value::Object(serde_json::Map::from_iter([("a".to_owned(), v)]));
            let keep = utilify_csv::FlattenOptions::DEFAULT.keep_arrays(true);
            assert!(matches!(
                utilify_csv::json::flatten(&root, &keep).unwrap_err().kind(),
                ErrorKind::DepthLimit { limit: 128 }
            ));
            let levels = utilify_csv::FlattenOptions::DEFAULT.max_levels(1);
            assert!(utilify_csv::json::flatten(&root, &levels).is_err());
            let unlimited = keep.depth_limit(usize::MAX).max_value_depth(usize::MAX);
            let flat = utilify_csv::json::flatten(&root, &unlimited).unwrap();
            assert_eq!(flat.len(), 1);
            // serde_json drops recursively: dismantle by hand.
            for mut v in [serde_json::Value::Object(flat), root] {
                loop {
                    let next = match &mut v {
                        serde_json::Value::Array(a) => a.pop(),
                        serde_json::Value::Object(o) => o.remove("a"),
                        _ => None,
                    };
                    match next {
                        Some(n) => v = n,
                        None => break,
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Fuzz regression (serde target): a header that is not UTF-8 is an error
/// for slice and streaming deserialization alike, with or without records.
#[test]
fn fuzz_serde_header_utf8() {
    let data: &[u8] = include_bytes!("fixtures/fuzz-regressions/serde-header-utf8.bin");
    let slice = utilify_csv::from_slice::<Vec<BTreeMap<String, String>>>(data);
    let streamed: Result<Vec<BTreeMap<String, String>>, _> =
        Reader::from_reader(data).deserialize().collect();
    assert_eq!(slice.is_ok(), streamed.is_ok(), "{slice:?} vs {streamed:?}");
    assert!(utilify_csv::from_slice::<Vec<(u8,)>>(b"\xff\r\n").is_err());
}
